//! The resolved palette every shell draws the editor with.
//!
//! This is a pure projection of [`theme::Theme`] onto the semantic colours the
//! editing surface needs. It is deliberately here rather than in a shell: the
//! meaning of "selection" or "code comment" must not change with the UI toolkit.

use theme::{Color, Theme};

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub window_bg: Color,
    pub titlebar_bg: Color,
    pub menubar_bg: Color,
    pub sidebar_bg: Color,
    pub editor_bg: Color,
    pub status_bg: Color,
    pub border: Color,
    pub text: Color,
    /// Brighter text for bold runs.
    pub bold: Color,
    /// Colour that marks italic runs instead of a slanted face.
    pub emphasis: Color,
    pub muted: Color,
    pub subtle: Color,
    pub accent: Color,
    pub hover: Color,
    pub pressed: Color,
    /// The "current" surface: an open menu or a pressed control.
    pub current: Color,
    pub caret: Color,
    pub selection: Color,
    pub card_bg: Color,
    pub card_border: Color,
    pub code_bg: Color,
    pub code_text: Color,
    pub link: Color,
    pub inline_code: Color,
    pub inline_code_bg: Color,
    pub quote_bar: Color,
    pub quote_bg: Color,
    pub rule: Color,
    /// Struck-through text lines.
    pub strike: Color,
    /// Background of `==highlighted==` text.
    pub highlight: Color,
    pub close_hover: Color,
    pub scroll_track: Color,
    pub scroll_thumb: Color,
    /// The thumb while hovered or dragged.
    pub scroll_thumb_active: Color,
    /// Backgrounds for every find match and the current one.
    pub find_match: Color,
    pub find_current: Color,
    /// A standalone image and its caption placeholder.
    pub image: Color,
    pub heading: [Color; 6],
    /// Dimmed Markdown syntax marks in projection mode.
    pub syntax: Color,
    /// List bullets and task checkboxes.
    pub bullet: Color,
    /// Fenced-code token colours.
    pub code_comment: Color,
    pub code_keyword: Color,
    pub code_string: Color,
    pub code_number: Color,
    /// Table header band and the rule under it.
    pub table_header_bg: Color,
    pub table_rule: Color,
    /// The sidebar's tab strip.
    pub tab_bg: Color,
    pub tab_text: Color,
    pub tab_active_text: Color,
    pub tab_active_bg: Color,
    pub tab_hover_bg: Color,
    pub tab_border: Color,
    /// The file tree and outline rows.
    pub tree_bg: Color,
    pub tree_text: Color,
    pub tree_muted: Color,
    pub tree_selected_bg: Color,
    pub tree_selected_text: Color,
    pub tree_hover_bg: Color,
    /// The status bar's text roles.
    pub status_text: Color,
    pub status_muted: Color,
    pub status_accent: Color,
    pub status_border: Color,
    /// Text inputs, resolved exactly like the reference `input_style`.
    pub input_bg: Color,
    pub input_text: Color,
    pub input_placeholder: Color,
    pub input_border: Color,
    pub input_focus_border: Color,
    pub input_selection: Color,
    /// Action buttons, resolved exactly like the reference `action_button`.
    pub button_bg: Color,
    pub button_text: Color,
    pub button_border: Color,
    pub button_hover_bg: Color,
    pub button_pressed_bg: Color,
}

