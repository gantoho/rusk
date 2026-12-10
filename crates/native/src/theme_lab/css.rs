//! Token ↔ CSS custom property mapping for the theme lab.
//!
//! The lab page is plain HTML/CSS/JS. It never knows the theme file format: the
//! server hands it one custom property per token, and edits come back as a
//! stylesheet. This module owns both directions so the mapping stays in sync
//! with [`crate::theme_fields::FIELDS`] (the registry the native studio also uses).
//!
//! Only tokens the theme model actually stores are mapped. Unknown declarations
//! are reported as warnings instead of being silently dropped; invalid values
//! are reported as errors and leave the previous value in place.

use theme::{Color, Theme};

use crate::theme_fields::{FIELDS, group_title};

/// Upper bound on the stylesheet a preview request may carry.
pub const MAX_CSS: usize = 256 * 1024;

/// A single editable token, as presented to the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The custom property name, including the leading `--`.
    pub name: String,
    /// The current value: `#rrggbb[aa]` for colours, a number for metrics.
    pub value: String,
    /// `"color"` or `"number"`; the page picks the matching control.
    pub kind: &'static str,
    /// Group key, used to build inspector sections.
    pub group: &'static str,
    /// Row label shown in the inspector.
    pub label: String,
    /// `"px"` or empty; number entries append it when writing CSS.
    pub unit: &'static str,
}

/// A problem found while parsing a stylesheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub name: String,
    pub message: String,
    /// Warnings do not block preview; errors mean a value was ignored.
    pub warning: bool,
}

impl Diagnostic {
    fn warning(name: &str, message: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            message: message.into(),
            warning: true,
        }
    }

    fn error(name: &str, message: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            message: message.into(),
            warning: false,
        }
    }
}

/// Metrics and fonts exposed as CSS variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Num {
    Radius,
    CardRadius,
    SidebarWidth,
    PaddingX,
    PaddingTop,
    PaddingBottom,
    ScrollbarWidth,
    ScrollbarGutter,
    ScrollbarMinThumb,
    FontSize,
    LineHeight,
}

const NUMBERS: &[Num] = &[
    Num::Radius,
    Num::CardRadius,
    Num::SidebarWidth,
    Num::PaddingX,
    Num::PaddingTop,
    Num::PaddingBottom,
    Num::ScrollbarWidth,
    Num::ScrollbarGutter,
    Num::ScrollbarMinThumb,
    Num::FontSize,
    Num::LineHeight,
];

impl Num {
    fn name(self) -> &'static str {
        match self {
            Self::Radius => "--metrics-radius",
            Self::CardRadius => "--metrics-card-radius",
            Self::SidebarWidth => "--metrics-sidebar-width",
            Self::PaddingX => "--metrics-content-padding-x",
            Self::PaddingTop => "--metrics-content-padding-top",
            Self::PaddingBottom => "--metrics-content-padding-bottom",
            Self::ScrollbarWidth => "--metrics-scrollbar-width",
            Self::ScrollbarGutter => "--metrics-scrollbar-gutter",
            Self::ScrollbarMinThumb => "--metrics-scrollbar-min-thumb",
            Self::FontSize => "--fonts-size",
            Self::LineHeight => "--fonts-line-height",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Radius => "圆角",
            Self::CardRadius => "卡片圆角",
            Self::SidebarWidth => "侧栏宽度",
            Self::PaddingX => "内容左右内边距",
            Self::PaddingTop => "内容上内边距",
            Self::PaddingBottom => "内容下内边距",
            Self::ScrollbarWidth => "滚动条宽度",
            Self::ScrollbarGutter => "滚动条留白",
            Self::ScrollbarMinThumb => "滚动条最小滑块",
            Self::FontSize => "正文字号",
            Self::LineHeight => "行高倍数",
        }
    }

    fn group(self) -> &'static str {
        match self {
            Self::FontSize | Self::LineHeight => "fonts",
            _ => "metrics",
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Self::LineHeight => "",
            _ => "px",
        }
    }

    /// Bounds mirror `theme::loader`'s validation, so the lab can never write a
    /// file the loader would reject.
    fn bounds(self) -> (f32, f32) {
        match self {
            Self::Radius | Self::CardRadius | Self::PaddingX => (0.0, 999.0),
            Self::PaddingTop | Self::PaddingBottom => (0.0, 999.0),
            Self::SidebarWidth => (160.0, 480.0),
            Self::ScrollbarWidth => (1.0, 40.0),
            Self::ScrollbarGutter => (0.0, 80.0),
            Self::ScrollbarMinThumb => (1.0, 999.0),
            Self::FontSize => (8.0, 48.0),
            Self::LineHeight => (1.0, 3.0),
        }
    }

    fn get(self, theme: &Theme) -> f32 {
        match self {
            Self::Radius => theme.metrics.radius,
            Self::CardRadius => theme.metrics.card_radius,
            Self::SidebarWidth => theme.metrics.sidebar_width,
            Self::PaddingX => theme.metrics.content_padding_x,
            Self::PaddingTop => theme.metrics.content_padding_top,
            Self::PaddingBottom => theme.metrics.content_padding_bottom,
            Self::ScrollbarWidth => theme.metrics.scrollbar_width,
            Self::ScrollbarGutter => theme.metrics.scrollbar_gutter,
            Self::ScrollbarMinThumb => theme.metrics.scrollbar_min_thumb,
            Self::FontSize => theme.fonts.size,
            Self::LineHeight => theme.fonts.line_height,
        }
    }

    fn set(self, theme: &mut Theme, value: f32) {
        match self {
            Self::Radius => theme.metrics.radius = value,
            Self::CardRadius => theme.metrics.card_radius = value,
            Self::SidebarWidth => theme.metrics.sidebar_width = value,
            Self::PaddingX => theme.metrics.content_padding_x = value,
            Self::PaddingTop => theme.metrics.content_padding_top = value,
            Self::PaddingBottom => theme.metrics.content_padding_bottom = value,
            Self::ScrollbarWidth => theme.metrics.scrollbar_width = value,
            Self::ScrollbarGutter => theme.metrics.scrollbar_gutter = value,
            Self::ScrollbarMinThumb => theme.metrics.scrollbar_min_thumb = value,
            Self::FontSize => theme.fonts.size = value,
            Self::LineHeight => theme.fonts.line_height = value,
        }
    }

    fn by_name(name: &str) -> Option<Self> {
        NUMBERS.iter().copied().find(|number| number.name() == name)
    }
}

