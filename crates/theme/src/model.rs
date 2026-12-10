//! Token model and the built-in dark palette.
//!
//! [`Theme::default`] is the single source of truth for the built-in dark
//! theme. Its values reproduce the palette that was previously hard-coded in
//! the application, so adopting the theme system is visually a no-op.

use serde::Serialize;

use crate::Color;

/// A built-in palette colour. The literals below are compile-time constants;
/// parsing them here keeps the table readable and verifies the syntax.
fn hex(value: &str) -> Color {
    Color::from_hex(value).expect("built-in theme colours are valid")
}

/// Descriptive metadata carried by a theme file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Meta {
    /// Display name, also used for `--theme <name>` lookups.
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The theme this one inherits from, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extends: Option<String>,
}

/// Font tokens. A missing family means "use the platform default".
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Fonts {
    /// Menu bar, sidebar and status bar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_family: Option<String>,
    /// Editor body text; missing glyphs fall back automatically.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mono_family: Option<String>,
    /// Editor font size in logical pixels.
    pub size: f32,
    /// Line height as a multiple of the font size.
    pub line_height: f32,
}

/// Spacing and shape tokens.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Metrics {
    /// Corner radius of controls.
    pub radius: f32,
    /// Corner radius of cards and floating panels.
    pub card_radius: f32,
    pub sidebar_width: f32,
    pub content_padding_x: f32,
    pub content_padding_top: f32,
    pub content_padding_bottom: f32,
    pub scrollbar_width: f32,
    pub scrollbar_gutter: f32,
    pub scrollbar_min_thumb: f32,
}

/// Window chrome colours.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Shell {
    pub window_bg: Color,
    pub sidebar_bg: Color,
    pub toolbar_bg: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub subtle: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub hover: Color,
    pub pressed: Color,
    pub current: Color,
    /// Text drawn on top of an accent-filled control.
    pub ink: Color,
}

/// Editor surface colours.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Editor {
    pub background: Color,
    pub text: Color,
    pub bold: Color,
    pub emphasis: Color,
    pub caret: Color,
    pub selection: Color,
    pub syntax: Color,
    pub code: Color,
    pub code_bg: Color,
    /// Comments in fenced code blocks.
    pub code_comment: Color,
    /// Language keywords in fenced code blocks.
    pub code_keyword: Color,
    /// String and character literals in fenced code blocks.
    pub code_string: Color,
    /// Numeric literals in fenced code blocks.
    pub code_number: Color,
    pub link: Color,
    pub card_bg: Color,
    pub card_border: Color,
    pub rule: Color,
    pub image: Color,
    pub bullet: Color,
    pub quote_bar: Color,
    pub quote_bg: Color,
    pub table_header_bg: Color,
    pub table_rule: Color,
    pub strike: Color,
    /// Background of `==highlighted==` text.
    pub highlight: Color,
    pub scroll_track: Color,
    pub scroll_thumb: Color,
    pub scroll_thumb_active: Color,
}

/// Sidebar chrome colours. Every field is an optional override: `None` falls
/// back to the matching shell token, so `shell.*` still drives the whole app.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Sidebar {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hover_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<Color>,
}

impl Sidebar {
    pub fn is_empty(&self) -> bool {
        self.background.is_none()
            && self.text.is_none()
            && self.muted.is_none()
            && self.hover_bg.is_none()
            && self.selected_bg.is_none()
            && self.selected_text.is_none()
            && self.border.is_none()
    }
}

/// Menu bar colours. `None` inherits from the shell.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Toolbar {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<Color>,
}

impl Toolbar {
    pub fn is_empty(&self) -> bool {
        self.background.is_none()
            && self.text.is_none()
            && self.muted.is_none()
            && self.border.is_none()
    }
}

/// Status-bar colours. `None` inherits from the shell.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct StatusBar {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<Color>,
}

impl StatusBar {
    pub fn is_empty(&self) -> bool {
        self.background.is_none()
            && self.text.is_none()
            && self.muted.is_none()
            && self.accent.is_none()
            && self.border.is_none()
    }
}

/// Sidebar tab-strip colours. `None` inherits from the sidebar or shell.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Tabs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hover_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<Color>,
}

impl Tabs {
    pub fn is_empty(&self) -> bool {
        self.background.is_none()
            && self.text.is_none()
            && self.active_text.is_none()
            && self.active_bg.is_none()
            && self.hover_bg.is_none()
            && self.border.is_none()
    }
}

/// File-tree and outline colours. `None` inherits from the sidebar or shell.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Tree {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hover_bg: Option<Color>,
}

