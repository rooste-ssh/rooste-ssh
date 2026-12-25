//! The application window: menu, session manager, tabs and dialogs.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use egui::{RichText, Ui};
use egui_tiles::{Container, LinearDir, SimplificationOptions, Tile, TileId, Tree, UiResponse};
use rooste_core::import::{putty, ssh_config};
use rooste_core::{Config, ConfigLocation, Profile, Protocol, SecretStore, Settings, Theme};
use rooste_protocols::ssh::AgentSource;
use rooste_tmux::TmuxWindowSnapshot;

use crate::dialogs::{self, Decision, ProfileEditor, SettingsEditor};
use crate::icons;
use crate::manager::{self, ManagerAction, ManagerState};
use crate::palette::{self as command_palette, Command};
use crate::picker::{PickId, PickKind, Picker, path_row};
use crate::session::ConnectRequest;
use crate::tab::{SessionTab, TabAction, TmuxRole};
use crate::theme;
use crate::tmux::{TmuxTarget, TmuxView};
use crate::tools::{AgentAction, AgentWindow, KeyConverter, KeyGenerator};
use crate::widgets;

pub use crate::tab::TabState;

/// Fields of the quick-connect form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectForm {
    pub host: String,
    pub port: String,
    pub user: String,
    pub password: String,
    pub key_file: String,
    pub use_agent: bool,
    pub allow_legacy: bool,
}

impl Default for ConnectForm {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: "22".into(),
            user: std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_default(),
            password: String::new(),
            key_file: String::new(),
            use_agent: true,
            allow_legacy: false,
        }
    }
}

impl ConnectForm {
    /// Validate the form into a request, or explain what is missing.
    pub fn request(&self) -> Result<ConnectRequest, String> {
        let host = self.host.trim();
        if host.is_empty() {
            return Err("Enter a host name.".into());
        }
        let port = self
            .port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|&p| p != 0)
            .ok_or("Port must be a number between 1 and 65535.")?;
        let user = self.user.trim();
        if user.is_empty() {
            return Err("Enter a user name.".into());
        }
        let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        Ok(ConnectRequest {
            host: host.to_owned(),
            port,
            user: user.to_owned(),
            password: non_empty(&self.password),
            key_file: non_empty(self.key_file.trim()).map(|p| rooste_core::expand_tilde(&p)),
            key_passphrase: None,
            use_agent: self.use_agent,
            allow_legacy: self.allow_legacy,
            known_hosts: None,
            cols: 80,
            rows: 24,
            prompt_for_password: true,
            proxy_jump: None,
            forward_agent: false,
            forward_x11: false,
            agent: AgentSource::Default,
            tunnels: Vec::new(),
            protocol: Protocol::Ssh,
            serial: Default::default(),
            tmux_command: None,
            tmux_scrollback_capture: 1_000,
            tmux_pause_after_secs: 5,
        })
    }
}

/// An open dialog.
#[derive(Debug)]
pub enum Dialog {
    EditProfile(Box<ProfileEditor>),
    Settings(SettingsEditor),
    DeleteProfile(String),
    CloseTab(TileId),
    /// Close a window or pane in the tmux session of the tab with this id.
    CloseTmux(u64, TmuxTarget),
    QuickConnect,
    Palette {
        query: String,
    },
    KeyGenerator(Box<KeyGenerator>),
    KeyConverter(Box<KeyConverter>),
    Agent(Box<AgentWindow>),
}

/// A message in the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub error: bool,
    /// A web link shown after the text.
    pub link: Option<(String, String)>,
}

/// Where imports read from; overridable for tests.
#[derive(Debug, Clone, Default)]
pub struct ImportSources {
    pub putty_dir: Option<PathBuf>,
    pub ssh_config: Option<PathBuf>,
}

struct TabBehavior {
    close_requests: Vec<TileId>,
    /// Picked from a tab's right-click menu.
    menu_actions: Vec<(TileId, TabMenuAction)>,
    /// Where scripts are kept, for the "Run script" menu.
    scripts_dir: Option<PathBuf>,
    /// The app's tmux sessions, while the tabs are drawn.
    tmux: BTreeMap<u64, TmuxView>,
    /// Windows and panes to close, in the tab with this id.
    tmux_close: Vec<(u64, TmuxTarget)>,
    /// Some terminal has the keyboard focus.
    terminal_focused: bool,
    /// The "New tab" button was clicked.
    new_tab: bool,
}

/// What a tab's status mark shows.
#[derive(Clone, Copy)]
enum TabStatus {
    Live,
    Busy,
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TabMenuAction {
    Duplicate,
    SplitRight,
    SplitDown,
    Files,
    Log,
    Record,
    RunScript(String),
    StopScript,
    OpenScriptsFolder,
    Reconnect,
    TmuxNewWindow,
    TmuxDetach,
    TmuxSyncPanes,
    Close,
}

impl egui_tiles::Behavior<SessionTab> for TabBehavior {
    fn pane_ui(&mut self, ui: &mut Ui, _tile_id: TileId, tab: &mut SessionTab) -> UiResponse {
        match self.tmux.get_mut(&tab.id) {
            Some(tmux) => {
                if let Some(target) = tmux.ui(ui, tab) {
                    self.tmux_close.push((tab.id, target));
                }
            }
            None => tab.ui(ui),
        }
        UiResponse::None
    }

    fn tab_title_for_pane(&mut self, tab: &SessionTab) -> egui::WidgetText {
        tab.title().into()
    }

    fn is_tab_closable(&self, _tiles: &egui_tiles::Tiles<SessionTab>, _tile_id: TileId) -> bool {
        true
    }

    fn on_tab_close(
        &mut self,
        _tiles: &mut egui_tiles::Tiles<SessionTab>,
        tile_id: TileId,
    ) -> bool {
        // Closing is decided by the app (it may ask first).
        self.close_requests.push(tile_id);
        false
    }

    fn tab_bar_height(&self, _style: &egui::Style) -> f32 {
        36.0
    }

    fn tab_bar_color(&self, visuals: &egui::Visuals) -> egui::Color32 {
        theme::colors(visuals).chrome
    }

    fn tab_bar_hline_stroke(&self, _visuals: &egui::Visuals) -> egui::Stroke {
        egui::Stroke::NONE
    }

    fn gap_width(&self, _style: &egui::Style) -> f32 {
        1.0
    }

    /// "New tab" after the last tab.
    fn tab_bar_trailing_ui(
        &mut self,
        _tiles: &egui_tiles::Tiles<SessionTab>,
        ui: &mut Ui,
        _tile_id: TileId,
        _tabs: &egui_tiles::Tabs,
    ) {
        ui.add_space(4.0);
        if widgets::icon_button_enabled(
            ui,
            true,
            icons::ADD,
            "New tab",
            "New connection (Ctrl+Shift+T)",
        )
        .clicked()
        {
            self.new_tab = true;
        }
    }

