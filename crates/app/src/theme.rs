//! Shared shell palette.
//!
//! The editor owns its own richer color set; this module is the flat palette the
//! chrome (sidebar, status bar, toolbar) draws from.

use iced::Color;

pub const WINDOW_BG: Color = Color::from_rgb(0.055, 0.062, 0.073);
pub const SIDEBAR_BG: Color = Color::from_rgb(0.078, 0.086, 0.102);
pub const TOOLBAR_BG: Color = Color::from_rgb(0.070, 0.078, 0.094);
pub const BORDER: Color = Color::from_rgb(0.145, 0.157, 0.180);
pub const TEXT: Color = Color::from_rgb(0.900, 0.910, 0.930);
pub const MUTED: Color = Color::from_rgb(0.520, 0.550, 0.610);
pub const SUBTLE: Color = Color::from_rgb(0.380, 0.410, 0.470);
pub const ACCENT: Color = Color::from_rgb(0.478, 0.635, 0.968);
pub const ACCENT_SOFT: Color = Color::from_rgba(0.478, 0.635, 0.968, 0.14);
pub const HOVER: Color = Color::from_rgb(0.110, 0.122, 0.145);
pub const PRESSED: Color = Color::from_rgb(0.135, 0.150, 0.178);
pub const CURRENT: Color = Color::from_rgb(0.120, 0.140, 0.180);
#[cfg(not(windows))]
pub const INK: Color = Color::from_rgb(0.055, 0.065, 0.085);
