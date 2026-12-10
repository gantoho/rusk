//! Editable theme tokens shared by the settings panel, the studio and the theme lab.

use theme::{Color, Theme};

/// One editable colour token.
pub struct ColorField {
    pub key: &'static str,
    pub group: &'static str,
    get: fn(&Theme) -> Color,
    set: fn(&mut Theme, Color),
    reset: fn(&mut Theme, &Theme),
    overridden: fn(&Theme) -> bool,
}

impl ColorField {
    pub fn effective(&self, theme: &Theme) -> Color {
        (self.get)(theme)
    }

    pub fn set(&self, theme: &mut Theme, color: Color) {
        (self.set)(theme, color);
    }

    pub fn reset(&self, theme: &mut Theme, base: &Theme) {
        (self.reset)(theme, base);
    }

    pub fn is_overridden(&self, theme: &Theme) -> bool {
        (self.overridden)(theme)
    }
}

/// Fallback sources for optional region tokens.
#[derive(Clone, Copy)]
enum Fallback {
    ShellSidebarBg,
    ShellToolbarBg,
    ShellBorder,
    ShellText,
    ShellMuted,
    ShellSubtle,
    ShellAccent,
    ShellHover,
    ShellPressed,
    ShellCurrent,
    ShellInk,
    SidebarBg,
    EditorCardBg,
    EditorSelection,
    AccentLight,
    AccentDark,
}

impl Fallback {
    fn resolve(self, theme: &Theme) -> Color {
        let shell = &theme.colors.shell;
        match self {
            Self::ShellSidebarBg => shell.sidebar_bg,
            Self::ShellToolbarBg => shell.toolbar_bg,
            Self::ShellBorder => shell.border,
            Self::ShellText => shell.text,
            Self::ShellMuted => shell.muted,
            Self::ShellSubtle => shell.subtle,
            Self::ShellAccent => shell.accent,
            Self::ShellHover => shell.hover,
            Self::ShellPressed => shell.pressed,
            Self::ShellCurrent => shell.current,
            Self::ShellInk => shell.ink,
            Self::SidebarBg => theme
                .colors
                .regions
                .sidebar
                .background
                .unwrap_or(shell.sidebar_bg),
            Self::EditorCardBg => theme.colors.editor.card_bg,
            Self::EditorSelection => theme.colors.editor.selection,
            Self::AccentLight => shell.accent.lighten(0.18),
            Self::AccentDark => shell.accent.darken(0.18),
        }
    }
}

macro_rules! solid {
    ($key:literal, $group:literal, $section:ident, $field:ident) => {
        ColorField {
            key: $key,
            group: $group,
            get: |theme| theme.colors.$section.$field,
            set: |theme, color| theme.colors.$section.$field = color,
            reset: |theme, base| theme.colors.$section.$field = base.colors.$section.$field,
            overridden: |_| false,
        }
    };
}

macro_rules! heading {
    ($key:literal, $index:literal) => {
        ColorField {
            key: $key,
            group: "heading",
            get: |theme| theme.colors.heading[$index],
            set: |theme, color| theme.colors.heading[$index] = color,
            reset: |theme, base| theme.colors.heading[$index] = base.colors.heading[$index],
            overridden: |_| false,
        }
    };
}

macro_rules! region {
    ($key:literal, $group:literal, $section:ident, $field:ident, $fallback:expr) => {
        ColorField {
            key: $key,
            group: $group,
            get: |theme| {
                theme
                    .colors
                    .regions
                    .$section
                    .$field
                    .unwrap_or_else(|| ($fallback).resolve(theme))
            },
            set: |theme, color| theme.colors.regions.$section.$field = Some(color),
            reset: |theme, _base| theme.colors.regions.$section.$field = None,
            overridden: |theme| theme.colors.regions.$section.$field.is_some(),
        }
    };
}

