//! The windows and panes of a `tmux -CC` session, shown inside the tab of its
//! connection: a row with the windows, and below it the panes of the current
//! one, laid out as tmux says.

use std::collections::BTreeMap;

use egui::{Pos2, Rect, Sense, Stroke, Ui, UiBuilder, Vec2, pos2, vec2};
use rooste_core::Settings;
use rooste_tmux::{
    LayoutGeometry, LayoutNode, TmuxClientAction, TmuxNotification, TmuxPaneId, TmuxWindowId,
    TmuxWindowSnapshot,
};

use crate::icons;
use crate::session::{SessionCommand, SessionSender};
use crate::tab::{SessionTab, TmuxRole};
use crate::terminal_view::{PADDING, SCROLLBAR_WIDTH};
use crate::theme;
use crate::widgets;

/// Something in a tmux session to close, which ends the programs in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TmuxTarget {
    Window(TmuxWindowId),
    Pane(TmuxPaneId),
}

/// One tmux window.
#[derive(Debug)]
pub struct TmuxWindow {
    pub id: TmuxWindowId,
    pub name: String,
    /// The pane that gets the keyboard input.
    pub active_pane: Option<TmuxPaneId>,
    /// What it shows: all its panes, or one while that is zoomed.
    layout: Option<LayoutNode>,
    zoomed: bool,
}

impl TmuxWindow {
    fn panes(&self) -> Vec<(TmuxPaneId, LayoutGeometry)> {
        self.layout
            .as_ref()
            .map(LayoutNode::panes)
            .unwrap_or_default()
    }

    /// The active pane, if it's shown, or else the first one that is.
    fn current_pane(&self) -> Option<TmuxPaneId> {
        let panes = self.panes();
        self.active_pane
            .filter(|active| panes.iter().any(|(id, _)| id == active))
            .or_else(|| panes.first().map(|(id, _)| *id))
    }
}

/// A window's name while it's being changed.
#[derive(Debug)]
struct Rename {
    window: TmuxWindowId,
    name: String,
    focus: bool,
}

/// The tmux session in one tab.
#[derive(Debug)]
pub struct TmuxView {
    sender: SessionSender,
    pub windows: Vec<TmuxWindow>,
    active: Option<TmuxWindowId>,
    pub panes: BTreeMap<TmuxPaneId, SessionTab>,
    /// The size in cells tmux was last told.
    client_size: Option<(u16, u16)>,
    /// The panes' common zoom: tmux needs cells of one size.
    zoom: f32,
    rename: Option<Rename>,
    /// The size last asked for while dragging the line between two panes.
    dragged_to: Option<u16>,
    /// The current window's button has to come into view.
    reveal: bool,
}

impl TmuxView {
    pub fn new(sender: SessionSender, zoom: f32) -> Self {
        Self {
            sender,
            windows: Vec::new(),
            active: None,
            panes: BTreeMap::new(),
            client_size: None,
            zoom,
            rename: None,
            dragged_to: None,
            reveal: false,
        }
    }

    fn act(&self, action: TmuxClientAction) {
        self.sender.send(SessionCommand::TmuxAction(action));
    }

    pub fn window(&self) -> Option<&TmuxWindow> {
        self.windows
            .iter()
            .find(|w| Some(w.id) == self.active)
            .or(self.windows.first())
    }

    fn window_mut(&mut self, id: TmuxWindowId) -> Option<&mut TmuxWindow> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    fn active_pane_id(&self) -> Option<TmuxPaneId> {
        self.window().and_then(TmuxWindow::current_pane)
    }

    /// The pane that gets the keyboard input.
    pub fn active_pane(&self) -> Option<&SessionTab> {
        self.panes.get(&self.active_pane_id()?)
    }

    pub fn active_pane_mut(&mut self) -> Option<&mut SessionTab> {
        self.panes.get_mut(&self.active_pane_id()?)
    }

