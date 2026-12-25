//! Applying settings to the UI and terminals.

use egui::{Color32, CornerRadius, Stroke};
use rooste_core::{Settings, Theme};
use rooste_terminal::Palette;

use crate::terminal_view::TerminalView;

pub fn palette(theme: Theme) -> Palette {
    match theme {
        Theme::Dark => Palette::default(),
        Theme::Light => Palette::light(),
    }
}

/// The interface colors: slate surfaces from the app icon, rust for the one
/// thing that matters (the main action, the cursor, the focused field), and
/// verdigris, copper's rust, for live connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    /// Behind panels, the menu bar and the tab bar.
    pub chrome: Color32,
    /// The terminal; the same as its palette's background.
    pub well: Color32,
    /// Dialogs, menus and cards.
    pub raised: Color32,
    /// Buttons.
    pub control: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub border: Color32,
    /// Checkboxes, slider rails and scrollbars.
    pub mark: Color32,
    pub text: Color32,
    pub strong: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_pressed: Color32,
    /// Text on `accent`.
    pub on_accent: Color32,
    /// The background of selected rows and text.
    pub selection: Color32,
    pub connected: Color32,
    pub warning: Color32,
    pub error: Color32,
    pub danger: Color32,
    pub danger_hover: Color32,
    pub danger_pressed: Color32,
}

const DARK: Colors = Colors {
    chrome: Color32::from_rgb(0x1f, 0x22, 0x29),
    well: Color32::from_rgb(0x17, 0x19, 0x1e),
    raised: Color32::from_rgb(0x27, 0x2b, 0x33),
    control: Color32::from_rgb(0x31, 0x36, 0x40),
    hover: Color32::from_rgb(0x3a, 0x40, 0x4b),
    pressed: Color32::from_rgb(0x44, 0x4b, 0x58),
    border: Color32::from_rgb(0x3a, 0x40, 0x4a),
    mark: Color32::from_rgb(0x4f, 0x57, 0x65),
    text: Color32::from_rgb(0xcd, 0xd2, 0xda),
    strong: Color32::from_rgb(0xf1, 0xf3, 0xf6),
    muted: Color32::from_rgb(0x98, 0xa0, 0xad),
    accent: Color32::from_rgb(0xf2, 0x7d, 0x2c),
    accent_hover: Color32::from_rgb(0xff, 0x94, 0x47),
    accent_pressed: Color32::from_rgb(0xd9, 0x69, 0x1c),
    on_accent: Color32::from_rgb(0x1f, 0x14, 0x0b),
    selection: Color32::from_rgb(0x44, 0x33, 0x28),
    connected: Color32::from_rgb(0x55, 0xb8, 0x9d),
    warning: Color32::from_rgb(0xe3, 0xb3, 0x41),
    error: Color32::from_rgb(0xff, 0x7b, 0x86),
    danger: Color32::from_rgb(0xc9, 0x34, 0x48),
    danger_hover: Color32::from_rgb(0xdb, 0x47, 0x5a),
    danger_pressed: Color32::from_rgb(0xac, 0x27, 0x3a),
};

const LIGHT: Colors = Colors {
    chrome: Color32::from_rgb(0xec, 0xee, 0xf2),
    well: Color32::from_rgb(0xfc, 0xfc, 0xfd),
    raised: Color32::from_rgb(0xff, 0xff, 0xff),
    control: Color32::from_rgb(0xf3, 0xf4, 0xf7),
    hover: Color32::from_rgb(0xdf, 0xe3, 0xe9),
    pressed: Color32::from_rgb(0xd0, 0xd5, 0xde),
    border: Color32::from_rgb(0xcd, 0xd2, 0xdb),
    mark: Color32::from_rgb(0xc3, 0xc9, 0xd4),
    text: Color32::from_rgb(0x30, 0x36, 0x41),
    strong: Color32::from_rgb(0x14, 0x18, 0x1f),
    muted: Color32::from_rgb(0x5c, 0x65, 0x73),
    accent: Color32::from_rgb(0xb0, 0x48, 0x0a),
    accent_hover: Color32::from_rgb(0x9c, 0x3e, 0x07),
    accent_pressed: Color32::from_rgb(0x8c, 0x37, 0x05),
    on_accent: Color32::WHITE,
    selection: Color32::from_rgb(0xf8, 0xdc, 0xc8),
    connected: Color32::from_rgb(0x15, 0x70, 0x5a),
    warning: Color32::from_rgb(0x8f, 0x62, 0x00),
    error: Color32::from_rgb(0xbd, 0x1f, 0x36),
    danger: Color32::from_rgb(0xc0, 0x26, 0x3c),
    danger_hover: Color32::from_rgb(0xa8, 0x1d, 0x32),
    danger_pressed: Color32::from_rgb(0x90, 0x16, 0x29),
};

