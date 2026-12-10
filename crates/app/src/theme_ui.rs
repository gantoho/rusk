//! The runtime view of a theme.
//!
//! [`theme`] stores colours as plain `f32` channels; widgets want `iced` types.
//! [`UiTheme`] performs that conversion once per install and keeps the result in
//! a process-wide slot, so every draw reads cheap `Copy` values instead of
//! re-parsing the model.

use std::sync::{Arc, OnceLock, RwLock};

use iced::{Color, Font};

use theme::{Color as TokenColor, Theme};

/// A thin, theme-coloured scrollbar shared by dialogs and side panels.
pub fn scrollbar_style(
    _theme: &iced::Theme,
    status: iced::widget::scrollable::Status,
) -> iced::widget::scrollable::Style {
    use iced::widget::{container, scrollable};
    use iced::{Border, Shadow, Vector};

    let hovered = matches!(
        status,
        scrollable::Status::Hovered {
            is_vertical_scrollbar_hovered: true,
            ..
        } | scrollable::Status::Dragged {
            is_vertical_scrollbar_dragged: true,
            ..
        }
    );
    let editor = ui().editor;
    let thumb = if hovered {
        editor.scroll_thumb_active
    } else {
        editor.scroll_thumb
    };
    let rail = scrollable::Rail {
        background: Some(iced::Color::TRANSPARENT.into()),
        border: Border {
            color: iced::Color::TRANSPARENT,
            width: 0.0,
            radius: iced::border::Radius::from(999.0),
        },
        scroller: scrollable::Scroller {
            background: thumb.into(),
            border: Border {
                color: iced::Color::TRANSPARENT,
                width: 0.0,
                radius: iced::border::Radius::from(999.0),
            },
        },
    };

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: ui().shell.pressed.into(),
            border: Border {
                color: editor.card_border,
                width: 1.0,
                radius: iced::border::Radius::from(999.0),
            },
            shadow: Shadow {
                color: iced::Color::from_rgba(0.0, 0.0, 0.0, 0.5),
                offset: Vector::ZERO,
                blur_radius: 2.0,
            },
            icon: ui().shell.muted,
        },
    }
}

/// A slim vertical scrollbar that occupies its own strip beside the content.
pub fn thin_scrollbar() -> iced::widget::scrollable::Direction {
    use iced::widget::scrollable::{Direction, Scrollbar};

    Direction::Vertical(Scrollbar::new().width(6.0).scroller_width(4.0).spacing(8.0))
}

/// Window-chrome colours, converted for iced.
#[derive(Debug, Clone, Copy)]
pub struct ShellUi {
    pub window_bg: Color,
    pub toolbar_bg: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub subtle: Color,
    pub accent: Color,
    pub hover: Color,
    pub pressed: Color,
    pub current: Color,
}

