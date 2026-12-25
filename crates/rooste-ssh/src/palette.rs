//! The command palette (Ctrl+Shift+P): every action and saved session,
//! filtered by typing.

use egui::{Id, Modal};
use rooste_core::Profile;

use crate::dialogs::Decision;
use crate::icons;
use crate::widgets::Row;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Connect(String),
    NewSession,
    QuickConnect,
    ImportPutty,
    ImportSshConfig,
    Settings,
    DuplicateTab,
    ToggleFiles,
    SplitRight,
    SplitDown,
    ToggleBroadcast,
    ToggleSessionManager,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    Find,
    ToggleLog,
    ToggleRecording,
    CloseTab,
    RunScript(String),
    OpenScriptsFolder,
    TmuxNewWindow,
    TmuxDetach,
    TmuxToggleSyncPanes,
}

/// Available commands with their labels.
pub fn commands(profiles: &[Profile], has_tab: bool, scripts: &[String]) -> Vec<(String, Command)> {
    commands_with_tmux(profiles, has_tab, false, scripts)
}

/// Available commands, including `tmux -CC` actions when a tmux session is active.
pub fn commands_with_tmux(
    profiles: &[Profile],
    has_tab: bool,
    has_tmux: bool,
    scripts: &[String],
) -> Vec<(String, Command)> {
    let mut list: Vec<(String, Command)> = profiles
        .iter()
        .map(|p| {
            (
                format!("Connect: {}", p.display_name()),
                Command::Connect(p.id.clone()),
            )
        })
        .collect();
    list.sort_by_key(|(label, _)| label.to_lowercase());
    list.extend([
        ("New session…".to_owned(), Command::NewSession),
        ("Quick connect…".to_owned(), Command::QuickConnect),
        ("Import from PuTTY".to_owned(), Command::ImportPutty),
        (
            "Import from ~/.ssh/config".to_owned(),
            Command::ImportSshConfig,
        ),
        ("Settings…".to_owned(), Command::Settings),
        (
            "Toggle session manager".to_owned(),
            Command::ToggleSessionManager,
        ),
    ]);
    if has_tab {
        list.extend([
            ("Find in terminal…".to_owned(), Command::Find),
            ("Files (SFTP)".to_owned(), Command::ToggleFiles),
            ("Start or stop logging".to_owned(), Command::ToggleLog),
            (
                "Start or stop recording".to_owned(),
                Command::ToggleRecording,
            ),
            ("Duplicate tab".to_owned(), Command::DuplicateTab),
            ("Split right".to_owned(), Command::SplitRight),
            ("Split down".to_owned(), Command::SplitDown),
            ("Zoom in".to_owned(), Command::ZoomIn),
            ("Zoom out".to_owned(), Command::ZoomOut),
            ("Reset zoom".to_owned(), Command::ResetZoom),
            (
                "Toggle broadcast input".to_owned(),
                Command::ToggleBroadcast,
            ),
            ("Close tab".to_owned(), Command::CloseTab),
        ]);
    }
    if has_tmux {
        list.extend([
            ("tmux: New window".to_owned(), Command::TmuxNewWindow),
            (
                "tmux: Toggle synchronize panes".to_owned(),
                Command::TmuxToggleSyncPanes,
            ),
            (
                "tmux: Detach session (keep running remotely)".to_owned(),
                Command::TmuxDetach,
            ),
        ]);
    }
    if has_tab {
        list.extend(scripts.iter().map(|name| {
            (
                format!("Run script: {name}"),
                Command::RunScript(name.clone()),
            )
        }));
    }
    list.push(("Open scripts folder".to_owned(), Command::OpenScriptsFolder));
    list
}

/// Commands whose label contains every word of `query`, in order.
pub fn filter<'a>(commands: &'a [(String, Command)], query: &str) -> Vec<&'a (String, Command)> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    commands
        .iter()
        .filter(|(label, _)| {
            let label = label.to_lowercase();
            words.iter().all(|w| label.contains(w))
        })
        .collect()
}