    fn tab_ui(
        &mut self,
        tiles: &mut egui_tiles::Tiles<SessionTab>,
        ui: &mut Ui,
        id: egui::Id,
        tile_id: TileId,
        state: &egui_tiles::TabState,
    ) -> egui::Response {
        let c = theme::colors(ui.visuals());
        let tmux = match tiles.get(tile_id) {
            Some(Tile::Pane(tab)) => self.tmux.get(&tab.id).map(TmuxView::has_focus),
            _ => None,
        };
        let (name, label, badges, status, focused) = match tiles.get(tile_id) {
            Some(Tile::Pane(tab)) => (
                tab.name.clone(),
                tab.title(),
                tab.badges(),
                match tab.state {
                    TabState::Connected => TabStatus::Live,
                    TabState::Connecting(_) | TabState::Reconnecting { .. } => TabStatus::Busy,
                    TabState::Closed(_) | TabState::Failed(_) => TabStatus::Ended,
                },
                tmux.unwrap_or(tab.view.has_focus),
            ),
            _ => {
                let text = self.tab_title_for_tile(tiles, tile_id).text().to_owned();
                (text.clone(), text, Vec::new(), TabStatus::Live, false)
            }
        };
        const MARGIN: f32 = 12.0;
        const STATUS: f32 = 16.0;
        const BADGE: f32 = 18.0;
        const CLOSE: f32 = 22.0;
        // With a split, the tab that gets the keyboard input stands out. While
        // no terminal has the focus (in a dialog, say), none is dimmed.
        let elsewhere = self.terminal_focused && !focused;
        let color = if state.active && !elsewhere {
            c.strong
        } else {
            c.muted
        };
        let font = egui::FontId::proportional(14.0);
        let mut job = egui::text::LayoutJob::simple_singleline(name, font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(220.0);
        let galley = ui.painter().layout_job(job);
        let tag = tmux.is_some().then(|| {
            let font = egui::FontId::proportional(12.0);
            ui.painter()
                .layout_no_wrap("tmux".to_owned(), font, c.muted)
        });
        let tag_width = tag.as_ref().map_or(0.0, |tag| tag.size().x + 8.0);
        let width = MARGIN
            + STATUS
            + galley.size().x
            + tag_width
            + badges.len() as f32 * BADGE
            + CLOSE
            + MARGIN;
        let (_, tab_rect) = ui.allocate_space(egui::vec2(width, ui.available_height()));

        let draggable = self.is_tile_draggable(tiles, tile_id);
        let sense = if draggable {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::click()
        };
        let tab_response = ui.interact(tab_rect, id, sense);
        tab_response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), state.active, &label)
        });

        if ui.is_rect_visible(tab_rect) && !state.is_being_dragged {
            let painter = ui.painter();
            let corners = egui::CornerRadius {
                nw: 8,
                ne: 8,
                sw: 0,
                se: 0,
            };
            let shape = tab_rect.with_min_y(tab_rect.top() + 4.0);
            if state.active {
                painter.rect_filled(shape, corners, c.well);
            } else if tab_response.hovered() {
                painter.rect_filled(shape.shrink2(egui::vec2(2.0, 3.0)), theme::RADIUS, c.hover);
            }

            let middle = shape.center().y;
            let mut x = tab_rect.left() + MARGIN;
            let dot = egui::pos2(x + 4.0, middle);
            match status {
                TabStatus::Live => {
                    painter.circle_filled(dot, 3.5, c.connected);
                }
                TabStatus::Busy => {
                    painter.circle_stroke(dot, 3.5, egui::Stroke::new(1.5, c.warning));
                }
                TabStatus::Ended => {
                    painter.text(
                        dot,
                        egui::Align2::CENTER_CENTER,
                        icons::CLOSE,
                        icons::font(12.0),
                        c.error,
                    );
                }
            }
            x += STATUS;
            let top = middle - galley.size().y / 2.0;
            let name_width = galley.size().x;
            painter.galley(egui::pos2(x, top), galley, color);
            x += name_width + 6.0;
            if let Some(tag) = tag {
                let top = middle - tag.size().y / 2.0;
                painter.galley(egui::pos2(x + 2.0, top), tag, c.muted);
                x += tag_width;
            }
            for (icon, _) in &badges {
                painter.text(
                    egui::pos2(x, middle),
                    egui::Align2::LEFT_CENTER,
                    icon,
                    icons::font(14.0),
                    c.warning,
                );
                x += BADGE;
            }

            let close_rect = egui::Rect::from_center_size(
                egui::pos2(tab_rect.right() - MARGIN - 4.0, middle),
                egui::Vec2::splat(20.0),
            );
            let close = ui.interact(close_rect, id.with("close"), egui::Sense::click());
            close.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "Close")
            });
            // The button stays in the tab order; it's only drawn when it's
            // likely to be wanted.
            if state.active || tab_response.hovered() || close.hovered() || close.has_focus() {
                if close.hovered() || close.has_focus() {
                    ui.painter().rect_filled(close_rect, 4.0, c.pressed);
                }
                ui.painter().text(
                    close_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    icons::CLOSE,
                    icons::font(13.0),
                    if close.hovered() { c.strong } else { c.muted },
                );
            }
            if (close.clicked() || tab_response.middle_clicked())
                && self.on_tab_close(tiles, tile_id)
            {
                tiles.remove(tile_id);
            }
        }

        self.on_tab_button(tiles, tile_id, tab_response)
    }

    fn on_tab_button(
        &mut self,
        tiles: &mut egui_tiles::Tiles<SessionTab>,
        tile_id: TileId,
        response: egui::Response,
    ) -> egui::Response {
        let Some(Tile::Pane(tab)) = tiles.get_mut(tile_id) else {
            return response;
        };
        let ended = tab.has_ended();
        let is_tmux = self.tmux.contains_key(&tab.id);
        // With tmux, the menu is about the active pane.
        let tab = match self.tmux.get_mut(&tab.id) {
            Some(tmux) => match tmux.active_pane_mut() {
                Some(pane) => pane,
                None => tab,
            },
            None => tab,
        };
        if response.clicked() {
            tab.view.focus_requested = true;
        }
        let logging = tab.log.is_some();
        let recording = tab.recording.is_some();
        let running_script = tab.script.is_some();
        let scripts_dir = self.scripts_dir.clone();
        response.context_menu(|ui| {
            let mut item = |ui: &mut Ui, label: &str, action: TabMenuAction| {
                if ui.button(label).clicked() {
                    self.menu_actions.push((tile_id, action));
                    ui.close();
                }
            };
            item(ui, "Duplicate tab", TabMenuAction::Duplicate);
            item(ui, "Split right", TabMenuAction::SplitRight);
            item(ui, "Split down", TabMenuAction::SplitDown);
            item(ui, "Files (SFTP)", TabMenuAction::Files);
            let log_label = if logging {
                "Stop logging"
            } else {
                "Start logging…"
            };
            item(ui, log_label, TabMenuAction::Log);
            let record_label = if recording {
                "Stop recording"
            } else {
                "Record session…"
            };
            item(ui, record_label, TabMenuAction::Record);
            if running_script {
                item(ui, "Stop script", TabMenuAction::StopScript);
            } else {
                ui.menu_button("Run script", |ui| {
                    let scripts = scripts_dir
                        .as_deref()
                        .map(crate::scripting::list_scripts)
                        .unwrap_or_default();
                    if scripts.is_empty() {
                        ui.weak("No scripts yet");
                    }
                    for name in scripts {
                        item(ui, &name, TabMenuAction::RunScript(name.clone()));
                    }
                    ui.separator();
                    item(ui, "Open scripts folder", TabMenuAction::OpenScriptsFolder);
                });
            }
            if is_tmux {
                ui.separator();
                item(ui, "tmux: Synchronize panes", TabMenuAction::TmuxSyncPanes);
                item(ui, "tmux: New window", TabMenuAction::TmuxNewWindow);
                item(ui, "tmux: Detach session", TabMenuAction::TmuxDetach);
            }
            if ended {
                item(ui, "Reconnect", TabMenuAction::Reconnect);
            }
            ui.separator();
            item(ui, "Close tab", TabMenuAction::Close);
        });
        response
    }

    fn simplification_options(&self) -> SimplificationOptions {
        SimplificationOptions {
            all_panes_must_have_tabs: true,
            ..SimplificationOptions::default()
        }
    }
}

/// The rooste-ssh application.
type UpdateReceiver = std::sync::mpsc::Receiver<Result<Option<crate::update::Release>, String>>;

pub struct RoosteApp {
    runtime: tokio::runtime::Runtime,
    pub config: Config,
    config_path: Option<PathBuf>,
    secrets: Arc<dyn SecretStore>,
    pub tree: Tree<SessionTab>,
    /// The tmux sessions, by the id of the tab they are shown in.
    pub tmux: BTreeMap<u64, TmuxView>,
    pub manager: ManagerState,
    pub dialog: Option<Dialog>,
    pub quick: ConnectForm,
    pub quick_error: Option<String>,
    pub notice: Option<Notice>,
    pub show_manager: bool,
    /// Input in one tab goes to all connected tabs.
    pub broadcast: bool,
    agent: AgentSource,
    /// The built-in SSH agent, once started.
    pub builtin_agent: Option<rooste_keys::Agent>,
    /// Result of the startup update check, when it finishes.
    /// A running update check, and whether the user asked for it.
    update_check: Option<(UpdateReceiver, bool)>,
    /// Where update checks ask; overridable for tests.
    update_api: String,
    /// A newer release to tell the user about, in a banner.
    pub update_banner: Option<crate::update::Release>,
    /// The UI context, once known, to wake the UI from background threads.
    ctx: Option<egui::Context>,
    /// Serial ports found when the profile editor opened.
    serial_ports: Vec<String>,
    /// Native file dialogs for the "Browse…" buttons.
    pub picker: Picker,
    /// The session waiting for the "Start logging…" dialog.
    log_target: Option<u64>,
    /// The session waiting for the "Record session…" dialog.
    recording_target: Option<u64>,
    known_hosts: Option<PathBuf>,
    imports: ImportSources,
    window_title: String,
    applied_theme: Option<Theme>,
    /// Each tab group's selected tab in the last frame, to move the keyboard
    /// focus along when it changes.
    selected_tabs: HashMap<TileId, TileId>,
}

impl std::fmt::Debug for RoosteApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoosteApp")
            .field(
                "tabs",
                &self.tabs().map(|t| (&t.name, &t.state)).collect::<Vec<_>>(),
            )
            .field("dialog", &self.dialog)
            .field("notice", &self.notice)
            .finish_non_exhaustive()
    }
}

impl RoosteApp {
    /// The app with the user's configuration and the OS credential store.
    pub fn new() -> Self {
        let location = ConfigLocation::detect();
        let (config, path, notice) = match Config::load(&location.path) {
            Ok(config) => (config, Some(location.path), None),
            Err(e) => (
                Config::default(),
                // Do not overwrite a file we could not read.
                None,
                Some(Notice {
                    text: format!("{e}; changes will not be saved"),
                    error: true,
                    link: None,
                }),
            ),
        };
        let mut app = Self::with_config(config, path, Arc::new(crate::secrets::KeyringStore));
        app.notice = notice;
        app
    }

    /// An app with the given configuration. `config_path` of `None` keeps
    /// changes in memory only.
    pub fn with_config(
        config: Config,
        config_path: Option<PathBuf>,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rooste-net")
            .enable_all()
            .build()
            .expect("start tokio runtime");
        let picker = Picker::new(runtime.handle().clone());
        Self {
            runtime,
            config,
            config_path,
            secrets,
            tree: Tree::empty(egui::Id::unique("tabs")),
            manager: ManagerState::default(),
            dialog: None,
            quick: ConnectForm::default(),
            quick_error: None,
            notice: None,
            show_manager: true,
            broadcast: false,
            agent: AgentSource::Default,
            builtin_agent: None,
            update_check: None,
            update_api: crate::update::RELEASES_API.into(),
            update_banner: None,
            ctx: None,
            serial_ports: Vec::new(),
            picker,
            tmux: BTreeMap::new(),
            log_target: None,
            recording_target: None,
            known_hosts: None,
            imports: ImportSources::default(),
            window_title: String::new(),
            applied_theme: None,
            selected_tabs: HashMap::new(),
        }
    }

