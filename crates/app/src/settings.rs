//! In-app settings panel.
//!
//! The page is drawn by the app, but choosing a font opens the operating
//! system's native font dialog. Colour and per-region token editing live in the
//! separate theme studio window (see [`crate::studio`]).

use std::path::PathBuf;

use iced::border::Radius;
use iced::widget::{button, column, container, row, scrollable, space, text};
use iced::{Alignment, Border, Element, Length, Padding};

use theme::{Color, Theme};

use crate::app::Message as AppMessage;
use crate::theme_ui::{self, ui};

/// One theme that can be applied from the settings panel.
#[derive(Debug, Clone)]
pub struct ThemeChoice {
    pub label: String,
    pub request: String,
    pub source: &'static str,
    pub path: Option<PathBuf>,
}

/// One page of the settings dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// Theme, fonts and layout all describe how the editor looks.
    Appearance,
    Behavior,
}

/// Messages emitted by the settings page.
#[derive(Debug, Clone)]
pub enum Message {
    Close,
    /// A click on the dimmed backdrop; it only blocks input.
    Ignore,
    SelectTab(Tab),
    ApplyTheme(usize),
    RefreshThemes,
    SetFontSize(f32),
    SetLineHeight(f32),
    SetSidebarWidth(f32),
    SetRadius(f32),
    SetCardRadius(f32),
    SetPaddingX(f32),
    SetPaddingTop(f32),
    ToggleAutoReload,
    ReloadTheme,
    OpenStudio,
    PickUiFont,
    PickEditorFont,
    Save,
    SaveAs,
    SaveToProject,
    SaveToGlobal,
    SavePath(Option<PathBuf>),
    ResetDraft,
}

/// The settings panel state.
pub struct PanelState {
    pub tab: Tab,
    pub base: Theme,
    pub draft: Theme,
    pub path: Option<PathBuf>,
    pub choices: Vec<ThemeChoice>,
    pub project_dir: Option<PathBuf>,
    pub global_dir: Option<PathBuf>,
    pub status: Option<String>,
    pub dirty: bool,
}

impl PanelState {
    pub fn new(
        theme: Theme,
        path: Option<PathBuf>,
        choices: Vec<ThemeChoice>,
        project_dir: Option<PathBuf>,
        global_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            tab: Tab::Appearance,
            base: theme.clone(),
            draft: theme,
            path,
            choices,
            project_dir,
            global_dir,
            status: None,
            dirty: false,
        }
    }

    /// Recompute the unsaved marker.
    pub fn mark_changed(&mut self) {
        self.dirty = self.draft != self.base;
    }

    /// Replace the working draft (used after applying a theme or reloading).
    pub fn replace(&mut self, theme: Theme, path: Option<PathBuf>) {
        self.base = theme.clone();
        self.draft = theme;
        self.path = path;
        self.status = None;
        self.dirty = false;
    }
}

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

/// Build the settings dialog card. The dialog uses the same theme tokens as
/// the main window and the theme studio, with categories on the left and the
/// selected page on the right.
pub fn dialog(state: &PanelState, auto_reload: bool) -> Element<'static, AppMessage> {
    let shell = ui().shell;
    let header = row![
        column![
            text("设置").size(16).color(shell.text),
            text("外观与行为").size(10).color(shell.muted),
        ]
        .spacing(2),
        space::horizontal(),
        icon_action("✕", Message::Close),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let nav = column![
        nav_item(Tab::Appearance, "◐", "外观", state.tab),
        nav_item(Tab::Behavior, "◎", "行为", state.tab),
    ]
    .spacing(2)
    .width(Length::Fill);

    let nav_panel = container(nav)
        .width(Length::Fixed(164.0))
        .height(Length::Fill)
        .padding(Padding {
            top: 12.0,
            right: 14.0,
            bottom: 8.0,
            left: 0.0,
        });

    let detail = container(
        scrollable(tab_body(state, auto_reload))
            .height(Length::Fill)
            .direction(theme_ui::thin_scrollbar())
            .style(theme_ui::scrollbar_style),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(Padding {
        top: 12.0,
        right: 4.0,
        bottom: 12.0,
        left: 15.0,
    });

    let panes = row![nav_panel, divider_vertical(), detail]
        .width(Length::Fill)
        .height(Length::Fill);

    let content = column![
        header,
        divider_horizontal(),
        panes,
        divider_horizontal(),
        footer(state)
    ]
    .spacing(12)
    .padding(Padding {
        top: 18.0,
        right: 20.0,
        bottom: 14.0,
        left: 20.0,
    })
    .height(Length::Fill);

    container(content)
        .width(Length::Fixed(720.0))
        .height(Length::Fill)
        .max_height(640.0)
        .style(move |_| container::Style {
            background: Some(ui().editor.card_bg.into()),
            border: Border {
                color: ui().editor.card_border,
                width: 1.0,
                radius: Radius::from(ui().metrics.card_radius),
            },
            shadow: iced::Shadow {
                color: iced::Color::from_rgba(0.0, 0.0, 0.0, 0.55),
                offset: iced::Vector::new(0.0, 12.0),
                blur_radius: 36.0,
            },
            ..Default::default()
        })
        .into()
}

/// A one-pixel horizontal rule inside the dialog.
fn divider_horizontal() -> Element<'static, AppMessage> {
    container(space::horizontal())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(|_| container::Style {
            background: Some(ui().editor.rule.into()),
            ..Default::default()
        })
        .into()
}