    pub fn has_focus(&self) -> bool {
        self.panes.values().any(|pane| pane.view.has_focus)
    }

    pub fn request_focus(&mut self) {
        if let Some(pane) = self.active_pane_mut() {
            pane.view.focus_requested = true;
        }
    }

    /// Run `change`; if it makes another pane the active one, the keyboard
    /// focus goes along.
    fn keeping_focus(&mut self, change: impl FnOnce(&mut Self)) {
        let focused = self.has_focus();
        let before = self.active_pane_id();
        change(self);
        if focused && self.active_pane_id() != before {
            self.request_focus();
        }
    }

    /// Take over the session's windows and panes, as tmux listed them.
    pub fn sync(
        &mut self,
        gateway: &SessionTab,
        windows: Vec<TmuxWindowSnapshot>,
        settings: &Settings,
    ) {
        self.keeping_focus(|view| {
            let listed = |id: &TmuxPaneId| {
                windows
                    .iter()
                    .any(|w| w.panes.iter().any(|p| p.pane_id == *id))
            };
            view.panes.retain(|id, pane| {
                let keep = listed(id);
                if !keep {
                    pane.close_locally();
                }
                keep
            });
            for window in &windows {
                let name = pane_name(gateway, &window.name);
                for snapshot in &window.panes {
                    match view.panes.get_mut(&snapshot.pane_id) {
                        Some(pane) => {
                            pane.name.clone_from(&name);
                            set_metadata(pane, &snapshot.title, &snapshot.cwd);
                            pane.resize_tmux_pane(snapshot.cols, snapshot.rows);
                        }
                        None => {
                            if let Some(mut pane) =
                                gateway.open_tmux_pane(name.clone(), snapshot, settings)
                            {
                                pane.view.zoom = view.zoom;
                                view.panes.insert(snapshot.pane_id, pane);
                            }
                        }
                    }
                }
            }
            let active = windows.iter().find(|w| w.active).map(|w| w.id);
            if active != view.active {
                view.active = active;
                view.reveal = true;
            }
            view.windows = windows
                .into_iter()
                .map(|w| {
                    let zoomed = is_zoomed(w.layout.as_ref(), w.visible_layout.as_ref());
                    TmuxWindow {
                        id: w.id,
                        active_pane: w.panes.iter().find(|p| p.active).map(|p| p.pane_id),
                        // A layout this version can't read: one pane is better
                        // than none.
                        layout: w.visible_layout.or(w.layout).or_else(|| {
                            let pane = w.panes.iter().find(|p| p.active)?;
                            Some(LayoutNode::Pane {
                                geom: LayoutGeometry {
                                    cols: pane.cols,
                                    rows: pane.rows,
                                    x: 0,
                                    y: 0,
                                },
                                pane_id: pane.pane_id,
                            })
                        }),
                        zoomed,
                        name: w.name,
                    }
                })
                .collect();
        });
    }

