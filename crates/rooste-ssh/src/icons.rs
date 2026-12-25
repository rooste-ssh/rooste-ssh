//! Icons: a subset of Phosphor (`assets/fonts/phosphor-subset.ttf`).
//!
//! They live in their own font family. The characters are in a private-use
//! range that terminal programs also use (Powerline, Nerd Fonts), so they
//! must not end up in the terminal's fallback fonts.

use egui::{FontFamily, FontId, RichText};

pub const ADD: char = '\u{e3d4}';
pub const BROADCAST: char = '\u{e324}';
pub const CARET_DOWN: char = '\u{e136}';
pub const CARET_RIGHT: char = '\u{e13a}';
pub const CHECK: char = '\u{e184}';
pub const CLOSE: char = '\u{e4f6}';
pub const CONNECT: char = '\u{eb5a}';
pub const DELETE: char = '\u{e4a6}';
pub const DOWN: char = '\u{e03e}';
pub const DOWNLOAD: char = '\u{e20c}';
pub const DOWNLOAD_TO: char = '\u{e010}';
pub const ERROR: char = '\u{e4e2}';
pub const FILE: char = '\u{e230}';
pub const FOLDER: char = '\u{e24a}';
pub const FOLDER_OPEN: char = '\u{e256}';
pub const IMPORT: char = '\u{e5dc}';
pub const INFO: char = '\u{e2ce}';
pub const LOGGING: char = '\u{e23a}';
pub const NETWORK: char = '\u{edde}';
pub const NEW_FOLDER: char = '\u{e25e}';
pub const PAUSE: char = '\u{e39e}';
pub const RECORDING: char = '\u{e3ee}';
pub const REFRESH: char = '\u{e036}';
pub const RENAME: char = '\u{e3b4}';
pub const SEARCH: char = '\u{e30c}';
pub const SERIAL: char = '\u{e956}';
pub const SETTINGS: char = '\u{e270}';
pub const SIDEBAR: char = '\u{ec24}';
pub const SPLIT_DOWN: char = '\u{e5a2}';
pub const SPLIT_RIGHT: char = '\u{e546}';
pub const TERMINAL: char = '\u{e47e}';
pub const UP: char = '\u{e08e}';
pub const UPLOAD: char = '\u{e4c0}';
pub const UPLOAD_FOLDER: char = '\u{ee52}';
pub const WARNING: char = '\u{e4e0}';

/// Every icon, to check that the font has them.
pub const ALL: &[char] = &[
    ADD,
    BROADCAST,
    CARET_DOWN,
    CARET_RIGHT,
    CHECK,
    CLOSE,
    CONNECT,
    DELETE,
    DOWN,
    DOWNLOAD,
    DOWNLOAD_TO,
    ERROR,
    FILE,
    FOLDER,
    FOLDER_OPEN,
    IMPORT,
    INFO,
    LOGGING,
    NETWORK,
    NEW_FOLDER,
    PAUSE,
    RECORDING,
    REFRESH,
    RENAME,
    SEARCH,
    SERIAL,
    SETTINGS,
    SIDEBAR,
    SPLIT_DOWN,
    SPLIT_RIGHT,
    TERMINAL,
    UP,
    UPLOAD,
    UPLOAD_FOLDER,
    WARNING,
];

pub fn family() -> FontFamily {
    FontFamily::Name("icons".into())
}

pub fn font(size: f32) -> FontId {
    FontId::new(size, family())
}

pub fn text(icon: char, size: f32) -> RichText {
    RichText::new(icon).font(font(size))
}