    /// Use a specific known_hosts file instead of `~/.ssh/known_hosts`.
    pub fn with_known_hosts(mut self, path: PathBuf) -> Self {
        self.known_hosts = Some(path);
        self
    }

    /// Check GitHub for a newer release in the background, if enabled.
    pub fn with_update_check(mut self) -> Self {
        if self.config.settings.check_updates {
            self.check_for_updates(false);
        }
        self
    }

    /// The UI context, so background work can wake the UI.
    pub fn with_context(mut self, ctx: egui::Context) -> Self {
        self.ctx = Some(ctx);
        self
    }

    /// Ask this URL instead of GitHub for the latest release (tests).
    pub fn with_update_api(mut self, url: impl Into<String>) -> Self {
        self.update_api = url.into();
        self
    }

    /// Look for a newer release in the background. A check the user asked
    /// for also reports "up to date" and errors, and ignores a skipped
    /// version.
    pub fn check_for_updates(&mut self, manual: bool) {
        let (tx, rx) = std::sync::mpsc::channel();
        let api = self.update_api.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let latest = crate::update::fetch_latest(
                &api,
                env!("CARGO_PKG_VERSION"),
                crate::update::Install::detect(),
            );
            let _ = tx.send(latest);
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        self.update_check = Some((rx, manual));
    }

    fn update_result(&mut self) {
        let Some((rx, manual)) = &self.update_check else {
            return;
        };
        let manual = *manual;
        let Ok(result) = rx.try_recv() else { return };
        self.update_check = None;
        match result {
            Ok(Some(release)) => {
                if manual || release.version != self.config.settings.skipped_version {
                    self.update_banner = Some(release);
                }
            }
            Ok(None) if manual => self.notify(
                format!(
                    "You have the latest version of Rooste SSH ({}).",
                    env!("CARGO_PKG_VERSION")
                ),
                false,
            ),
            Err(e) if manual => self.notify(format!("Could not check for updates: {e}"), true),
            _ => {}
        }
    }

