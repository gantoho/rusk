//! The JSON Schema shipped with the crate, for editor autocomplete.

/// Schema describing a theme file (TOML and JSON share the same shape).
pub const JSON_SCHEMA: &str = include_str!("../theme.schema.json");
