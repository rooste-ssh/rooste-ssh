//! Modal dialogs. Each returns what the user decided; the app applies it.

use std::path::PathBuf;

use egui::{Id, Modal, Ui};
use rooste_core::{
    FlowControl, Parity, Profile, Protocol, SerialSettings, Settings, Theme, Tunnel, TunnelKind,
};
use rooste_protocols::ssh::UnknownHostKey;

use crate::picker::{PickId, PickKind, Picker, path_row};
use crate::session::PromptKind;
use crate::widgets;

/// Outcome of a dialog for one frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision<T> {
    Pending,
    Cancel,
    Accept(T),
}

fn labeled(
    ui: &mut Ui,
    label: &str,
    add: impl FnOnce(&mut Ui) -> egui::Response,
) -> egui::Response {
    let label = form_label(ui, label);
    let response = add(ui).labelled_by(label.id);
    ui.end_row();
    response
}

/// A label in the first column of a form.
pub fn form_label(ui: &mut Ui, text: &str) -> egui::Response {
    let muted = crate::theme::colors(ui.visuals()).muted;
    ui.label(egui::RichText::new(text).color(muted))
}

/// A form row with the host and, at its end, the port.
pub fn host_and_port(
    ui: &mut Ui,
    host: &mut String,
    port: &mut String,
    default_port: &str,
) -> (egui::Response, egui::Response) {
    const PORT_WIDTH: f32 = 64.0;
    let label = form_label(ui, "Host");
    let size = egui::vec2(crate::theme::FIELD_WIDTH, ui.spacing().interact_size.y);
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let responses = ui
        .allocate_ui_with_layout(size, layout, |ui| {
            let port_label = ui.fonts_mut(|f| {
                let font = egui::FontId::proportional(14.0);
                f.layout_no_wrap("Port".into(), font, egui::Color32::PLACEHOLDER)
                    .size()
                    .x
            });
            let gaps = 2.0 * ui.spacing().item_spacing.x;
            let host = ui
                .add(
                    egui::TextEdit::singleline(host)
                        .margin(crate::theme::FIELD_MARGIN)
                        .desired_width(size.x - PORT_WIDTH - port_label - gaps),
                )
                .labelled_by(label.id);
            let label = form_label(ui, "Port");
            let port = ui
                .add(
                    egui::TextEdit::singleline(port)
                        .margin(crate::theme::FIELD_MARGIN)
                        .hint_text(default_port.to_owned())
                        .desired_width(PORT_WIDTH),
                )
                .labelled_by(label.id);
            (host, port)
        })
        .inner;
    ui.end_row();
    responses
}

fn text(ui: &mut Ui, label: &str, value: &mut String) -> egui::Response {
    labeled(ui, label, |ui| {
        ui.add(
            egui::TextEdit::singleline(value)
                .margin(crate::theme::FIELD_MARGIN)
                .desired_width(crate::theme::FIELD_WIDTH),
        )
    })
}

/// A dialog's bottom row, aligned right. `add` adds
/// the buttons from right to left.
pub fn footer(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    // As wide as the content above, so the dialog doesn't stretch.
    let width = ui.min_rect().width().max(240.0);
    ui.add_space(16.0);
    let size = egui::vec2(width, 32.0);
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.spacing_mut().interact_size.y = 32.0;
        ui.spacing_mut().button_padding.x = 16.0;
        add(ui);
    });
}

/// Checkboxes stacked in one grid cell, closer together than grid rows.
fn checkboxes(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.label("");
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        add(ui);
    });
    ui.end_row();
}

/// Cancel and the main action, which `accept_button` draws.
fn buttons_with(
    ui: &mut Ui,
    accept: &str,
    accept_button: fn(&mut Ui, &str) -> egui::Response,
) -> (bool, bool) {
    let mut result = (false, false);
    footer(ui, |ui| {
        result.1 = ui.button("Cancel").clicked();
        result.0 = accept_button(ui, accept).clicked();
    });
    result
}