/// A one-pixel vertical rule between the navigation and the page.
fn divider_vertical() -> Element<'static, AppMessage> {
    container(space::horizontal())
        .width(Length::Fixed(1.0))
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(ui().shell.border.into()),
            ..Default::default()
        })
        .into()
}

/// A raised group inside the dialog page.
fn card(content: Element<'static, AppMessage>) -> Element<'static, AppMessage> {
    container(content)
        .width(Length::Fill)
        .padding(Padding {
            top: 12.0,
            right: 14.0,
            bottom: 12.0,
            left: 14.0,
        })
        .style(|_| container::Style {
            background: Some(ui().shell.pressed.into()),
            border: Border {
                color: ui().editor.card_border,
                width: 1.0,
                radius: Radius::from(10.0),
            },
            ..Default::default()
        })
        .into()
}

fn nav_item(
    tab: Tab,
    icon: &'static str,
    label: &'static str,
    current: Tab,
) -> Element<'static, AppMessage> {
    let selected = tab == current;
    let shell = ui().shell;
    button(
        row![
            text(icon)
                .size(11)
                .color(if selected { shell.text } else { shell.muted })
                .width(Length::Fixed(18.0)),
            text(label)
                .size(12)
                .color(if selected { shell.text } else { shell.muted }),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .on_press(AppMessage::Panel(Message::SelectTab(tab)))
    .width(Length::Fill)
    .padding(Padding {
        top: 7.0,
        right: 10.0,
        bottom: 7.0,
        left: 10.0,
    })
    .style(move |_theme, status| {
        let shell = ui().shell;
        let background = if selected {
            Some(shell.current.into())
        } else {
            match status {
                button::Status::Hovered => Some(shell.hover.into()),
                button::Status::Pressed => Some(shell.pressed.into()),
                _ => None,
            }
        };
        button::Style {
            background,
            text_color: if selected { shell.text } else { shell.muted },
            border: Border {
                color: iced::Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(7.0),
            },
            ..Default::default()
        }
    })
    .into()
}

fn tab_body(state: &PanelState, auto_reload: bool) -> Element<'static, AppMessage> {
    match state.tab {
        Tab::Appearance => appearance_page(state),
        Tab::Behavior => behavior_page(state, auto_reload),
    }
}

fn appearance_page(state: &PanelState) -> Element<'static, AppMessage> {
    let shell = ui().shell;
    let source = state
        .choices
        .iter()
        .find(|choice| choice_selected(state, choice))
        .map_or("内置", |choice| choice.source);

    let mut current = column![
        text("当前主题").size(9).color(shell.muted),
        row![
            text(state.draft.meta.name.clone())
                .size(13)
                .color(shell.text),
            tag(source),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(4);
    current = current.push(match &state.path {
        Some(path) => text(path.display().to_string())
            .size(9)
            .color(shell.subtle)
            .width(Length::Fill),
        None => text("内置主题，随应用提供").size(9).color(shell.subtle),
    });

    let theme_header = row![
        text("主题").size(11).color(shell.text),
        space::horizontal(),
        ghost_action("重新扫描", Message::RefreshThemes),
        ghost_action("打开主题工作台", Message::OpenStudio),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let families = card(
        column![
            font_row(
                "界面字体",
                state
                    .draft
                    .fonts
                    .ui_family
                    .clone()
                    .unwrap_or_else(|| "（系统默认）".to_owned()),
                Message::PickUiFont,
            ),
            divider_horizontal(),
            font_row(
                "编辑器字体",
                state
                    .draft
                    .fonts
                    .mono_family
                    .clone()
                    .unwrap_or_else(|| "（系统默认）".to_owned()),
                Message::PickEditorFont,
            ),
        ]
        .spacing(10)
        .into(),
    );

    let typography = card(
        column![
            stepper(
                "字号",
                format!("{} px", number(state.draft.fonts.size)),
                Message::SetFontSize((state.draft.fonts.size - 1.0).clamp(8.0, 48.0)),
                Message::SetFontSize((state.draft.fonts.size + 1.0).clamp(8.0, 48.0)),
            ),
            divider_horizontal(),
            stepper(
                "行高",
                format!("{:.1}", state.draft.fonts.line_height),
                Message::SetLineHeight(
                    ((state.draft.fonts.line_height - 0.1) * 10.0)
                        .round()
                        .clamp(10.0, 30.0)
                        / 10.0,
                ),
                Message::SetLineHeight(
                    ((state.draft.fonts.line_height + 0.1) * 10.0)
                        .round()
                        .clamp(10.0, 30.0)
                        / 10.0,
                ),
            ),
        ]
        .spacing(10)
        .into(),
    );

    let preview = container(
        text("Aa 中文示例 AaBbCc 0123")
            .size(state.draft.fonts.size)
            .color(ui().editor.text),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 16.0,
        right: 16.0,
        bottom: 16.0,
        left: 16.0,
    })
    .style(|_| container::Style {
        background: Some(ui().editor.background.into()),
        border: Border {
            color: ui().editor.card_border,
            width: 1.0,
            radius: Radius::from(10.0),
        },
        ..Default::default()
    });

    let layout = card(
        column![
            stepper(
                "侧栏宽度",
                format!("{} px", number(state.draft.metrics.sidebar_width)),
                Message::SetSidebarWidth(
                    (state.draft.metrics.sidebar_width - 10.0).clamp(160.0, 480.0)
                ),
                Message::SetSidebarWidth(
                    (state.draft.metrics.sidebar_width + 10.0).clamp(160.0, 480.0)
                ),
            ),
            divider_horizontal(),
            stepper(
                "正文左右边距",
                format!("{} px", number(state.draft.metrics.content_padding_x)),
                Message::SetPaddingX(
                    (state.draft.metrics.content_padding_x - 2.0).clamp(0.0, 120.0)
                ),
                Message::SetPaddingX(
                    (state.draft.metrics.content_padding_x + 2.0).clamp(0.0, 120.0)
                ),
            ),
            divider_horizontal(),
            stepper(
                "正文顶部边距",
                format!("{} px", number(state.draft.metrics.content_padding_top)),
                Message::SetPaddingTop(
                    (state.draft.metrics.content_padding_top - 2.0).clamp(0.0, 120.0)
                ),
                Message::SetPaddingTop(
                    (state.draft.metrics.content_padding_top + 2.0).clamp(0.0, 120.0)
                ),
            ),
        ]
        .spacing(10)
        .into(),
    );

    let corners = card(
        column![
            stepper(
                "控件圆角",
                format!("{} px", number(state.draft.metrics.radius)),
                Message::SetRadius((state.draft.metrics.radius - 1.0).clamp(0.0, 24.0)),
                Message::SetRadius((state.draft.metrics.radius + 1.0).clamp(0.0, 24.0)),
            ),
            divider_horizontal(),
            stepper(
                "卡片圆角",
                format!("{} px", number(state.draft.metrics.card_radius)),
                Message::SetCardRadius((state.draft.metrics.card_radius - 1.0).clamp(0.0, 32.0)),
                Message::SetCardRadius((state.draft.metrics.card_radius + 1.0).clamp(0.0, 32.0)),
            ),
        ]
        .spacing(10)
        .into(),
    );

    column![
        page_title("外观"),
        page_hint("主题、字体与版面尺寸，修改会立即应用。"),
        theme_header,
        card(current.into()),
        card(theme_list(state)),
        section_title("字体家族"),
        families,
        section_title("排版"),
        typography,
        section_title("预览"),
        preview,
        section_title("布局"),
        layout,
        section_title("圆角"),
        corners,
    ]
    .spacing(10)
    .width(Length::Fill)
    .into()
}

fn behavior_page(state: &PanelState, auto_reload: bool) -> Element<'static, AppMessage> {
    let reload = card(
        column![
            row![
                column![
                    text("自动重载主题文件").size(10).color(ui().shell.text),
                    text("主题文件被外部保存后自动应用")
                        .size(9)
                        .color(ui().shell.muted),
                ]
                .spacing(1)
                .width(Length::Fill),
                switch(auto_reload, Message::ToggleAutoReload),
            ]
            .align_y(Alignment::Center)
            .width(Length::Fill),
            divider_horizontal(),
            row![ghost_action("立即重载当前主题", Message::ReloadTheme)].width(Length::Fill),
        ]
        .spacing(10)
        .into(),
    );

    let directories = card(
        column![
            info_row(
                "项目目录",
                path_text(state.project_dir.as_deref())
                    .unwrap_or_else(|| "（未找到项目目录）".to_owned()),
            ),
            divider_horizontal(),
            info_row(
                "全局目录",
                path_text(state.global_dir.as_deref())
                    .unwrap_or_else(|| "（未找到全局目录）".to_owned()),
            ),
        ]
        .spacing(10)
        .into(),
    );

    let startup = card(
        column![
            info_row(
                "主题选择顺序",
                "--theme / RUSK_THEME / builtin:dark".to_owned()
            ),
            divider_horizontal(),
            page_hint("设置对话框打开期间暂停热重载；关闭后再应用外部保存的主题。"),
        ]
        .spacing(10)
        .into(),
    );

    column![
        page_title("行为"),
        page_hint("控制主题文件的重载方式与保存位置。"),
        section_title("重载"),
        reload,
        section_title("主题目录"),
        directories,
        section_title("启动顺序"),
        startup,
    ]
    .spacing(10)
    .width(Length::Fill)
    .into()
}

fn page_title(label: &'static str) -> Element<'static, AppMessage> {
    text(label).size(15).color(ui().shell.text).into()
}

fn page_hint(label: &'static str) -> Element<'static, AppMessage> {
    text(label).size(10).color(ui().shell.muted).into()
}

fn font_row(label: &'static str, value: String, message: Message) -> Element<'static, AppMessage> {
    let mut row = row![
        column![
            text(label).size(10).color(ui().shell.text),
            text(value).size(9).color(ui().shell.muted),
        ]
        .spacing(1)
        .width(Length::Fill),
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill);
    if crate::native_dialog::supported() {
        row = row.push(ghost_action("选择…", message));
    }
    row.into()
}

fn theme_list(state: &PanelState) -> Element<'static, AppMessage> {
    let mut list = column![].spacing(2).width(Length::Fill);
    for (index, choice) in state.choices.iter().enumerate() {
        let selected = choice_selected(state, choice);
        list = list.push(theme_choice_row(index, choice, selected));
    }
    list.into()
}

/// Whether `choice` is the theme currently shown in the editor.
fn choice_selected(state: &PanelState, choice: &ThemeChoice) -> bool {
    match &choice.path {
        Some(path) => state.path.as_ref() == Some(path),
        None => state.path.is_none() && state.base.meta.name == choice.label,
    }
}

fn theme_choice_row(
    index: usize,
    choice: &ThemeChoice,
    selected: bool,
) -> Element<'static, AppMessage> {
    let shell = ui().shell;
    let text_color = if selected { shell.text } else { shell.muted };
    let mut labels = column![text(choice.label.clone()).size(12).color(text_color)]
        .spacing(1)
        .width(Length::Fill);
    // Local themes carry their file name, so two themes with the same title
    // stay distinguishable.
    if let Some(path) = &choice.path {
        let file = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        labels = labels.push(text(file).size(9).color(shell.subtle));
    }
    button(
        row![
            text(if selected { "✓" } else { "" })
                .size(10)
                .color(shell.accent)
                .width(Length::Fixed(14.0)),
            labels,
            tag(choice.source),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .on_press(AppMessage::Panel(Message::ApplyTheme(index)))
    .width(Length::Fill)
    .padding(Padding {
        top: 7.0,
        right: 8.0,
        bottom: 7.0,
        left: 8.0,
    })
    .style(move |_theme, status| {
        let shell = ui().shell;
        let background = if selected {
            Some(shell.current.into())
        } else {
            match status {
                button::Status::Hovered => Some(shell.hover.into()),
                button::Status::Pressed => Some(shell.pressed.into()),
                _ => None,
            }
        };
        button::Style {
            background,
            text_color,
            border: Border {
                color: iced::Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(7.0),
            },
            ..Default::default()
        }
    })
    .into()
}

fn footer(state: &PanelState) -> Element<'static, AppMessage> {
    let shell = ui().shell;
    column![
        row![
            ghost_action("还原", Message::ResetDraft),
            space::horizontal(),
            ghost_action("保存到项目", Message::SaveToProject),
            ghost_action("保存到全局", Message::SaveToGlobal),
            ghost_action("另存为…", Message::SaveAs),
            primary_action("保存", Message::Save),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        row![
            if state.dirty {
                text("● 未保存").size(9).color(shell.accent)
            } else {
                text("已同步").size(9).color(shell.subtle)
            },
            space::horizontal(),
            text(state.status.clone().unwrap_or_default())
                .size(9)
                .color(shell.subtle),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    ]
    .spacing(8)
    .into()
}

fn section_title(label: &'static str) -> Element<'static, AppMessage> {
    container(text(label).size(11).color(ui().shell.text))
        .padding(Padding {
            top: 8.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        })
        .into()
}

fn info_row(label: &'static str, value: String) -> Element<'static, AppMessage> {
    column![
        text(label).size(9).color(ui().shell.muted),
        text(value)
            .size(10)
            .color(ui().shell.text)
            .width(Length::Fill),
    ]
    .spacing(2)
    .width(Length::Fill)
    .into()
}

fn stepper(
    label: &'static str,
    value: String,
    minus: Message,
    plus: Message,
) -> Element<'static, AppMessage> {
    row![
        text(label).size(10).color(ui().shell.text),
        space::horizontal(),
        ghost_action("−", minus),
        text(value).size(10).color(ui().shell.muted),
        ghost_action("+", plus),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

/// A small source badge, so built-in and local themes read at a glance.
fn tag(label: &'static str) -> Element<'static, AppMessage> {
    container(text(label).size(9).color(ui().shell.muted))
        .padding(Padding {
            top: 2.0,
            right: 6.0,
            bottom: 2.0,
            left: 6.0,
        })
        .style(|_| container::Style {
            background: Some(ui().shell.pressed.into()),
            border: Border {
                color: ui().shell.border,
                width: 1.0,
                radius: Radius::from(6.0),
            },
            ..Default::default()
        })
        .into()
}

/// An on/off switch: a pill track whose knob slides to the active side.
fn switch(on: bool, message: Message) -> Element<'static, AppMessage> {
    let shell = ui().shell;
    let knob = container(space::horizontal())
        .width(Length::Fixed(12.0))
        .height(Length::Fixed(12.0))
        .style(|_| container::Style {
            background: Some(iced::Color::WHITE.into()),
            border: Border {
                color: iced::Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(6.0),
            },
            ..Default::default()
        });
    let track = container(knob)
        .width(Length::Fixed(32.0))
        .height(Length::Fixed(18.0))
        .padding(Padding {
            top: 3.0,
            right: 3.0,
            bottom: 3.0,
            left: 3.0,
        })
        .align_x(if on { Alignment::End } else { Alignment::Start })
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(if on { shell.accent } else { shell.border }.into()),
            border: Border {
                color: iced::Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(9.0),
            },
            ..Default::default()
        });
    button(track)
        .on_press(AppMessage::Panel(message))
        .padding(0)
        .style(|_theme, status| {
            let background = match status {
                button::Status::Hovered => Some(ui().shell.hover.into()),
                button::Status::Pressed => Some(ui().shell.pressed.into()),
                _ => None,
            };
            button::Style {
                background,
                border: Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(9.0),
                },
                ..Default::default()
            }
        })
        .into()
}

/// Whole values read without a trailing `.0` (15 rather than 15.0).
fn number(value: f32) -> String {
    if (value - value.round()).abs() < 0.05 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

fn ghost_action(label: impl Into<String>, message: Message) -> Element<'static, AppMessage> {
    let label = label.into();
    button(text(label).size(10))
        .on_press(AppMessage::Panel(message))
        .padding(Padding {
            top: 5.0,
            right: 9.0,
            bottom: 5.0,
            left: 9.0,
        })
        .style(|_theme, status| {
            let palette = ui().button;
            let background = match status {
                button::Status::Hovered => Some(palette.hover_bg.into()),
                button::Status::Pressed => Some(palette.pressed_bg.into()),
                _ => Some(palette.background.into()),
            };
            button::Style {
                background,
                text_color: palette.text,
                border: Border {
                    color: palette.border,
                    width: 1.0,
                    radius: Radius::from(ui().metrics.radius),
                },
                ..Default::default()
            }
        })
        .into()
}

/// A compact icon-only button, used for the close control in the header.
fn icon_action(label: &'static str, message: Message) -> Element<'static, AppMessage> {
    button(text(label).size(12))
        .on_press(AppMessage::Panel(message))
        .padding(Padding {
            top: 4.0,
            right: 7.0,
            bottom: 4.0,
            left: 7.0,
        })
        .style(|_theme, status| {
            let shell = ui().shell;
            let background = match status {
                button::Status::Hovered => Some(shell.hover.into()),
                button::Status::Pressed => Some(shell.pressed.into()),
                _ => None,
            };
            button::Style {
                background,
                text_color: shell.muted,
                border: Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(6.0),
                },
                ..Default::default()
            }
        })
        .into()
}

fn primary_action(label: impl Into<String>, message: Message) -> Element<'static, AppMessage> {
    let label = label.into();
    button(text(label).size(11))
        .on_press(AppMessage::Panel(message))
        .padding(Padding {
            top: 5.0,
            right: 14.0,
            bottom: 5.0,
            left: 14.0,
        })
        .style(|_theme, status| {
            let palette = ui().button;
            let background = match status {
                button::Status::Hovered => palette.primary_hover_bg,
                button::Status::Pressed => palette.primary_pressed_bg,
                _ => palette.primary_bg,
            };
            button::Style {
                background: Some(background.into()),
                text_color: palette.primary_text,
                border: Border {
                    color: background,
                    width: 1.0,
                    radius: Radius::from(ui().metrics.radius),
                },
                ..Default::default()
            }
        })
        .into()
}

fn path_text(path: Option<&std::path::Path>) -> Option<String> {
    path.map(|path| path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_keys_are_unique() {
        let mut keys: Vec<&str> = FIELDS.iter().map(|field| field.key).collect();
        let total = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), total);
    }

    #[test]
    fn region_tokens_override_and_reset() {
        let mut theme = Theme::builtin_dark();
        let field = FIELDS
            .iter()
            .find(|field| field.key == "sidebar.background")
            .expect("sidebar token");
        let inherited = field.effective(&theme);

        field.set(&mut theme, Color::from_hex("#010203").expect("hex"));
        assert!(field.is_overridden(&theme));
        assert_eq!(
            field.effective(&theme),
            Color::from_hex("#010203").expect("hex")
        );

        field.reset(&mut theme, &Theme::builtin_dark());
        assert!(!field.is_overridden(&theme));
        assert_eq!(field.effective(&theme), inherited);
    }

    #[test]
    fn every_token_starts_with_a_valid_hex_value() {
        let theme = Theme::builtin_dark();
        for field in FIELDS {
            let hex = field.effective(&theme).to_hex();
            assert!(Color::from_hex(&hex).is_ok(), "{}: {hex}", field.key);
        }
    }
}