#[must_use]
pub fn resolve(theme: &Theme) -> Palette {
    let shell = theme.colors.shell;
    let editor = theme.colors.editor;
    let sidebar = theme
        .colors
        .regions
        .sidebar
        .background
        .unwrap_or(shell.sidebar_bg);
    let tree = &theme.colors.regions.tree;
    let tree_bg = tree.background.unwrap_or(sidebar);
    // Every region token falls back exactly like the reference shell resolves it.
    let status = &theme.colors.regions.status_bar;
    let tabs = &theme.colors.regions.tabs;
    let input = &theme.colors.regions.input;
    let button = &theme.colors.regions.button;
    Palette {
        window_bg: shell.window_bg,
        titlebar_bg: shell.toolbar_bg,
        menubar_bg: shell.window_bg,
        sidebar_bg: sidebar,
        editor_bg: editor.background,
        status_bg: shell.toolbar_bg,
        border: shell.border,
        text: shell.text,
        bold: editor.bold,
        emphasis: editor.emphasis,
        muted: shell.muted,
        subtle: shell.subtle,
        accent: shell.accent,
        hover: shell.hover,
        pressed: shell.pressed,
        current: shell.current,
        caret: editor.caret,
        selection: editor.selection,
        card_bg: editor.card_bg,
        card_border: editor.card_border,
        code_bg: editor.code_bg,
        code_text: editor.code,
        link: editor.link,
        inline_code: editor.code,
        inline_code_bg: editor.code_bg,
        quote_bar: editor.quote_bar,
        quote_bg: editor.quote_bg,
        rule: editor.rule,
        strike: editor.strike,
        highlight: editor.highlight,
        close_hover: Color::rgb(0.769, 0.169, 0.110),
        scroll_track: editor.scroll_track,
        scroll_thumb: editor.scroll_thumb,
        scroll_thumb_active: editor.scroll_thumb_active,
        // The reference editor tints the selection colour itself: `background =
        // ui().editor.selection; background.a *= 0.4` for a plain hit and
        // `*= 0.85` for the active one, so find highlights track the theme's
        // selection instead of a fixed accent.
        find_match: Color::rgba(
            editor.selection.r,
            editor.selection.g,
            editor.selection.b,
            editor.selection.a * 0.4,
        ),
        find_current: Color::rgba(
            editor.selection.r,
            editor.selection.g,
            editor.selection.b,
            editor.selection.a * 0.85,
        ),
        image: editor.image,
        heading: theme.colors.heading,
        syntax: editor.syntax,
        bullet: editor.bullet,
        code_comment: editor.code_comment,
        code_keyword: editor.code_keyword,
        code_string: editor.code_string,
        code_number: editor.code_number,
        table_header_bg: editor.table_header_bg,
        table_rule: editor.table_rule,
        tab_bg: tabs.background.unwrap_or(sidebar),
        tab_text: tabs.text.unwrap_or(shell.subtle),
        tab_active_text: tabs.active_text.unwrap_or(shell.text),
        tab_active_bg: tabs.active_bg.unwrap_or(shell.current),
        tab_hover_bg: tabs.hover_bg.unwrap_or(shell.hover),
        tab_border: tabs.border.unwrap_or(shell.border),
        tree_bg,
        tree_text: tree.text.unwrap_or(shell.text),
        tree_muted: tree.muted.unwrap_or(shell.muted),
        tree_selected_bg: tree.selected_bg.unwrap_or(shell.current),
        tree_selected_text: tree.selected_text.unwrap_or(shell.text),
        tree_hover_bg: tree.hover_bg.unwrap_or(shell.hover),
        status_text: status.text.unwrap_or(shell.text),
        status_muted: status.muted.unwrap_or(shell.subtle),
        status_accent: status.accent.unwrap_or(shell.accent),
        status_border: status.border.unwrap_or(shell.border),
        input_bg: input.background.unwrap_or(editor.card_bg),
        input_text: input.text.unwrap_or(shell.text),
        input_placeholder: input.placeholder.unwrap_or(shell.subtle),
        input_border: input.border.unwrap_or(shell.border),
        input_focus_border: input.focus_border.unwrap_or(shell.accent),
        input_selection: input.selection.unwrap_or(editor.selection),
        button_bg: button.background.unwrap_or(shell.hover),
        button_text: button.text.unwrap_or(shell.text),
        button_border: button.border.unwrap_or(shell.border),
        button_hover_bg: button.hover_bg.unwrap_or(shell.pressed),
        button_pressed_bg: button.pressed_bg.unwrap_or(shell.current),
    }
}