fn buttons(ui: &mut Ui, accept: &str) -> (bool, bool) {
    buttons_with(ui, accept, crate::theme::primary_button)
}

/// Editing a profile, with string fields for parsing on save.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileEditor {
    pub profile: Profile,
    pub port: String,
    pub key_file: String,
    pub tags: String,
    pub proxy_jump: String,
    /// New password to store; empty keeps the stored one.
    pub password: String,
    pub is_new: bool,
    pub error: Option<String>,
    pub section: Section,
}

/// The parts of the session editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Connection,
    /// How to log in (SSH only).
    Login,
    /// Jump host, forwarding and tunnels (SSH only).
    Network,
    Extras,
}

impl ProfileEditor {
    pub fn new(profile: Profile, is_new: bool) -> Self {
        Self {
            port: profile.port.map(|p| p.to_string()).unwrap_or_default(),
            key_file: profile
                .key_file
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            tags: profile.tags.join(", "),
            proxy_jump: profile.proxy_jump.clone().unwrap_or_default(),
            password: String::new(),
            profile,
            is_new,
            error: None,
            section: Section::Connection,
        }
    }

    /// Validate the fields into a profile.
    pub fn finish(&self) -> Result<Profile, String> {
        let mut profile = self.profile.clone();
        profile.host = profile.host.trim().to_owned();
        profile.name = profile.name.trim().to_owned();
        profile.tmux_session_name = profile.tmux_session_name.trim().to_owned();
        profile.folder = profile
            .folder
            .split('/')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("/");
        if profile.host.is_empty() {
            return Err(if profile.protocol == Protocol::Serial {
                "Enter a serial port, such as COM3 or /dev/ttyUSB0.".into()
            } else {
                "Enter a host name.".into()
            });
        }
        profile.port = match self.port.trim() {
            "" => None,
            port => Some(
                port.parse::<u16>()
                    .ok()
                    .filter(|&p| p != 0)
                    .ok_or("Port must be a number between 1 and 65535.")?,
            ),
        };
        let trimmed = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_owned());
        profile.key_file = trimmed(&self.key_file).map(PathBuf::from);
        profile.proxy_jump = trimmed(&self.proxy_jump);
        for tunnel in &profile.tunnels {
            tunnel
                .validate()
                .map_err(|e| format!("Tunnel {}: {e}", tunnel.describe()))?;
        }
        profile.tags = self
            .tags
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .collect();
        Ok(profile)
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        folders: &[String],
        ports: &[String],
        scripts: &[String],
        picker: &mut Picker,
    ) -> Decision<(Profile, String)> {
        let mut decision = Decision::Pending;
        let title = if self.is_new {
            "New session"
        } else {
            "Edit session"
        };
        Modal::new(Id::unique("profile-editor"))
            .frame(crate::theme::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width(EDITOR_WIDTH);
                ui.heading(title);
                ui.add_space(10.0);
                if self.profile.protocol == Protocol::Ssh {
                    let sections = [
                        (Section::Connection, "Connection"),
                        (Section::Login, "Login"),
                        (Section::Network, "Tunnels and forwarding"),
                        (Section::Extras, "Extras"),
                    ];
                    widgets::segmented(ui, &mut self.section, &sections);
                } else {
                    if matches!(self.section, Section::Login | Section::Network) {
                        self.section = Section::Connection;
                    }
                    let sections = [
                        (Section::Connection, "Connection"),
                        (Section::Extras, "Extras"),
                    ];
                    widgets::segmented(ui, &mut self.section, &sections);
                }
                ui.add_space(12.0);
                let fields = if self.profile.protocol == Protocol::Serial {
                    410.0
                } else {
                    280.0
                };
                // The same height in every section, so the dialog doesn't
                // jump; less in small windows, for the heading and buttons.
                let height = (ctx.content_rect().height() - 240.0).clamp(140.0, fields);
                egui::ScrollArea::vertical()
                    .id_salt(self.section as u8)
                    .auto_shrink(false)
                    .min_scrolled_height(height)
                    .max_height(height)
                    .show(ui, |ui| {
                        egui::Grid::new(("profile-fields", self.section as u8))
                            .num_columns(2)
                            .min_col_width(LABEL_WIDTH)
                            .spacing(crate::theme::FORM_SPACING)
                            .show(ui, |ui| match self.section {
                                Section::Connection => self.connection_fields(ui, folders, ports),
                                Section::Login => self.login_fields(ui, picker),
                                Section::Network => self.network_fields(ui),
                                Section::Extras => self.extra_fields(ui, scripts),
                            });
                        if self.section == Section::Network {
                            tunnels_ui(ui, &mut self.profile.tunnels);
                        }
                    });
                if let Some(error) = &self.error {
                    ui.add_space(8.0);
                    widgets::error_message(ui, error);
                }
                let (save, cancel) = buttons(ui, "Save");
                if save {
                    match self.finish() {
                        Ok(profile) => {
                            decision = Decision::Accept((profile, self.password.clone()))
                        }
                        Err(e) => {
                            // Show the fields the message is about.
                            self.section = if e.starts_with("Tunnel ") {
                                Section::Network
                            } else {
                                Section::Connection
                            };
                            self.error = Some(e);
                        }
                    }
                }
                if cancel {
                    decision = Decision::Cancel;
                }
            });
        decision
    }

    fn connection_fields(&mut self, ui: &mut Ui, folders: &[String], ports: &[String]) {
        let p = &mut self.profile;
        text(ui, "Name", &mut p.name);
        labeled(ui, "Protocol", |ui| {
            let choices = Protocol::ALL.map(|protocol| (protocol, protocol_name(protocol)));
            widgets::segmented(ui, &mut p.protocol, &choices)
        });
        if p.protocol == Protocol::Serial {
            serial_fields(ui, &mut p.host, &mut p.serial, ports);
        } else {
            let default_port = p
                .protocol
                .default_port()
                .map(|d| d.to_string())
                .unwrap_or_default();
            host_and_port(ui, &mut p.host, &mut self.port, &default_port);
        }
        if p.protocol == Protocol::Ssh {
            text(ui, "User", &mut p.user);
        }
        labeled(ui, "Folder", |ui| {
            with_choices(ui, folders, None, |ui, chosen| {
                if let Some(folder) = chosen {
                    p.folder = folder;
                }
                ui.add(
                    egui::TextEdit::singleline(&mut p.folder)
                        .margin(crate::theme::FIELD_MARGIN)
                        .hint_text("e.g. Work/Production")
                        .desired_width(f32::INFINITY),
                )
            })
        });
        text(ui, "Tags", &mut self.tags);
    }

    fn login_fields(&mut self, ui: &mut Ui, picker: &mut Picker) {
        let p = &mut self.profile;
        path_row(
            ui,
            "Key file",
            &mut self.key_file,
            picker,
            PickId::ProfileKeyFile,
            PickKind::OpenFile,
        );
        checkboxes(ui, |ui| {
            widgets::checkbox(ui, &mut p.use_agent, "Use SSH agent");
            widgets::checkbox(
                ui,
                &mut p.save_password,
                "Save password in the system keyring",
            );
        });
        if p.save_password {
            labeled(ui, "Password", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.password)
                        .margin(crate::theme::FIELD_MARGIN)
                        .password(true)
                        .hint_text("unchanged")
                        .desired_width(crate::theme::FIELD_WIDTH),
                )
            });
        }
        checkboxes(ui, |ui| {
            widgets::checkbox(ui, &mut p.allow_legacy, "Allow legacy algorithms")
                .on_hover_text("Offer outdated SHA-1 and CBC algorithms for old devices");
        });
    }

    fn network_fields(&mut self, ui: &mut Ui) {
        let p = &mut self.profile;
        text(ui, "Jump host", &mut self.proxy_jump)
            .on_hover_text("Connect through this server first (ProxyJump)");
        checkboxes(ui, |ui| {
            widgets::checkbox(ui, &mut p.forward_agent, "Forward SSH agent");
            widgets::checkbox(ui, &mut p.forward_x11, "Forward X11").on_hover_text(
                "Show the server's graphical programs here. \
                 Needs a local X server (on Windows e.g. VcXsrv).",
            );
        });
    }

    fn extra_fields(&mut self, ui: &mut Ui, scripts: &[String]) {
        let p = &mut self.profile;
        labeled(ui, "Run on connect", |ui| {
            let shown = if p.on_connect_script.is_empty() {
                "Nothing".to_owned()
            } else {
                p.on_connect_script.clone()
            };
            egui::ComboBox::from_id_salt("on-connect-script")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut p.on_connect_script, String::new(), "Nothing");
                    for name in scripts {
                        ui.selectable_value(&mut p.on_connect_script, name.clone(), name);
                    }
                })
                .response
                .on_hover_text(
                    "A script from the scripts folder to run each time this session connects",
                )
        });
        if p.protocol == Protocol::Ssh {
            checkboxes(ui, |ui| {
                widgets::checkbox(
                    ui,
                    &mut p.tmux_auto_attach,
                    "Attach to tmux (-CC) on connect",
                )
                .on_hover_text(
                    "Run `tmux -u -CC new-session -A -s <session>` automatically \
                         so remote tmux windows and splits open as native tabs and panes.",
                );
            });
            if p.tmux_auto_attach {
                labeled(ui, "tmux session", |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut p.tmux_session_name)
                            .margin(crate::theme::FIELD_MARGIN)
                            .hint_text("main")
                            .desired_width(crate::theme::FIELD_WIDTH),
                    )
                });
            }
        }
        labeled(ui, "Notes", |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut p.notes)
                    .margin(crate::theme::FIELD_MARGIN)
                    .desired_rows(5)
                    .desired_width(crate::theme::FIELD_WIDTH),
            )
        });
    }
}