/// `shell.window_bg` → `--shell-window-bg`.
fn var_name(key: &str) -> String {
    format!("--{}", key.replace(['.', '_'], "-"))
}

fn group_title_for(group: &str) -> &'static str {
    match group {
        "metrics" => "度量",
        "fonts" => "字体",
        other => group_title(other),
    }
}

fn format_number(value: f32, unit: &str) -> String {
    format!("{value}{unit}")
}

/// Every token as a value the page can display and edit.
pub fn entries(theme: &Theme) -> Vec<Entry> {
    let mut entries = Vec::with_capacity(FIELDS.len() + NUMBERS.len());
    for field in FIELDS {
        entries.push(Entry {
            name: var_name(field.key),
            value: field.effective(theme).to_hex(),
            kind: "color",
            group: field.group,
            label: field.key.to_owned(),
            unit: "",
        });
    }
    for number in NUMBERS {
        entries.push(Entry {
            name: number.name().to_owned(),
            value: format_number(number.get(theme), ""),
            kind: "number",
            group: number.group(),
            label: number.label().to_owned(),
            unit: number.unit(),
        });
    }
    entries
}

/// Serialise every token as a declarations-only stylesheet.
pub fn to_css(theme: &Theme) -> String {
    let mut css = String::new();
    let mut group = "";
    for entry in entries(theme) {
        if entry.group != group {
            group = entry.group;
            css.push_str(&format!("/* {} */\n", group_title_for(group)));
        }
        let unit = if entry.kind == "number" {
            entry.unit
        } else {
            ""
        };
        css.push_str(&format!("{}: {}{};\n", entry.name, entry.value, unit));
    }
    css
}

/// A custom property map, ready to be sent as JSON.
pub fn vars(theme: &Theme) -> Vec<(String, String)> {
    entries(theme)
        .into_iter()
        .map(|entry| {
            let value = if entry.kind == "number" {
                format!("{}{}", entry.value, entry.unit)
            } else {
                entry.value
            };
            (entry.name, value)
        })
        .collect()
}