    /// The "new version" banner below the menu bar.
    fn update_banner_ui(&mut self, ui: &mut Ui) {
        let Some(release) = self.update_banner.clone() else {
            return;
        };
        let c = theme::colors(ui.visuals());
        egui::Panel::top("update-banner")
            .frame(
                egui::Frame::side_top_panel(&ui.ctx().global_style())
                    .fill(c.selection)
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    widgets::icon_label(ui, icons::DOWNLOAD, c.accent);
                    ui.label(
                        RichText::new(format!(
                            "Rooste SSH {} is available (you have {}).",
                            release.version,
                            env!("CARGO_PKG_VERSION")
                        ))
                        .strong(),
                    );
                    if ui.button("Release notes").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&release.url));
                    }
                    if ui.button("Download").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&release.download));
                    }
                    if ui
                        .button("Skip this version")
                        .on_hover_text("Don't tell me about this version again")
                        .clicked()
                    {
                        self.config.settings.skipped_version = release.version.clone();
                        self.save_config();
                        self.update_banner = None;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::icon_button(ui, icons::CLOSE, "Hide until next start").clicked()
                        {
                            self.update_banner = None;
                        }
                    });
                });
            });
    }

    /// Use a specific SSH agent for login and forwarding.
    pub fn with_agent(mut self, agent: AgentSource) -> Self {
        self.agent = agent;
        self
    }

    pub fn with_import_sources(mut self, imports: ImportSources) -> Self {
        self.imports = imports;
        self
    }

    pub fn secrets(&self) -> &dyn SecretStore {
        &*self.secrets
    }

    /// All open sessions: the tabs, and the tmux panes in them.
    pub fn tabs(&self) -> impl Iterator<Item = &SessionTab> {
        let tabs = self.tree.tiles.tiles().filter_map(|tile| match tile {
            Tile::Pane(tab) => Some(tab),
            Tile::Container(_) => None,
        });
        tabs.chain(self.tmux.values().flat_map(|tmux| tmux.panes.values()))
    }

    /// All open sessions, mutably.
    pub fn tabs_mut(&mut self) -> impl Iterator<Item = &mut SessionTab> {
        let tabs = self
            .tree
            .tiles
            .iter_mut()
            .filter_map(|(_, tile)| match tile {
                Tile::Pane(tab) => Some(tab),
                Tile::Container(_) => None,
            });
        let panes = self.tmux.values_mut();
        tabs.chain(panes.flat_map(|tmux| tmux.panes.values_mut()))
    }

    /// Whether this is a tab whose terminal is hidden behind tmux's windows.
    fn is_gateway(tab: &SessionTab) -> bool {
        matches!(tab.tmux_role, TmuxRole::Gateway { .. })
    }

    /// The tmux session in a tab.
    fn tmux(&self, id: TileId) -> Option<&TmuxView> {
        self.tmux.get(&self.tab(id)?.id)
    }

    /// The session that gets the input in a tab: the tab's own or, with
    /// tmux, the active pane's.
    fn session(&self, id: TileId) -> Option<&SessionTab> {
        let tab = self.tab(id)?;
        let pane = self.tmux.get(&tab.id).and_then(TmuxView::active_pane);
        Some(pane.unwrap_or(tab))
    }

    fn session_mut(&mut self, id: TileId) -> Option<&mut SessionTab> {
        let session = self.session(id)?.id;
        self.session_by_id(session)
    }

    fn session_by_id(&mut self, id: u64) -> Option<&mut SessionTab> {
        self.tabs_mut().find(|tab| tab.id == id)
    }

    fn tab(&self, id: TileId) -> Option<&SessionTab> {
        match self.tree.tiles.get(id) {
            Some(Tile::Pane(tab)) => Some(tab),
            _ => None,
        }
    }

    fn tab_mut(&mut self, id: TileId) -> Option<&mut SessionTab> {
        match self.tree.tiles.get_mut(id) {
            Some(Tile::Pane(tab)) => Some(tab),
            _ => None,
        }
    }

    fn find_tile_by_tab_id(&self, tab_id: u64) -> Option<TileId> {
        self.tree
            .tiles
            .iter()
            .find_map(|(tile_id, tile)| match tile {
                Tile::Pane(tab) if tab.id == tab_id => Some(*tile_id),
                _ => None,
            })
    }

    fn has_active_tmux(&self) -> bool {
        !self.tmux.is_empty()
    }

    /// The first visible tab.
    fn active_tab_id(&self) -> Option<TileId> {
        self.tree
            .active_tiles()
            .into_iter()
            .find(|id| matches!(self.tree.tiles.get(*id), Some(Tile::Pane(_))))
    }

    fn save_config(&mut self) {
        if let Some(path) = &self.config_path
            && let Err(e) = self.config.save(path)
        {
            self.notice = Some(Notice {
                text: e.to_string(),
                error: true,
                link: None,
            });
        }
    }

    fn notify(&mut self, text: impl Into<String>, error: bool) {
        self.notice = Some(Notice {
            text: text.into(),
            error,
            link: None,
        });
    }

    fn request_for(&self, profile: &Profile) -> ConnectRequest {
        let user = if profile.user.is_empty() {
            self.config.settings.default_user.clone()
        } else {
            profile.user.clone()
        };
        ConnectRequest {
            host: profile.host.clone(),
            port: profile.effective_port(),
            user,
            password: profile
                .save_password
                .then(|| self.secrets.get(&profile.id))
                .flatten(),
            key_file: profile
                .key_file
                .as_ref()
                .map(|p| rooste_core::expand_tilde(&p.to_string_lossy())),
            key_passphrase: None,
            use_agent: profile.use_agent,
            allow_legacy: profile.allow_legacy,
            known_hosts: self.known_hosts.clone(),
            cols: 80,
            rows: 24,
            prompt_for_password: true,
            proxy_jump: profile.proxy_jump.clone(),
            forward_agent: profile.forward_agent,
            forward_x11: profile.forward_x11,
            agent: self.session_agent(),
            tunnels: profile.tunnels.clone(),
            protocol: profile.protocol,
            serial: profile.serial,
            tmux_command: profile.tmux_attach_command(),
            tmux_scrollback_capture: self.config.settings.tmux_scrollback_capture,
            tmux_pause_after_secs: self.config.settings.tmux_pause_after_secs,
        }
    }

    /// Open a tab for a saved profile.
    pub fn connect_profile(&mut self, ctx: &egui::Context, profile_id: &str) {
        let Some(profile) = self.config.profile(profile_id).cloned() else {
            return;
        };
        let request = self.request_for(&profile);
        let mut tab = SessionTab::open(
            self.runtime.handle(),
            ctx,
            profile.display_name(),
            request,
            &self.config.settings,
        );
        tab.profile_id = Some(profile.id.clone());
        tab.save_password = profile.save_password;
        if !profile.on_connect_script.is_empty()
            && let Some(dir) = self.scripts_dir()
        {
            tab.on_connect_script = Some(dir.join(&profile.on_connect_script));
        }
        self.add_tab(tab);
    }

    fn quick_connect(&mut self, ctx: &egui::Context) -> bool {
        match self.quick.request() {
            Ok(mut request) => {
                request.known_hosts = self.known_hosts.clone();
                request.tmux_scrollback_capture = self.config.settings.tmux_scrollback_capture;
                request.tmux_pause_after_secs = self.config.settings.tmux_pause_after_secs;
                let name = format!("{}@{}", request.user, request.host);
                let tab = SessionTab::open(
                    self.runtime.handle(),
                    ctx,
                    name,
                    request,
                    &self.config.settings,
                );
                self.add_tab(tab);
                self.quick_error = None;
                self.quick.password.clear();
                true
            }
            Err(message) => {
                self.quick_error = Some(message);
                false
            }
        }
    }

    fn add_tab(&mut self, tab: SessionTab) {
        self.add_tab_beside(tab, self.active_tab_id());
    }

    /// Add a tab to the tab group of `beside` (or the root).
    fn add_tab_beside(&mut self, mut tab: SessionTab, beside: Option<TileId>) -> TileId {
        // A new tab takes the keyboard focus.
        tab.view.focus_requested = true;
        let id = self.tree.tiles.insert_pane(tab);
        let target = beside
            .and_then(|tile| self.tree.tiles.parent_of(tile))
            .or(self.tree.root);
        match target.and_then(|t| self.tree.tiles.get_mut(t)) {
            Some(Tile::Container(Container::Tabs(tabs))) => {
                tabs.add_child(id);
                tabs.set_active(id);
            }
            _ => {
                let children = self.tree.root.into_iter().chain([id]).collect();
                let tabs = self.tree.tiles.insert_tab_tile(children);
                if let Some(Tile::Container(Container::Tabs(t))) = self.tree.tiles.get_mut(tabs) {
                    t.set_active(id);
                }
                self.tree.root = Some(tabs);
            }
        }
        id
    }

    /// Show the tmux session's windows and panes, as tmux listed them.
    fn sync_tmux(&mut self, tab_id: u64, windows: Vec<TmuxWindowSnapshot>) {
        let settings = self.config.settings.clone();
        let Some(tile) = self.find_tile_by_tab_id(tab_id) else {
            return;
        };
        let Some(Tile::Pane(tab)) = self.tree.tiles.get(tile) else {
            return;
        };
        let attached = !self.tmux.contains_key(&tab_id);
        if attached {
            let Some(sender) = tab.session_sender() else {
                return;
            };
            self.tmux
                .insert(tab_id, TmuxView::new(sender, tab.view.zoom));
        }
        if let Some(tmux) = self.tmux.get_mut(&tab_id) {
            tmux.sync(tab, windows, &settings);
            if attached && tab.view.has_focus {
                tmux.request_focus();
            }
        }
        if attached && let Some(tab) = self.tab_mut(tile) {
            tab.view.has_focus = false;
        }
    }

    fn handle_tmux_detached(&mut self, tab_id: u64, reason: Option<String>) {
        if let Some(tmux) = self.tmux.remove(&tab_id) {
            let focused = tmux.has_focus();
            for (_, mut pane) in tmux.panes {
                pane.close_locally();
            }
            if focused && let Some(tab) = self.session_by_id(tab_id) {
                tab.view.focus_requested = true;
            }
        }
        let msg = match reason {
            Some(r) if !r.is_empty() => format!("Detached from tmux session ({r})."),
            _ => "Detached from tmux session.".to_owned(),
        };
        self.notify(msg, false);
    }

    /// When a tab group switches to another tab (egui_tiles does that on
    /// mouse press, before a click), the new tab takes the keyboard focus if
    /// the old one had it.
    fn follow_tab_switches(&mut self) {
        let selected: HashMap<TileId, TileId> = self
            .tree
            .tiles
            .iter()
            .filter_map(|(&group, tile)| match tile {
                Tile::Container(Container::Tabs(tabs)) => tabs.active.map(|tab| (group, tab)),
                _ => None,
            })
            .collect();
        for (group, &tab) in &selected {
            if let Some(&old) = self.selected_tabs.get(group)
                && old != tab
                && let Some(from) = self.session_mut(old)
                && std::mem::take(&mut from.view.has_focus)
                && let Some(new) = self.session_mut(tab)
            {
                new.view.focus_requested = true;
            }
        }
        self.selected_tabs = selected;
    }

    fn request_close(&mut self, id: TileId) {
        let confirm = self.config.settings.confirm_close;
        match self.tab_mut(id) {
            Some(tab) if confirm && tab.is_active() => self.dialog = Some(Dialog::CloseTab(id)),
            Some(_) => self.close_tab(id),
            None => {}
        }
    }

    fn close_tab(&mut self, id: TileId) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.close();
        let tab_id = tab.id;
        let gateway = Self::is_gateway(tab);
        self.tree.remove_recursively(id);
        if gateway {
            self.handle_tmux_detached(tab_id, None);
        }
    }

    /// Close a tmux window or pane, asking first if the settings say so.
    fn request_close_tmux(&mut self, tab_id: u64, target: TmuxTarget) {
        if self.config.settings.confirm_close {
            self.dialog = Some(Dialog::CloseTmux(tab_id, target));
        } else if let Some(tmux) = self.tmux.get(&tab_id) {
            tmux.close(target);
        }
    }

    /// The agent offered to sessions.
    fn session_agent(&self) -> AgentSource {
        match &self.builtin_agent {
            Some(agent) if self.config.settings.use_builtin_agent => {
                AgentSource::Path(agent.path().to_owned())
            }
            _ => self.agent.clone(),
        }
    }

    fn agent_action(&mut self, window: &mut AgentWindow, action: AgentAction) {
        window.error = None;
        let result: Result<(), String> = match action {
            AgentAction::Start => self
                .runtime
                .block_on(rooste_keys::Agent::start(None))
                .map(|agent| self.builtin_agent = Some(agent))
                .map_err(|e| format!("Could not start the agent: {e}")),
            AgentAction::Stop => {
                self.builtin_agent = None;
                window.keys.clear();
                Ok(())
            }
            AgentAction::Load => (|| {
                let agent = self
                    .builtin_agent
                    .as_ref()
                    .ok_or("The agent is not running.")?;
                let path = rooste_core::expand_tilde(window.key_file.trim());
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                let passphrase =
                    (!window.passphrase.is_empty()).then_some(window.passphrase.as_str());
                let key = rooste_keys::load(&text, passphrase).map_err(|e| e.to_string())?;
                self.runtime
                    .block_on(agent.add(&key))
                    .map_err(|e| e.to_string())?;
                window.key_file.clear();
                window.passphrase.clear();
                Ok(())
            })(),
            AgentAction::Remove(fingerprint) => (|| {
                let agent = self
                    .builtin_agent
                    .as_ref()
                    .ok_or("The agent is not running.")?;
                let key = window
                    .keys
                    .iter()
                    .find(|k| rooste_keys::fingerprint(k) == fingerprint)
                    .ok_or("No such key.")?;
                self.runtime
                    .block_on(agent.remove(key))
                    .map_err(|e| e.to_string())
            })(),
            AgentAction::Refresh => Ok(()),
        };
        if let Err(e) = result {
            window.error = Some(e);
        }
        if let Some(agent) = &self.builtin_agent {
            match self.runtime.block_on(agent.keys()) {
                Ok(keys) => window.keys = keys,
                Err(e) => window.error = Some(e.to_string()),
            }
        }
    }

    /// A new tab connecting like the active one.
    pub fn duplicate_active(&mut self) {
        if let Some(id) = self.active_tab_id() {
            self.duplicate_tab(id);
        }
    }

    /// A new tab connecting like `id`, in the same tab group.
    fn duplicate_tab(&mut self, id: TileId) {
        let settings = self.config.settings.clone();
        if let Some(tab) = self
            .tree
            .tiles
            .get_pane(&id)
            .map(|tab| tab.duplicate(&settings))
        {
            self.add_tab_beside(tab, Some(id));
        }
    }

    /// Open a copy of the active tab beside it.
    pub fn split_active(&mut self, dir: LinearDir) {
        if let Some(id) = self.active_tab_id() {
            self.split_tab(id, dir);
        }
    }

    /// Open a copy of tab `active` beside its tab group (or split the active tmux pane).
    fn split_tab(&mut self, active: TileId, dir: LinearDir) {
        if let Some(tmux) = self.tmux(active) {
            tmux.split(dir == LinearDir::Horizontal);
            return;
        }

        let settings = self.config.settings.clone();
        let Some(mut tab) = self
            .tree
            .tiles
            .get_pane(&active)
            .map(|t| t.duplicate(&settings))
        else {
            return;
        };
        tab.view.focus_requested = true;
        // Split the tab group holding the active tab.
        let group = self.tree.tiles.parent_of(active).unwrap_or(active);
        let pane = self.tree.tiles.insert_pane(tab);
        let new_group = self.tree.tiles.insert_tab_tile(vec![pane]);
        let split = match dir {
            LinearDir::Horizontal => self
                .tree
                .tiles
                .insert_horizontal_tile(vec![group, new_group]),
            LinearDir::Vertical => self.tree.tiles.insert_vertical_tile(vec![group, new_group]),
        };
        match self.tree.tiles.parent_of(group).filter(|&p| p != split) {
            Some(parent) => {
                if let Some(Tile::Container(container)) = self.tree.tiles.get_mut(parent) {
                    replace_child(container, group, split);
                }
            }
            None => self.tree.root = Some(split),
        }
    }

    fn tab_menu_action(&mut self, id: TileId, action: TabMenuAction) {
        match action {
            TabMenuAction::Duplicate => self.duplicate_tab(id),
            TabMenuAction::SplitRight => self.split_tab(id, LinearDir::Horizontal),
            TabMenuAction::SplitDown => self.split_tab(id, LinearDir::Vertical),
            TabMenuAction::Files => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.toggle_files();
                }
            }
            TabMenuAction::Log => self.toggle_log(id),
            TabMenuAction::Record => self.toggle_recording(id),
            TabMenuAction::RunScript(name) => {
                if let Some(dir) = self.scripts_dir()
                    && let Some(tab) = self.session_mut(id)
                {
                    tab.run_script(&dir.join(name));
                }
            }
            TabMenuAction::StopScript => {
                if let Some(tab) = self.session_mut(id) {
                    tab.stop_script();
                }
            }
            TabMenuAction::OpenScriptsFolder => self.open_scripts_folder(),
            TabMenuAction::Reconnect => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.reconnect();
                }
            }
            TabMenuAction::TmuxNewWindow => {
                if let Some(tmux) = self.tmux(id) {
                    tmux.new_window();
                }
            }
            TabMenuAction::TmuxDetach => {
                if let Some(tmux) = self.tmux(id) {
                    tmux.detach();
                }
            }
            TabMenuAction::TmuxSyncPanes => {
                if let Some(window) = self.tmux(id).and_then(TmuxView::toggle_sync_panes) {
                    self.notify(
                        format!("Toggled synchronize-panes in the tmux window {window}."),
                        false,
                    );
                }
            }
            TabMenuAction::Close => self.request_close(id),
        }
    }

    /// Stop the tab's log, or ask where to start one.
    fn toggle_log(&mut self, id: TileId) {
        let log_dir = self.config.settings.log_dir.trim();
        let dir = if log_dir.is_empty() {
            theme::download_dir(&self.config.settings)
        } else {
            rooste_core::expand_tilde(log_dir)
        };
        let Some(tab) = self.session_mut(id) else {
            return;
        };
        if tab.log.is_some() {
            tab.stop_log();
            return;
        }
        let suggested = dir.join(crate::tab::log_file_name(&tab.name));
        let (ctx, session) = (tab.ctx.clone(), tab.id);
        self.log_target = Some(session);
        self.picker.open(
            &ctx,
            PickId::SessionLog,
            PickKind::SaveFile,
            &suggested.display().to_string(),
        );
    }

    /// Stop the tab's recording, or ask where to start one.
    fn toggle_recording(&mut self, id: TileId) {
        let log_dir = self.config.settings.log_dir.trim();
        let dir = if log_dir.is_empty() {
            theme::download_dir(&self.config.settings)
        } else {
            rooste_core::expand_tilde(log_dir)
        };
        let Some(tab) = self.session_mut(id) else {
            return;
        };
        if tab.recording.is_some() {
            tab.stop_recording();
            return;
        }
        let suggested = dir.join(crate::recording::recording_file_name(&tab.name));
        let (ctx, session) = (tab.ctx.clone(), tab.id);
        self.recording_target = Some(session);
        self.picker.open(
            &ctx,
            PickId::SessionRecording,
            PickKind::SaveFile,
            &suggested.display().to_string(),
        );
    }

    /// The folder scripts are kept in.
    fn scripts_dir(&self) -> Option<PathBuf> {
        crate::scripting::scripts_dir(self.config_path.as_deref())
    }

    /// Open the scripts folder in the file manager, creating it (with an
    /// example script) the first time.
    fn open_scripts_folder(&mut self) {
        let Some(dir) = self.scripts_dir() else {
            self.notify("Scripts need a configuration folder.", true);
            return;
        };
        if let Err(e) = crate::scripting::ensure_scripts_dir(&dir) {
            self.notify(format!("Could not create {}: {e}", dir.display()), true);
            return;
        }
        let path = dir.display().to_string().replace('\\', "/");
        let url = if path.starts_with('/') {
            format!("file://{path}")
        } else {
            format!("file:///{path}")
        };
        if let Some(ctx) = &self.ctx {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        self.notify(format!("Scripts are in {}", dir.display()), false);
    }

    fn toggle_broadcast(&mut self) {
        self.broadcast = !self.broadcast;
        let count = self
            .tabs()
            .filter(|t| t.state == TabState::Connected && !Self::is_gateway(t))
            .count();
        if self.broadcast {
            self.notify(
                format!("Broadcasting input to {count} connected tabs."),
                false,
            );
        } else {
            self.notify("Stopped broadcasting input.", false);
        }
    }

    fn run_command(&mut self, ctx: &egui::Context, command: Command) {
        match command {
            Command::Connect(id) => self.connect_profile(ctx, &id),
            Command::NewSession => self.handle_manager(ctx, ManagerAction::New),
            Command::QuickConnect => self.dialog = Some(Dialog::QuickConnect),
            Command::ImportPutty => self.import(true),
            Command::ImportSshConfig => self.import(false),
            Command::Settings => {
                self.dialog = Some(Dialog::Settings(SettingsEditor {
                    settings: self.config.settings.clone(),
                }))
            }
            Command::DuplicateTab => self.duplicate_active(),
            Command::ToggleFiles => {
                if let Some(id) = self.active_tab_id()
                    && let Some(tab) = self.tab_mut(id)
                {
                    tab.toggle_files();
                }
            }
            Command::SplitRight => self.split_active(LinearDir::Horizontal),
            Command::SplitDown => self.split_active(LinearDir::Vertical),
            Command::ToggleBroadcast => self.toggle_broadcast(),
            Command::ToggleSessionManager => self.show_manager = !self.show_manager,
            Command::ToggleLog => {
                if let Some(id) = self.active_tab_id() {
                    self.toggle_log(id);
                }
            }
            Command::RunScript(name) => {
                if let Some(dir) = self.scripts_dir()
                    && let Some(id) = self.active_tab_id()
                    && let Some(tab) = self.session_mut(id)
                {
                    tab.run_script(&dir.join(name));
                }
            }
            Command::OpenScriptsFolder => self.open_scripts_folder(),
            Command::ToggleRecording => {
                if let Some(id) = self.active_tab_id() {
                    self.toggle_recording(id);
                }
            }
            Command::Find => {
                if let Some(id) = self.active_tab_id()
                    && let Some(tab) = self.session_mut(id)
                {
                    tab.open_find();
                }
            }
            Command::ZoomIn | Command::ZoomOut | Command::ResetZoom => {
                if let Some(id) = self.active_tab_id()
                    && let Some(tab) = self.session_mut(id)
                {
                    match command {
                        Command::ZoomIn => tab.view.zoom_in(),
                        Command::ZoomOut => tab.view.zoom_out(),
                        _ => tab.view.reset_zoom(),
                    }
                }
            }
            Command::TmuxNewWindow => {
                if let Some(id) = self.active_tab_id() {
                    self.tab_menu_action(id, TabMenuAction::TmuxNewWindow);
                }
            }
            Command::TmuxDetach => {
                if let Some(id) = self.active_tab_id() {
                    self.tab_menu_action(id, TabMenuAction::TmuxDetach);
                }
            }
            Command::TmuxToggleSyncPanes => {
                if let Some(id) = self.active_tab_id() {
                    self.tab_menu_action(id, TabMenuAction::TmuxSyncPanes);
                }
            }
            Command::CloseTab => {
                if let Some(id) = self.active_tab_id() {
                    self.request_close(id);
                }
            }
        }
    }

    fn import(&mut self, from_putty: bool) {
        let (source, result) = if from_putty {
            let result = match &self.imports.putty_dir {
                Some(dir) => putty::import_dir(dir),
                None => putty::import_default(),
            };
            ("PuTTY", result)
        } else {
            let result = match &self.imports.ssh_config {
                Some(path) => ssh_config::import_file(path),
                None => ssh_config::import_default(),
            };
            ("~/.ssh/config", result)
        };
        match result {
            Ok(profiles) => {
                let found = profiles.len();
                let added = self.config.merge_imported(profiles);
                self.save_config();
                let skipped = found - added;
                let text = match (added, skipped) {
                    (0, 0) => format!("No sessions found in {source}."),
                    (added, 0) => format!("Imported {added} sessions from {source}."),
                    (added, skipped) => format!(
                        "Imported {added} sessions from {source} ({skipped} already existed)."
                    ),
                };
                self.notify(text, false);
            }
            Err(e) => self.notify(format!("Could not import from {source}: {e}"), true),
        }
    }

    fn apply_settings(&mut self, settings: Settings) {
        self.config.settings = settings;
        self.save_config();
        let settings = self.config.settings.clone();
        for (_, tile) in self.tree.tiles.iter_mut() {
            if let Tile::Pane(tab) = tile {
                tab.apply_settings(&settings);
            }
        }
    }

    fn handle_manager(&mut self, ctx: &egui::Context, action: ManagerAction) {
        match action {
            ManagerAction::QuickConnect => self.dialog = Some(Dialog::QuickConnect),
            ManagerAction::Import { putty } => self.import(putty),
            ManagerAction::New | ManagerAction::NewInFolder(_) => {
                let folder = match action {
                    ManagerAction::NewInFolder(folder) => folder,
                    _ => String::new(),
                };
                let profile = Profile {
                    user: self.config.settings.default_user.clone(),
                    folder,
                    ..Profile::default()
                };
                self.serial_ports = rooste_protocols::serial::available_ports();
                self.dialog = Some(Dialog::EditProfile(Box::new(ProfileEditor::new(
                    profile, true,
                ))));
            }
            ManagerAction::Connect(id) => self.connect_profile(ctx, &id),
            ManagerAction::Edit(id) => {
                if let Some(profile) = self.config.profile(&id) {
                    self.serial_ports = rooste_protocols::serial::available_ports();
                    self.dialog = Some(Dialog::EditProfile(Box::new(ProfileEditor::new(
                        profile.clone(),
                        false,
                    ))));
                }
            }
            ManagerAction::Duplicate(id) => {
                if let Some(copy) = self.config.profile(&id).map(Profile::duplicate) {
                    self.manager.selected = Some(copy.id.clone());
                    self.config.upsert_profile(copy);
                    self.save_config();
                }
            }
            ManagerAction::Delete(id) => self.dialog = Some(Dialog::DeleteProfile(id)),
        }
    }

    /// Draw one frame.
    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.picker.poll();
        if let Some(path) = self.picker.take(PickId::SessionLog)
            && let Some(id) = self.log_target.take()
            && let Some(tab) = self.session_by_id(id)
        {
            tab.start_log(&path);
        }
        if let Some(path) = self.picker.take(PickId::SessionRecording)
            && let Some(id) = self.recording_target.take()
            && let Some(tab) = self.session_by_id(id)
        {
            tab.start_recording(&path);
        }
        crate::fonts::ensure_installed(&ctx);
        // Before the terminal reads keys, so these keys don't reach the shell.
        self.terminal_shortcuts(&ctx);
        if self.applied_theme != Some(self.config.settings.theme) {
            ctx.set_visuals(theme::visuals(self.config.settings.theme));
            ctx.all_styles_mut(theme::spacing);
            self.applied_theme = Some(self.config.settings.theme);
        }

        self.ctx.get_or_insert_with(|| ctx.clone());
        self.update_result();

        self.poll_sessions(&ctx);

        self.menu_bar(ui);
        self.update_banner_ui(ui);
        self.status_bar(ui);
        if self.show_manager {
            let mut action = None;
            let connected: HashSet<String> = self
                .tabs()
                .filter(|tab| tab.state == TabState::Connected)
                .filter_map(|tab| tab.profile_id.clone())
                .collect();
            egui::Panel::left("session-manager")
                .frame(theme::side_panel_frame(&ctx))
                .resizable(true)
                .default_size(240.0)
                .show(ui, |ui| {
                    action =
                        manager::show(ui, &mut self.manager, &self.config.profiles, &connected);
                });
            if let Some(action) = action {
                self.handle_manager(&ctx, action);
            }
        }

        // No margin (tabs reach the edges), but the theme's background: the
        // window behind it is nearly black.
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(theme::colors(&ctx.global_style().visuals).well))
            .show(ui, |ui| {
                if self.tree.is_empty() {
                    self.welcome(ui);
                } else {
                    let mut behavior = TabBehavior {
                        close_requests: Vec::new(),
                        menu_actions: Vec::new(),
                        scripts_dir: self.scripts_dir(),
                        tmux: BTreeMap::new(),
                        tmux_close: Vec::new(),
                        terminal_focused: self.tabs().any(|tab| tab.view.has_focus),
                        new_tab: false,
                    };
                    let broadcast = self.broadcast;
                    for tab in self.tabs_mut() {
                        tab.broadcast =
                            broadcast && tab.state == TabState::Connected && !Self::is_gateway(tab);
                    }
                    crate::terminal_view::set_focus_pending(
                        ui.ctx(),
                        self.tabs().any(|tab| tab.view.focus_requested),
                    );
                    behavior.tmux = std::mem::take(&mut self.tmux);
                    self.tree.ui(&mut behavior, ui);
                    self.tmux = std::mem::take(&mut behavior.tmux);
                    self.follow_tab_switches();
                    self.deliver_broadcast();
                    if behavior.new_tab {
                        self.dialog = Some(Dialog::QuickConnect);
                    }
                    for id in behavior.close_requests {
                        self.request_close(id);
                    }
                    for (tab, target) in behavior.tmux_close {
                        self.request_close_tmux(tab, target);
                    }
                    for (id, action) in behavior.menu_actions {
                        self.tab_menu_action(id, action);
                    }
                }
            });

        self.dialogs(&ctx);
        self.shortcuts(&ctx);
        self.update_window_title(&ctx);
    }

    /// Act on session events and on what tabs ask for.
    fn poll_sessions(&mut self, ctx: &egui::Context) {
        // First the connections, which bring the output of their tmux panes.
        for gateways in [true, false] {
            let mut actions = Vec::new();
            for tab in self.tabs_mut() {
                if matches!(tab.tmux_role, TmuxRole::Pane { .. }) != gateways {
                    tab.poll(ctx);
                    actions.append(&mut tab.take_actions());
                }
            }
            for action in actions {
                self.tab_action(action);
            }
        }
    }

    fn tab_action(&mut self, action: TabAction) {
        match action {
            TabAction::EnableLegacy { profile_id } => {
                if let Some(profile) =
                    profile_id.and_then(|id| self.config.profiles.iter_mut().find(|p| p.id == id))
                {
                    profile.allow_legacy = true;
                    self.save_config();
                }
            }
            TabAction::Notify { text, error } => self.notify(text, error),
            TabAction::RememberDownloadFolder(dir) => {
                self.config.settings.last_download_to = dir.display().to_string();
                self.save_config();
                let settings = self.config.settings.clone();
                for tab in self.tabs_mut() {
                    tab.apply_settings(&settings);
                }
            }
            TabAction::SavePassword {
                profile_id,
                password,
            } => {
                if let Err(e) = self.secrets.set(&profile_id, &password) {
                    self.notify(e, true);
                }
            }
            TabAction::TmuxTopologySynced {
                gateway_tab_id,
                windows,
            } => self.sync_tmux(gateway_tab_id, windows),
            TabAction::TmuxPaneOutput {
                gateway_tab_id,
                pane_id,
                bytes,
            } => {
                if let Some(tmux) = self.tmux.get_mut(&gateway_tab_id)
                    && let Some(pane) = tmux.panes.get_mut(&pane_id)
                {
                    pane.receive_tmux_output(&bytes);
                }
            }
            TabAction::TmuxNotification {
                gateway_tab_id,
                notification,
            } => {
                if let Some(tile) = self.find_tile_by_tab_id(gateway_tab_id)
                    && let Some(Tile::Pane(tab)) = self.tree.tiles.get(tile)
                    && let Some(tmux) = self.tmux.get_mut(&gateway_tab_id)
                {
                    tmux.notify(tab, notification);
                }
            }
            TabAction::TmuxPaneMetadata {
                gateway_tab_id,
                pane_id,
                title,
                cwd,
            } => {
                if let Some(tmux) = self.tmux.get_mut(&gateway_tab_id) {
                    tmux.metadata(pane_id, &title, &cwd);
                }
            }
            TabAction::TmuxDetached {
                gateway_tab_id,
                reason,
            } => self.handle_tmux_detached(gateway_tab_id, reason),
        }
    }

    /// Send input typed in broadcasting tabs to every connected tab.
    fn deliver_broadcast(&mut self) {
        let mut input = Vec::new();
        for tab in self.tabs_mut() {
            input.append(&mut tab.outbox);
        }
        if input.is_empty() {
            return;
        }
        for tab in self.tabs_mut() {
            if !Self::is_gateway(tab) {
                tab.send_input(input.clone());
            }
        }
    }

    fn menu_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        egui::Panel::top("menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("Session", |ui| {
                    if ui.button("New session…").clicked() {
                        self.handle_manager(&ctx, ManagerAction::New);
                        ui.close();
                    }
                    if ui.button("Quick connect…").clicked() {
                        self.dialog = Some(Dialog::QuickConnect);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Import from PuTTY").clicked() {
                        self.import(true);
                        ui.close();
                    }
                    if ui.button("Import from ~/.ssh/config").clicked() {
                        self.import(false);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Settings…").clicked() {
                        self.dialog = Some(Dialog::Settings(SettingsEditor {
                            settings: self.config.settings.clone(),
                        }));
                        ui.close();
                    }
                });
                ui.menu_button("Tab", |ui| {
                    let has_tab = self.active_tab_id().is_some();
                    if ui
                        .add_enabled(
                            has_tab,
                            egui::Button::new("Find…").shortcut_text("Ctrl+Shift+F"),
                        )
                        .clicked()
                    {
                        self.run_command(&ctx, Command::Find);
                        ui.close();
                    }
                    let logging = self
                        .active_tab_id()
                        .and_then(|id| self.session(id))
                        .is_some_and(|tab| tab.log.is_some());
                    let log_label = if logging {
                        "Stop logging"
                    } else {
                        "Start logging…"
                    };
                    if ui
                        .add_enabled(has_tab, egui::Button::new(log_label))
                        .clicked()
                    {
                        self.run_command(&ctx, Command::ToggleLog);
                        ui.close();
                    }
                    let recording = self
                        .active_tab_id()
                        .and_then(|id| self.session(id))
                        .is_some_and(|tab| tab.recording.is_some());
                    let record_label = if recording {
                        "Stop recording"
                    } else {
                        "Record session…"
                    };
                    if ui
                        .add_enabled(has_tab, egui::Button::new(record_label))
                        .clicked()
                    {
                        self.run_command(&ctx, Command::ToggleRecording);
                        ui.close();
                    }
                    for (label, command) in [
                        ("Files (SFTP)", Command::ToggleFiles),
                        ("Duplicate tab", Command::DuplicateTab),
                        ("Split right", Command::SplitRight),
                        ("Split down", Command::SplitDown),
                    ] {
                        if ui.add_enabled(has_tab, egui::Button::new(label)).clicked() {
                            self.run_command(&ctx, command);
                            ui.close();
                        }
                    }
                    if widgets::checkbox(ui, &mut self.broadcast, "Broadcast input to all tabs")
                        .clicked()
                    {
                        self.broadcast = !self.broadcast;
                        self.toggle_broadcast();
                        ui.close();
                    }
                    if self.has_active_tmux() {
                        ui.separator();
                        if ui.button("tmux: New window").clicked() {
                            self.run_command(&ctx, Command::TmuxNewWindow);
                            ui.close();
                        }
                        if ui.button("tmux: Synchronize panes").clicked() {
                            self.run_command(&ctx, Command::TmuxToggleSyncPanes);
                            ui.close();
                        }
                        if ui.button("tmux: Detach session").clicked() {
                            self.run_command(&ctx, Command::TmuxDetach);
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui
                        .add_enabled(has_tab, egui::Button::new("Close tab"))
                        .clicked()
                    {
                        self.run_command(&ctx, Command::CloseTab);
                        ui.close();
                    }
                });
                ui.menu_button("Tools", |ui| {
                    if ui.button("Key generator…").clicked() {
                        self.dialog = Some(Dialog::KeyGenerator(Box::default()));
                        ui.close();
                    }
                    if ui.button("Convert key (PuTTY / OpenSSH)…").clicked() {
                        self.dialog = Some(Dialog::KeyConverter(Box::default()));
                        ui.close();
                    }
                    if ui.button("SSH agent…").clicked() {
                        let mut window = AgentWindow::default();
                        self.agent_action(&mut window, AgentAction::Refresh);
                        self.dialog = Some(Dialog::Agent(Box::new(window)));
                        ui.close();
                    }
                });
                ui.menu_button("View", |ui| {
                    if widgets::checkbox(ui, &mut self.show_manager, "Session manager").clicked() {
                        ui.close();
                    }
                    if ui.button("Command palette…").clicked() {
                        self.dialog = Some(Dialog::Palette {
                            query: String::new(),
                        });
                        ui.close();
                    }
                    ui.separator();
                    let has_tab = self.active_tab_id().is_some();
                    for (label, shortcut, command) in [
                        ("Zoom in", "Ctrl +", Command::ZoomIn),
                        ("Zoom out", "Ctrl −", Command::ZoomOut),
                        ("Reset zoom", "Ctrl 0", Command::ResetZoom),
                    ] {
                        let button = egui::Button::new(label).shortcut_text(shortcut);
                        if ui.add_enabled(has_tab, button).clicked() {
                            self.run_command(&ctx, command);
                            ui.close();
                        }
                    }
                });
                ui.menu_button("Help", |ui| {
                    if ui.button("Check for updates").clicked() {
                        self.check_for_updates(true);
                        ui.close();
                    }
                    if ui.button("Project page").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(
                            "https://github.com/rooste-ssh/rooste-ssh",
                        ));
                        ui.close();
                    }
                    ui.separator();
                    ui.weak(format!("Rooste SSH {}", env!("CARGO_PKG_VERSION")));
                });
                self.menu_bar_tools(ui);
            });
        });
    }

    /// The most used actions, at the right end of the menu bar.
    fn menu_bar_tools(&mut self, ui: &mut Ui) {
        // The menus come first in narrow windows.
        if ui.available_width() < 380.0 {
            return;
        }
        let ctx = ui.ctx().clone();
        let has_tab = self.active_tab_id().is_some();
        let mut chosen = None;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (icon, label, tooltip, command) in [
                (
                    icons::SPLIT_DOWN,
                    "Split the tab down",
                    "Split down: the same session again, below",
                    Command::SplitDown,
                ),
                (
                    icons::SPLIT_RIGHT,
                    "Split the tab right",
                    "Split right: the same session again, beside this one",
                    Command::SplitRight,
                ),
                (
                    icons::FOLDER,
                    "Show or hide files",
                    "Show or hide files (SFTP)",
                    Command::ToggleFiles,
                ),
            ] {
                if widgets::icon_button_enabled(ui, has_tab, icon, label, tooltip).clicked() {
                    chosen = Some(command);
                }
            }
            if widgets::icon_button(ui, icons::SIDEBAR, "Show or hide sessions").clicked() {
                self.show_manager = !self.show_manager;
            }
            ui.add_space(8.0);
            ui.spacing_mut().button_padding = egui::vec2(8.0, 4.0);
            let muted = theme::colors(ui.visuals()).muted;
            let search = egui::Button::new((
                icons::text(icons::SEARCH, 15.0).color(muted),
                RichText::new("Search commands").color(muted),
            ))
            .shortcut_text("Ctrl+Shift+P")
            .fill(theme::colors(ui.visuals()).well)
            .stroke(egui::Stroke::new(1.0, theme::colors(ui.visuals()).border))
            .min_size(egui::vec2(250.0, 26.0));
            let search = ui.add(search);
            search.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, "Search commands")
            });
            if search.clicked() {
                self.dialog = Some(Dialog::Palette {
                    query: String::new(),
                });
            }
        });
        if let Some(command) = chosen {
            self.run_command(&ctx, command);
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let Some(notice) = self.notice.clone() else {
            return;
        };
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                let c = theme::colors(ui.visuals());
                if notice.error {
                    widgets::icon_label(ui, icons::ERROR, c.error);
                    ui.colored_label(c.error, &notice.text);
                } else {
                    widgets::icon_label(ui, icons::INFO, c.muted);
                    ui.label(&notice.text);
                }
                if let Some((label, url)) = &notice.link {
                    ui.hyperlink_to(label, url);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::icon_button(ui, icons::CLOSE, "Dismiss").clicked() {
                        self.notice = None;
                    }
                });
            });
        });
    }

    fn welcome(&mut self, ui: &mut Ui) {
        const CARD: f32 = 482.0;
        let ctx = ui.ctx().clone();
        let c = theme::colors(ui.visuals());
        egui::ScrollArea::vertical().show(ui, |ui| {
            // Centered, a little above the middle.
            let spare = (ui.available_height() - 440.0).max(0.0);
            ui.add_space(24.0 + spare * 0.4);
            let left = ((ui.available_width() - CARD) / 2.0).max(16.0);
            ui.horizontal(|ui| {
                ui.add_space(left);
                ui.vertical(|ui| {
                    ui.set_width(CARD);
                    ui.horizontal(|ui| {
                        prompt_mark(ui, c);
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.heading("Connect to a server");
                            let hint = if self.config.profiles.is_empty() {
                                "Fill in the host, or save it as a session to reuse it."
                            } else {
                                "Fill in the host, or double-click a saved session."
                            };
                            ui.label(RichText::new(hint).weak());
                        });
                    });
                    ui.add_space(14.0);
                    egui::Frame::new()
                        .fill(c.chrome)
                        .stroke(egui::Stroke::new(1.0, c.border))
                        .corner_radius(12)
                        .inner_margin(20)
                        .show(ui, |ui| {
                            ui.set_width(CARD - 42.0);
                            let mut submit = self.quick_form(ui);
                            ui.add_space(10.0);
                            let size = egui::vec2(ui.available_width(), 34.0);
                            submit |= theme::primary(ui, |ui| {
                                ui.add_sized(size, egui::Button::new("Connect"))
                            })
                            .clicked();
                            if submit {
                                self.quick_connect(&ctx);
                            }
                        });
                });
            });
        });
    }

    /// The quick-connect fields. Returns true when the user presses Enter in
    /// one; the caller adds the Connect button.
    fn quick_form(&mut self, ui: &mut Ui) -> bool {
        let mut submit = false;
        egui::Grid::new("quick-connect")
            .num_columns(2)
            .min_col_width(dialogs::LABEL_WIDTH)
            .spacing(crate::theme::FORM_SPACING)
            .show(ui, |ui| {
                let mut field = |ui: &mut Ui, label: &str, value: &mut String, password: bool| {
                    let label = dialogs::form_label(ui, label);
                    let edit = egui::TextEdit::singleline(value)
                        .margin(crate::theme::FIELD_MARGIN)
                        .password(password)
                        .desired_width(crate::theme::FIELD_WIDTH);
                    let response = ui.add(edit).labelled_by(label.id);
                    submit |=
                        response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.end_row();
                };
                let (host, port) =
                    dialogs::host_and_port(ui, &mut self.quick.host, &mut self.quick.port, "22");
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let entered = enter && (host.lost_focus() || port.lost_focus());
                field(ui, "User", &mut self.quick.user, false);
                field(ui, "Password", &mut self.quick.password, true);
                let key_file = path_row(
                    ui,
                    "Key file",
                    &mut self.quick.key_file,
                    &mut self.picker,
                    PickId::QuickKeyFile,
                    PickKind::OpenFile,
                );
                submit |= entered;
                submit |= key_file.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.label("");
                widgets::checkbox(ui, &mut self.quick.use_agent, "Use SSH agent");
                ui.end_row();
                ui.label("");
                widgets::checkbox(ui, &mut self.quick.allow_legacy, "Allow legacy algorithms")
                    .on_hover_text("Offer outdated SHA-1 and CBC algorithms for old devices");
                ui.end_row();
            });
        if let Some(error) = &self.quick_error {
            ui.add_space(6.0);
            widgets::error_message(ui, error);
        }
        submit
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        // Host keys and prompts from sessions take priority.
        for tab in self.tabs_mut() {
            if let Some(key) = tab.pending_host_key().cloned() {
                match dialogs::host_key(ctx, &key) {
                    Decision::Accept(()) => tab.answer_host_key(true),
                    Decision::Cancel => tab.answer_host_key(false),
                    Decision::Pending => {}
                }
                return;
            }
            if let Some(prompt) = tab.prompt.as_mut() {
                let decision = dialogs::prompt(ctx, &prompt.kind, prompt.retry, &mut prompt.input);
                match decision {
                    Decision::Accept(secret) => tab.answer_prompt(Some(secret)),
                    Decision::Cancel => tab.answer_prompt(None),
                    Decision::Pending => {}
                }
                return;
            }
        }

        let has_tmux = self.has_active_tmux();
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let keep = match &mut dialog {
            Dialog::EditProfile(editor) => {
                let scripts = self
                    .scripts_dir()
                    .map(|dir| crate::scripting::list_scripts(&dir))
                    .unwrap_or_default();
                match editor.show(
                    ctx,
                    &self.config.folders(),
                    &self.serial_ports,
                    &scripts,
                    &mut self.picker,
                ) {
                    Decision::Pending => true,
                    Decision::Cancel => false,
                    Decision::Accept((profile, password)) => {
                        if profile.save_password && !password.is_empty() {
                            if let Err(e) = self.secrets.set(&profile.id, &password) {
                                self.notify(e, true);
                            }
                        } else if !profile.save_password {
                            self.secrets.delete(&profile.id);
                        }
                        self.manager.selected = Some(profile.id.clone());
                        self.config.upsert_profile(profile);
                        self.save_config();
                        false
                    }
                }
            }
            Dialog::Settings(editor) => match editor.show(ctx, &mut self.picker) {
                Decision::Pending => true,
                Decision::Cancel => false,
                Decision::Accept(settings) => {
                    self.apply_settings(settings);
                    false
                }
            },
            Dialog::DeleteProfile(id) => {
                let name = self
                    .config
                    .profile(id)
                    .map(Profile::display_name)
                    .unwrap_or_default();
                match dialogs::confirm(
                    ctx,
                    "delete-profile",
                    "Delete session",
                    &format!("Delete the saved session \"{name}\"?"),
                    "Delete",
                ) {
                    Decision::Pending => true,
                    Decision::Cancel => false,
                    Decision::Accept(()) => {
                        self.secrets.delete(id);
                        self.config.remove_profile(id);
                        self.save_config();
                        false
                    }
                }
            }
            Dialog::CloseTab(id) => {
                let id = *id;
                let text = if self.tmux(id).is_some() {
                    "Close this connection? The tmux session keeps running on the server."
                } else {
                    "This tab has an active connection. Close it?"
                };
                match dialogs::confirm(ctx, "close-tab", "Close tab", text, "Close") {
                    Decision::Pending => true,
                    Decision::Cancel => false,
                    Decision::Accept(()) => {
                        self.close_tab(id);
                        false
                    }
                }
            }
            Dialog::CloseTmux(tab, target) => {
                let (title, text) = match target {
                    TmuxTarget::Window(_) => (
                        "Close window",
                        "Close this tmux window? Everything running in it on the server ends.",
                    ),
                    TmuxTarget::Pane(_) => (
                        "Close pane",
                        "Close this tmux pane? What is running in it on the server ends.",
                    ),
                };
                match dialogs::confirm(ctx, "close-tmux", title, text, "Close") {
                    Decision::Pending => self.tmux.contains_key(tab),
                    Decision::Cancel => false,
                    Decision::Accept(()) => {
                        if let Some(tmux) = self.tmux.get(tab) {
                            tmux.close(*target);
                        }
                        false
                    }
                }
            }
            Dialog::Palette { query } => {
                let scripts = self
                    .scripts_dir()
                    .map(|dir| crate::scripting::list_scripts(&dir))
                    .unwrap_or_default();
                let commands = command_palette::commands_with_tmux(
                    &self.config.profiles,
                    self.active_tab_id().is_some(),
                    has_tmux,
                    &scripts,
                );
                match command_palette::show(ctx, query, &commands) {
                    Decision::Pending => true,
                    Decision::Cancel => false,
                    Decision::Accept(command) => {
                        self.run_command(ctx, command);
                        false
                    }
                }
            }
            Dialog::KeyGenerator(generator) => {
                generator.show(ctx, &mut self.picker) == Decision::Pending
            }
            Dialog::KeyConverter(converter) => {
                converter.show(ctx, &mut self.picker) == Decision::Pending
            }
            Dialog::Agent(window) => {
                let mut use_agent = self.config.settings.use_builtin_agent;
                let (decision, action) = window.show(
                    ctx,
                    self.builtin_agent.as_ref(),
                    &mut use_agent,
                    &mut self.picker,
                );
                if use_agent != self.config.settings.use_builtin_agent {
                    self.config.settings.use_builtin_agent = use_agent;
                    self.save_config();
                }
                if let Some(action) = action {
                    self.agent_action(window, action);
                }
                decision == Decision::Pending
            }
            Dialog::QuickConnect => {
                let mut keep = true;
                egui::Modal::new(egui::Id::unique("quick-connect-dialog"))
                    .frame(crate::theme::dialog_frame(ctx))
                    .show(ctx, |ui| {
                        ui.heading("Quick connect");
                        ui.add_space(10.0);
                        let mut submit = self.quick_form(ui);
                        let mut cancel = false;
                        crate::dialogs::footer(ui, |ui| {
                            cancel = ui.button("Cancel").clicked();
                            submit |= crate::theme::primary_button(ui, "Connect").clicked();
                        });
                        if cancel || (submit && self.quick_connect(ctx)) {
                            keep = false;
                        }
                    });
                keep
            }
        };
        if keep && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        // Ctrl+Shift on Linux and Windows, ⌘⇧ on macOS.
        let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(ctrl_shift, Key::T))) {
            self.dialog = Some(Dialog::QuickConnect);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(ctrl_shift, Key::P))) {
            self.dialog = Some(Dialog::Palette {
                query: String::new(),
            });
        }
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(ctrl_shift, Key::W)))
            && let Some(id) = self.active_tab_id()
        {
            self.request_close(id);
        }
    }

    /// Shortcuts the terminal would otherwise take as input: Ctrl + / Ctrl -
    /// / Ctrl 0 zoom the active tab's text, Ctrl+Shift+F finds in it.
    fn terminal_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        // egui would zoom the whole interface on these keys.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let pressed = |key| {
            ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, key)))
        };
        let find = KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::F);
        if ctx.input_mut(|i| i.consume_shortcut(&find)) {
            self.run_command(ctx, Command::Find);
        }
        let command = if pressed(Key::Plus) || pressed(Key::Equals) {
            Command::ZoomIn
        } else if pressed(Key::Minus) {
            Command::ZoomOut
        } else if pressed(Key::Num0) {
            Command::ResetZoom
        } else {
            return;
        };
        self.run_command(ctx, command);
    }

    fn update_window_title(&mut self, ctx: &egui::Context) {
        let title = match self.active_tab_id().and_then(|id| self.session(id)) {
            Some(tab) => format!(
                "{} — Rooste SSH",
                tab.remote_title.clone().unwrap_or_else(|| tab.name.clone())
            ),
            None => "Rooste SSH".into(),
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }
}