/// Wide enough for the section names and a tunnel's fields.
const EDITOR_WIDTH: f32 = 440.0;
/// The first column of forms, so sections line up.
pub const LABEL_WIDTH: f32 = 104.0;

/// A text field with a button that lists `choices` to fill it with. `empty`
/// is shown when there are none; without it, there is no button then.
fn with_choices(
    ui: &mut Ui,
    choices: &[String],
    empty: Option<&str>,
    field: impl FnOnce(&mut Ui, Option<String>) -> egui::Response,
) -> egui::Response {
    let size = egui::vec2(crate::theme::FIELD_WIDTH, ui.spacing().interact_size.y);
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        let mut chosen = None;
        if !choices.is_empty() || empty.is_some() {
            let caret = crate::icons::text(crate::icons::CARET_DOWN, 13.0);
            let menu = ui.menu_button(caret, |ui| {
                if let (true, Some(text)) = (choices.is_empty(), empty) {
                    ui.weak(text);
                }
                for choice in choices {
                    if ui.button(choice).clicked() {
                        chosen = Some(choice.clone());
                        ui.close();
                    }
                }
            });
            menu.response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Choose"));
        }
        field(ui, chosen)
    })
    .inner
}

fn serial_fields(ui: &mut Ui, port: &mut String, serial: &mut SerialSettings, ports: &[String]) {
    labeled(ui, "Serial port", |ui| {
        with_choices(ui, ports, Some("No serial ports found"), |ui, chosen| {
            if let Some(name) = chosen {
                *port = name;
            }
            ui.add(
                egui::TextEdit::singleline(port)
                    .margin(crate::theme::FIELD_MARGIN)
                    .hint_text(if cfg!(windows) {
                        "COM3"
                    } else {
                        "/dev/ttyUSB0"
                    })
                    .desired_width(f32::INFINITY),
            )
        })
    });
    labeled(ui, "Speed (baud)", |ui| {
        egui::ComboBox::from_id_salt("baud")
            .selected_text(serial.baud.to_string())
            .show_ui(ui, |ui| {
                for rate in SerialSettings::BAUD_RATES {
                    ui.selectable_value(&mut serial.baud, rate, rate.to_string());
                }
            })
            .response
    });
    labeled(ui, "Data bits", |ui| {
        let choices = [(5, "5"), (6, "6"), (7, "7"), (8, "8")];
        widgets::segmented(ui, &mut serial.data_bits, &choices)
    });
    labeled(ui, "Parity", |ui| {
        let choices = [
            (Parity::None, "None"),
            (Parity::Odd, "Odd"),
            (Parity::Even, "Even"),
        ];
        widgets::segmented(ui, &mut serial.parity, &choices)
    });
    labeled(ui, "Stop bits", |ui| {
        widgets::segmented(ui, &mut serial.stop_bits, &[(1, "1"), (2, "2")])
    });
    labeled(ui, "Flow control", |ui| {
        let choices = [
            (FlowControl::None, "None"),
            (FlowControl::XonXoff, "XON/XOFF"),
            (FlowControl::RtsCts, "RTS/CTS"),
        ];
        widgets::segmented(ui, &mut serial.flow_control, &choices)
    });
}

