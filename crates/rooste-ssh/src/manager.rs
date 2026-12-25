//! The session manager: saved profiles in a searchable folder tree.

use std::collections::{BTreeMap, HashSet};

use egui::collapsing_header::CollapsingState;
use egui::{RichText, Ui};
use rooste_core::{Profile, Protocol};

use crate::icons;
use crate::theme::colors;
use crate::widgets::{self, Row};

/// What the user asked for in the session manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagerAction {
    New,
    /// A new session in this folder (`Work/Prod`).
    NewInFolder(String),
    QuickConnect,
    /// Import from PuTTY (true) or from `~/.ssh/config` (false).
    Import {
        putty: bool,
    },
    Connect(String),
    Edit(String),
    Duplicate(String),
    Delete(String),
}

#[derive(Debug, Default)]
pub struct ManagerState {
    pub search: String,
    pub selected: Option<String>,
}

#[derive(Default)]
struct Folder<'a> {
    folders: BTreeMap<String, Folder<'a>>,
    profiles: Vec<&'a Profile>,
}

impl<'a> Folder<'a> {
    fn build(profiles: &'a [Profile]) -> Self {
        let mut root = Folder::default();
        for profile in profiles {
            let mut node = &mut root;
            for part in profile.folder.split('/').filter(|s| !s.is_empty()) {
                node = node.folders.entry(part.to_owned()).or_default();
            }
            node.profiles.push(profile);
        }
        root.sort();
        root
    }

    fn sort(&mut self) {
        self.profiles
            .sort_by_key(|p| p.display_name().to_lowercase());
        for folder in self.folders.values_mut() {
            folder.sort();
        }
    }
}

/// Draw the session manager. `connected` has the ids of the profiles with a
/// live connection.
pub fn show(
    ui: &mut Ui,
    state: &mut ManagerState,
    profiles: &[Profile],
    connected: &HashSet<String>,
) -> Option<ManagerAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        widgets::section(ui, "Sessions");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::icon_button_enabled(ui, true, icons::ADD, "Add session", "New session")
                .clicked()
            {
                action = Some(ManagerAction::New);
            }
        });
    });
    let muted = colors(ui.visuals()).muted;
    let search = ui.add(
        egui::TextEdit::singleline(&mut state.search)
            .margin(crate::theme::FIELD_MARGIN)
            .prefix(icons::text(icons::SEARCH, 15.0).color(muted))
            .hint_text("Search")
            .desired_width(f32::INFINITY),
    );
    search.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Search"));
    ui.add_space(4.0);

    if profiles.is_empty() {
        ui.add_space(8.0);
        ui.label("No saved sessions yet");
        ui.label(RichText::new("Save a server to connect with a double-click.").weak());
        ui.add_space(6.0);
        if widgets::button_with_icon(ui, icons::ADD, "Create a session").clicked() {
            action = Some(ManagerAction::New);
        }
        if widgets::button_with_icon(ui, icons::IMPORT, "Import SSH config")
            .on_hover_text("Add the hosts in ~/.ssh/config")
            .clicked()
        {
            action = Some(ManagerAction::Import { putty: false });
        }
        if widgets::button_with_icon(ui, icons::IMPORT, "Import PuTTY sessions").clicked() {
            action = Some(ManagerAction::Import { putty: true });
        }
        background_menu(ui, &mut action);
        return action;
    }

    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            if state.search.trim().is_empty() {
                let root = Folder::build(profiles);
                folder_ui(ui, &root, "", 0, state, connected, &mut action);
            } else {
                let mut matches: Vec<&Profile> = profiles
                    .iter()
                    .filter(|p| p.matches(&state.search))
                    .collect();
                matches.sort_by_key(|p| p.display_name().to_lowercase());
                if matches.is_empty() {
                    ui.label(RichText::new("No matching sessions").weak());
                }
                for profile in matches {
                    let live = connected.contains(&profile.id);
                    profile_ui(ui, profile, 0, true, live, state, &mut action);
                }
            }
            background_menu(ui, &mut action);
        });
    action
}

/// Right-clicking the empty part of the panel.
fn background_menu(ui: &mut Ui, action: &mut Option<ManagerAction>) {
    let size = ui.available_size().max(egui::vec2(0.0, 40.0));
    let response = ui.allocate_response(size, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::List, true, "Session list"));
    response.context_menu(|ui| {
        let mut item = |ui: &mut Ui, label: &str, chosen: ManagerAction| {
            if ui.button(label).clicked() {
                *action = Some(chosen);
                ui.close();
            }
        };
        item(ui, "New session…", ManagerAction::New);
        item(ui, "Quick connect…", ManagerAction::QuickConnect);
        ui.separator();
        item(
            ui,
            "Import from ~/.ssh/config",
            ManagerAction::Import { putty: false },
        );
        item(
            ui,
            "Import from PuTTY",
            ManagerAction::Import { putty: true },
        );
    });
}

