//! Rusk theme model.
//!
//! A theme is a flat set of semantic tokens (colours, fonts and a few metrics)
//! that every part of the UI draws from. The built-in dark palette lives in
//! [`Theme::default`]; external themes are parsed from TOML by [`load_str`] and
//! merged onto those defaults, so a theme only needs to override what differs.
//!
//! The crate deliberately has no GUI dependency: it can be exercised, validated
//! and published without creating a window.

mod color;
mod loader;
mod metrics;
mod model;
mod schema;

pub use color::Color;
pub use loader::{
    Format, LoadedTheme, Source, ThemeError, ThemeInfo, global_dir, list, load, load_file,
    load_str, project_dir, project_root, save_file, slug,
};
pub use metrics::{composite, contrast, contrast_warnings};
pub use model::{
    Buttons, Colors, Editor, Fonts, Inputs, Meta, Metrics, Regions, Shell, Sidebar, StatusBar,
    Tabs, Theme, Toolbar, Tree,
};
pub use schema::JSON_SCHEMA;

/// The theme schema version understood by this build.
pub const SCHEMA_VERSION: u32 = 1;