fn tunnels_ui(ui: &mut Ui, tunnels: &mut Vec<Tunnel>) {
    ui.add_space(12.0);
    widgets::section(ui, "Port forwarding");
    if tunnels.is_empty() {
        ui.weak("Reach a service on the server's network as if it ran here, or the reverse.");
    }
    let mut remove = None;
    for (i, tunnel) in tunnels.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(("tunnel-kind", i))
                .width(80.0)
                .selected_text(match tunnel.kind {
                    TunnelKind::Local => "Local",
                    TunnelKind::Remote => "Remote",
                    TunnelKind::Dynamic => "SOCKS",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut tunnel.kind, TunnelKind::Local, "Local");
                    ui.selectable_value(&mut tunnel.kind, TunnelKind::Remote, "Remote");
                    ui.selectable_value(&mut tunnel.kind, TunnelKind::Dynamic, "SOCKS");
                })
                .response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Kind"));
            ui.add(
                egui::TextEdit::singleline(&mut tunnel.listen)
                    .margin(crate::theme::FIELD_MARGIN)
                    .hint_text("listen port")
                    .desired_width(110.0),
            )
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Listen"));
            if tunnel.kind != TunnelKind::Dynamic {
                ui.weak("to");
                ui.add(
                    egui::TextEdit::singleline(&mut tunnel.target)
                        .margin(crate::theme::FIELD_MARGIN)
                        .hint_text("host:port")
                        .desired_width(150.0),
                )
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Target"));
            }
            if widgets::icon_button(ui, crate::icons::DELETE, "Remove tunnel").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        tunnels.remove(i);
    }
    if widgets::button_with_icon(ui, crate::icons::ADD, "Add tunnel").clicked() {
        tunnels.push(Tunnel::default());
    }
}