    /// Follow a change in the session.
    pub fn notify(&mut self, gateway: &SessionTab, notification: TmuxNotification) {
        match notification {
            TmuxNotification::PaneExited { pane } => {
                self.keeping_focus(|view| {
                    if let Some(mut pane) = view.panes.remove(&pane) {
                        pane.close_locally();
                    }
                });
            }
            TmuxNotification::WindowRenamed { window, name } => {
                let full_name = pane_name(gateway, &name);
                let Some(window) = self.window_mut(window) else {
                    return;
                };
                window.name = name;
                for (id, _) in window.panes() {
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.name.clone_from(&full_name);
                    }
                }
            }
            TmuxNotification::WindowPaneChanged { window, pane } => {
                self.keeping_focus(|view| {
                    if let Some(window) = view.window_mut(window) {
                        window.active_pane = Some(pane);
                    }
                });
            }
            TmuxNotification::SessionWindowChanged { window, .. } => {
                // A window that isn't known yet comes with the next listing.
                if self.windows.iter().any(|w| w.id == window) {
                    self.keeping_focus(|view| {
                        view.active = Some(window);
                        view.reveal = true;
                    });
                }
            }
            TmuxNotification::LayoutChange {
                window,
                layout,
                visible_layout,
                ..
            } => {
                self.dragged_to = None;
                self.keeping_focus(|view| {
                    // The panes' sizes change now, before the output that
                    // follows, which is meant for the new ones.
                    let hidden = layout.panes();
                    let zoomed = is_zoomed(Some(&layout), visible_layout.as_ref());
                    let shown = visible_layout.unwrap_or(layout);
                    for (id, geom) in hidden.into_iter().chain(shown.panes()) {
                        if let Some(pane) = view.panes.get_mut(&id) {
                            pane.resize_tmux_pane(geom.cols, geom.rows);
                        }
                    }
                    if let Some(window) = view.window_mut(window) {
                        window.layout = Some(shown);
                        window.zoomed = zoomed;
                    }
                });
            }
            TmuxNotification::Pause { pane } => self.set_paused(pane, true),
            TmuxNotification::Continue { pane } => self.set_paused(pane, false),
            // A window is only gone once it's missing from the next listing:
            // tmux also sends `%window-close` when another session that
            // shares it lets go of it.
            _ => {}
        }
    }

    fn set_paused(&mut self, pane: TmuxPaneId, now: bool) {
        if let Some(pane) = self.panes.get_mut(&pane)
            && let TmuxRole::Pane { paused, .. } = &mut pane.tmux_role
        {
            *paused = now;
        }
    }

    pub fn metadata(&mut self, pane: TmuxPaneId, title: &str, cwd: &str) {
        if let Some(pane) = self.panes.get_mut(&pane) {
            set_metadata(pane, title, cwd);
        }
    }

    /// The current folder in the active pane.
    fn cwd(&self) -> Option<String> {
        match &self.active_pane()?.tmux_role {
            TmuxRole::Pane { cwd, .. } if !cwd.is_empty() => Some(cwd.clone()),
            _ => None,
        }
    }

    pub fn new_window(&self) {
        self.act(TmuxClientAction::NewWindow { cwd: self.cwd() });
    }

    /// Split the active pane.
    pub fn split(&self, right: bool) {
        let Some(pane) = self.active_pane_id() else {
            return;
        };
        let cwd = self.cwd();
        self.act(if right {
            TmuxClientAction::SplitHorizontal { pane, cwd }
        } else {
            TmuxClientAction::SplitVertical { pane, cwd }
        });
    }

    pub fn detach(&self) {
        self.sender
            .send(SessionCommand::ExitTmuxControlMode { force: false });
    }

    /// Send input typed in one pane to all panes of the window, or stop.
    /// Returns the window's name.
    pub fn toggle_sync_panes(&self) -> Option<String> {
        let window = self.window()?;
        self.act(TmuxClientAction::ToggleSyncPanes { window: window.id });
        Some(window.name.clone())
    }

    pub fn close(&self, target: TmuxTarget) {
        self.act(match target {
            TmuxTarget::Window(window) => TmuxClientAction::KillWindow { window },
            TmuxTarget::Pane(pane) => TmuxClientAction::KillPane { pane },
        });
    }

    fn select(&mut self, window: TmuxWindowId) {
        if self.window().is_some_and(|w| w.id == window) {
            self.request_focus();
            return;
        }
        self.active = Some(window);
        self.request_focus();
        self.act(TmuxClientAction::SelectWindow { window });
    }

    /// Draw the session. Returns what the user asked to close.
    pub fn ui(&mut self, ui: &mut Ui, gateway: &mut SessionTab) -> Option<TmuxTarget> {
        if let TmuxRole::Gateway { cwd, .. } = &mut gateway.tmux_role {
            *cwd = self.cwd().unwrap_or_default();
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let close = self.window_bar(ui, gateway);
        gateway.tmux_tools_ui(ui);
        gateway.tunnels_ui(ui);
        let shown: Vec<_> = self.window().map(TmuxWindow::panes).unwrap_or_default();
        for (id, _) in &shown {
            if let Some(pane) = self.panes.get_mut(id) {
                pane.bars_ui(ui);
            }
        }
        gateway.files_ui(ui);
        self.panes_ui(ui, &shown);
        close
    }

    /// The row with the session's windows.
    fn window_bar(&mut self, ui: &mut Ui, gateway: &mut SessionTab) -> Option<TmuxTarget> {
        let c = theme::colors(ui.visuals());
        let mut close = None;
        let row = egui::Frame::NONE
            .fill(c.well)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                let size = vec2(ui.available_width(), BAR_HEIGHT);
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(size, layout, |ui| {
                    ui.set_min_size(size);
                    ui.spacing_mut().interact_size.y = BAR_HEIGHT;
                    ui.spacing_mut().button_padding = vec2(10.0, 2.0);
                    self.more_menu(ui, gateway);
                    if ui
                        .button("Detach")
                        .on_hover_text("Leave tmux. Everything in it keeps running on the server.")
                        .clicked()
                    {
                        self.detach();
                    }
                    ui.add_space(8.0);
                    let layout = egui::Layout::left_to_right(egui::Align::Center);
                    ui.with_layout(layout, |ui| {
                        egui::ScrollArea::horizontal()
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let ids: Vec<_> = self.windows.iter().map(|w| w.id).collect();
                                for id in ids {
                                    close = close.or(self.window_button(ui, id));
                                }
                                if widgets::icon_button(ui, icons::ADD, "New tmux window").clicked()
                                {
                                    self.new_window();
                                }
                            });
                    });
                });
            });
        let rect = row.response.rect;
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1.0, c.border),
        );
        self.reveal = false;
        close
    }

    fn more_menu(&mut self, ui: &mut Ui, gateway: &mut SessionTab) {
        let label = (icons::text(icons::CARET_DOWN, 12.0), "More");
        let menu = ui.menu_button(label, |ui| {
            let TmuxRole::Gateway {
                session_name,
                show_log,
                show_command,
                ..
            } = &mut gateway.tmux_role
            else {
                return;
            };
            ui.weak(format!("tmux session: {session_name}"));
            ui.separator();
            if ui.button("Run a tmux command…").clicked() {
                *show_command = true;
                let id = ui.ctx().memory(|m| m.focused());
                if let Some(id) = id {
                    ui.ctx().memory_mut(|m| m.surrender_focus(id));
                }
                ui.close();
            }
            if widgets::checkbox(ui, show_log, "Show the protocol log").clicked() {
                ui.close();
            }
            ui.separator();
            if ui
                .button("Force exit")
                .on_hover_text("For when tmux no longer answers and Detach does nothing")
                .clicked()
            {
                self.sender
                    .send(SessionCommand::ExitTmuxControlMode { force: true });
                ui.close();
            }
        });
        menu.response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, "More tmux actions")
        });
    }

    /// One window in the row. Returns what the user asked to close.
    fn window_button(&mut self, ui: &mut Ui, id: TmuxWindowId) -> Option<TmuxTarget> {
        if self.rename.as_ref().is_some_and(|r| r.window == id) {
            self.rename_field(ui);
            return None;
        }
        const MARGIN: f32 = 10.0;
        const BADGE: f32 = 18.0;
        const CLOSE: f32 = 20.0;
        let c = theme::colors(ui.visuals());
        let current = self.window().is_some_and(|w| w.id == id);
        let window = self.windows.iter().find(|w| w.id == id)?;
        let mut badges: Vec<(char, &str)> = Vec::new();
        for pane in window.panes().iter().filter_map(|(p, _)| self.panes.get(p)) {
            for badge in pane.badges() {
                if !badges.contains(&badge) {
                    badges.push(badge);
                }
            }
        }
        let name = if window.name.is_empty() {
            window.id.to_string()
        } else {
            window.name.clone()
        };
        let label = format!("Window {name}");
        let color = if current { c.strong } else { c.muted };
        let mut job = egui::text::LayoutJob::simple_singleline(
            name.clone(),
            egui::FontId::proportional(13.5),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(180.0);
        let galley = ui.painter().layout_job(job);
        let width = MARGIN + galley.size().x + badges.len() as f32 * BADGE + 4.0 + CLOSE + 4.0;
        let (rect, response) = ui.allocate_exact_size(vec2(width, BAR_HEIGHT), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), current, &label)
        });
        if current && self.reveal {
            response.scroll_to_me(None);
        }
        let painter = ui.painter();
        if current {
            painter.rect_filled(rect, theme::RADIUS, c.control);
        } else if response.hovered() || response.has_focus() {
            painter.rect_filled(rect, theme::RADIUS, c.hover);
        }
        let middle = rect.center().y;
        let mut x = rect.left() + MARGIN;
        let text_width = galley.size().x;
        painter.galley(pos2(x, middle - galley.size().y / 2.0), galley, color);
        x += text_width + 6.0;
        for (icon, _) in &badges {
            painter.text(
                pos2(x, middle),
                egui::Align2::LEFT_CENTER,
                icon,
                icons::font(14.0),
                c.warning,
            );
            x += BADGE;
        }
        let close_rect = Rect::from_center_size(
            pos2(rect.right() - 4.0 - CLOSE / 2.0, middle),
            Vec2::splat(18.0),
        );
        let close = ui.interact(close_rect, response.id.with("close"), Sense::click());
        close.widget_info(|| {
            let label = format!("Close window {name}");
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label)
        });
        if current || response.hovered() || close.hovered() || close.has_focus() {
            if close.hovered() || close.has_focus() {
                ui.painter().rect_filled(close_rect, 4.0, c.pressed);
            }
            ui.painter().text(
                close_rect.center(),
                egui::Align2::CENTER_CENTER,
                icons::CLOSE,
                icons::font(12.0),
                if close.hovered() { c.strong } else { c.muted },
            );
        }

        if close.clicked() || response.middle_clicked() {
            return Some(TmuxTarget::Window(id));
        }
        if response.double_clicked() {
            self.start_rename(id, &name);
        } else if response.clicked() {
            self.select(id);
        }
        let mut target = None;
        response.context_menu(|ui| target = self.window_menu(ui, id, &name));
        target
    }

    fn window_menu(&mut self, ui: &mut Ui, id: TmuxWindowId, name: &str) -> Option<TmuxTarget> {
        let window = self.windows.iter().find(|w| w.id == id)?;
        let pane = window.current_pane()?;
        let split = window.zoomed || window.panes().len() > 1;
        let zoom = if window.zoomed {
            "Show all panes"
        } else {
            "Zoom the active pane"
        };
        let cwd = match self.panes.get(&pane).map(|p| &p.tmux_role) {
            Some(TmuxRole::Pane { cwd, .. }) if !cwd.is_empty() => Some(cwd.clone()),
            _ => None,
        };
        let mut target = None;
        if ui.button("Rename…").clicked() {
            self.start_rename(id, name);
            ui.close();
        }
        ui.separator();
        if ui.button("Split right").clicked() {
            self.act(TmuxClientAction::SplitHorizontal {
                pane,
                cwd: cwd.clone(),
            });
            ui.close();
        }
        if ui.button("Split down").clicked() {
            self.act(TmuxClientAction::SplitVertical { pane, cwd });
            ui.close();
        }
        if split {
            if ui.button(zoom).clicked() {
                self.act(TmuxClientAction::ZoomPane { pane });
                ui.close();
            }
            if ui.button("Close the active pane").clicked() {
                target = Some(TmuxTarget::Pane(pane));
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Close window").clicked() {
            target = Some(TmuxTarget::Window(id));
            ui.close();
        }
        target
    }

    fn start_rename(&mut self, window: TmuxWindowId, name: &str) {
        self.rename = Some(Rename {
            window,
            name: name.to_owned(),
            focus: true,
        });
    }

    fn rename_field(&mut self, ui: &mut Ui) {
        let Some(rename) = &mut self.rename else {
            return;
        };
        let edit = ui.add(egui::TextEdit::singleline(&mut rename.name).desired_width(140.0));
        edit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Window name"));
        if std::mem::take(&mut rename.focus) {
            edit.request_focus();
        } else if !edit.has_focus() {
            let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
            let window = rename.window;
            let name = rename.name.trim().to_owned();
            self.rename = None;
            if !cancelled && !name.is_empty() {
                self.act(TmuxClientAction::RenameWindow { window, name });
            }
            self.request_focus();
        }
    }

    /// The panes of the current window.
    fn panes_ui(&mut self, ui: &mut Ui, shown: &[(TmuxPaneId, LayoutGeometry)]) {
        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, Sense::hover());
        // Zooming one pane (with the mouse wheel, say) zooms them all.
        if let Some(pane) = self.panes.values().find(|p| p.view.zoom != self.zoom) {
            self.zoom = pane.view.zoom;
        }
        for pane in self.panes.values_mut() {
            pane.view.zoom = self.zoom;
        }
        let Some(cell) = self.active_pane().map(|p| p.view.cell_size(ui.ctx())) else {
            return;
        };
        let origin = area.min + Vec2::splat(PADDING);
        let grid = area.size() - Vec2::splat(2.0 * PADDING) - vec2(SCROLLBAR_WIDTH, 0.0);
        let size = (
            ((grid.x / cell.x).floor() as u16).max(20),
            ((grid.y / cell.y).floor() as u16).max(5),
        );
        // Not at every step while the edge of the file panel is dragged.
        if self.client_size != Some(size) && !ui.input(|i| i.pointer.primary_down()) {
            self.client_size = Some(size);
            self.sender.send(SessionCommand::TmuxResizeClient {
                cols: size.0,
                rows: size.1,
            });
        }

        let Some(layout) = self.window().and_then(|w| w.layout.clone()) else {
            return;
        };
        let active = self.active_pane_id();
        let width = layout.geometry().cols;
        let mut clicked = None;
        for (id, geom) in shown {
            let Some(pane) = self.panes.get_mut(id) else {
                continue;
            };
            let min = origin + vec2(f32::from(geom.x), f32::from(geom.y)) * cell;
            // Between panes there's one cell, with a line in the middle.
            let scrollbar = if geom.x.saturating_add(geom.cols) >= width {
                PADDING + SCROLLBAR_WIDTH
            } else {
                cell.x / 2.0
            };
            let had_focus = pane.view.has_focus;
            let builder = UiBuilder::new().max_rect(area).id_salt(("pane", id.0));
            ui.scope_builder(builder, |ui| {
                ui.set_clip_rect(area.intersect(ui.clip_rect()));
                pane.tmux_pane_ui(ui, min, scrollbar, Some(*id) == active);
            });
            if pane.view.has_focus && !had_focus && Some(*id) != active {
                clicked = Some(*id);
            }
        }
        for (id, pane) in &mut self.panes {
            if !shown.iter().any(|(s, _)| s == id) {
                pane.view.has_focus = false;
            }
        }
        if let Some(pane) = clicked {
            if let Some(window) = self.window().map(|w| w.id)
                && let Some(window) = self.window_mut(window)
            {
                window.active_pane = Some(pane);
            }
            self.act(TmuxClientAction::SelectPane { pane });
        }
        self.lines(ui, &layout, area, origin, cell, layout.geometry());
    }

    /// The lines between the panes, which can be dragged.
    fn lines(
        &mut self,
        ui: &mut Ui,
        node: &LayoutNode,
        area: Rect,
        origin: Pos2,
        cell: Vec2,
        window: LayoutGeometry,
    ) {
        let (children, vertical_lines) = match node {
            LayoutNode::Pane { .. } => return,
            LayoutNode::HorizontalSplit { children, .. } => (children, true),
            LayoutNode::VerticalSplit { children, .. } => (children, false),
        };
        for child in children {
            self.lines(ui, child, area, origin, cell, window);
        }
        let c = theme::colors(ui.visuals());
        let geom = node.geometry();
        // From the middle of the lines around this split, or the area's edge.
        let range = if vertical_lines {
            egui::Rangef::new(
                if geom.y == 0 {
                    area.top()
                } else {
                    origin.y + (f32::from(geom.y) - 0.5) * cell.y
                },
                if geom.y + geom.rows >= window.rows {
                    area.bottom()
                } else {
                    origin.y + (f32::from(geom.y + geom.rows) + 0.5) * cell.y
                },
            )
        } else {
            egui::Rangef::new(
                if geom.x == 0 {
                    area.left()
                } else {
                    origin.x + (f32::from(geom.x) - 0.5) * cell.x
                },
                if geom.x + geom.cols >= window.cols {
                    area.right()
                } else {
                    origin.x + (f32::from(geom.x + geom.cols) + 0.5) * cell.x
                },
            )
        };
        for (index, pair) in children.windows(2).enumerate() {
            let (before, after) = (pair[0].geometry(), pair[1].geometry());
            let (start, len, next) = if vertical_lines {
                (before.x, before.cols, after.cols)
            } else {
                (before.y, before.rows, after.rows)
            };
            let (origin, cell) = if vertical_lines {
                (origin.x, cell.x)
            } else {
                (origin.y, cell.y)
            };
            let at = (origin + (f32::from(start + len) + 0.5) * cell).round() - 0.5;
            let grab = egui::Rangef::new(at - 3.0, at + 3.0);
            let (rect, icon) = if vertical_lines {
                (
                    Rect::from_x_y_ranges(grab, range),
                    egui::CursorIcon::ResizeHorizontal,
                )
            } else {
                (
                    Rect::from_x_y_ranges(range, grab),
                    egui::CursorIcon::ResizeVertical,
                )
            };
            let mut color = c.border;
            if let Some(resize) = Resize::of(children, index) {
                let id = ui
                    .scope_id()
                    .with(("line", resize.pane().0, vertical_lines));
                let line = ui.interact(rect, id, Sense::drag()).on_hover_cursor(icon);
                if line.hovered() || line.dragged() {
                    color = c.muted;
                }
                if let Some(pos) = line.interact_pointer_pos().filter(|_| line.dragged()) {
                    let pos = if vertical_lines { pos.x } else { pos.y };
                    let cells = ((pos - origin) / cell - 0.5).round() - f32::from(start);
                    let wanted = cells.clamp(1.0, f32::from((len + next).max(2) - 1)) as u16;
                    if wanted != self.dragged_to.unwrap_or(len) {
                        self.dragged_to = Some(wanted);
                        self.act(resize.action(wanted, len + next, vertical_lines));
                    }
                } else if line.drag_stopped() {
                    self.dragged_to = None;
                }
            }
            let stroke = Stroke::new(1.0, color);
            if vertical_lines {
                ui.painter().vline(at, range, stroke);
            } else {
                ui.painter().hline(range, at, stroke);
            }
        }
    }
}

