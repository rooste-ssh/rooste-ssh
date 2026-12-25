//! One terminal tab: a session, its terminal and pending prompts.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{RichText, Ui};
use rooste_core::Settings;
use rooste_protocols::ssh::UnknownHostKey;
use rooste_terminal::{Palette, PlainText, SearchDirection, TermEvent, Terminal};
use rooste_tmux::{
    TmuxClientAction, TmuxNotification, TmuxPaneId, TmuxPaneSnapshot, TmuxWindowSnapshot,
};
use tokio::sync::oneshot;

use crate::files::FilesPanel;
use crate::icons;
use crate::scripting::ScriptEvent;
use crate::session::{
    ConnectRequest, Failure, PromptKind, Session, SessionCommand, SessionEvent, SessionSender,
    TunnelStatus,
};
use crate::terminal_view::TerminalView;
use crate::theme;
use crate::widgets;

/// Reconnect attempts before giving up.
const MAX_RECONNECTS: u32 = 10;
const MAX_PROTOCOL_LOG_LINES: usize = 200;

/// Connection state of a tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabState {
    Connecting(String),
    Connected,
    /// The connection dropped; trying again at `at`.
    Reconnecting {
        attempt: u32,
        at: Instant,
    },
    Closed(Option<u32>),
    Failed(String),
}

/// Role of a tab in `tmux -CC` control mode integration.
#[derive(Debug, Clone)]
pub enum TmuxRole {
    /// Standard 1:1 terminal session.
    None,
    /// The tab hosting the `tmux -CC` control connection. Its windows are in
    /// a [`crate::tmux::TmuxView`].
    Gateway {
        session_name: String,
        protocol_log: VecDeque<String>,
        show_log: bool,
        show_command: bool,
        custom_command: String,
        /// The current folder in the active pane.
        cwd: String,
    },
    /// A pane of a remote `tmux -CC` window.
    Pane {
        sender: SessionSender,
        pane_id: TmuxPaneId,
        cwd: String,
        paused: bool,
    },
}

/// A secret the session is waiting for.
#[derive(Debug)]
pub struct PendingPrompt {
    pub kind: PromptKind,
    pub retry: bool,
    pub input: String,
    reply: oneshot::Sender<Option<String>>,
}

/// What a tab asks the application to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabAction {
    /// Save this password for the tab's profile.
    SavePassword {
        profile_id: String,
        password: String,
    },
    /// The user allowed legacy algorithms for this tab (and its profile).
    EnableLegacy { profile_id: Option<String> },
    /// The user chose this folder with "Download to…".
    RememberDownloadFolder(std::path::PathBuf),
    /// Show a message in the status bar (from a script or tmux mode).
    Notify { text: String, error: bool },
    /// Gateway tab synced the full window/pane topology from `tmux -CC`.
    TmuxTopologySynced {
        gateway_tab_id: u64,
        windows: Vec<TmuxWindowSnapshot>,
    },
    /// Gateway tab received decoded VT output for a child tmux pane.
    TmuxPaneOutput {
        gateway_tab_id: u64,
        pane_id: TmuxPaneId,
        bytes: Vec<u8>,
    },
    /// Gateway tab received an incremental `tmux -CC` notification.
    TmuxNotification {
        gateway_tab_id: u64,
        notification: TmuxNotification,
    },
    /// Gateway tab received updated pane title and working directory.
    TmuxPaneMetadata {
        gateway_tab_id: u64,
        pane_id: TmuxPaneId,
        title: String,
        cwd: String,
    },
    /// Gateway tab exited `tmux -CC` control mode.
    TmuxDetached {
        gateway_tab_id: u64,
        reason: Option<String>,
    },
}

/// A script running in a tab.
#[derive(Debug)]
pub struct RunningScript {
    pub handle: crate::scripting::ScriptHandle,
    /// Turns session output into the plain text scripts match against.
    text: PlainText,
}

/// A file receiving a tab's output as plain text.
#[derive(Debug)]
pub struct SessionLog {
    pub path: std::path::PathBuf,
    file: std::io::BufWriter<std::fs::File>,
    text: PlainText,
}

impl SessionLog {
    /// Open (or append to) `path` and write a header line.
    fn open(path: &std::path::Path, session: &str) -> std::io::Result<Self> {
        use std::io::Write;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        let mut log = Self {
            path: path.to_owned(),
            file: std::io::BufWriter::new(file),
            text: PlainText::new(),
        };
        let now = jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S");
        writeln!(log.file, "=== {session}, {now} ===")?;
        log.file.flush()?;
        Ok(log)
    }

    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let text = self.text.convert(bytes);
        self.file.write_all(text.as_bytes())?;
        self.file.flush()
    }
}

/// A file name for a new log of session `name`, such as
/// `web-1 2026-10-14 15-30-00.log`.
pub fn log_file_name(name: &str) -> String {
    session_file_name(name, "log")
}

/// `<session> <date time>.<extension>`, with characters that are awkward in
/// file names replaced.
pub fn session_file_name(name: &str, extension: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_.@".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let now = jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H-%M-%S");
    format!("{} {now}.{extension}", safe.trim())
}