/// The prompt from the app icon.
fn prompt_mark(ui: &mut Ui, c: &theme::Colors) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(44.0), egui::Sense::hover());
    let painter = ui.painter();
    // The icon's own slate, in both themes.
    painter.rect_filled(rect, 10.0, egui::Color32::from_rgb(0x1f, 0x22, 0x29));
    painter.rect_stroke(
        rect,
        10.0,
        egui::Stroke::new(1.0, c.border),
        egui::StrokeKind::Inside,
    );
    let at = |x: f32, y: f32| rect.min + egui::vec2(x, y);
    let stroke = egui::Stroke::new(3.5, egui::Color32::from_rgb(0xf2, 0x7d, 0x2c));
    painter.line(vec![at(11.0, 15.0), at(20.0, 22.0), at(11.0, 29.0)], stroke);
    painter.line_segment([at(23.0, 31.0), at(34.0, 31.0)], stroke);
}

/// Replace `old` with `new` among a container's children.
fn replace_child(container: &mut Container, old: TileId, new: TileId) {
    let children = match container {
        Container::Tabs(tabs) => {
            if tabs.active == Some(old) {
                tabs.active = Some(new);
            }
            &mut tabs.children
        }
        Container::Linear(linear) => &mut linear.children,
        Container::Grid(_) => return,
    };
    for child in children.iter_mut() {
        if *child == old {
            *child = new;
        }
    }
}

impl Default for RoosteApp {
    fn default() -> Self {
        Self::new()
    }
}

impl eframe::App for RoosteApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_form_validation() {
        let mut form = ConnectForm {
            user: "me".into(),
            ..ConnectForm::default()
        };
        assert_eq!(form.request().unwrap_err(), "Enter a host name.");
        form.host = " example.com ".into();
        form.port = "0".into();
        assert!(form.request().unwrap_err().starts_with("Port"));
        form.port = "2222".into();
        form.password = "pw".into();
        let request = form.request().unwrap();
        assert_eq!(request.host, "example.com");
        assert_eq!(request.port, 2222);
        assert_eq!(request.password.as_deref(), Some("pw"));
        assert!(request.prompt_for_password);
    }
}