/// The colors for a theme.
pub fn theme_colors(theme: Theme) -> &'static Colors {
    match theme {
        Theme::Dark => &DARK,
        Theme::Light => &LIGHT,
    }
}

/// The colors of the theme in use.
pub fn colors(visuals: &egui::Visuals) -> &'static Colors {
    if visuals.dark_mode { &DARK } else { &LIGHT }
}

/// Corners of buttons, text fields and rows.
pub const RADIUS: u8 = 6;

pub fn visuals(theme: Theme) -> egui::Visuals {
    let c = theme_colors(theme);
    let (mut v, shadow_alpha) = match theme {
        Theme::Dark => (egui::Visuals::dark(), 110),
        Theme::Light => (egui::Visuals::light(), 45),
    };
    let radius = CornerRadius::same(RADIUS);
    let state = |fill: Color32, stroke: Color32, text: Color32| egui::style::WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: Stroke::new(1.0, stroke),
        corner_radius: radius,
        fg_stroke: Stroke::new(1.0, text),
        expansion: 0.0,
    };
    v.widgets.noninteractive = state(c.raised, c.border, c.text);
    v.widgets.inactive = state(c.control, c.border, c.text);
    // Checkboxes, slider rails and scrollbars, which have no outline.
    v.widgets.inactive.bg_fill = c.mark;
    v.widgets.hovered = state(c.hover, c.border, c.strong);
    v.widgets.active = state(c.pressed, c.border, c.strong);
    v.widgets.open = state(c.hover, c.border, c.strong);
    // The stroke is also the outline of the focused text field.
    v.selection.bg_fill = c.selection;
    v.selection.stroke = Stroke::new(1.0, c.accent);
    v.weak_text_color = Some(c.muted);
    v.hyperlink_color = c.accent;
    v.warn_fg_color = c.warning;
    v.error_fg_color = c.error;
    v.panel_fill = c.chrome;
    v.window_fill = c.raised;
    v.window_stroke = Stroke::new(1.0, c.border);
    v.faint_bg_color = c.raised;
    v.extreme_bg_color = c.well;
    v.text_edit_bg_color = Some(c.well);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = egui::Shadow {
        offset: [0, 12],
        blur: 40,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha),
    };
    v.popup_shadow = egui::Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(shadow_alpha),
    };
    v.slider_trailing_fill = true;
    v
}

/// Width of text fields in forms, including any "Browse…" button.
pub const FIELD_WIDTH: f32 = 320.0;
/// Space inside text fields around the text.
pub const FIELD_MARGIN: egui::Margin = egui::Margin::symmetric(6, 4);
/// Column and row gaps in form grids.
pub const FORM_SPACING: [f32; 2] = [16.0, 10.0];

/// Text sizes and roomier spacing than egui's compact defaults.
pub fn spacing(style: &mut egui::Style) {
    use egui::{FontFamily, FontId, TextStyle};
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(14.0)),
        (
            TextStyle::Heading,
            FontId::new(19.0, crate::fonts::semibold()),
        ),
        (
            TextStyle::Monospace,
            FontId::new(13.0, FontFamily::Monospace),
        ),
    ]
    .into();
    let s = &mut style.spacing;
    s.item_spacing = egui::vec2(8.0, 6.0);
    s.button_padding = egui::vec2(10.0, 4.0);
    s.interact_size.y = 28.0;
    s.menu_margin = egui::Margin::same(6);
    s.window_margin = egui::Margin::same(12);
    s.menu_spacing = 4.0;
    s.icon_width = 16.0;
    s.icon_width_inner = 9.0;
    s.icon_spacing = 8.0;
}

