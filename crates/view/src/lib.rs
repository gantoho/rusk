//! Rusk's editor view core.
//!
//! Everything the editing surface needs except the platform itself:
//!
//! * [`render`] turns the canonical source into display lines, wrapping rows
//!   and block decorations (the echo/projection mechanism);
//! * [`geometry`] maps between source bytes, display columns and screen points
//!   through a [`geometry::TextMeasure`] supplied by the shell;
//! * [`edit`] turns user intents (motions, deletions, structural edits, inline
//!   markers) into document changes.
//!
//! No GUI type is mentioned here. A shell provides text measurement, image
//! sizing and painting; the experience — where the caret lands, what deleting
//! a word does, how a block echoes itself — stays exactly the same.

pub mod edit;
pub mod geometry;
pub mod highlight;
pub mod paint;
pub mod palette;
pub mod render;

pub use edit::{Inline, Intent, Motion, Outcome};
pub use geometry::{
    TextMeasure, caret_point, cell_columns, ensure_visible, font_for, line_x, source_at,
};
pub use paint::{Editor, Frame, Hits, Shape};
pub use palette::Palette;
pub use render::{
    Cache, CodeTone, ImagePreview, Kind, Line, Rendered, Row, Rows, Run, Seg, Tone, Visual,
    VisualKind, Wrap, build, build_with_reveal, invalidate, line_index, rows, update,
    update_with_reveal,
};
