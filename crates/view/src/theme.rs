//! The two fixed appearances supported by the application: Dark and Light.
//!
//! There are no external theme files, token editors or runtime overrides.
//! Rendering still needs a palette and typography schedule, so the two
//! built-in palettes live here as plain values and the rest of the program
//! reads them through [`Appearance::theme`].

/// A colour with normalised `f32` channels in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// Parse `#RRGGBB` or `#RRGGBBAA`.
    pub fn from_hex(value: &str) -> Result<Self, String> {
        let digits = value.strip_prefix('#').unwrap_or(value);
        if digits.len() != 6 && digits.len() != 8 {
            return Err(format!(
                "invalid color `{value}`: expected #RRGGBB or #RRGGBBAA"
            ));
        }
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(format!(
                "invalid color `{value}`: expected hexadecimal digits"
            ));
        }
        let channel = |index: usize| -> f32 {
            let byte =
                u8::from_str_radix(&digits[index..index + 2], 16).expect("checked hex digits");
            f32::from(byte) / 255.0
        };
        Ok(Self {
            r: channel(0),
            g: channel(2),
            b: channel(4),
            a: if digits.len() == 8 { channel(6) } else { 1.0 },
        })
    }

    /// Format as `#rrggbb`, or `#rrggbbaa` when translucent.
    #[must_use]
    pub fn to_hex(self) -> String {
        let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        if self.a >= 1.0 {
            format!(
                "#{:02x}{:02x}{:02x}",
                channel(self.r),
                channel(self.g),
                channel(self.b)
            )
        } else {
            format!(
                "#{:02x}{:02x}{:02x}{:02x}",
                channel(self.r),
                channel(self.g),
                channel(self.b),
                channel(self.a)
            )
        }
    }
}

fn hex(value: &str) -> Color {
    Color::from_hex(value).expect("built-in appearance colors are valid")
}

/// Fixed typography. Family values are the shell's default platform faces.
#[derive(Debug, Clone, PartialEq)]
pub struct Fonts {
    pub ui_family: Option<String>,
    pub mono_family: Option<String>,
    pub size: f32,
    pub line_height: f32,
}

/// Fixed spacing and shape metrics.
#[derive(Debug, Clone, PartialEq)]
pub struct Metrics {
    pub radius: f32,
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
#[derive(Debug, Clone, Copy, PartialEq)]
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
    pub ink: Color,
}

/// Editor surface colours.
#[derive(Debug, Clone, Copy, PartialEq)]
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
    pub code_comment: Color,
    pub code_keyword: Color,
    pub code_string: Color,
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
    pub highlight: Color,
    pub scroll_track: Color,
    pub scroll_thumb: Color,
    pub scroll_thumb_active: Color,
}

/// Every colour in one fixed appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colors {
    pub shell: Shell,
    pub editor: Editor,
    /// Heading colours for levels 1 through 6.
    pub heading: [Color; 6],
}

/// A resolved appearance: fixed typography, metrics and colours.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub fonts: Fonts,
    pub metrics: Metrics,
    pub colors: Colors,
}

/// The only two appearances the app offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Appearance {
    #[default]
    Dark,
    Light,
}

impl Appearance {
    #[must_use]
    pub fn theme(self) -> Theme {
        match self {
            Self::Dark => Theme::dark(),
            Self::Light => Theme::light(),
        }
    }

    #[must_use]
    pub fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "暗黑主题",
            Self::Light => "明亮主题",
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

impl Theme {
    #[must_use]
    pub fn dark() -> Self {
        Self {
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
            },
        }
    }

    #[must_use]
    pub fn light() -> Self {
        Self {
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
            },
            ..Self::dark()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_appearances_have_distinct_surfaces() {
        let dark = Theme::dark();
        let light = Theme::light();
        assert_ne!(
            dark.colors.editor.background,
            light.colors.editor.background
        );
        assert!(dark.colors.editor.background.r < 0.2);
        assert!(light.colors.editor.background.r > 0.9);
        assert_eq!(dark.fonts, light.fonts);
        assert_eq!(dark.metrics, light.metrics);
    }

    #[test]
    fn toggling_switches_between_dark_and_light() {
        assert_eq!(Appearance::Dark.toggled(), Appearance::Light);
        assert_eq!(Appearance::Light.toggled(), Appearance::Dark);
        assert_eq!(Appearance::default(), Appearance::Dark);
    }

    #[test]
    fn hex_colors_include_alpha_only_when_needed() {
        assert_eq!(Color::rgb(1.0, 0.0, 0.0).to_hex(), "#ff0000");
        assert_eq!(Color::rgba(0.0, 0.0, 1.0, 0.5).to_hex(), "#0000ff80");
        assert!(Color::from_hex("#12345").is_err());
    }
}