/// The find bar's state.
#[derive(Debug, Default)]
pub struct FindBar {
    pub query: String,
    /// Whether the last search found something (`None` before searching).
    pub found: Option<bool>,
    /// Focus the text field on the next frame.
    focus: bool,
}

static NEXT_TAB_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Debug)]
pub struct SessionTab {
    /// Unique and stable for the tab's lifetime (egui_tiles moves panes in
    /// memory, so addresses cannot serve as widget ids).
    pub id: u64,
    /// Name of the saved profile, or `user@host`.
    pub name: String,
    /// Title set by the remote application, if any.
    pub remote_title: Option<String>,
    pub state: TabState,
    pub terminal: Terminal,
    pub view: TerminalView,
    pub request: ConnectRequest,
    pub profile_id: Option<String>,
    /// Save a password entered at the prompt for this profile.
    pub save_password: bool,
    pub tunnels: Vec<TunnelStatus>,
    /// Input typed here goes to every broadcasting tab.
    pub broadcast: bool,
    /// Input waiting to be broadcast by the app.
    pub outbox: Vec<u8>,
    pub auto_reconnect: bool,
    /// Why the last attempt failed, when it did.
    pub failure: Option<Failure>,
    pub prompt: Option<PendingPrompt>,
    /// The find bar above the terminal, when open.
    pub find: Option<FindBar>,
    /// The session log, while the tab's output is being saved.
    pub log: Option<SessionLog>,
    /// The running script, if any.
    pub script: Option<RunningScript>,
    /// A script to run each time the session connects.
    pub on_connect_script: Option<std::path::PathBuf>,
    /// The asciinema recording, while the tab is being recorded.
    pub recording: Option<crate::recording::SessionRecording>,
    /// The SFTP side panel, when shown.
    pub files: Option<FilesPanel>,
    /// Role in `tmux -CC` control mode integration.
    pub tmux_role: TmuxRole,
    download_dir: std::path::PathBuf,
    /// The folder last chosen with "Download to…".
    recent_download_dir: Option<std::path::PathBuf>,
    session: Option<Session>,
    host_key: Option<(UnknownHostKey, oneshot::Sender<bool>)>,
    /// Grid size the server was last told about.
    remote_size: (u16, u16),
    reconnects: u32,
    runtime: tokio::runtime::Handle,
    pub(crate) ctx: egui::Context,
    actions: Vec<TabAction>,
}

impl SessionTab {
    pub fn open(
        runtime: &tokio::runtime::Handle,
        ctx: &egui::Context,
        name: String,
        request: ConnectRequest,
        settings: &Settings,
    ) -> Self {
        let mut view = TerminalView::default();
        theme::apply_to_view(&mut view, settings);
        let log_dir = settings.log_dir.trim();
        let log_path = (!log_dir.is_empty())
            .then(|| rooste_core::expand_tilde(log_dir).join(log_file_name(&name)));
        let mut tab = Self {
            id: NEXT_TAB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            name,
            remote_title: None,
            state: TabState::Connecting("Connecting…".into()),
            terminal: Terminal::with_options(
                request.cols.max(1),
                request.rows.max(1),
                theme::palette(settings.theme),
                settings.scrollback_lines,
            ),
            view,
            remote_size: (request.cols.max(1), request.rows.max(1)),
            session: Some(Self::spawn(runtime, ctx, request.clone())),
            request,
            profile_id: None,
            save_password: false,
            tunnels: Vec::new(),
            broadcast: false,
            outbox: Vec::new(),
            auto_reconnect: settings.auto_reconnect,
            failure: None,
            prompt: None,
            find: None,
            log: None,
            recording: None,
            script: None,
            on_connect_script: None,
            files: None,
            tmux_role: TmuxRole::None,
            download_dir: crate::theme::download_dir(settings),
            recent_download_dir: crate::theme::recent_download_dir(settings),
            host_key: None,
            reconnects: 0,
            runtime: runtime.clone(),
            ctx: ctx.clone(),
            actions: Vec::new(),
        };
        if let Some(path) = log_path {
            tab.start_log(&path);
        }
        tab
    }

    /// The terminal of a remote `tmux -CC` pane, which talks to the server
    /// through this (gateway) tab's connection.
    pub(crate) fn open_tmux_pane(
        &self,
        name: String,
        pane: &TmuxPaneSnapshot,
        settings: &Settings,
    ) -> Option<Self> {
        let sender = self.session_sender()?;
        let mut view = TerminalView::default();
        theme::apply_to_view(&mut view, settings);
        let (cols, rows) = (pane.cols.clamp(1, 1000), pane.rows.clamp(1, 1000));
        Some(Self {
            id: NEXT_TAB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            name,
            remote_title: (!pane.title.is_empty()).then(|| pane.title.clone()),
            state: TabState::Connected,
            terminal: Terminal::with_options(
                cols,
                rows,
                theme::palette(settings.theme),
                settings.scrollback_lines,
            ),
            view,
            remote_size: (cols, rows),
            session: None,
            request: self.request.clone(),
            profile_id: self.profile_id.clone(),
            save_password: false,
            tunnels: Vec::new(),
            broadcast: false,
            outbox: Vec::new(),
            auto_reconnect: false,
            failure: None,
            prompt: None,
            find: None,
            log: None,
            recording: None,
            script: None,
            on_connect_script: None,
            files: None,
            tmux_role: TmuxRole::Pane {
                sender,
                pane_id: pane.pane_id,
                cwd: pane.cwd.clone(),
                paused: false,
            },
            download_dir: crate::theme::download_dir(settings),
            recent_download_dir: crate::theme::recent_download_dir(settings),
            host_key: None,
            reconnects: 0,
            runtime: self.runtime.clone(),
            ctx: self.ctx.clone(),
            actions: Vec::new(),
        })
    }

