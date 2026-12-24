//! Small widgets shared by the panels and dialogs.

use egui::{Align2, Color32, FontId, Response, RichText, Sense, Stroke, Ui, vec2};

use crate::icons;
use crate::theme::{RADIUS, colors};

pub const ROW_HEIGHT: f32 = 28.0;
/// How much deeper each folder level sits.
pub const ROW_INDENT: f32 = 16.0;

/// A square button with only an icon. `label` is its tooltip and its name for
/// screen readers.
pub fn icon_button(ui: &mut Ui, icon: char, label: &str) -> Response {
    icon_button_enabled(ui, true, icon, label, label)
}

/// Like [`icon_button`], with a longer tooltip and possibly disabled.
pub fn icon_button_enabled(
    ui: &mut Ui,
    enabled: bool,
    icon: char,
    label: &str,
    tooltip: &str,
) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = vec2(6.0, 4.0);
        let button = egui::Button::new(icons::text(icon, 17.0))
            .frame_when_inactive(false)
            .min_size(vec2(28.0, 28.0));
        let response = ui.add_enabled(enabled, button);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
        response
            .on_hover_text(tooltip)
            .on_disabled_hover_text(tooltip)
    })
    .inner
}

/// A button with an icon before its text.
pub fn button_with_icon(ui: &mut Ui, icon: char, label: &str) -> Response {
    let response = ui.button((icons::text(icon, 16.0), label));
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    response
}

/// An icon next to text of the normal size.
pub fn icon_label(ui: &mut Ui, icon: char, color: Color32) {
    ui.add(egui::Label::new(icons::text(icon, 16.0).color(color)).selectable(false));
}

/// A message in a tinted box: `icon` and `text` in `color`.
pub fn message(ui: &mut Ui, icon: char, color: Color32, text: &str) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.12))
        .corner_radius(RADIUS)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                icon_label(ui, icon, color);
                ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
            });
        });
}

pub fn error_message(ui: &mut Ui, text: &str) {
    let color = colors(ui.visuals()).error;
    message(ui, icons::ERROR, color, text);
}

/// A checkbox: outlined when off, filled with the accent color when on.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, label: &str) -> Response {
    let c = colors(ui.visuals());
    let on = *checked;
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for (state, fill, outline) in [
            (&mut widgets.inactive, c.accent, c.mark),
            (&mut widgets.hovered, c.accent_hover, c.muted),
            (&mut widgets.active, c.accent_pressed, c.muted),
        ] {
            state.bg_fill = if on { fill } else { c.well };
            state.bg_stroke = Stroke::new(1.0, if on { fill } else { outline });
            state.corner_radius = 4.into();
            state.fg_stroke = Stroke::new(2.0, c.on_accent);
        }
        ui.checkbox(checked, RichText::new(label).color(c.text))
    })
    .inner
}

/// The title of a group of settings.
pub fn section(ui: &mut Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .font(FontId::new(14.0, crate::fonts::semibold()))
            .color(colors(ui.visuals()).strong),
    );
}

/// Choices of which one is selected, joined in one control.
pub fn segmented<T: PartialEq + Clone>(
    ui: &mut Ui,
    value: &mut T,
    choices: &[(T, &str)],
) -> Response {
    let c = colors(ui.visuals());
    egui::Frame::new()
        .fill(c.well)
        .stroke(Stroke::new(1.0, c.border))
        .corner_radius(RADIUS + 2)
        .inner_margin(2)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().interact_size.y = 24.0;
                ui.spacing_mut().button_padding.x = 12.0;
                for (choice, label) in choices {
                    let selected = value == choice;
                    let text =
                        RichText::new(*label).color(if selected { c.strong } else { c.muted });
                    let button = egui::Button::selectable(selected, text)
                        .fill(if selected {
                            c.control
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(Stroke::NONE);
                    if ui.add(button).clicked() {
                        *value = choice.clone();
                    }
                }
            })
            .response
        })
        .inner
}

/// One full-width row in a list or tree.
#[derive(Debug, Clone)]
pub struct Row {
    pub icon: char,
    pub icon_color: Color32,
    pub text: String,
    /// Muted text at the right edge.
    pub detail: String,
    /// The row's name for screen readers.
    pub label: String,
    pub selected: bool,
    /// Depth in a tree, which leaves room for carets; `None` in plain lists.
    pub level: Option<usize>,
    /// Folders: whether it is open, shown as a caret.
    pub open: Option<bool>,
    /// A live connection.
    pub live: bool,
    pub strong: bool,
}

impl Row {
    pub fn new(icon: char, icon_color: Color32, text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            icon,
            icon_color,
            label: text.clone(),
            text,
            detail: String::new(),
            selected: false,
            level: None,
            open: None,
            live: false,
            strong: false,
        }
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let c = colors(ui.visuals());
        let size = vec2(ui.available_width(), ROW_HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let (selected, label) = (self.selected, self.label);
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &label));
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let painter = ui.painter_at(rect);
        let fill = if self.selected {
            c.selection
        } else if response.is_pointer_button_down_on() {
            c.pressed
        } else if response.hovered() || response.context_menu_opened() {
            c.hover
        } else {
            Color32::TRANSPARENT
        };
        painter.rect_filled(rect, RADIUS, fill);
        if response.has_focus() {
            let stroke = Stroke::new(1.0, c.accent);
            painter.rect_stroke(rect, RADIUS, stroke, egui::StrokeKind::Inside);
        }

        let middle = rect.center().y;
        let mut x = rect.left() + 8.0 + self.level.unwrap_or(0) as f32 * ROW_INDENT;
        if let Some(open) = self.open {
            let caret = if open {
                icons::CARET_DOWN
            } else {
                icons::CARET_RIGHT
            };
            painter.text(
                egui::pos2(x, middle),
                Align2::LEFT_CENTER,
                caret,
                icons::font(11.0),
                c.muted,
            );
        }
        if self.level.is_some() {
            x += 16.0;
        }
        painter.text(
            egui::pos2(x, middle),
            Align2::LEFT_CENTER,
            self.icon,
            icons::font(16.0),
            self.icon_color,
        );
        x += 24.0;

        let mut right = rect.right() - 8.0;
        if self.live {
            painter.circle_filled(egui::pos2(right - 4.0, middle), 3.5, c.connected);
            right -= 16.0;
        }
        if !self.detail.is_empty() {
            let drawn = painter.text(
                egui::pos2(right, middle),
                Align2::RIGHT_CENTER,
                &self.detail,
                FontId::proportional(12.0),
                c.muted,
            );
            right = drawn.left() - 8.0;
        }
        let color = if self.selected || self.strong {
            c.strong
        } else {
            c.text
        };
        let mut job =
            egui::text::LayoutJob::simple_singleline(self.text, FontId::proportional(14.0), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(0.0));
        let galley = painter.layout_job(job);
        let top = middle - galley.size().y / 2.0;
        painter.galley(egui::pos2(x, top), galley, color);
        response
    }
}
