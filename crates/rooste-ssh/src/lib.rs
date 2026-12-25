//! rooste-ssh desktop application.

pub mod app;
pub mod box_drawing;
pub mod dialogs;
pub mod files;
pub mod fonts;
pub mod icons;
pub mod keys;
pub mod manager;
pub mod palette;
pub mod picker;
pub mod recording;
pub mod scripting;
pub mod secrets;
pub mod session;
pub mod tab;
pub mod terminal_view;
pub mod theme;
pub mod tmux;
pub mod tools;
pub mod update;
pub mod widgets;

pub use app::RoosteApp;