fn folder_ui(
    ui: &mut Ui,
    folder: &Folder<'_>,
    path: &str,
    level: usize,
    state: &mut ManagerState,
    connected: &HashSet<String>,
    action: &mut Option<ManagerAction>,
) {
    for (name, child) in &folder.folders {
        let child_path = if path.is_empty() {
            name.clone()
        } else {
            format!("{path}/{name}")
        };
        let id = ui.make_persistent_id(("folder", &child_path));
        let mut open = CollapsingState::load_with_default_open(ui.ctx(), id, true);
        let is_open = open.is_open();
        let icon = if is_open {
            icons::FOLDER_OPEN
        } else {
            icons::FOLDER
        };
        let row = Row {
            level: Some(level),
            open: Some(is_open),
            strong: true,
            ..Row::new(icon, colors(ui.visuals()).muted, name)
        };
        let response = row.show(ui);
        if response.clicked() {
            open.toggle(ui);
        }
        response.context_menu(|ui| {
            if ui.button("New session in this folder…").clicked() {
                *action = Some(ManagerAction::NewInFolder(child_path.clone()));
                ui.close();
            }
        });
        open.show_body_unindented(ui, |ui| {
            folder_ui(ui, child, &child_path, level + 1, state, connected, action);
        });
    }
    for profile in &folder.profiles {
        let live = connected.contains(&profile.id);
        profile_ui(ui, profile, level, false, live, state, action);
    }
}

fn profile_ui(
    ui: &mut Ui,
    profile: &Profile,
    level: usize,
    show_folder: bool,
    live: bool,
    state: &mut ManagerState,
    action: &mut Option<ManagerAction>,
) {
    let selected = state.selected.as_deref() == Some(profile.id.as_str());
    let icon = match profile.protocol {
        Protocol::Ssh => icons::TERMINAL,
        Protocol::Serial => icons::SERIAL,
        Protocol::Telnet | Protocol::Raw => icons::NETWORK,
    };
    let row = Row {
        level: Some(level),
        selected,
        live,
        ..Row::new(icon, colors(ui.visuals()).muted, profile.display_name())
    };
    let mut address = match (profile.user.as_str(), profile.effective_port()) {
        ("", port) => format!("{}:{port}", profile.host),
        (user, port) => format!("{user}@{}:{port}", profile.host),
    };
    if profile.protocol == Protocol::Serial {
        address = profile.host.clone();
    }
    if show_folder && !profile.folder.is_empty() {
        address.push_str(&format!("\nin {}", profile.folder));
    }
    if live {
        address.push_str("\nConnected");
    }
    address.push_str("\nDouble-click to connect");
    let response = row.show(ui).on_hover_text(address);
    if response.clicked() {
        state.selected = Some(profile.id.clone());
    }
    if response.double_clicked() {
        *action = Some(ManagerAction::Connect(profile.id.clone()));
    }
    response.context_menu(|ui| {
        let id = profile.id.clone();
        if ui.button("Connect").clicked() {
            *action = Some(ManagerAction::Connect(id.clone()));
        }
        if ui.button("Edit…").clicked() {
            *action = Some(ManagerAction::Edit(id.clone()));
        }
        if ui.button("Duplicate").clicked() {
            *action = Some(ManagerAction::Duplicate(id.clone()));
        }
        if ui.button("Delete…").clicked() {
            *action = Some(ManagerAction::Delete(id));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_tree_is_nested_and_sorted() {
        let p = |name: &str, folder: &str| Profile {
            name: name.into(),
            folder: folder.into(),
            host: "h".into(),
            ..Profile::default()
        };
        let profiles = vec![
            p("b", "Work/Prod"),
            p("a", "Work/Prod"),
            p("z", ""),
            p("c", "Work"),
        ];
        let root = Folder::build(&profiles);
        assert_eq!(root.profiles.len(), 1);
        let work = &root.folders["Work"];
        assert_eq!(work.profiles[0].name, "c");
        let names: Vec<_> = work.folders["Prod"]
            .profiles
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(names, ["a", "b"]);
    }
}
