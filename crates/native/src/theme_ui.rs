//! The resolved palette the renderer draws with. Kept as a re-export so the
//! single source of truth lives in the GUI-free `view` core.

pub use view::palette::{Palette, resolve};