impl Tree {
    pub fn is_empty(&self) -> bool {
        self.background.is_none()
            && self.text.is_none()
            && self.muted.is_none()
            && self.selected_text.is_none()
            && self.selected_bg.is_none()
            && self.hover_bg.is_none()
    }
}

/// Text-input colours. `None` inherits from the shell or editor.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Inputs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_border: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<Color>,
}

impl Inputs {
    pub fn is_empty(&self) -> bool {
        self.background.is_none()
            && self.text.is_none()
            && self.placeholder.is_none()
            && self.border.is_none()
            && self.focus_border.is_none()
            && self.selection.is_none()
    }
}

/// Button colours. `None` inherits from the shell.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Buttons {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hover_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pressed_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_text: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_hover_bg: Option<Color>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_pressed_bg: Option<Color>,
}

impl Buttons {
    pub fn is_empty(&self) -> bool {
        self.background.is_none()
            && self.text.is_none()
            && self.border.is_none()
            && self.hover_bg.is_none()
            && self.pressed_bg.is_none()
            && self.primary_bg.is_none()
            && self.primary_text.is_none()
            && self.primary_hover_bg.is_none()
            && self.primary_pressed_bg.is_none()
    }
}

/// Optional per-region overrides layered on top of the shell tokens.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct Regions {
    #[serde(skip_serializing_if = "Sidebar::is_empty")]
    pub sidebar: Sidebar,
    #[serde(skip_serializing_if = "Toolbar::is_empty")]
    pub toolbar: Toolbar,
    #[serde(skip_serializing_if = "StatusBar::is_empty")]
    pub status_bar: StatusBar,
    #[serde(skip_serializing_if = "Tabs::is_empty")]
    pub tabs: Tabs,
    #[serde(skip_serializing_if = "Tree::is_empty")]
    pub tree: Tree,
    #[serde(skip_serializing_if = "Inputs::is_empty")]
    pub input: Inputs,
    #[serde(skip_serializing_if = "Buttons::is_empty")]
    pub button: Buttons,
}

impl Regions {
    pub fn is_empty(&self) -> bool {
        self.sidebar.is_empty()
            && self.toolbar.is_empty()
            && self.status_bar.is_empty()
            && self.tabs.is_empty()
            && self.tree.is_empty()
            && self.input.is_empty()
            && self.button.is_empty()
    }
}

/// Every colour token, grouped by the surface it belongs to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colors {
    pub shell: Shell,
    pub editor: Editor,
    /// Heading colours for levels 1 through 6.
    pub heading: [Color; 6],
    /// Per-region overrides; empty fields inherit from `shell`.
    pub regions: Regions,
}

/// A resolved theme: defaults plus whatever a theme file overrode.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub meta: Meta,
    pub fonts: Fonts,
    pub metrics: Metrics,
    pub colors: Colors,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            meta: Meta {
                name: "Rusk Dark".to_owned(),
                author: None,
                version: None,
                extends: None,
            },
            fonts: Fonts {
                ui_family: None,
                mono_family: None,
                size: 15.0,
                line_height: 1.65,
            },
            metrics: Metrics {
                radius: 8.0,
                card_radius: 12.0,
                sidebar_width: 248.0,
                content_padding_x: 48.0,
                content_padding_top: 20.0,
                content_padding_bottom: 48.0,
                scrollbar_width: 5.0,
                scrollbar_gutter: 14.0,
                scrollbar_min_thumb: 36.0,
            },
            colors: Colors {
                // A near-neutral charcoal surface: the chrome stays quiet so the
                // document is the only thing that draws the eye. Blue is reserved
                // for the caret, links and the single primary action.
                shell: Shell {
                    window_bg: hex("#1a1a1a"),
                    sidebar_bg: hex("#171717"),
                    toolbar_bg: hex("#171717"),
                    border: hex("#2b2b2b"),
                    text: hex("#e9e9e9"),
                    muted: hex("#9c9c9c"),
                    subtle: hex("#6d6d6d"),
                    accent: hex("#4766f0"),
                    accent_soft: hex("#4766f026"),
                    hover: hex("#232323"),
                    pressed: hex("#2a2a2a"),
                    current: hex("#303030"),
                    ink: hex("#ffffff"),
                },
                editor: Editor {
                    background: hex("#1c1c1c"),
                    text: hex("#e8e8e8"),
                    bold: hex("#f2f2f2"),
                    emphasis: hex("#c3b5f0"),
                    caret: hex("#4766f0"),
                    selection: hex("#4766f042"),
                    syntax: hex("#7c7c7c"),
                    code: hex("#d8a57c"),
                    code_bg: hex("#ffffff10"),
                    code_comment: hex("#7d7d7d"),
                    code_keyword: hex("#92b4ff"),
                    code_string: hex("#a8c98c"),
                    code_number: hex("#e0b083"),
                    link: hex("#8aa9ff"),
                    card_bg: hex("#212121"),
                    card_border: hex("#2e2e2e"),
                    rule: hex("#3a3a3a"),
                    image: hex("#ada0ef"),
                    bullet: hex("#8f8f8f"),
                    quote_bar: hex("#4a4a4a"),
                    quote_bg: hex("#ffffff08"),
                    table_header_bg: hex("#232323"),
                    table_rule: hex("#2f2f2f"),
                    strike: hex("#8f8f8f"),
                    highlight: hex("#e3b34140"),
                    scroll_track: hex("#ffffff08"),
                    scroll_thumb: hex("#ffffff1f"),
                    scroll_thumb_active: hex("#ffffff3d"),
                },
                heading: [
                    hex("#f5f5f5"),
                    hex("#ededed"),
                    hex("#e1e1e1"),
                    hex("#d1d1d1"),
                    hex("#bfbfbf"),
                    hex("#a9a9a9"),
                ],
                regions: Regions::default(),
            },
        }
    }
}