const BAR_HEIGHT: f32 = 26.0;

/// How to move the line between two parts of a split: by the size of a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resize {
    Before(TmuxPaneId),
    After(TmuxPaneId),
}

impl Resize {
    /// For the line after `children[index]`.
    ///
    /// tmux resizes the part of the nearest split in that direction a pane is
    /// in, so the pane must be directly in one of the two parts. It moves the
    /// line after that part, or before it if it's the last one.
    fn of(children: &[LayoutNode], index: usize) -> Option<Self> {
        let direct = |node: &LayoutNode| match node {
            LayoutNode::Pane { pane_id, .. } => Some(*pane_id),
            LayoutNode::HorizontalSplit { children, .. }
            | LayoutNode::VerticalSplit { children, .. } => children.iter().find_map(|c| match c {
                LayoutNode::Pane { pane_id, .. } => Some(*pane_id),
                _ => None,
            }),
        };
        let after = children.get(index + 1)?;
        direct(&children[index]).map(Self::Before).or_else(|| {
            let last = index + 2 == children.len();
            direct(after).filter(|_| last).map(Self::After)
        })
    }

    fn pane(self) -> TmuxPaneId {
        match self {
            Self::Before(pane) | Self::After(pane) => pane,
        }
    }

    /// Give the first part `size` of the `both` cells.
    fn action(self, size: u16, both: u16, width: bool) -> TmuxClientAction {
        let size = match self {
            Self::Before(_) => size,
            Self::After(_) => both - size,
        };
        TmuxClientAction::ResizePane {
            pane: self.pane(),
            cols: width.then_some(size),
            rows: (!width).then_some(size),
        }
    }
}