pub fn show(
    ctx: &egui::Context,
    query: &mut String,
    commands: &[(String, Command)],
) -> Decision<Command> {
    let mut decision = Decision::Pending;
    let selected_id = Id::unique("command-palette-selected");
    // Near the top, so the list grows and shrinks downwards only.
    let area = Modal::default_area(Id::unique("command-palette"))
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 80.0));
    let response = Modal::new(Id::unique("command-palette"))
        .area(area)
        .frame(crate::theme::dialog_frame(ctx).inner_margin(10))
        .show(ctx, |ui| {
            ui.set_width(520.0);
            // Before the text field, which would use the arrow keys itself.
            let (up, down) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                )
            });
            let c = crate::theme::colors(ui.visuals());
            let edit = ui.add(
                egui::TextEdit::singleline(query)
                    .margin(egui::Margin::symmetric(8, 8))
                    .prefix(icons::text(icons::SEARCH, 16.0).color(c.muted))
                    .hint_text("Type a command or session name")
                    .desired_width(f32::INFINITY),
            );
            edit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Command"));
            edit.request_focus();
            let matches = filter(commands, query);
            let last = matches.len().saturating_sub(1);
            let mut selected: usize = ui.data(|d| d.get_temp(selected_id)).unwrap_or(0);
            if edit.changed() {
                selected = 0;
            }
            if down {
                selected = if selected >= last { 0 } else { selected + 1 };
            }
            if up {
                selected = selected.checked_sub(1).unwrap_or(last);
            }
            selected = selected.min(last);
            ui.data_mut(|d| d.insert_temp(selected_id, selected));
            if ui.input(|i| i.key_pressed(egui::Key::Enter))
                && let Some((_, command)) = matches.get(selected)
            {
                decision = Decision::Accept(command.clone());
            }
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(380.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    if matches.is_empty() {
                        ui.weak("No matching commands");
                    }
                    for (index, (label, command)) in matches.into_iter().enumerate() {
                        let row = Row {
                            selected: index == selected,
                            detail: shortcut(command).to_owned(),
                            ..Row::new(icon(command), c.muted, label)
                        };
                        let response = row.show(ui);
                        if index == selected && (up || down) {
                            response.scroll_to_me(None);
                        }
                        if response.clicked() {
                            decision = Decision::Accept(command.clone());
                        }
                    }
                });
        });
    if decision == Decision::Pending
        && (response.should_close() || ctx.input(|i| i.key_pressed(egui::Key::Escape)))
    {
        decision = Decision::Cancel;
    }
    if decision != Decision::Pending {
        ctx.data_mut(|d| d.remove::<usize>(selected_id));
    }
    decision
}

fn icon(command: &Command) -> char {
    match command {
        Command::QuickConnect => icons::CONNECT,
        Command::NewSession => icons::ADD,
        Command::ImportPutty | Command::ImportSshConfig => icons::IMPORT,
        Command::Settings => icons::SETTINGS,
        Command::ToggleFiles => icons::FOLDER,
        Command::SplitRight => icons::SPLIT_RIGHT,
        Command::SplitDown => icons::SPLIT_DOWN,
        Command::ToggleBroadcast | Command::TmuxToggleSyncPanes => icons::BROADCAST,
        Command::ToggleSessionManager => icons::SIDEBAR,
        Command::Find => icons::SEARCH,
        Command::ToggleLog => icons::LOGGING,
        Command::ToggleRecording => icons::RECORDING,
        Command::CloseTab | Command::TmuxDetach => icons::CLOSE,
        Command::OpenScriptsFolder => icons::FOLDER_OPEN,
        Command::Connect(_)
        | Command::DuplicateTab
        | Command::ZoomIn
        | Command::ZoomOut
        | Command::ResetZoom
        | Command::RunScript(_)
        | Command::TmuxNewWindow => icons::TERMINAL,
    }
}

/// The command's keyboard shortcut, if it has one.
fn shortcut(command: &Command) -> &'static str {
    match command {
        Command::Find => "Ctrl+Shift+F",
        Command::ZoomIn => "Ctrl +",
        Command::ZoomOut => "Ctrl −",
        Command::ResetZoom => "Ctrl 0",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_filtering() {
        let profiles = vec![Profile {
            name: "Web server".into(),
            host: "h".into(),
            ..Profile::default()
        }];
        let without_tab = commands(&profiles, false, &[]);
        assert!(without_tab.iter().all(|(_, c)| *c != Command::SplitRight));
        let all = commands(&profiles, true, &["backup.rhai".to_owned()]);
        let hits = filter(&all, "conn web");
        assert_eq!(hits.len(), 1);
        assert!(matches!(hits[0].1, Command::Connect(_)));
        assert_eq!(filter(&all, "split").len(), 2);
        assert!(
            matches!(&filter(&all, "backup")[0].1, Command::RunScript(n) if n == "backup.rhai")
        );
        assert!(
            without_tab
                .iter()
                .all(|(_, c)| !matches!(c, Command::RunScript(_)))
        );
        assert_eq!(filter(&all, "").len(), all.len());
        assert!(filter(&all, "zzz").is_empty());
    }
}