/// Every editable colour, in display order.
pub static FIELDS: &[ColorField] = &[
    solid!("shell.window_bg", "shell", shell, window_bg),
    solid!("shell.sidebar_bg", "shell", shell, sidebar_bg),
    solid!("shell.toolbar_bg", "shell", shell, toolbar_bg),
    solid!("shell.border", "shell", shell, border),
    solid!("shell.text", "shell", shell, text),
    solid!("shell.muted", "shell", shell, muted),
    solid!("shell.subtle", "shell", shell, subtle),
    solid!("shell.accent", "shell", shell, accent),
    solid!("shell.accent_soft", "shell", shell, accent_soft),
    solid!("shell.hover", "shell", shell, hover),
    solid!("shell.pressed", "shell", shell, pressed),
    solid!("shell.current", "shell", shell, current),
    solid!("shell.ink", "shell", shell, ink),
    solid!("editor.background", "editor", editor, background),
    solid!("editor.text", "editor", editor, text),
    solid!("editor.bold", "editor", editor, bold),
    solid!("editor.emphasis", "editor", editor, emphasis),
    solid!("editor.caret", "editor", editor, caret),
    solid!("editor.selection", "editor", editor, selection),
    solid!("editor.syntax", "editor", editor, syntax),
    solid!("editor.code", "editor", editor, code),
    solid!("editor.code_bg", "editor", editor, code_bg),
    solid!("editor.code_comment", "editor", editor, code_comment),
    solid!("editor.code_keyword", "editor", editor, code_keyword),
    solid!("editor.code_string", "editor", editor, code_string),
    solid!("editor.code_number", "editor", editor, code_number),
    solid!("editor.link", "editor", editor, link),
    solid!("editor.card_bg", "editor", editor, card_bg),
    solid!("editor.card_border", "editor", editor, card_border),
    solid!("editor.rule", "editor", editor, rule),
    solid!("editor.image", "editor", editor, image),
    solid!("editor.bullet", "editor", editor, bullet),
    solid!("editor.quote_bar", "editor", editor, quote_bar),
    solid!("editor.quote_bg", "editor", editor, quote_bg),
    solid!("editor.table_header_bg", "editor", editor, table_header_bg),
    solid!("editor.table_rule", "editor", editor, table_rule),
    solid!("editor.strike", "editor", editor, strike),
    solid!("editor.scroll_track", "editor", editor, scroll_track),
    solid!("editor.scroll_thumb", "editor", editor, scroll_thumb),
    solid!(
        "editor.scroll_thumb_active",
        "editor",
        editor,
        scroll_thumb_active
    ),
    heading!("heading.1", 0),
    heading!("heading.2", 1),
    heading!("heading.3", 2),
    heading!("heading.4", 3),
    heading!("heading.5", 4),
    heading!("heading.6", 5),
    region!(
        "sidebar.background",
        "sidebar",
        sidebar,
        background,
        Fallback::ShellSidebarBg
    ),
    region!(
        "sidebar.text",
        "sidebar",
        sidebar,
        text,
        Fallback::ShellText
    ),
    region!(
        "sidebar.muted",
        "sidebar",
        sidebar,
        muted,
        Fallback::ShellMuted
    ),
    region!(
        "sidebar.hover_bg",
        "sidebar",
        sidebar,
        hover_bg,
        Fallback::ShellHover
    ),
    region!(
        "sidebar.selected_bg",
        "sidebar",
        sidebar,
        selected_bg,
        Fallback::ShellCurrent
    ),
    region!(
        "sidebar.selected_text",
        "sidebar",
        sidebar,
        selected_text,
        Fallback::ShellText
    ),
    region!(
        "sidebar.border",
        "sidebar",
        sidebar,
        border,
        Fallback::ShellBorder
    ),
    region!(
        "toolbar.background",
        "toolbar",
        toolbar,
        background,
        Fallback::ShellToolbarBg
    ),
    region!(
        "toolbar.text",
        "toolbar",
        toolbar,
        text,
        Fallback::ShellText
    ),
    region!(
        "toolbar.muted",
        "toolbar",
        toolbar,
        muted,
        Fallback::ShellSubtle
    ),
    region!(
        "toolbar.border",
        "toolbar",
        toolbar,
        border,
        Fallback::ShellBorder
    ),
    region!(
        "status_bar.background",
        "status_bar",
        status_bar,
        background,
        Fallback::ShellToolbarBg
    ),
    region!(
        "status_bar.text",
        "status_bar",
        status_bar,
        text,
        Fallback::ShellText
    ),
    region!(
        "status_bar.muted",
        "status_bar",
        status_bar,
        muted,
        Fallback::ShellSubtle
    ),
    region!(
        "status_bar.accent",
        "status_bar",
        status_bar,
        accent,
        Fallback::ShellAccent
    ),
    region!(
        "status_bar.border",
        "status_bar",
        status_bar,
        border,
        Fallback::ShellBorder
    ),
    region!(
        "tabs.background",
        "tabs",
        tabs,
        background,
        Fallback::SidebarBg
    ),
    region!("tabs.text", "tabs", tabs, text, Fallback::ShellSubtle),
    region!(
        "tabs.active_text",
        "tabs",
        tabs,
        active_text,
        Fallback::ShellText
    ),
    region!(
        "tabs.active_bg",
        "tabs",
        tabs,
        active_bg,
        Fallback::ShellCurrent
    ),
    region!(
        "tabs.hover_bg",
        "tabs",
        tabs,
        hover_bg,
        Fallback::ShellHover
    ),
    region!("tabs.border", "tabs", tabs, border, Fallback::ShellBorder),
    region!(
        "tree.background",
        "tree",
        tree,
        background,
        Fallback::SidebarBg
    ),
    region!("tree.text", "tree", tree, text, Fallback::ShellMuted),
    region!("tree.muted", "tree", tree, muted, Fallback::ShellSubtle),
    region!(
        "tree.selected_text",
        "tree",
        tree,
        selected_text,
        Fallback::ShellText
    ),
    region!(
        "tree.selected_bg",
        "tree",
        tree,
        selected_bg,
        Fallback::ShellCurrent
    ),
    region!(
        "tree.hover_bg",
        "tree",
        tree,
        hover_bg,
        Fallback::ShellHover
    ),
    region!(
        "input.background",
        "input",
        input,
        background,
        Fallback::EditorCardBg
    ),
    region!("input.text", "input", input, text, Fallback::ShellText),
    region!(
        "input.placeholder",
        "input",
        input,
        placeholder,
        Fallback::ShellSubtle
    ),
    region!(
        "input.border",
        "input",
        input,
        border,
        Fallback::ShellBorder
    ),
    region!(
        "input.focus_border",
        "input",
        input,
        focus_border,
        Fallback::ShellAccent
    ),
    region!(
        "input.selection",
        "input",
        input,
        selection,
        Fallback::EditorSelection
    ),
    region!(
        "button.background",
        "button",
        button,
        background,
        Fallback::ShellHover
    ),
    region!("button.text", "button", button, text, Fallback::ShellText),
    region!(
        "button.border",
        "button",
        button,
        border,
        Fallback::ShellBorder
    ),
    region!(
        "button.hover_bg",
        "button",
        button,
        hover_bg,
        Fallback::ShellPressed
    ),
    region!(
        "button.pressed_bg",
        "button",
        button,
        pressed_bg,
        Fallback::ShellCurrent
    ),
    region!(
        "button.primary_bg",
        "button",
        button,
        primary_bg,
        Fallback::ShellAccent
    ),
    region!(
        "button.primary_text",
        "button",
        button,
        primary_text,
        Fallback::ShellInk
    ),
    region!(
        "button.primary_hover_bg",
        "button",
        button,
        primary_hover_bg,
        Fallback::AccentLight
    ),
    region!(
        "button.primary_pressed_bg",
        "button",
        button,
        primary_pressed_bg,
        Fallback::AccentDark
    ),
];

/// Human-readable title for a token group, shared with the studio.
pub fn group_title(group: &str) -> &'static str {
    match group {
        "shell" => "窗口与外壳",
        "editor" => "编辑器",
        "heading" => "标题",
        "sidebar" => "侧栏",
        "toolbar" => "菜单栏",
        "status_bar" => "状态栏",
        "tabs" => "侧栏标签",
        "tree" => "文件树与大纲",
        "input" => "输入框",
        "button" => "按钮",
        _ => "其他",
    }
}