fn is_zoomed(layout: Option<&LayoutNode>, visible: Option<&LayoutNode>) -> bool {
    matches!(
        (layout, visible),
        (Some(all), Some(shown)) if all.panes().len() > shown.panes().len()
    )
}

/// What a pane is called in the window title and in names of log files.
fn pane_name(gateway: &SessionTab, window: &str) -> String {
    format!("{} {window}", gateway.name)
}

fn set_metadata(pane: &mut SessionTab, title: &str, new_cwd: &str) {
    if !title.is_empty() {
        pane.remote_title = Some(title.to_owned());
    }
    if let TmuxRole::Pane { cwd, .. } = &mut pane.tmux_role
        && !new_cwd.is_empty()
    {
        *cwd = new_cwd.to_owned();
    }
}

#[cfg(test)]
mod tests {
    use rooste_tmux::parse_layout;

    use super::*;

    fn resize(layout: &str, index: usize) -> Option<Resize> {
        match parse_layout(layout).unwrap() {
            LayoutNode::HorizontalSplit { children, .. }
            | LayoutNode::VerticalSplit { children, .. } => Resize::of(&children, index),
            LayoutNode::Pane { .. } => panic!("not a split"),
        }
    }

    #[test]
    fn lines_are_moved_by_a_pane_next_to_them() {
        // Two panes side by side.
        let layout = "0000,81x24,0,0{40x24,0,0,1,40x24,41,0,2}";
        assert_eq!(resize(layout, 0), Some(Resize::Before(TmuxPaneId(1))));
        // The left part is split again, down and then right: its pane that
        // spans the whole width is the one to resize.
        let layout = "0000,81x24,0,0{40x24,0,0[40x12,0,0{20x12,0,0,1,19x12,21,0,2},40x11,0,13,3],\
                      40x24,41,0,4}";
        assert_eq!(resize(layout, 0), Some(Resize::Before(TmuxPaneId(3))));
        // Without one there, the last part on the right.
        let layout = "0000,81x24,0,0{40x24,0,0[40x12,0,0{20x12,0,0,1,19x12,21,0,2},\
                      40x11,0,13{20x11,0,13,3,19x11,21,13,5}],40x24,41,0,4}";
        assert_eq!(resize(layout, 0), Some(Resize::After(TmuxPaneId(4))));
        assert_eq!(
            Resize::After(TmuxPaneId(4)).action(30, 80, true),
            TmuxClientAction::ResizePane {
                pane: TmuxPaneId(4),
                cols: Some(50),
                rows: None
            }
        );
    }
}