    /// Follow the size tmux gave the pane.
    pub(crate) fn resize_tmux_pane(&mut self, cols: u16, rows: u16) {
        let size = (cols.clamp(1, 1000), rows.clamp(1, 1000));
        if self.terminal.size() == size {
            return;
        }
        let ppp = self.ctx.pixels_per_point();
        let cell = self.view.cell_size(&self.ctx) * ppp;
        self.terminal
            .resize(size.0, size.1, cell.x as u16, cell.y as u16);
        self.remote_size = size;
        if let Some(recording) = &mut self.recording
            && recording.resize(size.0, size.1).is_err()
        {
            self.recording = None;
        }
    }

    fn spawn(
        runtime: &tokio::runtime::Handle,
        ctx: &egui::Context,
        request: ConnectRequest,
    ) -> Session {
        let wake = ctx.clone();
        Session::spawn(runtime, request, move || wake.request_repaint())
    }

    /// Obtain a cloneable command sender if this tab owns a live session or is a tmux pane.
    pub fn session_sender(&self) -> Option<SessionSender> {
        if let Some(session) = &self.session {
            return Some(session.sender());
        }
        if let TmuxRole::Pane { sender, .. } = &self.tmux_role {
            return Some(sender.clone());
        }
        None
    }

    fn send_session(&self, command: SessionCommand) {
        if let Some(session) = &self.session {
            session.send(command);
        } else if let TmuxRole::Pane { sender, .. } = &self.tmux_role {
            sender.send(command);
        }
    }

    /// Feed decoded `%output` bytes into a tmux pane tab.
    pub fn receive_tmux_output(&mut self, bytes: &[u8]) {
        self.terminal.advance(bytes);
        if let Some(script) = &mut self.script {
            let text = script.text.convert(bytes);
            script.handle.output(&text);
        }
        if let Some(log) = &mut self.log
            && let Err(e) = log.write(bytes)
        {
            let path = log.path.display().to_string();
            self.log = None;
            self.note(&format!("Stopped logging to {path}: {e}"));
        }
        if let Some(recording) = &mut self.recording
            && let Err(e) = recording.output(bytes)
        {
            let path = recording.path.display().to_string();
            self.recording = None;
            self.note(&format!("Stopped recording to {path}: {e}"));
        }
    }

    /// A new tab connecting to the same place.
    pub fn duplicate(&self, settings: &Settings) -> Self {
        let mut tab = Self::open(
            &self.runtime,
            &self.ctx,
            self.name.clone(),
            self.request.clone(),
            settings,
        );
        tab.profile_id = self.profile_id.clone();
        tab.save_password = self.save_password;
        tab
    }

    /// Connect again in this tab, keeping the terminal contents.
    pub fn restart(&mut self) {
        self.close();
        let (cols, rows) = self.terminal.size();
        (self.request.cols, self.request.rows) = (cols, rows);
        self.remote_size = (cols, rows);
        self.tmux_role = TmuxRole::None;
        self.terminal.exit_tmux_control_mode();
        self.session = Some(Self::spawn(&self.runtime, &self.ctx, self.request.clone()));
        self.state = TabState::Connecting("Connecting…".into());
        self.failure = None;
        self.tunnels.clear();
        // The SFTP session belonged to the old connection.
        if self.files.is_some() {
            self.files = Some(self.new_files_panel());
        }
    }

    /// Open the find bar (or focus it if it is open).
    pub fn open_find(&mut self) {
        let find = self.find.get_or_insert_with(FindBar::default);
        find.focus = true;
    }