pub fn protocol_name(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Ssh => "SSH",
        Protocol::Serial => "Serial",
        Protocol::Telnet => "Telnet",
        Protocol::Raw => "Raw TCP",
    }
}

/// Editing application settings.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsEditor {
    pub settings: Settings,
}

impl SettingsEditor {
    pub fn show(&mut self, ctx: &egui::Context, picker: &mut Picker) -> Decision<Settings> {
        let mut decision = Decision::Pending;
        Modal::new(Id::unique("settings"))
            .frame(crate::theme::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.heading("Settings");
                ui.add_space(10.0);
                let s = &mut self.settings;
                let height = (ctx.content_rect().height() - 200.0).max(160.0);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| {
                        widgets::section(ui, "Appearance");
                        settings_grid(ui, "appearance", |ui| {
                            labeled(ui, "Theme", |ui| {
                                let choices = [(Theme::Dark, "Dark"), (Theme::Light, "Light")];
                                widgets::segmented(ui, &mut s.theme, &choices)
                            });
                            labeled(ui, "Font size", |ui| {
                                ui.add(egui::Slider::new(&mut s.font_size, 8.0..=32.0).step_by(1.0))
                            });
                        });
                        ui.add_space(12.0);
                        widgets::section(ui, "Terminal");
                        settings_grid(ui, "terminal", |ui| {
                            labeled(ui, "Scrollback lines", |ui| {
                                ui.add(
                                    egui::DragValue::new(&mut s.scrollback_lines)
                                        .range(100..=200_000)
                                        .speed(100),
                                )
                            });
                            checkboxes(ui, |ui| {
                                widgets::checkbox(
                                    ui,
                                    &mut s.copy_on_select,
                                    "Copy text when selected",
                                );
                            });
                            path_row(
                                ui,
                                "Log sessions to",
                                &mut s.log_dir,
                                picker,
                                PickId::LogDir,
                                PickKind::Folder,
                            )
                            .on_hover_text(
                                "Every session's output is saved as text in this folder. \
                                 Leave empty to log only when you start it from a tab.",
                            );
                        });
                        ui.add_space(12.0);
                        widgets::section(ui, "Connections and files");
                        settings_grid(ui, "connections", |ui| {
                            text(ui, "Default user", &mut s.default_user);
                            path_row(
                                ui,
                                "Download folder",
                                &mut s.download_dir,
                                picker,
                                PickId::DownloadDir,
                                PickKind::Folder,
                            );
                            checkboxes(ui, |ui| {
                                widgets::checkbox(
                                    ui,
                                    &mut s.auto_reconnect,
                                    "Reconnect automatically when a connection drops",
                                );
                                widgets::checkbox(
                                    ui,
                                    &mut s.confirm_close,
                                    "Ask before closing a connected tab",
                                );
                                widgets::checkbox(
                                    ui,
                                    &mut s.check_updates,
                                    "Check for updates at startup",
                                );
                            });
                        });
                    });
                let (save, cancel) = buttons(ui, "Save");
                if save {
                    decision = Decision::Accept(self.settings.clone());
                }
                if cancel {
                    decision = Decision::Cancel;
                }
            });
        decision
    }
}