impl Theme {
    /// The default built-in theme.
    pub fn builtin_dark() -> Self {
        Self::default()
    }

    /// A light built-in theme for bright rooms and projection.
    pub fn builtin_light() -> Self {
        Self {
            meta: Meta {
                name: "Rusk Light".to_owned(),
                author: None,
                version: None,
                extends: None,
            },
            colors: Colors {
                shell: Shell {
                    window_bg: hex("#f6f6f6"),
                    sidebar_bg: hex("#f0f0f0"),
                    toolbar_bg: hex("#f6f6f6"),
                    border: hex("#e2e2e2"),
                    text: hex("#1d1d1d"),
                    muted: hex("#636363"),
                    subtle: hex("#949494"),
                    accent: hex("#4766f0"),
                    accent_soft: hex("#4766f01f"),
                    hover: hex("#eaeaea"),
                    pressed: hex("#e2e2e2"),
                    current: hex("#e6e9f5"),
                    ink: hex("#ffffff"),
                },
                editor: Editor {
                    background: hex("#ffffff"),
                    text: hex("#1f1f1f"),
                    bold: hex("#0d0d0d"),
                    emphasis: hex("#6746bd"),
                    caret: hex("#4766f0"),
                    selection: hex("#4766f033"),
                    syntax: hex("#8b8b8b"),
                    code: hex("#a4561f"),
                    code_bg: hex("#a4561f14"),
                    code_comment: hex("#8a8a8a"),
                    code_keyword: hex("#7048b6"),
                    code_string: hex("#3f7a3a"),
                    code_number: hex("#9a5a1c"),
                    link: hex("#2a5cd6"),
                    card_bg: hex("#f6f6f6"),
                    card_border: hex("#e2e2e2"),
                    rule: hex("#d6d6d6"),
                    image: hex("#6f57c4"),
                    bullet: hex("#7c7c7c"),
                    quote_bar: hex("#c6c6c6"),
                    quote_bg: hex("#00000006"),
                    table_header_bg: hex("#f1f1f1"),
                    table_rule: hex("#dfdfdf"),
                    strike: hex("#707070"),
                    highlight: hex("#f6df6a66"),
                    scroll_track: hex("#00000008"),
                    scroll_thumb: hex("#00000026"),
                    scroll_thumb_active: hex("#0000004d"),
                },
                heading: [
                    hex("#121212"),
                    hex("#1d1d1d"),
                    hex("#2c2c2c"),
                    hex("#3b3b3b"),
                    hex("#4b4b4b"),
                    hex("#5f5f5f"),
                ],
                regions: Regions::default(),
            },
            ..Self::default()
        }
    }

    /// Resolve a built-in theme by name (`builtin:dark`, `dark`, its display
    /// name, or the same for light). Returns `None` for anything not built in.
    pub fn builtin(name: &str) -> Option<Self> {
        match name.trim() {
            "builtin:dark" | "dark" | "Rusk Dark" => Some(Self::builtin_dark()),
            "builtin:light" | "light" | "Rusk Light" => Some(Self::builtin_light()),
            _ => None,
        }
    }
}