    fn find_ui(&mut self, ui: &mut Ui) {
        let Some(find) = &mut self.find else {
            return;
        };
        let mut search = None;
        let mut close = false;
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let muted = theme::colors(ui.visuals()).muted;
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut find.query)
                            .margin(crate::theme::FIELD_MARGIN)
                            .prefix(icons::text(icons::SEARCH, 15.0).color(muted))
                            .hint_text("Find")
                            .desired_width(240.0),
                    );
                    edit.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Find")
                    });
                    if std::mem::take(&mut find.focus) {
                        edit.request_focus();
                    }
                    let (enter, shift, escape) = ui.input(|i| {
                        (
                            i.key_pressed(egui::Key::Enter),
                            i.modifiers.shift,
                            i.key_pressed(egui::Key::Escape),
                        )
                    });
                    if edit.changed() {
                        search = Some((SearchDirection::Up, true));
                    }
                    // Enter: previous (older) match; Shift+Enter: next.
                    if edit.lost_focus() && enter {
                        let direction = if shift {
                            SearchDirection::Down
                        } else {
                            SearchDirection::Up
                        };
                        search = Some((direction, false));
                        edit.request_focus();
                    }
                    if (edit.has_focus() || edit.lost_focus()) && escape {
                        close = true;
                    }
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let button = widgets::icon_button;
                    if button(ui, icons::UP, "Previous match (Enter)").clicked() {
                        search = Some((SearchDirection::Up, false));
                    }
                    if button(ui, icons::DOWN, "Next match (Shift+Enter)").clicked() {
                        search = Some((SearchDirection::Down, false));
                    }
                    if find.found == Some(false) {
                        ui.colored_label(ui.visuals().error_fg_color, "Not found");
                    }
                    if button(ui, icons::CLOSE, "Close search (Esc)").clicked() {
                        close = true;
                    }
                });
            });
        if let Some((direction, restart)) = search {
            if restart {
                // The text changed: start again from the newest output.
                self.terminal.clear_search();
            }
            find.found = if find.query.is_empty() {
                self.terminal.clear_search();
                None
            } else {
                Some(self.terminal.find(&find.query, direction))
            };
        }
        if close {
            self.find = None;
            self.terminal.clear_search();
        }
    }

    /// Connect again after a failure, with a fresh reconnect budget.
    pub fn reconnect(&mut self) {
        self.reconnects = 0;
        self.restart();
    }

    fn new_files_panel(&self) -> FilesPanel {
        FilesPanel::new(
            self.download_dir.clone(),
            self.recent_download_dir.clone(),
            self.runtime.clone(),
        )
    }

    /// Show or hide the SFTP file panel.
    pub fn toggle_files(&mut self) {
        if self.files.take().is_none() {
            self.files = Some(self.new_files_panel());
            if self.state == TabState::Connected {
                self.send_session(SessionCommand::OpenFiles);
            }
        }
    }

    /// What the tab bar shows next to the name: an icon and its meaning.
    pub fn badges(&self) -> Vec<(char, &'static str)> {
        let paused = matches!(self.tmux_role, TmuxRole::Pane { paused: true, .. });
        [
            (
                self.request.allow_legacy,
                icons::WARNING,
                "legacy algorithms allowed",
            ),
            (self.broadcast, icons::BROADCAST, "broadcasting input"),
            (self.log.is_some(), icons::LOGGING, "logging"),
            (self.recording.is_some(), icons::RECORDING, "recording"),
            (paused, icons::PAUSE, "paused"),
        ]
        .into_iter()
        .filter(|(shown, ..)| *shown)
        .map(|(_, icon, meaning)| (icon, meaning))
        .collect()
    }

    /// The tab's name and state in words, for screen readers.
    pub fn title(&self) -> String {
        let state = match self.state {
            TabState::Connecting(_) => Some("connecting"),
            TabState::Reconnecting { .. } => Some("reconnecting"),
            TabState::Connected => None,
            TabState::Closed(_) => Some("closed"),
            TabState::Failed(_) => Some("failed"),
        };
        let mut title = self.name.clone();
        for part in state
            .into_iter()
            .chain(self.badges().into_iter().map(|(_, meaning)| meaning))
        {
            title.push_str(", ");
            title.push_str(part);
        }
        title
    }

    /// The session failed or closed.
    pub fn has_ended(&self) -> bool {
        matches!(self.state, TabState::Closed(_) | TabState::Failed(_))
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.state,
            TabState::Connecting(_) | TabState::Connected | TabState::Reconnecting { .. }
        )
    }

    /// The host key waiting for the user's decision, if any.
    pub fn pending_host_key(&self) -> Option<&UnknownHostKey> {
        self.host_key.as_ref().map(|(key, _)| key)
    }

    pub fn answer_host_key(&mut self, trust: bool) {
        if let Some((_, reply)) = self.host_key.take() {
            let _ = reply.send(trust);
        }
    }

    /// Answer the pending prompt; `None` cancels the login.
    pub fn answer_prompt(&mut self, answer: Option<String>) {
        if let Some(prompt) = self.prompt.take() {
            let _ = prompt.reply.send(answer);
        }
    }

    pub fn apply_settings(&mut self, settings: &Settings) {
        theme::apply_to_view(&mut self.view, settings);
        self.terminal.set_palette(theme::palette(settings.theme));
        self.terminal.set_scrollback(settings.scrollback_lines);
        if !matches!(self.tmux_role, TmuxRole::Pane { .. }) {
            self.auto_reconnect = settings.auto_reconnect;
        }
        self.download_dir = crate::theme::download_dir(settings);
        self.recent_download_dir = crate::theme::recent_download_dir(settings);
        if let Some(files) = &mut self.files {
            files.download_dir = self.download_dir.clone();
            files.recent_dir = self.recent_download_dir.clone();
        }
    }

    pub fn palette(&self) -> Palette {
        self.terminal.palette()
    }

    /// Send input to the remote side (used for broadcasts and scripts).
    pub fn send_input(&mut self, bytes: Vec<u8>) {
        if self.state == TabState::Connected {
            self.terminal.scroll_to_bottom();
            match &self.tmux_role {
                TmuxRole::Pane {
                    sender, pane_id, ..
                } => {
                    sender.send(SessionCommand::TmuxPaneInput {
                        pane_id: *pane_id,
                        bytes,
                    });
                }
                TmuxRole::Gateway { .. } => {
                    // Gateway tabs in tmux control mode do not accept terminal keyboard input.
                }
                TmuxRole::None => {
                    self.send_session(SessionCommand::Input(bytes));
                }
            }
        }
    }

    /// Save the tab's output from now on to `path` (appending).
    pub fn start_log(&mut self, path: &std::path::Path) {
        match SessionLog::open(path, &self.name) {
            Ok(log) => self.log = Some(log),
            Err(e) => self.note(&format!("Could not log to {}: {e}", path.display())),
        }
    }

    /// Run the script at `path` in this tab, replacing a running one.
    pub fn run_script(&mut self, path: &std::path::Path) {
        let info = crate::scripting::SessionInfo {
            name: self.name.clone(),
            host: self.request.host.clone(),
            user: self.request.user.clone(),
        };
        let ctx = self.ctx.clone();
        let handle = crate::scripting::start(path, info, Arc::new(move || ctx.request_repaint()));
        self.script = Some(RunningScript {
            handle,
            text: PlainText::new(),
        });
    }

    pub fn stop_script(&mut self) {
        if let Some(script) = &self.script {
            script.handle.cancel();
        }
    }

    /// Act on what the running script asked for.
    fn poll_script(&mut self) {
        let Some(script) = &self.script else { return };
        let name = script.handle.name.clone();
        let events = script.handle.events();
        for event in events {
            match event {
                ScriptEvent::Send(bytes) => {
                    self.send_input(bytes);
                }
                ScriptEvent::Notify(text) => {
                    self.actions.push(TabAction::Notify { text, error: false });
                }
                ScriptEvent::Ask {
                    question,
                    hidden,
                    reply,
                } => {
                    self.prompt = Some(PendingPrompt {
                        kind: PromptKind::script(&name, &question, hidden),
                        retry: false,
                        input: String::new(),
                        reply,
                    });
                }
                ScriptEvent::Finished(result) => {
                    self.script = None;
                    let (text, error) = match result {
                        Ok(()) => (format!("Script {name} finished."), false),
                        Err(e) if e == "cancelled" => (format!("Script {name} stopped."), false),
                        Err(e) => (format!("Script {name} failed: {e}"), true),
                    };
                    self.actions.push(TabAction::Notify { text, error });
                    return;
                }
            }
        }
    }

    /// A slim bar while a script runs, with a button to stop it.
    fn script_ui(&mut self, ui: &mut Ui) {
        let Some(script) = &self.script else { return };
        let name = script.handle.name.clone();
        let mut stop = false;
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("Running script {name}"));
                    stop = ui.button("Stop").clicked();
                });
            });
        if stop {
            self.stop_script();
        }
    }

    /// Record the tab's output from now on to `path` (asciicast; replaces
    /// the file).
    pub fn start_recording(&mut self, path: &std::path::Path) {
        let (cols, rows) = self.terminal.size();
        match crate::recording::SessionRecording::create(path, &self.name, cols, rows) {
            Ok(recording) => self.recording = Some(recording),
            Err(e) => self.note(&format!("Could not record to {}: {e}", path.display())),
        }
    }

    pub fn stop_recording(&mut self) {
        self.recording = None;
    }

    pub fn stop_log(&mut self) {
        self.log = None;
    }

    fn note(&mut self, text: &str) {
        self.terminal
            .advance(format!("\r\n\x1b[33m{text}\x1b[0m\r\n").as_bytes());
    }

    fn failed(&mut self, failure: Failure) {
        self.prompt = None;
        if failure.lost && self.auto_reconnect && self.reconnects < MAX_RECONNECTS {
            self.reconnects += 1;
            let delay = Duration::from_secs(2u64.pow(self.reconnects.min(5)).min(30));
            self.note(&format!(
                "[{} — reconnecting in {}s]",
                failure.message,
                delay.as_secs()
            ));
            self.state = TabState::Reconnecting {
                attempt: self.reconnects,
                at: Instant::now() + delay,
            };
            self.failure = Some(failure);
            return;
        }
        if failure.lost {
            self.note(&format!("[{}]", failure.message));
        }
        self.state = TabState::Failed(failure.message.clone());
        self.failure = Some(failure);
    }

    fn ensure_gateway_role(&mut self) {
        if !matches!(self.tmux_role, TmuxRole::Gateway { .. }) {
            self.tmux_role = TmuxRole::Gateway {
                session_name: "tmux".to_owned(),
                protocol_log: VecDeque::new(),
                show_log: false,
                show_command: false,
                custom_command: String::new(),
                cwd: String::new(),
            };
        }
    }

    /// Handle session and terminal events, and due reconnects.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.poll_script();
        let events = self.session.as_ref().map(Session::poll).unwrap_or_default();
        for event in events {
            match event {
                SessionEvent::Status(text) => self.state = TabState::Connecting(text),
                SessionEvent::HostKey { key, reply } => self.host_key = Some((key, reply)),
                SessionEvent::Prompt { kind, retry, reply } => {
                    self.prompt = Some(PendingPrompt {
                        kind,
                        retry,
                        input: String::new(),
                        reply,
                    })
                }
                SessionEvent::PasswordAccepted(password) => {
                    if self.save_password
                        && let Some(profile_id) = &self.profile_id
                    {
                        self.actions.push(TabAction::SavePassword {
                            profile_id: profile_id.clone(),
                            password,
                        });
                    }
                }
                SessionEvent::Connected => {
                    if self.reconnects > 0 {
                        self.note("[reconnected]");
                    }
                    self.reconnects = 0;
                    self.state = TabState::Connected;
                    if let Some(path) = self.on_connect_script.clone() {
                        self.run_script(&path);
                    }
                    if self.files.is_some() {
                        self.send_session(SessionCommand::OpenFiles);
                    }
                }
                SessionEvent::Files(mut handle) => {
                    if let TmuxRole::Gateway { cwd, .. } = &self.tmux_role
                        && !cwd.is_empty()
                    {
                        handle.home = cwd.clone();
                    }
                    if let Some(files) = &mut self.files {
                        files.attach(handle);
                    }
                }
                SessionEvent::FilesFailed(message) => {
                    if let Some(files) = &mut self.files {
                        files.error = Some(message);
                    }
                }
                SessionEvent::Tunnels(statuses) => self.tunnels = statuses,
                SessionEvent::Output(bytes) => {
                    self.receive_tmux_output(&bytes);
                }
                SessionEvent::TmuxTopologySynced {
                    session_name: name,
                    windows,
                    ..
                } => {
                    self.ensure_gateway_role();
                    if let TmuxRole::Gateway { session_name, .. } = &mut self.tmux_role {
                        *session_name = name;
                    }
                    self.actions.push(TabAction::TmuxTopologySynced {
                        gateway_tab_id: self.id,
                        windows,
                    });
                }
                SessionEvent::TmuxPaneOutput { pane_id, bytes } => {
                    self.actions.push(TabAction::TmuxPaneOutput {
                        gateway_tab_id: self.id,
                        pane_id,
                        bytes,
                    });
                }
                SessionEvent::TmuxNotification(notification) => {
                    self.ensure_gateway_role();
                    if let TmuxNotification::SessionChanged { ref name, .. } = notification
                        && let TmuxRole::Gateway { session_name, .. } = &mut self.tmux_role
                    {
                        *session_name = name.clone();
                    }
                    self.actions.push(TabAction::TmuxNotification {
                        gateway_tab_id: self.id,
                        notification,
                    });
                }
                SessionEvent::TmuxPaneMetadata {
                    pane_id,
                    title,
                    cwd,
                } => {
                    self.actions.push(TabAction::TmuxPaneMetadata {
                        gateway_tab_id: self.id,
                        pane_id,
                        title,
                        cwd,
                    });
                }
                SessionEvent::TmuxProtocolLog(line) => {
                    self.ensure_gateway_role();
                    if let TmuxRole::Gateway { protocol_log, .. } = &mut self.tmux_role {
                        if protocol_log.len() >= MAX_PROTOCOL_LOG_LINES {
                            protocol_log.pop_front();
                        }
                        protocol_log.push_back(line);
                    }
                }
                SessionEvent::TmuxDetached { reason } => {
                    self.tmux_role = TmuxRole::None;
                    self.terminal.exit_tmux_control_mode();
                    self.note("[tmux control mode detached]");
                    self.actions.push(TabAction::TmuxDetached {
                        gateway_tab_id: self.id,
                        reason,
                    });
                }
                SessionEvent::Closed { exit_status } => {
                    self.prompt = None;
                    self.state = TabState::Closed(exit_status);
                    if matches!(self.tmux_role, TmuxRole::Gateway { .. }) {
                        self.tmux_role = TmuxRole::None;
                        self.terminal.exit_tmux_control_mode();
                        self.actions.push(TabAction::TmuxDetached {
                            gateway_tab_id: self.id,
                            reason: Some("Connection closed".to_owned()),
                        });
                    }
                }
                SessionEvent::Failed(failure) => {
                    self.failed(failure);
                    if matches!(self.tmux_role, TmuxRole::Gateway { .. }) {
                        self.tmux_role = TmuxRole::None;
                        self.terminal.exit_tmux_control_mode();
                        self.actions.push(TabAction::TmuxDetached {
                            gateway_tab_id: self.id,
                            reason: Some("Connection failed".to_owned()),
                        });
                    }
                }
            }
        }
        if let TabState::Reconnecting { at, .. } = self.state {
            let now = Instant::now();
            if now >= at {
                self.restart();
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        for event in self.terminal.take_events() {
            match event {
                // tmux itself answers what programs in its panes ask.
                TermEvent::Reply(_) if matches!(self.tmux_role, TmuxRole::Pane { .. }) => {}
                TermEvent::Reply(bytes) => self.send_input(bytes),
                TermEvent::Title(title) => self.remote_title = Some(title),
                TermEvent::ResetTitle => self.remote_title = None,
                TermEvent::Clipboard(text) => ctx.copy_text(text),
                TermEvent::Bell => {}
                TermEvent::TmuxControlModeEntered(_) => {
                    self.ensure_gateway_role();
                }
            }
        }
    }

    /// Actions queued since the last call.
    pub fn take_actions(&mut self) -> Vec<TabAction> {
        std::mem::take(&mut self.actions)
    }

    pub fn status_text(&self) -> String {
        match &self.state {
            TabState::Connecting(text) => text.clone(),
            TabState::Connected => "Connected".into(),
            TabState::Reconnecting { attempt, at } => {
                let secs = at.saturating_duration_since(Instant::now()).as_secs() + 1;
                format!(
                    "Connection lost. Reconnecting in {secs}s (attempt {attempt} of {MAX_RECONNECTS})…"
                )
            }
            TabState::Closed(Some(code)) => format!("Session closed (exit status {code})"),
            TabState::Closed(None) => "Session closed".into(),
            TabState::Failed(message) => message.clone(),
        }
    }

    pub fn close(&mut self) {
        self.answer_host_key(false);
        self.answer_prompt(None);
        match &self.tmux_role {
            TmuxRole::Pane {
                sender, pane_id, ..
            } => {
                sender.send(SessionCommand::TmuxAction(TmuxClientAction::KillPane {
                    pane: *pane_id,
                }));
            }
            TmuxRole::Gateway { .. } => {
                self.send_session(SessionCommand::ExitTmuxControlMode { force: false });
                self.send_session(SessionCommand::Close);
            }
            TmuxRole::None => {
                self.send_session(SessionCommand::Close);
            }
        }
    }

    /// Close the tab locally without sending remote kill or close commands.
    pub fn close_locally(&mut self) {
        self.answer_host_key(false);
        self.answer_prompt(None);
    }

    /// Shown until tmux has listed its windows.
    fn tmux_attaching_ui(&mut self, ui: &mut Ui) {
        if !matches!(self.tmux_role, TmuxRole::Gateway { .. }) {
            return;
        }
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Attaching to tmux…");
                    if ui.button("Cancel").clicked() {
                        self.send_session(SessionCommand::ExitTmuxControlMode { force: true });
                    }
                });
            });
    }

    /// The tmux command field and the protocol log, when shown.
    pub(crate) fn tmux_tools_ui(&mut self, ui: &mut Ui) {
        let TmuxRole::Gateway {
            protocol_log,
            show_log,
            show_command,
            custom_command,
            ..
        } = &mut self.tmux_role
        else {
            return;
        };
        let mut run = None;
        if *show_command {
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let id = ui.make_persistent_id("tmux-command");
                        let edit = ui.add(
                            egui::TextEdit::singleline(custom_command)
                                .id(id)
                                .margin(crate::theme::FIELD_MARGIN)
                                .hint_text("tmux command, e.g. select-layout tiled")
                                .desired_width(320.0),
                        );
                        edit.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::TextInput, true, "tmux command")
                        });
                        let (enter, escape) = ui.input(|i| {
                            (
                                i.key_pressed(egui::Key::Enter),
                                i.key_pressed(egui::Key::Escape),
                            )
                        });
                        let enter = edit.lost_focus() && enter;
                        if (ui.button("Run").clicked() || enter)
                            && !custom_command.trim().is_empty()
                        {
                            run = Some(std::mem::take(custom_command));
                            edit.request_focus();
                        }
                        if widgets::icon_button(ui, icons::CLOSE, "Hide the command field")
                            .clicked()
                            || (edit.lost_focus() && escape)
                        {
                            *show_command = false;
                        }
                    });
                });
        }
        if *show_log {
            egui::Frame::NONE
                .fill(theme::colors(ui.visuals()).chrome)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(120.0)
                        .auto_shrink([false, true])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for line in protocol_log.iter() {
                                ui.monospace(line);
                            }
                        });
                });
        }
        if let Some(command) = run {
            self.send_session(SessionCommand::TmuxAction(TmuxClientAction::RawCommand {
                command,
            }));
        }
    }

    /// Draw a tmux pane, with its first cell at `origin`.
    pub(crate) fn tmux_pane_ui(
        &mut self,
        ui: &mut Ui,
        origin: egui::Pos2,
        scrollbar: f32,
        idle_focus: bool,
    ) {
        let out = self
            .view
            .show_grid(ui, &mut self.terminal, origin, scrollbar, idle_focus);
        self.send_typed(out.send);
    }

    /// Send what was typed in this tab: here, or to every tab.
    fn send_typed(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() {
        } else if self.broadcast {
            self.outbox.extend(bytes);
        } else {
            self.send_input(bytes);
        }
    }

    fn tmux_pane_banner_ui(&mut self, ui: &mut Ui) {
        let TmuxRole::Pane {
            sender,
            pane_id,
            paused,
            ..
        } = &mut self.tmux_role
        else {
            return;
        };
        if !*paused {
            return;
        }
        let mut resume = false;
        egui::Frame::NONE
            .fill(ui.visuals().faint_bg_color)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let warning = ui.visuals().warn_fg_color;
                    widgets::icon_label(ui, icons::PAUSE, warning);
                    ui.colored_label(
                        warning,
                        "Output in this tmux pane was paused by flow control.",
                    );
                    if crate::theme::primary_button(ui, "Resume output").clicked() {
                        resume = true;
                    }
                });
            });
        if resume {
            *paused = false;
            sender.send(SessionCommand::TmuxAction(TmuxClientAction::ContinuePane {
                pane: *pane_id,
            }));
        }
    }

    /// Draw the tab: status and tunnel lines when needed, then the terminal.
    pub fn ui(&mut self, ui: &mut Ui) {
        if !matches!(self.state, TabState::Connected) {
            // The status on its own line, wrapped (errors can be long), with
            // any buttons below it.
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    let status = self.status_text();
                    let c = theme::colors(ui.visuals());
                    match self.state {
                        TabState::Failed(_) => widgets::error_message(ui, &status),
                        TabState::Closed(_) => widgets::message(ui, icons::INFO, c.muted, &status),
                        _ => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.add(egui::Label::new(status).wrap());
                            });
                        }
                    }
                    ui.horizontal(|ui| match self.state {
                        TabState::Reconnecting { .. } => {
                            if ui.button("Cancel").clicked() {
                                let message = self.failure.as_ref().map_or_else(
                                    || "Connection lost".into(),
                                    |f| f.message.clone(),
                                );
                                self.state = TabState::Failed(message);
                            }
                            if crate::theme::primary_button(ui, "Reconnect now").clicked() {
                                self.restart();
                            }
                        }
                        TabState::Closed(_) | TabState::Failed(_) => {
                            if theme::primary_button(ui, "Reconnect").clicked() {
                                self.reconnect();
                            }
                            if self.failure.as_ref().is_some_and(|f| f.legacy_hint)
                                && ui
                                    .button("Allow legacy algorithms and retry")
                                    .on_hover_text(
                                        "This server only supports outdated SHA-1/CBC algorithms. \
                                     Only continue if you trust the network.",
                                    )
                                    .clicked()
                            {
                                self.request.allow_legacy = true;
                                self.actions.push(TabAction::EnableLegacy {
                                    profile_id: self.profile_id.clone(),
                                });
                                self.restart();
                            }
                        }
                        _ => {}
                    });
                });
        }
        self.tunnels_ui(ui);
        self.tmux_attaching_ui(ui);
        self.bars_ui(ui);
        self.files_ui(ui);
        let out = self.view.show(ui, &mut self.terminal);
        if self.state == TabState::Connected {
            // Also catches resizes that happened while connecting.
            let size = self.terminal.size();
            if size != self.remote_size {
                self.send_session(SessionCommand::Resize(size.0, size.1));
                self.remote_size = size;
                if let Some(recording) = &mut self.recording
                    && recording.resize(size.0, size.1).is_err()
                {
                    self.recording = None;
                }
            }
            self.send_typed(out.send);
        }
    }

    /// The bars above the terminal: paused output, a running script, find.
    pub(crate) fn bars_ui(&mut self, ui: &mut Ui) {
        self.tmux_pane_banner_ui(ui);
        self.script_ui(ui);
        self.find_ui(ui);
    }

    /// The outcome of each saved tunnel.
    pub(crate) fn tunnels_ui(&mut self, ui: &mut Ui) {
        if !self.tunnels.is_empty() {
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let c = theme::colors(ui.visuals());
                        for tunnel in &self.tunnels {
                            let (icon, color, text, detail) = match &tunnel.result {
                                Ok(detail) => (icons::CHECK, c.connected, c.muted, detail),
                                Err(error) => (icons::ERROR, c.error, c.error, error),
                            };
                            ui.label(icons::text(icon, 14.0).color(color));
                            ui.label(RichText::new(&tunnel.description).small().color(text))
                                .on_hover_text(detail);
                            ui.add_space(6.0);
                        }
                    });
                });
        }
    }

    /// The SFTP panel, when shown.
    pub(crate) fn files_ui(&mut self, ui: &mut Ui) {
        let panel_id = egui::Id::unique(("files", self.id));
        if let Some(files) = &mut self.files {
            files.poll();
            egui::Panel::right(panel_id)
                .frame(crate::theme::side_panel_frame(ui.ctx()))
                .resizable(true)
                .default_size(340.0)
                .min_size(280.0)
                .show(ui, |ui| files.ui(ui));
            if let Some(dir) = files.chosen_dir.take() {
                self.actions.push(TabAction::RememberDownloadFolder(dir));
            }
        }
    }
}