/// Apply a declarations-only stylesheet on top of `theme`.
///
/// Valid tokens are applied even when other declarations fail, so a single
/// half-typed hex value does not freeze the whole preview.
pub fn apply(theme: &mut Theme, css: &str) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for statement in statements(css) {
        let (name, value) = match statement.split_once(':') {
            Some((name, value)) => (name.trim(), value.trim()),
            None => continue,
        };
        if !name.starts_with("--") || value.is_empty() {
            continue;
        }
        let value = value.trim_end_matches(['}', '{']).trim();
        if value.is_empty() {
            continue;
        }

        if let Some(field) = FIELDS.iter().find(|field| var_name(field.key) == name) {
            match Color::from_hex(value) {
                Ok(color) => field.set(theme, color),
                Err(error) => diagnostics.push(Diagnostic::error(name, error)),
            }
            continue;
        }

        if let Some(number) = Num::by_name(name) {
            match parse_number(value) {
                Some(parsed) => {
                    let (min, max) = number.bounds();
                    if !(min..=max).contains(&parsed) {
                        diagnostics.push(Diagnostic::error(
                            name,
                            format!("{parsed} 超出允许范围 {min}..={max}"),
                        ));
                    } else {
                        number.set(theme, parsed);
                    }
                }
                None => {
                    diagnostics.push(Diagnostic::error(name, format!("无法解析数值 `{value}`")))
                }
            }
            continue;
        }

        diagnostics.push(Diagnostic::warning(name, "未知变量，已忽略"));
    }
    diagnostics
}

/// Split a stylesheet into `name: value` statements, discarding comments and
/// blocks. Values are returned verbatim (including any unit suffix).
fn statements(css: &str) -> Vec<String> {
    let mut cleaned = String::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            while let Some(inner) = chars.next() {
                if inner == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }

    cleaned
        .split(';')
        .map(str::trim)
        .filter(|statement| statement.starts_with("--") && statement.contains(':'))
        .map(str::to_owned)
        .collect()
}

fn parse_number(value: &str) -> Option<f32> {
    let value = value.trim();
    let value = value.strip_suffix("px").unwrap_or(value).trim();
    let parsed: f32 = value.parse().ok()?;
    parsed.is_finite().then_some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_names_replace_separators() {
        assert_eq!(var_name("shell.window_bg"), "--shell-window-bg");
        assert_eq!(
            var_name("button.primary_hover_bg"),
            "--button-primary-hover-bg"
        );
    }

    #[test]
    fn every_colour_token_is_exported_exactly_once() {
        let theme = Theme::default();
        let entries = entries(&theme);
        let colors = entries.iter().filter(|entry| entry.kind == "color").count();
        assert_eq!(colors, FIELDS.len());
        let mut names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total);
    }

    #[test]
    fn stylesheet_round_trips_through_the_mapping() {
        let source = Theme::builtin_light();
        let css = to_css(&source);

        let mut target = Theme::default();
        let diagnostics = apply(&mut target, &css);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");

        for field in FIELDS {
            // Colours that are derived (for example `accent.lighten`) never had
            // an exact byte value; the stylesheet round trip quantises to hex.
            assert_eq!(
                field.effective(&target).to_hex(),
                field.effective(&source).to_hex(),
                "{}",
                field.key
            );
        }
        for number in NUMBERS {
            assert_eq!(
                number.get(&target),
                number.get(&source),
                "{}",
                number.name()
            );
        }
    }

    #[test]
    fn unknown_variables_are_warnings() {
        let mut theme = Theme::default();
        let diagnostics = apply(&mut theme, "--mystery-token: #ffffff;");
        assert_eq!(diagnostics.len(), 1);
        assert!(diagnostics[0].warning);
        assert_eq!(diagnostics[0].name, "--mystery-token");
    }

    #[test]
    fn malformed_colour_keeps_the_previous_value() {
        let mut theme = Theme::default();
        let before = theme.colors.shell.accent;
        let diagnostics = apply(&mut theme, "--shell-accent: not-a-colour;");
        assert_eq!(theme.colors.shell.accent, before);
        assert_eq!(diagnostics.len(), 1);
        assert!(!diagnostics[0].warning);
    }

    #[test]
    fn out_of_range_metrics_are_rejected() {
        let mut theme = Theme::default();
        let before = theme.metrics.sidebar_width;
        let diagnostics = apply(&mut theme, "--metrics-sidebar-width: 9999px;");
        assert_eq!(theme.metrics.sidebar_width, before);
        assert_eq!(diagnostics.len(), 1);
        assert!(!diagnostics[0].warning);
    }

    #[test]
    fn numbers_accept_px_and_bare_values() {
        let mut theme = Theme::default();
        apply(
            &mut theme,
            "--metrics-radius: 4px; --fonts-line-height: 1.5;",
        );
        assert_eq!(theme.metrics.radius, 4.0);
        assert_eq!(theme.fonts.line_height, 1.5);
    }

    #[test]
    fn comments_and_blocks_are_ignored() {
        let diagnostics = apply(
            &mut Theme::default(),
            "/* note */ :root { --shell-accent: #123456; }",
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }
}