fn settings_grid(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(4.0);
    egui::Grid::new(("settings", id))
        .num_columns(2)
        .min_col_width(LABEL_WIDTH)
        .spacing(crate::theme::FORM_SPACING)
        .show(ui, add);
}

/// Ask for a password or key passphrase.
pub fn prompt(
    ctx: &egui::Context,
    kind: &PromptKind,
    retry: bool,
    input: &mut String,
) -> Decision<String> {
    let mut decision = Decision::Pending;
    Modal::new(Id::unique("secret-prompt"))
        .frame(crate::theme::dialog_frame(ctx))
        .show(ctx, |ui| {
            let (heading, label, hidden) = match kind {
                PromptKind::Password { user, host } => (
                    "Password".to_owned(),
                    format!("Password for {user}@{host}"),
                    true,
                ),
                PromptKind::Passphrase { key_file } => (
                    "Key passphrase".to_owned(),
                    format!("Passphrase for key {}", key_file.display()),
                    true,
                ),
                PromptKind::Interactive {
                    user,
                    host,
                    name,
                    prompt,
                    echo,
                    ..
                } => {
                    let heading = if name.trim().is_empty() {
                        format!("Log in to {user}@{host}")
                    } else {
                        name.trim().to_owned()
                    };
                    (heading, prompt.trim_end_matches(':').to_owned(), !echo)
                }
                PromptKind::Script {
                    script,
                    question,
                    hidden,
                } => (format!("Script {script}"), question.clone(), *hidden),
            };
            ui.heading(heading);
            if let PromptKind::Interactive { instructions, .. } = kind
                && !instructions.trim().is_empty()
            {
                ui.label(instructions.trim());
            }
            if retry {
                widgets::error_message(ui, "Not accepted, please try again.");
            }
            ui.add_space(4.0);
            let label = form_label(ui, &label);
            let response = ui
                .add(
                    egui::TextEdit::singleline(input)
                        .margin(crate::theme::FIELD_MARGIN)
                        .password(hidden)
                        .desired_width(crate::theme::FIELD_WIDTH),
                )
                .labelled_by(label.id);
            if !response.has_focus() && !response.lost_focus() {
                response.request_focus();
            }
            let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let accept = match kind {
                PromptKind::Script { .. } => "OK",
                _ => "Log in",
            };
            let (ok, cancel) = buttons(ui, accept);
            if ok || enter {
                decision = Decision::Accept(std::mem::take(input));
            } else if cancel {
                decision = Decision::Cancel;
            }
        });
    decision
}