/// Editor-surface colours, converted for iced.
#[derive(Debug, Clone, Copy)]
pub struct EditorUi {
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

impl EditorUi {
    /// The caret colour at a custom opacity, for its soft glow.
    pub fn caret_alpha(&self, alpha: f32) -> Color {
        Color {
            a: alpha,
            ..self.caret
        }
    }
}

/// Sidebar colours, converted for iced.
#[derive(Debug, Clone, Copy)]
pub struct SidebarUi {
    pub background: Color,
    pub muted: Color,
    pub border: Color,
}

/// Tab-strip colours, converted for iced.
#[derive(Debug, Clone, Copy)]
pub struct TabsUi {
    pub background: Color,
    pub text: Color,
    pub active_text: Color,
    pub active_bg: Color,
    pub hover_bg: Color,
    pub border: Color,
}

/// File-tree and outline colours, converted for iced.
#[derive(Debug, Clone, Copy)]
pub struct TreeUi {
    pub background: Color,
    pub text: Color,
    pub muted: Color,
    pub selected_text: Color,
    pub selected_bg: Color,
    pub hover_bg: Color,
}

/// Menu bar colours, converted for iced.
#[derive(Debug, Clone, Copy)]
pub struct ToolbarUi {
    pub background: Color,
    pub text: Color,
    pub muted: Color,
    pub border: Color,
}

/// Status-bar colours, converted for iced.
#[derive(Debug, Clone, Copy)]
pub struct StatusBarUi {
    pub background: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub border: Color,
}

/// Text-input colours, converted for iced.
#[derive(Debug, Clone, Copy)]
pub struct InputUi {
    pub background: Color,
    pub text: Color,
    pub placeholder: Color,
    pub border: Color,
    pub focus_border: Color,
    pub selection: Color,
}

/// Button colours, converted for iced.
#[derive(Debug, Clone, Copy)]
pub struct ButtonUi {
    pub background: Color,
    pub text: Color,
    pub border: Color,
    pub hover_bg: Color,
    pub pressed_bg: Color,
    pub primary_bg: Color,
    pub primary_text: Color,
    pub primary_hover_bg: Color,
    pub primary_pressed_bg: Color,
}

/// Spacing and shape values.
#[derive(Debug, Clone, Copy)]
pub struct MetricsUi {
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

/// Resolve an optional region override to an iced colour.
fn resolve(value: Option<TokenColor>, fallback: TokenColor) -> Color {
    value.unwrap_or(fallback).into_iced()
}

/// A resolved theme in the types widgets draw with.
#[derive(Debug, Clone)]
pub struct UiTheme {
    pub shell: ShellUi,
    pub editor: EditorUi,
    pub sidebar: SidebarUi,
    pub tabs: TabsUi,
    pub tree: TreeUi,
    pub toolbar: ToolbarUi,
    pub status_bar: StatusBarUi,
    pub input: InputUi,
    pub button: ButtonUi,
    pub heading: [Color; 6],
    /// Editor body font (monospace).
    pub font: Font,
    /// Menu bar, sidebar and status-bar font.
    pub ui_font: Font,
    pub font_size: f32,
    pub line_height: f32,
    pub metrics: MetricsUi,
}

impl UiTheme {
    fn from_theme(theme: &Theme) -> Self {
        let colors = &theme.colors;
        let regions = &colors.regions;
        let shell = &colors.shell;
        let sidebar_bg = regions.sidebar.background.unwrap_or(shell.sidebar_bg);
        let tree_bg = regions.tree.background.unwrap_or(sidebar_bg);
        let accent = shell.accent;
        Self {
            shell: ShellUi {
                window_bg: colors.shell.window_bg.into_iced(),
                toolbar_bg: colors.shell.toolbar_bg.into_iced(),
                border: colors.shell.border.into_iced(),
                text: colors.shell.text.into_iced(),
                muted: colors.shell.muted.into_iced(),
                subtle: colors.shell.subtle.into_iced(),
                accent: colors.shell.accent.into_iced(),
                hover: colors.shell.hover.into_iced(),
                pressed: colors.shell.pressed.into_iced(),
                current: colors.shell.current.into_iced(),
            },
            editor: EditorUi {
                background: colors.editor.background.into_iced(),
                text: colors.editor.text.into_iced(),
                bold: colors.editor.bold.into_iced(),
                emphasis: colors.editor.emphasis.into_iced(),
                caret: colors.editor.caret.into_iced(),
                selection: colors.editor.selection.into_iced(),
                syntax: colors.editor.syntax.into_iced(),
                code: colors.editor.code.into_iced(),
                code_bg: colors.editor.code_bg.into_iced(),
                code_comment: colors.editor.code_comment.into_iced(),
                code_keyword: colors.editor.code_keyword.into_iced(),
                code_string: colors.editor.code_string.into_iced(),
                code_number: colors.editor.code_number.into_iced(),
                link: colors.editor.link.into_iced(),
                card_bg: colors.editor.card_bg.into_iced(),
                card_border: colors.editor.card_border.into_iced(),
                rule: colors.editor.rule.into_iced(),
                image: colors.editor.image.into_iced(),
                bullet: colors.editor.bullet.into_iced(),
                quote_bar: colors.editor.quote_bar.into_iced(),
                quote_bg: colors.editor.quote_bg.into_iced(),
                table_header_bg: colors.editor.table_header_bg.into_iced(),
                table_rule: colors.editor.table_rule.into_iced(),
                strike: colors.editor.strike.into_iced(),
                highlight: colors.editor.highlight.into_iced(),
                scroll_track: colors.editor.scroll_track.into_iced(),
                scroll_thumb: colors.editor.scroll_thumb.into_iced(),
                scroll_thumb_active: colors.editor.scroll_thumb_active.into_iced(),
            },
            sidebar: SidebarUi {
                background: sidebar_bg.into_iced(),
                muted: resolve(regions.sidebar.muted, shell.muted),
                border: resolve(regions.sidebar.border, shell.border),
            },
            tabs: TabsUi {
                background: resolve(regions.tabs.background, sidebar_bg),
                text: resolve(regions.tabs.text, shell.subtle),
                active_text: resolve(regions.tabs.active_text, shell.text),
                active_bg: resolve(regions.tabs.active_bg, shell.current),
                hover_bg: resolve(regions.tabs.hover_bg, shell.hover),
                border: resolve(regions.tabs.border, shell.border),
            },
            tree: TreeUi {
                background: tree_bg.into_iced(),
                text: resolve(regions.tree.text, shell.text),
                muted: resolve(regions.tree.muted, shell.muted),
                selected_text: resolve(regions.tree.selected_text, shell.text),
                selected_bg: resolve(regions.tree.selected_bg, shell.current),
                hover_bg: resolve(regions.tree.hover_bg, shell.hover),
            },
            toolbar: ToolbarUi {
                background: resolve(regions.toolbar.background, shell.toolbar_bg),
                text: resolve(regions.toolbar.text, shell.text),
                muted: resolve(regions.toolbar.muted, shell.subtle),
                border: resolve(regions.toolbar.border, shell.border),
            },
            status_bar: StatusBarUi {
                background: resolve(regions.status_bar.background, shell.toolbar_bg),
                text: resolve(regions.status_bar.text, shell.text),
                muted: resolve(regions.status_bar.muted, shell.subtle),
                accent: resolve(regions.status_bar.accent, shell.accent),
                border: resolve(regions.status_bar.border, shell.border),
            },
            input: InputUi {
                background: resolve(regions.input.background, colors.editor.card_bg),
                text: resolve(regions.input.text, shell.text),
                placeholder: resolve(regions.input.placeholder, shell.subtle),
                border: resolve(regions.input.border, shell.border),
                focus_border: resolve(regions.input.focus_border, shell.accent),
                selection: resolve(regions.input.selection, colors.editor.selection),
            },
            button: ButtonUi {
                background: resolve(regions.button.background, shell.hover),
                text: resolve(regions.button.text, shell.text),
                border: resolve(regions.button.border, shell.border),
                hover_bg: resolve(regions.button.hover_bg, shell.pressed),
                pressed_bg: resolve(regions.button.pressed_bg, shell.current),
                primary_bg: resolve(regions.button.primary_bg, accent),
                primary_text: resolve(regions.button.primary_text, shell.ink),
                primary_hover_bg: resolve(regions.button.primary_hover_bg, accent.lighten(0.18)),
                primary_pressed_bg: resolve(regions.button.primary_pressed_bg, accent.darken(0.18)),
            },
            heading: colors.heading.map(TokenColor::into_iced),
            font: named_font(&theme.fonts.mono_family, default_mono_font()),
            ui_font: named_font(&theme.fonts.ui_family, default_ui_font()),
            font_size: theme.fonts.size,
            line_height: theme.fonts.line_height,
            metrics: MetricsUi {
                radius: theme.metrics.radius,
                card_radius: theme.metrics.card_radius,
                sidebar_width: theme.metrics.sidebar_width,
                content_padding_x: theme.metrics.content_padding_x,
                content_padding_top: theme.metrics.content_padding_top,
                content_padding_bottom: theme.metrics.content_padding_bottom,
                scrollbar_width: theme.metrics.scrollbar_width,
                scrollbar_gutter: theme.metrics.scrollbar_gutter,
                scrollbar_min_thumb: theme.metrics.scrollbar_min_thumb,
            },
        }
    }
}

/// The shell font used when a theme does not name one.
fn default_ui_font() -> Font {
    #[cfg(target_os = "windows")]
    {
        // A CJK-first family keeps Chinese labels the same size as Latin text.
        Font::with_name("Microsoft YaHei UI")
    }
    #[cfg(not(target_os = "windows"))]
    {
        Font::DEFAULT
    }
}

/// The editor font used when a theme does not name one.
fn default_mono_font() -> Font {
    #[cfg(target_os = "windows")]
    {
        // Naming the family makes cosmic-text resolve missing CJK glyphs through
        // the common fallback list; the generic keyword picks a smaller face.
        Font::with_name("Consolas")
    }
    #[cfg(not(target_os = "windows"))]
    {
        Font::MONOSPACE
    }
}

/// Resolve a theme font family, falling back to the platform default.
fn named_font(family: &Option<String>, fallback: Font) -> Font {
    match family.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => {
            // iced wants `&'static str`; a theme font is installed rarely and
            // stays alive for the life of the process.
            let name: &'static str = Box::leak(name.to_owned().into_boxed_str());
            Font::with_name(name)
        }
        _ => fallback,
    }
}

static CURRENT: OnceLock<RwLock<Arc<UiTheme>>> = OnceLock::new();

fn slot() -> &'static RwLock<Arc<UiTheme>> {
    CURRENT.get_or_init(|| RwLock::new(Arc::new(UiTheme::from_theme(&Theme::default()))))
}

/// Replace the theme every widget draws with.
pub fn install(theme: &Theme) {
    let next = Arc::new(UiTheme::from_theme(theme));
    *slot().write().expect("theme lock poisoned") = next;
}

/// The current theme.
pub fn ui() -> Arc<UiTheme> {
    slot().read().expect("theme lock poisoned").clone()
}

/// Converts a model colour into the renderer's colour type. A local trait is
/// required because both `From` and `iced::Color` are foreign.
pub(crate) trait IntoIced {
    fn into_iced(self) -> Color;
}

impl IntoIced for TokenColor {
    fn into_iced(self) -> Color {
        Color::from_rgba(self.r, self.g, self.b, self.a)
    }
}
