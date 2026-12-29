//! Rusk's editor view core.
//!
//! Everything the editing surface needs except the platform itself:
//!
//! * [`render`] turns the canonical source into display lines, wrapping rows
//!   and block decorations (the echo/projection mechanism);
//! * [`geometry`] maps between source bytes, display columns and screen points
//!   through a [`geometry::TextMeasure`] supplied by the shell;
//! * [`edit`] turns user intents (motions, deletions, structural edits, inline
//!   markers) into document changes;
//! * [`layout`] and [`scroll`] hold the reading column and the scroll limits,
//!   so every shell shows and moves through the document identically;
//! * [`find`] keeps the find/replace session over the source bytes.
//!
//! No GUI type is mentioned here. A shell provides text measurement, image
//! sizing and painting; the experience — where the caret lands, what deleting
//! a word does, how a block echoes itself — stays exactly the same.

pub mod edit;
pub mod export;
pub mod find;
pub mod geometry;
pub mod highlight;
pub mod layout;
pub mod paint;
pub mod palette;
pub mod render;
pub mod scroll;
pub mod session;
pub mod text_field;
pub mod theme;

pub use edit::{Inline, Intent, Motion, NodeCommand, Outcome};
pub use geometry::{TextMeasure, caret_point, cell_columns, font_for, line_x, source_at};
pub use paint::{Editor, Frame, Hits, Shape};
pub use palette::Palette;
pub use render::{
    Cache, CodeTone, ImagePreview, Kind, Line, Rendered, Reveal, Row, Rows, Run, Seg, Tone, Visual,
    VisualKind, Wrap, build, build_with_reveal, invalidate, line_index, rows, update,
    update_with_reveal,
};
pub use scroll::Scrollbar;
pub use text_field::TextField;
pub use theme::{Appearance, Color, Theme};