/// Ask whether to trust an unknown host key.
pub fn host_key(ctx: &egui::Context, key: &UnknownHostKey) -> Decision<()> {
    let mut decision = Decision::Pending;
    Modal::new(Id::unique("host-key"))
        .frame(crate::theme::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.heading("Unknown host");
            let host = if key.port == 22 {
                key.host.clone()
            } else {
                format!("{}:{}", key.host, key.port)
            };
            ui.label(format!(
                "The authenticity of host {host} can't be established. Check that this fingerprint \
             matches the server before trusting it."
            ));
            ui.add_space(6.0);
            ui.label(format!("{} key fingerprint:", key.algorithm));
            let well = crate::theme::colors(ui.visuals()).well;
            egui::Frame::new()
                .fill(well)
                .corner_radius(crate::theme::RADIUS)
                .inner_margin(10)
                .show(ui, |ui| ui.monospace(&key.fingerprint));
            let (trust, cancel) = buttons(ui, "Trust and connect");
            if trust {
                decision = Decision::Accept(());
            } else if cancel {
                decision = Decision::Cancel;
            }
        });
    decision
}

/// A yes/cancel question.
pub fn confirm(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    text: &str,
    accept: &str,
) -> Decision<()> {
    let mut decision = Decision::Pending;
    Modal::new(Id::unique(id))
        .frame(crate::theme::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(title);
            ui.add_space(4.0);
            ui.label(text);
            let (yes, cancel) = buttons_with(ui, accept, crate::theme::danger_button);
            if yes {
                decision = Decision::Accept(());
            } else if cancel {
                decision = Decision::Cancel;
            }
        });
    decision
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_validation_and_parsing() {
        let mut editor = ProfileEditor::new(Profile::default(), true);
        assert_eq!(editor.finish().unwrap_err(), "Enter a host name.");
        editor.profile.host = " db.example.com ".into();
        editor.profile.folder = " Work / / Prod ".into();
        editor.port = "70000".into();
        assert!(editor.finish().unwrap_err().starts_with("Port"));
        editor.port = "2200".into();
        editor.tags = "db, prod,, ".into();
        editor.key_file = " ~/.ssh/id ".into();
        editor.proxy_jump = "".into();
        let p = editor.finish().unwrap();
        assert_eq!(p.host, "db.example.com");
        assert_eq!(p.folder, "Work/Prod");
        assert_eq!(p.port, Some(2200));
        assert_eq!(p.tags, ["db", "prod"]);
        assert_eq!(p.key_file, Some(PathBuf::from("~/.ssh/id")));
        assert_eq!(p.proxy_jump, None);
    }

    #[test]
    fn editor_round_trips_existing_profile() {
        let profile = Profile {
            host: "h".into(),
            port: Some(2222),
            tags: vec!["a".into(), "b".into()],
            proxy_jump: Some("jump".into()),
            key_file: Some("/k".into()),
            ..Profile::default()
        };
        let editor = ProfileEditor::new(profile.clone(), false);
        assert_eq!(editor.finish().unwrap(), profile);
    }
}