/// `add` with buttons in `text` on `fills` (normal, hovered, pressed).
fn colored_buttons<R>(
    ui: &mut egui::Ui,
    fills: [Color32; 3],
    text: Color32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        let states = [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
        ];
        for (state, fill) in states.into_iter().zip(fills) {
            state.weak_bg_fill = fill;
            state.bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke.color = text;
        }
        add(ui)
    })
    .inner
}

/// `add` with buttons styled as a dialog's main action.
pub fn primary<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let c = colors(ui.visuals());
    let fills = [c.accent, c.accent_hover, c.accent_pressed];
    colored_buttons(ui, fills, c.on_accent, add)
}

/// A dialog's main action.
pub fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    primary(ui, |ui| ui.button(text))
}

/// A dialog's main action when it destroys something.
pub fn danger_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let c = colors(ui.visuals());
    let fills = [c.danger, c.danger_hover, c.danger_pressed];
    colored_buttons(ui, fills, Color32::WHITE, |ui| ui.button(text))
}

/// The frame of side panels (sessions, files).
pub fn side_panel_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::side_top_panel(&ctx.global_style()).inner_margin(10)
}

/// The frame of modal dialogs.
pub fn dialog_frame(ctx: &egui::Context) -> egui::Frame {
    let visuals = &ctx.global_style().visuals;
    egui::Frame::new()
        .fill(visuals.window_fill)
        .stroke(visuals.window_stroke)
        .corner_radius(visuals.window_corner_radius)
        .shadow(visuals.window_shadow)
        .inner_margin(24)
}

pub fn apply_to_view(view: &mut TerminalView, settings: &Settings) {
    view.font_size = settings.font_size.clamp(6.0, 48.0);
    view.copy_on_select = settings.copy_on_select;
}

/// The folder last chosen with "Download to…", if any.
pub fn recent_download_dir(settings: &Settings) -> Option<std::path::PathBuf> {
    let dir = settings.last_download_to.trim();
    (!dir.is_empty()).then(|| rooste_core::expand_tilde(dir))
}

/// Where SFTP downloads are saved.
pub fn download_dir(settings: &Settings) -> std::path::PathBuf {
    if settings.download_dir.trim().is_empty() {
        crate::files::default_download_dir()
    } else {
        rooste_core::expand_tilde(settings.download_dir.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG contrast ratio.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |c: Color32| {
            let c = egui::Rgba::from(c);
            0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b()
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_is_readable_on_every_surface() {
        for theme in [Theme::Dark, Theme::Light] {
            let c = theme_colors(theme);
            for surface in [c.chrome, c.well, c.raised] {
                for text in [
                    c.text,
                    c.strong,
                    c.muted,
                    c.accent,
                    c.connected,
                    c.warning,
                    c.error,
                ] {
                    let ratio = contrast(text, surface);
                    assert!(
                        ratio >= 4.5,
                        "{theme:?}: {text:?} on {surface:?} is {ratio:.2}"
                    );
                }
            }
            for (text, fill) in [
                (c.on_accent, c.accent),
                (c.on_accent, c.accent_hover),
                (c.on_accent, c.accent_pressed),
                (Color32::WHITE, c.danger),
                (c.strong, c.selection),
                (c.muted, c.selection),
                (c.strong, c.hover),
            ] {
                let ratio = contrast(text, fill);
                assert!(
                    ratio >= 4.5,
                    "{theme:?}: {text:?} on {fill:?} is {ratio:.2}"
                );
            }
        }
    }

    #[test]
    fn the_terminal_background_matches_the_interface() {
        for theme in [Theme::Dark, Theme::Light] {
            let bg = palette(theme).background;
            assert_eq!(
                Color32::from_rgb(bg.r, bg.g, bg.b),
                theme_colors(theme).well
            );
        }
    }
}
