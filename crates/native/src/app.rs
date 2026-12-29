//! Editor state, layout, painting and input.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use core::structure;
use core::transaction::EditKind;
use core::{Document, DocumentStats, Edit, Selection, Transaction, ViewMode};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::gfx::{Cells, Gfx};
use crate::inspector;
use crate::platform;
use crate::studio;
use crate::text::{self, Line};
use crate::text_input::{char_at, field_key};
use crate::theme_lab;
use crate::theme_ui::{self, Palette};
use view::TextField;
use workbench::git;
use workbench::tree::is_markdown;
use workbench::{SortMode, TreeEntry};

use crate::layout::{
    BUTTON_W, FILES_TOP, FIND_H, OUTLINE_EDGE, OUTLINE_FOLD_W, OUTLINE_GAP, OUTLINE_PAD,
    OUTLINE_STEP, SIDEBAR_MAX_W, SIDEBAR_MIN_W, TREE_ROW_GAP, TREE_ROW_H,
};
pub use crate::layout::{Layout, RESIZE_BORDER, TITLE_H};
pub use crate::menu::{Command, Menu, MenuRow, command_meta, menu_rows};
pub use view::find::Field as FindField;
pub use view::paint::Rect;

use view::find::Find;

/// Trim `text` so it fits `max` DIPs, ending in an ellipsis when cut.
fn ellipsize(g: &mut Gfx, text: &str, size: f32, ui: bool, bold: bool, max: f32) -> String {
    if g.measure(text, size, ui, bold) <= max {
        return text.to_owned();
    }
    let mut out = String::new();
    for ch in text.chars() {
        out.push(ch);
        if g.measure(&format!("{out}…"), size, ui, bold) > max {
            out.pop();
            break;
        }
    }
    out.push('…');
    out
}

/// The drop-down card under one top-level menu.
fn menu_card_rect(menus: &[(&'static str, Rect); 6], menu: Menu) -> Rect {
    let (_, bar) = menus[menu.index()];
    let mut height = 8.0;
    for row in menu_rows(menu) {
        height += match row {
            MenuRow::Command(_) => 26.0,
            MenuRow::Separator => 9.0,
        };
    }
    Rect::new(bar.x, bar.bottom(), 240.0, height)
}

/// Which list the sidebar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Outline,
    Files,
    Git,
}

/// The word shown in the sort button, matching the reference menu's entries.
fn order_label(mode: SortMode) -> &'static str {
    match mode {
        SortMode::Name => "名称",
        SortMode::Modified => "时间",
        SortMode::Size => "大小",
    }
}

/// The arrow that matches `mode` under the current reverse flag. "time" and
/// "size" read best newest/largest first, so their natural order descends.
fn sort_glyph(mode: SortMode, reverse: bool) -> &'static str {
    let descending = match mode {
        SortMode::Name => reverse,
        SortMode::Modified | SortMode::Size => !reverse,
    };
    if descending { "↓" } else { "↑" }
}

/// What a sort-panel row does when pressed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SortAction {
    /// Pick the natural (false) or flipped (true) direction.
    Direction(bool),
    /// Order by this key, keeping the chosen direction.
    Mode(SortMode),
}

/// The label of one sidebar tab, in the reference strip's order and wording.
fn tab_label(tab: SidebarTab) -> &'static str {
    match tab {
        SidebarTab::Files => "文件",
        SidebarTab::Outline => "大纲",
        SidebarTab::Git => "Git",
    }
}

/// The rows of the tree's context menu; `None` is a separator.
fn context_rows(target: Option<&Path>) -> Vec<Option<ContextAction>> {
    let mut rows = Vec::new();
    match target {
        Some(path) => {
            if path.is_file() {
                rows.push(Some(ContextAction::Open));
            }
            rows.push(Some(ContextAction::Rename));
            rows.push(None);
            rows.push(Some(ContextAction::NewDoc));
            rows.push(Some(ContextAction::NewFolder));
            rows.push(None);
            rows.push(Some(ContextAction::Reveal));
            rows.push(Some(ContextAction::CopyPath));
            rows.push(None);
            rows.push(Some(ContextAction::Delete));
        }
        None => {
            rows.push(Some(ContextAction::NewDoc));
            rows.push(Some(ContextAction::NewFolder));
            rows.push(None);
            rows.push(Some(ContextAction::Refresh));
        }
    }
    rows
}

/// Which control of the find bar a click or hover targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindHit {
    Field(FindField),
    ToggleCase,
    ToggleReplace,
    Prev,
    Next,
    Replace,
    ReplaceAll,
    Close,
}

/// Whichever control currently owns the keyboard.
///
/// Keyboard events, IME composition and caret painting all consult this one
/// answer, so a keystroke can never land in a field the user has left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// The document itself.
    Editor,
    /// One field of the find bar.
    Find(FindField),
    /// The inline rename field in the file tree.
    Rename,
    /// The commit message box in the Git tab.
    Git,
    /// The Files filter box.
    Filter,
    /// The file tree itself, navigated with the arrow keys.
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hover {
    None,
    Minimize,
    Maximize,
    Close,
    Menu(Menu),
    MenuItem(usize),
    Tab(SidebarTab),
    StatusPill,
    Refresh,
    Sort,
    /// One row of the sort panel: the direction chips, then the modes.
    SortItem(usize),
    Outline(usize),
    File(usize),
    GitRow(usize),
    GitStage,
    GitCommit,
    Find(FindHit),
    Setting(usize),
    Inspector(usize),
    /// The Files filter box and its clear button.
    Filter,
    FilterClear,
    /// The empty tree's "open folder" button.
    OpenFolder,
    /// The draggable rule between the sidebar and the editor.
    SidebarEdge,
    /// One row of the tree's context menu.
    ContextItem(usize),
}

/// Inline marker pairs the format commands toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Inline {
    Bold,
    Italic,
    Link,
}

/// Text the IME is still composing. It is drawn at the caret but is not part of
/// the document until the input method commits it.
struct Composition {
    text: String,
    /// Caret position inside `text`, in UTF-16 code units.
    cursor: usize,
}

/// The inline rename field shown in place of a tree row.
#[derive(Clone)]
struct Rename {
    /// The entry being renamed.
    path: PathBuf,
    edit: TextField,
}

impl Rename {
    /// A fresh field for `value` with the name (or its stem) selected.
    fn new(path: PathBuf, value: String, select_stem: bool) -> Self {
        // Selecting the stem leaves the extension in place, so typing renames
        // `notes.md` to `diary.md` without the user re-entering the suffix.
        let caret = if select_stem {
            value
                .rfind('.')
                .filter(|dot| *dot > 0)
                .map_or_else(|| value.chars().count(), |dot| value[..dot].chars().count())
        } else {
            value.chars().count()
        };
        Self {
            path,
            edit: TextField::with_selection(value, 0, caret),
        }
    }
}

/// Follow `path` across a rename of `from` to `to`. A plain prefix string is
/// not enough: renaming `notes` must not move `notes-old/file.md`.
fn moved_path(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() {
        to.to_path_buf()
    } else {
        to.join(rest)
    })
}

/// One row of the Files tree's right-click menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContextAction {
    Open,
    NewDoc,
    NewFolder,
    Rename,
    Reveal,
    CopyPath,
    Delete,
    Refresh,
}

impl ContextAction {
    fn label(self) -> &'static str {
        match self {
            ContextAction::Open => "打开",
            ContextAction::NewDoc => "新建文档",
            ContextAction::NewFolder => "新建文件夹",
            ContextAction::Rename => "重命名…",
            ContextAction::Reveal => "在资源管理器中显示",
            ContextAction::CopyPath => "复制路径",
            ContextAction::Delete => "删除",
            ContextAction::Refresh => "刷新",
        }
    }

    /// Destructive rows are tinted; the rest use the normal ink.
    fn danger(self) -> bool {
        matches!(self, ContextAction::Delete)
    }
}

/// The tree's right-click menu: where it opened and which entry it names.
struct ContextMenu {
    at: (f32, f32),
    target: Option<PathBuf>,
}

/// One theme the settings panel can switch to.
#[derive(Clone)]
struct ThemeChoice {
    label: String,
    /// A name or path accepted by `theme::load`.
    request: String,
    source: &'static str,
    path: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Appearance,
    Behavior,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingAction {
    ApplyTheme(usize),
    PickUiFont,
    PickEditorFont,
    StepFontSize(bool),
    StepLineHeight(bool),
    StepSidebar(bool),
    StepPaddingX(bool),
    StepPaddingTop(bool),
    StepRadius(bool),
    StepCardRadius(bool),
    ToggleAutoReload,
    ReloadTheme,
    RefreshThemes,
    OpenStudio,
    Tab(SettingsTab),
    ResetDraft,
    SaveProject,
    SaveGlobal,
    SaveAs,
    Save,
    Close,
}

/// The in-app settings overlay.
#[derive(Clone)]
struct Settings {
    tab: SettingsTab,
    entries: Vec<ThemeChoice>,
    selected: usize,
    /// The theme the panel opened with, used by Reset and the dirty mark.
    base: theme::Theme,
    /// The file this theme came from, when it has one.
    path: Option<PathBuf>,
    auto_reload: bool,
    scroll: f32,
    max_scroll: f32,
    status: Option<String>,
    /// Click targets produced by the last paint.
    hits: Vec<(Rect, SettingAction)>,
}

/// What the editor was about to do when unsaved edits got in the way. The
/// card resolves it once the user picks a button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pending {
    New,
    /// Start a new document in a specific folder chosen by the tree menu.
    NewIn(PathBuf),
    Open,
    Load(PathBuf),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmChoice {
    Save,
    Discard,
    Cancel,
}

pub struct App {
    pub doc: Document,
    pub theme: theme::Theme,
    pub pal: Palette,
    /// Font size the theme started with, used by Zoom Reset.
    default_size: f32,
    pub size: (f32, f32),
    pub dpi: f32,
    pub scroll: f32,
    pub sidebar_open: bool,
    pub sidebar_tab: SidebarTab,
    sort: SortMode,
    sort_reverse: bool,
    /// The sort button above the Files list, which opens the panel.
    sort_btn: Rect,
    /// Whether the sort panel is showing, its card and its row targets.
    sort_menu_open: bool,
    sort_card: Option<Rect>,
    sort_hits: Vec<(Rect, SortAction)>,
    /// The re-read button beside the sort control, and the mode pill at the
    /// right end of the status bar.
    refresh_btn: Rect,
    status_pill: Rect,
    /// Outline headings, by source byte, whose sub-headings are folded away.
    collapsed: HashSet<usize>,
    /// The commit message typed in the Git tab.
    git_message: TextField,
    /// Constrain the text column to a comfortable reading measure.
    pub measure: bool,
    pub sidebar_scroll: f32,
    /// Distance from the sidebar thumb's top to the pointer while dragging.
    sidebar_scroll_drag: Option<f32>,
    /// Whether the pointer rests on the sidebar's scrollbar thumb.
    sidebar_scroll_hover: bool,
    /// Whether the window itself holds the keyboard focus.
    window_focused: bool,
    /// Whether the window is maximized, so the maximize glyph can turn into
    /// the restore glyph. Pushed in by the shell each frame.
    pub zoomed: bool,
    /// Whether the caret holds the keyboard. Cleared when focus moves to a
    /// field, a menu, a dialog or an opened document, restored on the way back.
    pub focused: bool,
    /// The focus to return to when the window comes back.
    restore_focus: bool,
    pub caret_on: bool,
    pub hover: Hover,
    /// Click streak and drag state of the text surface.
    gestures: view::session::Session,
    /// Distance from the scrollbar thumb's top to the pointer while dragging.
    scroll_drag: Option<f32>,
    /// Whether the pointer rests on the scrollbar thumb.
    scroll_hover: bool,
    /// Whether the pointer rests on a link underline.
    link_hover: bool,
    /// Last pointer position, in DIPs, for hover styling at paint time.
    pointer: (f32, f32),
    pub status: Option<String>,
    lines: Vec<Line>,
    /// Block-level decorations (cards, bands, rules) for the current lines.
    visuals: Vec<text::Visual>,
    /// Display lines of closing code fences, cropped from their card.
    card_fences: Vec<usize>,
    /// Visual rows derived from the display lines for the current width.
    rows: text::Rows,
    stats: DocumentStats,
    lines_rev: u64,
    /// The selection the current display was projected for.
    lines_sel: (usize, usize),
    /// Whether the document held the keyboard when the current lines were
    /// projected; an unfocused editor reveals no syntax.
    lines_focus: bool,
    lines_mode: ViewMode,
    /// Column budget the current lines were wrapped for.
    lines_wrap: text::Wrap,
    /// The fence line read as literal text when the current lines were built.
    lines_typing: Option<usize>,
    /// Incremental projection cache shared with `view::render::update`.
    render_cache: text::Cache,
    /// Revision the cached [`App::stats`] were computed for.
    stats_rev: u64,
    /// Monospace cell metrics of the face in use, read from `Gfx` each frame.
    cells: Cells,
    outline_hits: Vec<(Rect, usize)>,
    outline_folds: Vec<(Rect, usize)>,
    file_hits: Vec<(Rect, usize)>,
    /// The hovered row's full name when its caption overflows the row.
    hover_name: Option<String>,
    /// Tree indices the Files filter leaves visible, in row order.
    tree_visible: Vec<usize>,
    /// The Files filter text and whether its box holds the keyboard.
    filter: TextField,
    filter_focused: bool,
    /// Whether the tree rows hold the keyboard for arrow-key navigation.
    files_focused: bool,
    /// The row the keyboard cursor rests on.
    tree_cursor: Option<PathBuf>,
    /// The last folder row toggled by a single press, so a double-click does
    /// not expand and immediately collapse it again.
    dir_click: Option<(PathBuf, Instant)>,
    /// The filter field, its clear button and the empty tree's open button.
    filter_rect: Rect,
    filter_clear: Rect,
    empty_open: Rect,
    /// The tree's themed right-click menu and the rows painted last frame.
    context: Option<ContextMenu>,
    context_hits: Vec<(Rect, ContextAction)>,
    context_card: Option<Rect>,
    /// Whether the pointer is dragging the sidebar's right edge.
    sidebar_drag: bool,
    tree_root: Option<PathBuf>,
    tree: Vec<TreeEntry>,
    expanded: HashSet<PathBuf>,
    git: Option<git::Status>,
    git_focused: bool,
    git_hits: Vec<(Rect, PathBuf, usize)>,
    git_field: Option<Rect>,
    git_button: Option<Rect>,
    git_stage: Option<Rect>,
    find: Option<Find>,
    find_hits: Vec<(FindHit, Rect)>,
    /// Checkbox hit areas and the source byte of their marker.
    task_hits: Vec<(Rect, usize)>,
    /// Fence-language badges: rectangle and the source range it edits.
    lang_hits: Vec<(Rect, std::ops::Range<usize>)>,
    /// Link underline hit areas, for hover feedback.
    link_hits: Vec<Rect>,
    composition: Option<Composition>,
    settings: Option<Settings>,
    /// The theme workbench overlay.
    studio: Option<studio::Studio>,
    /// The browser theme lab, when it is running.
    lab: Option<theme_lab::Lab>,
    /// What the editor was about to do when unsaved edits got in the way.
    confirm: Option<Pending>,
    /// The three buttons of the unsaved-changes card, for hit testing.
    confirm_hits: Vec<(Rect, ConfirmChoice)>,
    /// Set when the card resolved to closing; the shell posts `WM_CLOSE`.
    pub close_requested: bool,
    /// The theme selected at startup or in the settings panel.
    theme_request: Option<String>,
    /// The top-level menu whose drop-down is open.
    open_menu: Option<Menu>,
    /// Rows of the open drop-down, for hit testing.
    menu_hits: Vec<(Rect, Command)>,
    /// The card of the open drop-down.
    menu_card: Option<Rect>,
    /// The token browser opened from the Theme menu.
    pub inspector: inspector::Inspector,
    /// A command chosen in the menu, for the window loop to dispatch.
    pending: Option<Command>,
    /// Reapply the theme file when it changes on disk.
    auto_reload: bool,
    /// The theme file last loaded, and its modification time.
    reload_path: Option<PathBuf>,
    reload_mtime: Option<std::time::SystemTime>,
    /// The open document's modification time at its last load or save, so an
    /// edit made elsewhere can be noticed.
    doc_mtime: Option<std::time::SystemTime>,
    /// The status message last observed and when it should disappear.
    status_seen: Option<String>,
    status_deadline: Option<Instant>,
    /// The inline rename in progress, and the row it occupies while painting.
    rename: Option<Rename>,
    rename_rect: Option<Rect>,
    /// Whether the pointer is dragging a selection inside the rename field.
    rename_drag: bool,
    /// The Enter that closed an inline rename also yields a `WM_CHAR`; the
    /// document now holds the keyboard, so that one newline is dropped.
    swallow_return: bool,
}

impl App {
    pub fn new(mut doc: Document, theme: theme::Theme) -> Self {
        let pal = theme_ui::resolve(&theme);
        let default_size = theme.fonts.size;
        let size = (1200.0, 800.0);
        let layout = Layout::compute(
            size.0,
            size.1,
            theme.metrics.sidebar_width,
            0.0,
            &theme.metrics,
            false,
        );
        let cells = Cells::default();
        let table = layout.editor.right() - layout.content.x - theme.metrics.scrollbar_gutter;
        let wrap = wrap_cols_for(
            layout.content.w,
            table.max(layout.content.w),
            theme.fonts.size,
            cells,
        );
        let mut lines = Vec::new();
        let mut visuals = Vec::new();
        let mut card_fences = Vec::new();
        let mut render_cache = text::Cache::default();
        // A fresh window starts unfocused: no caret, no echoed markers.
        text::update_with_reveal(
            &mut render_cache,
            &mut doc,
            &theme,
            &crate::images::SIZING,
            &mut lines,
            &mut visuals,
            &mut card_fences,
            text::Reveal::Hidden,
        );
        let rows = text::rows(&lines, wrap);
        let stats = doc.stats();
        let revision = doc.revision();
        let selection = doc.selection();
        let mode = doc.mode();
        let typing = doc.typing_line();
        let mut app = Self {
            doc,
            theme,
            pal,
            default_size,
            size: (1200.0, 800.0),
            dpi: 96.0,
            scroll: 0.0,
            sidebar_open: true,
            sidebar_tab: SidebarTab::Files,
            sort: SortMode::Name,
            sort_reverse: false,
            sort_btn: Rect::default(),
            sort_menu_open: false,
            sort_card: None,
            sort_hits: Vec::new(),
            refresh_btn: Rect::default(),
            status_pill: Rect::default(),
            collapsed: HashSet::new(),
            git_message: TextField::default(),
            measure: false,
            sidebar_scroll: 0.0,
            sidebar_scroll_drag: None,
            sidebar_scroll_hover: false,
            window_focused: false,
            zoomed: false,
            focused: false,
            restore_focus: false,
            caret_on: true,
            hover: Hover::None,
            gestures: view::session::Session::default(),
            scroll_drag: None,
            scroll_hover: false,
            link_hover: false,
            pointer: (0.0, 0.0),
            status: None,
            lines,
            visuals,
            card_fences,
            rows,
            stats,
            lines_rev: revision,
            lines_sel: (selection.anchor, selection.head),
            lines_focus: false,
            lines_mode: mode,
            lines_wrap: wrap,
            lines_typing: typing,
            render_cache,
            stats_rev: revision,
            cells,
            outline_hits: Vec::new(),
            outline_folds: Vec::new(),
            file_hits: Vec::new(),
            hover_name: None,
            tree_visible: Vec::new(),
            filter: TextField::default(),
            filter_focused: false,
            files_focused: false,
            tree_cursor: None,
            dir_click: None,
            filter_rect: Rect::default(),
            filter_clear: Rect::default(),
            empty_open: Rect::default(),
            context: None,
            context_hits: Vec::new(),
            context_card: None,
            sidebar_drag: false,
            tree_root: None,
            tree: Vec::new(),
            expanded: HashSet::new(),
            git: None,
            git_focused: false,
            git_hits: Vec::new(),
            git_field: None,
            git_button: None,
            git_stage: None,
            find: None,
            find_hits: Vec::new(),
            task_hits: Vec::new(),
            lang_hits: Vec::new(),
            link_hits: Vec::new(),
            composition: None,
            settings: None,
            studio: None,
            lab: None,
            confirm: None,
            confirm_hits: Vec::new(),
            close_requested: false,
            theme_request: None,
            open_menu: None,
            menu_hits: Vec::new(),
            menu_card: None,
            inspector: inspector::Inspector::new(),
            pending: None,
            auto_reload: true,
            reload_path: None,
            reload_mtime: None,
            doc_mtime: None,
            status_seen: None,
            status_deadline: None,
            rename: None,
            rename_rect: None,
            rename_drag: false,
            swallow_return: false,
        };
        app.stamp_document_mtime();
        app.refresh_tree();
        app
    }

    /// Re-project after a remote image finished downloading, so its bitmap
    /// replaces the text fallback without waiting for the next edit.
    pub fn reload_images(&mut self) {
        self.relayout();
    }

    /// Re-project and re-wrap every line after the theme or a view setting
    /// changed. The projection cache is dropped because the theme feeds the
    /// projection itself.
    fn relayout(&mut self) {
        let wrap = self.wrap_cols();
        text::invalidate(&mut self.render_cache);
        let reveal = self.doc.selection();
        text::update_with_reveal(
            &mut self.render_cache,
            &mut self.doc,
            &self.theme,
            &crate::images::SIZING,
            &mut self.lines,
            &mut self.visuals,
            &mut self.card_fences,
            text::Reveal::from_focus(self.focused, reveal),
        );
        self.rows = text::rows(&self.lines, wrap);
        self.stats = self.doc.stats();
        self.stats_rev = self.doc.revision();
        self.lines_rev = self.doc.revision();
        let selection = self.doc.selection();
        self.lines_sel = (selection.anchor, selection.head);
        self.lines_focus = self.focused;
        self.lines_mode = self.doc.mode();
        self.lines_wrap = wrap;
        self.lines_typing = self.doc.typing_line();
        self.clamp_scroll();
    }

    /// Remember which theme the window was started with.
    pub fn set_theme_request(&mut self, request: Option<String>) {
        self.theme_request = request;
        self.note_theme_path();
    }

    /// Remember the file behind the current theme so edits can be reloaded.
    fn note_theme_path(&mut self) {
        let path = self
            .theme_request
            .as_deref()
            .map(PathBuf::from)
            .filter(|path| path.is_file());
        self.reload_mtime = path
            .as_deref()
            .and_then(|path| std::fs::metadata(path).ok())
            .and_then(|meta| meta.modified().ok());
        self.reload_path = path;
    }

    pub fn settings_open(&self) -> bool {
        self.settings.is_some()
    }

    /// Take the command chosen in the menu, if any.
    pub fn take_pending_command(&mut self) -> Option<Command> {
        self.pending.take()
    }

    fn project_root(&self) -> Option<PathBuf> {
        let start = self.tree_root.as_deref().or_else(|| self.doc.path())?;
        theme::project_root(start)
    }

    /// Built-in themes first, then the files found in the project and user
    /// theme directories.
    fn theme_choices(root: Option<&Path>) -> Vec<ThemeChoice> {
        let mut choices = vec![
            ThemeChoice {
                label: "Rusk Dark".to_owned(),
                request: "builtin:dark".to_owned(),
                source: "builtin",
                path: None,
            },
            ThemeChoice {
                label: "Rusk Light".to_owned(),
                request: "builtin:light".to_owned(),
                source: "builtin",
                path: None,
            },
        ];
        for info in theme::list(root) {
            choices.push(ThemeChoice {
                label: info.name,
                request: info.path.to_string_lossy().into_owned(),
                source: info.source.as_str(),
                path: Some(info.path),
            });
        }
        choices
    }

    fn open_settings(&mut self) {
        self.studio = None;
        let entries = Self::theme_choices(self.project_root().as_deref());
        let selected = self
            .theme_request
            .as_ref()
            .and_then(|request| entries.iter().position(|choice| &choice.request == request))
            .unwrap_or(0);
        self.settings = Some(Settings {
            tab: SettingsTab::Appearance,
            entries,
            selected,
            base: self.theme.clone(),
            path: self.reload_path.clone(),
            auto_reload: self.auto_reload,
            scroll: 0.0,
            max_scroll: 0.0,
            status: None,
            hits: Vec::new(),
        });
    }

    fn close_settings(&mut self) {
        self.settings = None;
        self.hover = Hover::None;
    }

    /// Open the theme workbench at startup for `--theme-dev`.
    pub fn open_studio_at_startup(&mut self) {
        // Dev mode keeps the workbench embedded, beside the inspector.
        self.open_studio_embedded();
    }

    /// Open the theme workbench with a sample preview.
    fn open_theme_studio(&mut self) {
        // The reference shell opens the workbench as its own process so the
        // editor stays live; mirror that, and keep the embedded panel only
        // as a fallback when the process cannot be spawned.
        if spawn_theme_studio(&self.theme_request) {
            return;
        }
        self.open_studio_embedded();
    }

    fn open_studio_embedded(&mut self) {
        self.settings = None;
        let path = self
            .theme_request
            .as_deref()
            .map(PathBuf::from)
            .filter(|path| path.is_file());
        self.studio = Some(studio::Studio::new(
            &self.theme,
            path,
            self.tree_root.clone(),
        ));
    }

    /// Start the browser theme lab on the current theme and open it.
    pub fn open_theme_lab(&mut self) {
        if self.lab.is_some() {
            self.status = Some("主题实验室已在运行".to_owned());
            return;
        }
        let root = self.project_root();
        let path = self
            .theme_request
            .as_deref()
            .map(PathBuf::from)
            .filter(|path| path.is_file());
        match theme_lab::Lab::start(self.theme.clone(), path, root) {
            Ok(lab) => {
                if let Err(error) = lab.open_browser() {
                    self.status = Some(format!("主题实验室：{error}"));
                } else {
                    self.status = Some("已在浏览器中打开主题实验室".to_owned());
                }
                self.lab = Some(lab);
            }
            Err(error) => self.status = Some(format!("主题实验室启动失败：{error}")),
        }
    }

    /// Apply any theme the lab pushed since the last check. `true` means the
    /// editor needs a repaint.
    pub fn poll_lab(&mut self) -> bool {
        let Some(lab) = self.lab.as_ref() else {
            return false;
        };
        let events = lab.drain();
        let mut changed = false;
        for event in events {
            match event {
                theme_lab::LabEvent::Theme(theme) => {
                    self.theme = *theme;
                    self.pal = theme_ui::resolve(&self.theme);
                    self.default_size = self.theme.fonts.size;
                    self.relayout();
                    changed = true;
                }
                theme_lab::LabEvent::Saved(path) => {
                    self.theme_request = Some(path.display().to_string());
                    self.note_theme_path();
                    self.status = Some(format!("主题已保存：{}", path.display()));
                    changed = true;
                }
            }
        }
        changed
    }

    /// Resolve and switch to the theme at `index`, keeping the overlay open.
    fn apply_theme(&mut self, index: usize) {
        let Some(choice) = self
            .settings
            .as_ref()
            .and_then(|settings| settings.entries.get(index))
            .cloned()
        else {
            return;
        };
        let root = self.project_root();
        match theme::load(Some(&choice.request), root.as_deref()) {
            Ok(loaded) => {
                self.theme = loaded.theme;
                self.pal = theme_ui::resolve(&self.theme);
                self.default_size = self.theme.fonts.size;
                self.theme_request = Some(choice.request);
                self.note_theme_path();
                self.relayout();
                let path = self.reload_path.clone();
                let base = self.theme.clone();
                if let Some(settings) = self.settings.as_mut() {
                    settings.selected = index;
                    settings.path = path;
                    settings.base = base;
                }
                self.status = Some(format!("主题：{}", choice.label));
            }
            Err(error) => self.status = Some(format!("主题加载失败：{error}")),
        }
    }

    /// The settings card and one rectangle per theme row.
    /// The centred settings card.
    fn settings_card(&self, l: &Layout) -> Rect {
        let w = 780.0_f32.min((l.w - 40.0).max(360.0));
        let h = 700.0_f32.min((l.h - 40.0).max(300.0));
        Rect::new((l.w - w) / 2.0, (l.h - h) / 2.0, w, h)
    }

    /// Reload the theme file when it changed on disk.
    pub fn poll_theme(&mut self) -> bool {
        // While the lab is open its unsaved preview owns the theme; reloading
        // the file underneath it would revert the preview on every tick.
        if !self.auto_reload || self.settings.is_some() || self.lab.is_some() {
            return false;
        }
        let Some(path) = self.reload_path.clone() else {
            return false;
        };
        let mtime = std::fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok();
        if mtime.is_none() || mtime == self.reload_mtime {
            return false;
        }
        self.reload_mtime = mtime;
        self.reload_theme_file(&path)
    }

    fn reload_theme_file(&mut self, path: &Path) -> bool {
        let root = self.project_root();
        let request = path.to_string_lossy();
        match theme::load(Some(request.as_ref()), root.as_deref()) {
            Ok(loaded) => {
                self.theme = loaded.theme;
                self.pal = theme_ui::resolve(&self.theme);
                self.default_size = self.theme.fonts.size;
                self.theme_request = Some(request.into_owned());
                self.note_theme_path();
                self.relayout();
                self.status = Some(format!("主题已重载：{}", path.display()));
                true
            }
            Err(error) => {
                self.status = Some(format!("主题重载失败：{error}"));
                true
            }
        }
    }

    /// Clear a status message once it has been visible long enough.
    pub fn tick_status(&mut self) {
        if self.status != self.status_seen {
            self.status_seen = self.status.clone();
            self.status_deadline = self
                .status
                .as_ref()
                .map(|_| Instant::now() + Duration::from_secs(4));
        } else if self
            .status_deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.status = None;
            self.status_seen = None;
            self.status_deadline = None;
        }
    }

    fn apply_setting(&mut self, action: SettingAction, hwnd: HWND) {
        match action {
            SettingAction::ApplyTheme(index) => self.apply_theme(index),
            SettingAction::Tab(tab) => {
                if let Some(settings) = self.settings.as_mut() {
                    settings.tab = tab;
                    settings.scroll = 0.0;
                }
            }
            SettingAction::PickUiFont => {
                let current = self.theme.fonts.ui_family.clone();
                if let Some((family, _size)) = platform::font_dialog(hwnd, current.as_deref()) {
                    self.theme.fonts.ui_family = Some(family.clone());
                    self.status = Some(format!("界面字体：{family}"));
                    self.relayout();
                }
            }
            SettingAction::PickEditorFont => {
                let current = self.theme.fonts.mono_family.clone();
                if let Some((family, points)) = platform::font_dialog(hwnd, current.as_deref()) {
                    self.theme.fonts.mono_family = Some(family.clone());
                    if points >= 6.0 {
                        self.theme.fonts.size = (points * 96.0 / 72.0).clamp(8.0, 48.0);
                    }
                    self.status = Some(format!("编辑器字体：{family}"));
                    self.relayout();
                }
            }
            SettingAction::StepFontSize(plus) => {
                let step = if plus { 1.0 } else { -1.0 };
                self.theme.fonts.size = (self.theme.fonts.size + step).clamp(8.0, 48.0);
                self.relayout();
            }
            SettingAction::StepLineHeight(plus) => {
                let step = if plus { 0.1 } else { -0.1 };
                let value = ((self.theme.fonts.line_height + step) * 10.0).round() / 10.0;
                self.theme.fonts.line_height = value.clamp(1.0, 3.0);
                self.relayout();
            }
            SettingAction::StepSidebar(plus) => {
                let step = if plus { 10.0 } else { -10.0 };
                self.theme.metrics.sidebar_width =
                    (self.theme.metrics.sidebar_width + step).clamp(160.0, 480.0);
                self.relayout();
            }
            SettingAction::StepPaddingX(plus) => {
                let step = if plus { 2.0 } else { -2.0 };
                self.theme.metrics.content_padding_x =
                    (self.theme.metrics.content_padding_x + step).clamp(0.0, 120.0);
                self.relayout();
            }
            SettingAction::StepPaddingTop(plus) => {
                let step = if plus { 2.0 } else { -2.0 };
                self.theme.metrics.content_padding_top =
                    (self.theme.metrics.content_padding_top + step).clamp(0.0, 120.0);
                self.relayout();
            }
            SettingAction::StepRadius(plus) => {
                let step = if plus { 1.0 } else { -1.0 };
                self.theme.metrics.radius = (self.theme.metrics.radius + step).clamp(0.0, 24.0);
                self.relayout();
            }
            SettingAction::StepCardRadius(plus) => {
                let step = if plus { 1.0 } else { -1.0 };
                self.theme.metrics.card_radius =
                    (self.theme.metrics.card_radius + step).clamp(0.0, 32.0);
                self.relayout();
            }
            SettingAction::ToggleAutoReload => {
                self.auto_reload = !self.auto_reload;
                if let Some(settings) = self.settings.as_mut() {
                    settings.auto_reload = self.auto_reload;
                }
            }
            SettingAction::ReloadTheme => match self.reload_path.clone() {
                Some(path) => {
                    if self.reload_theme_file(&path)
                        && let Some(settings) = self.settings.as_mut()
                    {
                        settings.base = self.theme.clone();
                        settings.status = Some(format!("已重载 {}", path.display()));
                    }
                }
                None => {
                    if let Some(settings) = self.settings.as_mut() {
                        settings.status = Some("这是内置主题".to_owned());
                    }
                }
            },
            SettingAction::RefreshThemes => {
                let entries = Self::theme_choices(self.project_root().as_deref());
                let selected = self
                    .theme_request
                    .as_ref()
                    .and_then(|request| {
                        entries.iter().position(|choice| &choice.request == request)
                    })
                    .unwrap_or(0);
                if let Some(settings) = self.settings.as_mut() {
                    settings.entries = entries;
                    settings.selected = selected;
                    settings.status = Some("已重新扫描主题目录".to_owned());
                }
            }
            SettingAction::OpenStudio => self.open_theme_studio(),
            SettingAction::ResetDraft => {
                let base = match self.settings.as_ref() {
                    Some(settings) => settings.base.clone(),
                    None => return,
                };
                self.theme = base;
                self.pal = theme_ui::resolve(&self.theme);
                self.default_size = self.theme.fonts.size;
                self.relayout();
                if let Some(settings) = self.settings.as_mut() {
                    settings.status = Some("已还原为打开时的主题".to_owned());
                }
            }
            SettingAction::SaveProject => {
                let dir = self.project_root().map(|root| theme::project_dir(&root));
                self.save_theme_into(dir);
            }
            SettingAction::SaveGlobal => self.save_theme_into(theme::global_dir()),
            SettingAction::SaveAs => self.save_theme_as(hwnd),
            SettingAction::Save => self.save_theme(hwnd),
            SettingAction::Close => self.close_settings(),
        }
    }

    fn save_theme_into(&mut self, dir: Option<PathBuf>) {
        let Some(dir) = dir else {
            if let Some(settings) = self.settings.as_mut() {
                settings.status = Some("没有可用的主题目录".to_owned());
            }
            return;
        };
        if let Err(error) = std::fs::create_dir_all(&dir) {
            if let Some(settings) = self.settings.as_mut() {
                settings.status = Some(format!("无法创建 {}：{error}", dir.display()));
            }
            return;
        }
        let mut name = self.theme.meta.name.trim().to_owned();
        if name.is_empty() {
            name = "theme".to_owned();
        }
        let path = dir.join(format!("{}.toml", theme::slug(&name)));
        self.write_theme(path);
    }

    fn save_theme(&mut self, hwnd: HWND) {
        let path = self
            .settings
            .as_ref()
            .and_then(|settings| settings.path.clone())
            .or_else(|| self.reload_path.clone());
        match path {
            Some(path) => self.write_theme(path),
            None => self.save_theme_as(hwnd),
        }
    }

    fn save_theme_as(&mut self, hwnd: HWND) {
        let suggested = self
            .reload_path
            .as_deref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("theme.toml")
            .to_owned();
        let Some(mut path) = platform::save_theme_dialog(hwnd, &suggested) else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("toml");
        }
        self.write_theme(path);
    }

    fn write_theme(&mut self, path: PathBuf) {
        let mut snapshot = self.theme.clone();
        if snapshot.meta.name.trim().is_empty() {
            snapshot.meta.name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("theme")
                .to_owned();
        }
        snapshot.meta.extends = None;
        match theme::save_file(&path, &snapshot) {
            Ok(()) => {
                self.theme = snapshot;
                self.pal = theme_ui::resolve(&self.theme);
                self.theme_request = Some(path.to_string_lossy().into_owned());
                self.note_theme_path();
                self.relayout();
                if let Some(settings) = self.settings.as_mut() {
                    settings.base = self.theme.clone();
                    settings.path = Some(path.clone());
                    settings.status = Some(format!("已保存 {}", path.display()));
                }
                self.status = Some(format!("已保存 {}", path.display()));
            }
            Err(error) => {
                if let Some(settings) = self.settings.as_mut() {
                    settings.status = Some(format!("保存失败：{error}"));
                }
                self.status = Some(format!("保存失败：{error}"));
            }
        }
    }

    pub fn title(&self) -> String {
        let name = self.doc.title();
        let mark = if self.doc.dirty() { " •" } else { "" };
        format!("{name}{mark} — Rusk")
    }

    pub fn layout(&self) -> Layout {
        let sidebar = if self.sidebar_open {
            self.theme.metrics.sidebar_width
        } else {
            0.0
        };
        let find = if self.find.is_some() { FIND_H } else { 0.0 };
        Layout::compute(
            self.size.0,
            self.size.1,
            sidebar,
            find,
            &self.theme.metrics,
            self.measure,
        )
    }

    pub fn on_size(&mut self, w: f32, h: f32, dpi: f32) {
        self.size = (w.max(1.0), h.max(1.0));
        self.dpi = dpi;
        self.clamp_scroll();
    }

    /// Adopt a remembered or dragged sidebar width, within the allowed range.
    pub fn set_sidebar_width(&mut self, width: f32) {
        self.theme.metrics.sidebar_width = width.clamp(SIDEBAR_MIN_W, SIDEBAR_MAX_W);
    }

    /// Whether a point rests on the sidebar's draggable right edge.
    pub fn sidebar_edge_at(&self, x: f32, y: f32) -> bool {
        let l = self.layout();
        self.sidebar_open
            && y >= l.sidebar.y
            && y < l.sidebar.bottom()
            && (x - l.sidebar.right()).abs() <= 3.0
    }

    fn ensure_lines(&mut self) {
        let selection = self.doc.selection();
        let wrap = self.wrap_cols();
        let wrap_changed = self.lines_wrap != wrap;
        let pending = self.lines_rev != self.doc.revision()
            || self.lines_sel != (selection.anchor, selection.head)
            || self.lines_focus != self.focused
            || self.lines_mode != self.doc.mode()
            || wrap_changed
            || self.lines_typing != self.doc.typing_line();
        if !pending {
            return;
        }
        // An unfocused document echoes no syntax: the projection only reveals
        // markers around the caret while the editor holds the keyboard.
        let changed = text::update_with_reveal(
            &mut self.render_cache,
            &mut self.doc,
            &self.theme,
            &crate::images::SIZING,
            &mut self.lines,
            &mut self.visuals,
            &mut self.card_fences,
            text::Reveal::from_focus(self.focused, selection),
        );
        if changed || wrap_changed {
            self.rows = text::rows(&self.lines, wrap);
            self.clamp_scroll();
        }
        if changed || self.stats_rev != self.doc.revision() {
            self.stats = self.doc.stats();
            self.stats_rev = self.doc.revision();
        }
        self.lines_rev = self.doc.revision();
        self.lines_sel = (selection.anchor, selection.head);
        self.lines_focus = self.focused;
        self.lines_mode = self.doc.mode();
        self.lines_wrap = wrap;
        self.lines_typing = self.doc.typing_line();
    }

    fn base(&self) -> f32 {
        self.theme.fonts.size
    }

    /// Monospace cells the editor's text column can hold.
    fn wrap_cols(&self) -> text::Wrap {
        let l = self.layout();
        // Tables wrap against the same budget as prose: their card is a
        // decoration and may not spill past the prose column.
        wrap_cols_for(l.content.w, l.content.w, self.base(), self.cells)
    }

    fn pad_top(&self) -> f32 {
        self.theme.metrics.content_padding_top
    }

    fn pad_bottom(&self) -> f32 {
        self.theme.metrics.content_padding_bottom
    }

    fn font_for(&self, line: &Line, available: f32) -> (f32, bool, bool) {
        view::geometry::font_for(self.doc.mode(), line, available, self.base())
    }

    /// Colour for one inline run in projection mode.
    fn content_height(&self) -> f32 {
        self.rows.height
    }

    fn max_scroll(&self) -> f32 {
        // The viewport already excludes the padding, so the content scrolls
        // by its height minus that window — the reference `scroll_limit`.
        view::scroll::limit(self.layout().content.h, self.content_height())
    }

    fn clamp_scroll(&mut self) {
        self.scroll =
            view::scroll::clamp(self.scroll, self.layout().content.h, self.content_height());
    }

    /// The scrollbar's clickable track and visible thumb, if the content
    /// overflows the viewport.
    ///
    /// Mirrors the reference widget: a `scrollbar_width`-wide bar centred in the
    /// `scrollbar_gutter` strip at the right edge, with a
    /// `scrollbar_min_thumb` minimum.
    fn scrollbar_geometry(&self) -> Option<view::Scrollbar> {
        let l = self.layout();
        let metrics = &self.theme.metrics;
        let viewport = l.content.h + self.pad_top() + self.pad_bottom();
        let total = self.content_height() + self.pad_top() + self.pad_bottom();
        let track = Rect::new(
            l.editor.right() - metrics.scrollbar_gutter * 0.5 - metrics.scrollbar_width * 0.5,
            l.find.bottom() + 6.0,
            metrics.scrollbar_width,
            (l.editor.h - l.find.h - 12.0).max(1.0),
        );
        view::scroll::scrollbar(
            self.scroll,
            self.max_scroll(),
            viewport,
            total,
            track,
            metrics.scrollbar_min_thumb,
        )
    }

    /// Top of a visual row in window coordinates.
    fn row_top(&self, row: usize) -> f32 {
        // `content.y` already includes the padding above the first line.
        let offset = self.rows.rows.get(row).map_or(0.0, |row| row.top);
        self.layout().content.y + offset - self.scroll
    }

    /// Top of a visual row's text box. The first row of an image reserves
    /// space above it for the picture.
    fn row_text_top(&self, row: usize) -> f32 {
        self.row_top(row) + self.rows.rows.get(row).map_or(0.0, |row| row.text_top)
    }

    fn caret_line(&self) -> usize {
        text::line_index(&self.lines, self.doc.selection().head)
    }

    /// The visual row holding the caret.
    fn caret_row(&self) -> usize {
        let line = self.caret_line();
        let head = self.doc.selection().head;
        let display = self
            .lines
            .get(line)
            .map_or(0, |line| line.source_to_display(head));
        self.rows.row_of(line, display)
    }

    fn scroll_to_caret(&mut self) {
        // Reveal changes the caret's row and width, so the layout has to be
        // current before the target row is measured.
        self.ensure_lines();
        self.clamp_scroll();
        let content_h = self.layout().content.h;
        let row = self.caret_row();
        self.scroll = view::scroll::reveal(&self.rows, row, content_h, self.scroll);
        self.clamp_scroll();
    }

    /// Put the caret's row in the middle of the viewport (find and outline
    /// jumps), after the reveal has settled into the layout.
    fn center_caret(&mut self) {
        self.ensure_lines();
        let content_h = self.layout().content.h;
        let row = self.caret_row();
        self.scroll = view::scroll::center(&self.rows, row, content_h);
        self.clamp_scroll();
    }

    /// Top-left corner of the caret in DIPs, used to place the IME windows.
    pub fn caret_point(&mut self, g: &mut Gfx) -> (f32, f32) {
        self.ensure_lines();
        self.clamp_scroll();
        let l = self.layout();
        let head = self.doc.selection().head;
        view::geometry::caret_point(
            g,
            self.doc.mode(),
            &self.lines,
            &self.rows,
            head,
            l.content.x,
            l.content.y,
            l.content.w,
            self.scroll,
            self.base(),
        )
    }

    /// Where the input method should anchor its windows: the caret in the
    /// document, or the end of whichever field holds the keyboard. `None`
    /// means nothing is typing, so the IME should stay out of the way.
    pub fn ime_point(&mut self, g: &mut Gfx) -> Option<(f32, f32)> {
        match self.input_focus()? {
            Focus::Editor => Some(self.caret_point(g)),
            Focus::Find(field) => {
                let l = self.layout();
                let find = self.find.as_ref()?;
                let edit = if field == FindField::Replace {
                    &find.replace
                } else {
                    &find.query
                };
                let width = self.field_caret_x(g, edit, Focus::Find(field), 0.0, 12.0, false);
                // Mirrors `draw_find_bar`: fields start 12px in, text sits 6px
                // below the field's top.
                let y = l.find.y + (FIND_H - 28.0) / 2.0 + 6.0;
                Some((l.find.x + 12.0 + width, y))
            }
            Focus::Git => {
                let field = self.git_field?;
                let width = self
                    .field_caret_x(g, &self.git_message, Focus::Git, field.x + 6.0, 12.0, false)
                    .min(field.x + field.w - 6.0);
                Some((width, field.y + 6.0))
            }
            Focus::Rename => {
                let row = self.rename_rect?;
                let rename = self.rename.as_ref()?;
                let depth = self
                    .tree
                    .iter()
                    .find(|entry| entry.path == rename.path)
                    .map_or(0, |entry| entry.depth);
                let field = Rect::new(row.x + 4.0, row.y + 1.0, row.w - 8.0, row.h - 2.0);
                let text_x = field.x + 6.0 + depth as f32 * 14.0;
                let bold = self
                    .tree
                    .iter()
                    .find(|entry| entry.path == rename.path)
                    .is_some_and(|entry| entry.is_dir);
                let width = self.field_caret_x(g, &rename.edit, Focus::Rename, text_x, 11.5, bold);
                Some((width, row.y + 6.0))
            }
            Focus::Filter | Focus::Files => {
                let field = self.filter_rect;
                let width = self
                    .field_caret_x(g, &self.filter, Focus::Filter, field.x + 25.0, 11.0, false)
                    .min(field.right() - 8.0);
                Some((width, field.y + 4.0))
            }
        }
    }

    /// Point the file tree at the folder of the open document and re-read it.
    /// A file inside the folder already on screen keeps that folder, expanding
    /// the way down to it; anything else moves the tree to its own directory.
    fn refresh_tree(&mut self) {
        let path = self.doc.path().map(Path::to_path_buf);
        // With no document open the browsed folder stays; a standalone file
        // becomes the tree's root only once it is actually loaded.
        let inside = match (&path, &self.tree_root) {
            (Some(path), Some(root)) => path.starts_with(root) && root.is_dir(),
            (None, Some(root)) => root.is_dir(),
            _ => false,
        };
        if inside {
            if let (Some(path), Some(root)) = (path.as_deref(), self.tree_root.clone()) {
                let mut dir = path.parent();
                while let Some(current) = dir {
                    if current == root.as_path() || !current.starts_with(&root) {
                        break;
                    }
                    self.expanded.insert(current.to_path_buf());
                    dir = current.parent();
                }
            }
        } else {
            // Like the reference explorer: a file opened on its own becomes the
            // tree's root and shows as a single row, rather than exposing the
            // whole directory around it.
            if self.tree_root != path {
                self.filter.clear();
            }
            self.tree_root = path;
            self.expanded.clear();
            self.sidebar_scroll = 0.0;
        }
        self.rebuild_tree();
        self.refresh_git();
    }

    /// Re-read the Git branch and changed paths for the tree in view.
    fn refresh_git(&mut self) {
        let base = self
            .tree_root
            .clone()
            .or_else(|| self.doc.path().map(Path::to_path_buf));
        self.git = base.as_deref().and_then(git::status);
    }

    /// Stage every change without committing.
    fn stage_git(&mut self) {
        let Some(root) = self.git.as_ref().map(|status| status.root.clone()) else {
            self.status = Some("当前工作区不在 Git 仓库中".to_owned());
            return;
        };
        match git::stage_all(&root) {
            Ok(()) => {
                self.refresh_git();
                self.status = Some("已暂存全部更改".to_owned());
            }
            Err(error) => self.status = Some(format!("暂存失败：{error}")),
        }
    }

    /// Stage every change and commit it with the typed message.
    fn commit_git(&mut self) {
        let Some(root) = self.git.as_ref().map(|status| status.root.clone()) else {
            self.status = Some("当前工作区不在 Git 仓库中".to_owned());
            return;
        };
        match git::commit(&root, self.git_message.text()) {
            Ok(()) => {
                self.git_message.clear();
                self.git_focused = false;
                self.refresh_git();
                self.status = Some("已提交".to_owned());
            }
            Err(error) => self.status = Some(format!("提交失败：{error}")),
        }
    }

    fn rebuild_tree(&mut self) {
        self.tree = workbench::tree::build(
            self.tree_root.as_deref(),
            &self.expanded,
            self.sort,
            self.sort_reverse,
        );
        self.sync_filter();
    }

    /// Re-read the tree from disk, keeping the expanded folders.
    fn refresh_files(&mut self) {
        self.rebuild_tree();
        self.refresh_git();
        self.status = Some("文件已刷新".to_owned());
    }

    /// Choose a tree order; choosing the active order flips it.
    fn set_sort(&mut self, mode: SortMode) {
        self.sort = mode;
        self.rebuild_tree();
    }

    /// Apply one choice from the sort panel. The direction rows keep the panel
    /// open so a mode can follow; a mode row closes it.
    fn apply_sort(&mut self, action: SortAction) {
        match action {
            SortAction::Direction(reverse) => {
                if self.sort_reverse != reverse {
                    self.sort_reverse = reverse;
                    self.rebuild_tree();
                }
            }
            SortAction::Mode(mode) => {
                self.sort = mode;
                self.rebuild_tree();
                self.sort_menu_open = false;
            }
        }
    }

    /// Fold or unfold the outline section that starts at `byte`.
    fn toggle_outline(&mut self, byte: usize) {
        if !self.collapsed.remove(&byte) {
            self.collapsed.insert(byte);
        }
    }

    fn toggle_dir(&mut self, path: &Path) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_path_buf());
        }
        self.rebuild_tree();
    }

    /// The band the active tab's list scrolls inside: (top, height).
    fn sidebar_view(&self) -> (f32, f32) {
        let sidebar = self.layout().sidebar;
        let (top, bottom) = match self.sidebar_tab {
            SidebarTab::Files => (sidebar.y + FILES_TOP, sidebar.bottom() - 10.0),
            SidebarTab::Outline => (sidebar.y + 91.0, sidebar.bottom() - 10.0),
            // The Git list ends above the message field and buttons.
            SidebarTab::Git => (sidebar.y + 106.0, sidebar.bottom() - 75.0),
        };
        (top, (bottom - top).max(0.0))
    }

    /// Height the active tab's rows occupy at their painted pitch.
    fn sidebar_content_height(&mut self) -> f32 {
        match self.sidebar_tab {
            SidebarTab::Files => self.visible_tree().len() as f32 * (TREE_ROW_H + TREE_ROW_GAP),
            SidebarTab::Git => self.git.as_ref().map_or(0, |git| git.modified.len()) as f32 * 26.0,
            SidebarTab::Outline => {
                let outline = self.doc.outline();
                let mut folded: Vec<u8> = Vec::new();
                let mut height = 0.0;
                for item in outline {
                    while folded.last().is_some_and(|level| item.level <= *level) {
                        folded.pop();
                    }
                    if !folded.is_empty() {
                        continue;
                    }
                    let size: f32 = match item.level {
                        1 => 13.0,
                        2 => 12.0,
                        _ => 11.5,
                    };
                    let line = (size * 1.336).round();
                    height += line + 2.0 * OUTLINE_PAD + OUTLINE_GAP;
                    if self.collapsed.contains(&item.byte) {
                        folded.push(item.level);
                    }
                }
                (height - OUTLINE_GAP).max(0.0)
            }
        }
    }

    fn sidebar_max_scroll(&mut self) -> f32 {
        let (_, view) = self.sidebar_view();
        view::scroll::limit(view, self.sidebar_content_height())
    }

    /// The sidebar list's clickable track and visible thumb, if the rows
    /// overflow the active tab's viewport.
    fn sidebar_scrollbar(&mut self) -> Option<view::Scrollbar> {
        let (top, view) = self.sidebar_view();
        let total = self.sidebar_content_height();
        let width = self.theme.metrics.scrollbar_width;
        let sidebar = self.layout().sidebar;
        let track = Rect::new(
            sidebar.right() - 10.0 - width,
            top + 4.0,
            width,
            (view - 8.0).max(1.0),
        );
        let max = self.sidebar_max_scroll();
        view::scroll::scrollbar(
            self.sidebar_scroll,
            max,
            view,
            total,
            track,
            self.theme.metrics.scrollbar_min_thumb,
        )
    }

    /// The tree indices the filter leaves visible, in row order.
    fn visible_tree(&self) -> Vec<usize> {
        workbench::tree::visible(&self.tree, self.filter.text())
    }

    /// Row position of `path` in the current visible list.
    fn visible_pos(&self, path: &Path) -> Option<usize> {
        self.tree_visible
            .iter()
            .position(|&index| self.tree[index].path == path)
    }

    /// Height of the Files card's viewport, below the filter row.
    fn tree_viewport(&self) -> f32 {
        (self.layout().sidebar.h - FILES_TOP - 10.0).max(TREE_ROW_H)
    }

    /// Recompute the visible rows after the filter or the tree changed, and
    /// keep the keyboard cursor somewhere that still exists.
    fn sync_filter(&mut self) {
        self.tree_visible = self.visible_tree();
        let cursor_visible = self
            .tree_cursor
            .as_ref()
            .is_some_and(|path| self.visible_pos(path).is_some());
        if !cursor_visible {
            self.tree_cursor = self
                .tree_visible
                .first()
                .map(|&index| self.tree[index].path.clone());
        }
        let rows = self.tree_visible.len() as f32 * (TREE_ROW_H + TREE_ROW_GAP);
        let max = (rows - self.tree_viewport()).max(0.0);
        self.sidebar_scroll = self.sidebar_scroll.clamp(0.0, max);
        let cursor = self.tree_cursor.clone();
        if let Some(pos) = cursor.and_then(|path| self.visible_pos(&path)) {
            self.ensure_tree_row_visible(pos);
        }
    }

    fn focus_filter(&mut self) {
        self.sidebar_open = true;
        self.sidebar_tab = SidebarTab::Files;
        self.focused = false;
        self.git_focused = false;
        self.files_focused = false;
        if let Some(find) = self.find.as_mut() {
            find.focus = FindField::None;
        }
        self.filter_focused = true;
        self.filter.select_all();
        self.caret_on = true;
    }

    /// Step the keyboard cursor through the visible rows.
    fn move_tree_cursor(&mut self, delta: i32) {
        if self.tree_visible.is_empty() {
            return;
        }
        let current = self
            .tree_cursor
            .clone()
            .and_then(|path| self.visible_pos(&path));
        let last = self.tree_visible.len() as i32 - 1;
        let next = match current {
            Some(pos) => (pos as i32 + delta).clamp(0, last) as usize,
            None if delta < 0 => last as usize,
            None => 0,
        };
        if let Some(&index) = self.tree_visible.get(next) {
            self.tree_cursor = Some(self.tree[index].path.clone());
            self.ensure_tree_row_visible(next);
        }
    }

    /// Scroll the Files card so row `pos` is inside the viewport.
    fn ensure_tree_row_visible(&mut self, pos: usize) {
        let row_h = TREE_ROW_H;
        let top = pos as f32 * (row_h + TREE_ROW_GAP);
        let viewport = self.tree_viewport();
        let rows = self.tree_visible.len() as f32 * (row_h + TREE_ROW_GAP);
        let max = (rows - viewport).max(0.0);
        if top < self.sidebar_scroll {
            self.sidebar_scroll = top;
        } else if top + row_h > self.sidebar_scroll + viewport {
            self.sidebar_scroll = top + row_h - viewport;
        }
        self.sidebar_scroll = self.sidebar_scroll.clamp(0.0, max);
    }

    /// Right arrow: unfold the cursor's folder, or step down a row.
    fn tree_step_in(&mut self) {
        let Some(path) = self.tree_cursor.clone() else {
            self.move_tree_cursor(1);
            return;
        };
        let folded = self
            .tree
            .iter()
            .find(|entry| entry.path == path)
            .is_some_and(|entry| entry.is_dir && !self.expanded.contains(&path));
        if folded {
            self.expanded.insert(path);
            self.rebuild_tree();
            self.sync_filter();
        }
    }

    /// Left arrow: fold the cursor's folder, else jump to its parent row.
    fn tree_step_out(&mut self) {
        let Some(path) = self.tree_cursor.clone() else {
            return;
        };
        let Some(entry) = self
            .tree
            .iter()
            .find(|entry| entry.path == path)
            .map(|entry| (entry.depth, entry.is_dir))
        else {
            return;
        };
        if entry.1 && self.expanded.contains(&path) {
            self.expanded.remove(&path);
            self.rebuild_tree();
            self.sync_filter();
            return;
        }
        let Some(pos) = self.visible_pos(&path) else {
            return;
        };
        let parent = self.tree_visible[..pos]
            .iter()
            .rev()
            .find(|&&index| self.tree[index].depth < entry.0)
            .copied();
        if let Some(index) = parent {
            let target = self.tree[index].path.clone();
            if let Some(pos) = self.visible_pos(&target) {
                self.tree_cursor = Some(target);
                self.ensure_tree_row_visible(pos);
            }
        }
    }

    /// Enter: fold a folder, or open the file under the keyboard cursor.
    fn tree_activate(&mut self) {
        let Some(path) = self.tree_cursor.clone() else {
            return;
        };
        let Some(is_dir) = self
            .tree
            .iter()
            .find(|entry| entry.path == path)
            .map(|entry| entry.is_dir)
        else {
            return;
        };
        if is_dir {
            self.toggle_dir(&path);
            self.sync_filter();
        } else if self.doc.path() != Some(path.as_path())
            && self.confirm_discard(Pending::Load(path.clone()))
        {
            self.load(path);
        }
    }

    /// Enter in the filter box: activate the cursor, or the first match.
    fn activate_visible(&mut self) {
        let cursor_ok = self
            .tree_cursor
            .as_ref()
            .is_some_and(|path| self.visible_pos(path).is_some());
        if !cursor_ok {
            self.tree_cursor = self
                .tree_visible
                .first()
                .map(|&index| self.tree[index].path.clone());
        }
        self.tree_activate();
    }

    /// Show the find bar; `replace` opens the second field as well.
    ///
    /// Opening it takes the keyboard away from the document, exactly like the
    /// reference shell, and `close_find` gives it back.
    fn open_find(&mut self, replace: bool) {
        self.git_focused = false;
        self.focused = false;
        if let Some(find) = self.find.as_mut() {
            find.open(replace);
            return;
        }
        let seed = if self.doc.selection().is_empty() {
            String::new()
        } else {
            let text = self.doc.selection_text();
            if text.contains(['\n', '\r']) || text.chars().count() > 120 {
                String::new()
            } else {
                text
            }
        };
        let mut find = Find::new(seed, replace);
        find.sync(&self.doc);
        self.find = Some(find);
        self.find_select_current();
    }

    fn close_find(&mut self) {
        self.find = None;
        self.find_hits.clear();
        self.hover = Hover::None;
        // The bar is gone, so the document takes the keyboard back.
        self.focus_editor();
    }

    /// Recompute the matches of the current query and keep `current` in range.
    fn sync_matches(&mut self) {
        if let Some(find) = self.find.as_mut() {
            find.sync(&self.doc);
        }
    }

    fn find_select_current(&mut self) {
        let selection = self.find.as_ref().and_then(|find| find.selection());
        if let Some(selection) = selection {
            self.doc.set_selection(selection);
            self.caret_on = true;
            self.center_caret();
        }
    }

    /// Flip case-sensitive matching and refresh the highlighted matches.
    fn toggle_find_case(&mut self) {
        if let Some(find) = self.find.as_mut() {
            find.toggle_case(&self.doc);
        }
        self.find_select_current();
    }

    /// Show or hide the replacement row.
    fn toggle_find_replace(&mut self) {
        if let Some(find) = self.find.as_mut() {
            find.toggle_replace();
        }
    }

    fn find_step(&mut self, forward: bool) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if !find.step(forward) {
            self.status = Some("没有匹配项".to_owned());
            return;
        }
        self.find_select_current();
    }

    fn replace_current(&mut self) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if find.replace_current(&mut self.doc) {
            self.ensure_lines();
        }
        self.find_select_current();
        self.scroll_to_caret();
    }

    fn replace_all(&mut self) {
        let empty = self
            .find
            .as_ref()
            .is_none_or(|find| find.matches.is_empty());
        if empty {
            if self.find.is_some() {
                self.status = Some("没有匹配项".to_owned());
            }
            return;
        }
        let count = self
            .find
            .as_mut()
            .expect("checked above")
            .replace_all(&mut self.doc);
        self.ensure_lines();
        self.scroll_to_caret();
        self.status = Some(format!("已替换 {count} 处"));
    }
}
impl App {
    pub fn draw(&mut self, g: &mut Gfx) {
        // The face may have changed since the last frame; adopt its cell metrics
        // before the wrap budget below is derived, so a family swap re-flows the
        // text in the same frame it starts rendering with the new glyphs.
        self.cells = g.cells();
        self.ensure_lines();
        self.clamp_scroll();
        if self.find.as_ref().is_some_and(|find| find.stale(&self.doc)) {
            self.sync_matches();
        }
        let l = self.layout();
        g.clear(self.pal.window_bg);
        self.draw_title(g, &l);
        if self.sidebar_open {
            self.draw_sidebar(g, &l);
        }
        self.draw_editor(g, &l);
        if self.inspector.open {
            self.inspector.draw(g, l.editor, &self.theme, &self.pal);
        }
        if self.find.is_some() {
            self.draw_find_bar(g, &l);
        }
        self.draw_status(g, &l);
        // The drop-down card floats over the sidebar, the editor and the
        // status bar, so the menu draws once those layers are down; dialogs
        // still come after it.
        self.draw_menu(g, &l);
        self.draw_context(g, &l);
        self.draw_sort_menu(g);
        // The tooltip floats over the editor too, so it is painted after it.
        if let Some(name) = self.hover_name.clone()
            && !self.gestures.dragging()
            && !self.sidebar_drag
            && self.context.is_none()
        {
            self.draw_tooltip(g, &l, &name);
        }
        if self.settings.is_some() {
            self.draw_settings(g, &l);
        }
        if self.confirm.is_some() {
            self.draw_confirm(g, &l);
        }
        if let Some(studio) = self.studio.as_mut() {
            studio.draw(g, l.w, l.h, &self.theme, &self.pal);
        }
    }

    fn draw_title(&mut self, g: &mut Gfx, l: &Layout) {
        let pal = self.pal;
        g.fill(0.0, 0.0, l.w, TITLE_H, pal.titlebar_bg);
        // A filled pixel keeps the rule on one whole row; a line at a .5
        // offset bleeds into both rows and greys the edge.
        g.fill(0.0, TITLE_H - 1.0, l.w, 1.0, pal.border);

        // The PNG ships with this crate and is read straight from the source
        // tree so the executable can be run without an install step.
        let logo = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/rusk.png"));
        g.draw_image(logo, 8.0, 6.0, 16.0, 16.0);
        g.text(
            "Rusk",
            12.0,
            pal.text,
            30.0,
            7.0,
            (l.w - BUTTON_W * 3.0 - 40.0).max(10.0),
            16.0,
            true,
            false,
        );

        for (rect, hover, close) in [
            (l.minimize, Hover::Minimize, false),
            (l.maximize, Hover::Maximize, false),
            (l.close, Hover::Close, true),
        ] {
            if self.hover == hover {
                let bg = if close { pal.close_hover } else { pal.hover };
                g.fill(rect.x, rect.y, rect.w, rect.h, bg);
            }
            let ink = if self.hover == hover && close {
                theme::Color::rgb(1.0, 1.0, 1.0)
            } else if self.hover == hover {
                pal.text
            } else {
                pal.subtle
            };
            let cx = rect.x + rect.w / 2.0;
            let cy = rect.y + rect.h / 2.0;
            match hover {
                Hover::Minimize => {
                    g.line(cx - 5.0, cy, cx + 5.0, cy, ink, 1.2);
                }
                Hover::Maximize => {
                    let (hw, hh) = (5.0, 4.5);
                    if self.zoomed {
                        // Restore: the front window sits over a back one.
                        g.line(
                            cx - hw + 1.5,
                            cy - hh - 0.5,
                            cx + hw,
                            cy - hh - 0.5,
                            ink,
                            1.2,
                        );
                        g.line(cx + hw, cy - hh - 0.5, cx + hw, cy + hh - 1.5, ink, 1.2);
                        g.line(cx - hw, cy - hh + 1.5, cx - hw, cy + hh, ink, 1.2);
                        g.line(cx - hw, cy + hh, cx + hw - 1.5, cy + hh, ink, 1.2);
                        g.line(
                            cx + hw - 1.5,
                            cy + hh,
                            cx + hw - 1.5,
                            cy - hh + 1.5,
                            ink,
                            1.2,
                        );
                        g.line(
                            cx - hw,
                            cy - hh + 1.5,
                            cx + hw - 1.5,
                            cy - hh + 1.5,
                            ink,
                            1.2,
                        );
                    } else {
                        g.line(cx - hw, cy - hh, cx + hw, cy - hh, ink, 1.2);
                        g.line(cx + hw, cy - hh, cx + hw, cy + hh, ink, 1.2);
                        g.line(cx + hw, cy + hh, cx - hw, cy + hh, ink, 1.2);
                        g.line(cx - hw, cy + hh, cx - hw, cy - hh, ink, 1.2);
                    }
                }
                _ => {
                    g.line(cx - 4.5, cy - 4.5, cx + 4.5, cy + 4.5, ink, 1.3);
                    g.line(cx + 4.5, cy - 4.5, cx - 4.5, cy + 4.5, ink, 1.3);
                }
            }
        }
    }

    fn draw_menu(&mut self, g: &mut Gfx, l: &Layout) {
        let pal = self.pal;
        self.menu_hits.clear();
        self.menu_card = None;
        for (index, menu) in Menu::ALL.iter().enumerate() {
            let (_, rect) = l.menus[index];
            let open = self.open_menu == Some(*menu);
            let hovered = self.hover == Hover::Menu(*menu);
            if open || hovered {
                let bg = if open {
                    pal.current
                } else if hovered {
                    pal.hover
                } else {
                    pal.pressed
                };
                g.round_fill(rect.x, rect.y, rect.w, rect.h, 6.0, bg);
            }
            // The label sits centred in its 48 DIP cell, measured first: the
            // reference menu button centres its text, and a fixed offset drifts as
            // soon as a label's width changes.
            let label = menu.label();
            let tw = g.measure(label, 11.0, true, false);
            g.text(
                label,
                11.0,
                pal.text,
                rect.x + (rect.w - tw) * 0.5,
                7.0,
                tw.max(1.0),
                16.0,
                true,
                false,
            );
        }

        let Some(open) = self.open_menu else {
            return;
        };
        let card = menu_card_rect(&l.menus, open);
        self.menu_card = Some(card);
        g.round_fill(
            card.x + 2.0,
            card.y + 4.0,
            card.w,
            card.h,
            10.0,
            theme::Color::rgba(0.0, 0.0, 0.0, 0.30),
        );
        g.round_fill(card.x, card.y, card.w, card.h, 8.0, pal.editor_bg);
        g.fill(card.x + 8.0, card.y, card.w - 16.0, 1.0, pal.border);

        let mut y = card.y + 4.0;
        let mut item = 0usize;
        for row in menu_rows(open) {
            match row {
                MenuRow::Separator => {
                    g.fill(card.x + 8.0, y + 4.0, card.w - 16.0, 1.0, pal.border);
                    y += 9.0;
                }
                MenuRow::Command(command) => {
                    let rect = Rect::new(card.x + 4.0, y, card.w - 8.0, 26.0);
                    if self.hover == Hover::MenuItem(item) {
                        g.round_fill(rect.x, rect.y, rect.w, rect.h, 5.0, pal.hover);
                    }
                    let (label, shortcut) = command_meta(*command);
                    g.text(
                        label,
                        11.5,
                        pal.text,
                        rect.x + 8.0,
                        rect.y + 5.0,
                        (rect.w - 20.0).max(8.0),
                        17.0,
                        true,
                        false,
                    );
                    if !shortcut.is_empty() {
                        let width = g.measure(shortcut, 9.5, true, false);
                        g.text(
                            shortcut,
                            9.5,
                            pal.subtle,
                            rect.right() - width - 8.0,
                            rect.y + 6.5,
                            width + 2.0,
                            15.0,
                            true,
                            false,
                        );
                    }
                    self.menu_hits.push((rect, *command));
                    y += 26.0;
                    item += 1;
                }
            }
        }
    }

    /// The tree's right-click menu, drawn in the same card language as the
    /// menu bar's drop-downs.
    fn draw_context(&mut self, g: &mut Gfx, l: &Layout) {
        let pal = self.pal;
        self.context_hits.clear();
        self.context_card = None;
        let Some(menu) = self.context.as_ref() else {
            return;
        };
        let target = menu.target.clone();
        let at = menu.at;
        let rows = context_rows(target.as_deref());

        let width = 196.0;
        let mut height = 8.0;
        for row in &rows {
            height += if row.is_some() { 26.0 } else { 9.0 };
        }
        let x = at.0.min(l.w - width - 6.0).max(6.0);
        let y = at.1.min(l.h - height - 6.0).max(TITLE_H + 2.0);
        let card = Rect::new(x, y, width, height);
        self.context_card = Some(card);
        g.round_fill(
            card.x + 2.0,
            card.y + 4.0,
            card.w,
            card.h,
            10.0,
            theme::Color::rgba(0.0, 0.0, 0.0, 0.30),
        );
        g.round_fill(card.x, card.y, card.w, card.h, 8.0, pal.editor_bg);
        g.round_stroke(card.x, card.y, card.w, card.h, 8.0, pal.border, 1.0);

        let mut row_y = card.y + 4.0;
        let mut item = 0usize;
        for row in rows {
            match row {
                None => {
                    g.fill(card.x + 8.0, row_y + 4.0, card.w - 16.0, 1.0, pal.border);
                    row_y += 9.0;
                }
                Some(action) => {
                    let rect = Rect::new(card.x + 4.0, row_y, card.w - 8.0, 26.0);
                    if self.hover == Hover::ContextItem(item) {
                        g.round_fill(rect.x, rect.y, rect.w, rect.h, 5.0, pal.hover);
                    }
                    let color = if action.danger() {
                        pal.close_hover
                    } else {
                        pal.text
                    };
                    g.text(
                        action.label(),
                        11.0,
                        color,
                        rect.x + 8.0,
                        rect.y + 5.0,
                        (rect.w - 16.0).max(8.0),
                        17.0,
                        true,
                        false,
                    );
                    self.context_hits.push((rect, action));
                    row_y += 26.0;
                    item += 1;
                }
            }
        }
    }

    /// The Files and Outline sidebars: the tab strip, the header row, the two
    /// section rules and the card the tree scrolls inside, at the reference shell's
    /// anchors (tabs +14, rule +40, header +51, rule +80, card +91).
    fn draw_sidebar(&mut self, g: &mut Gfx, l: &Layout) {
        let pal = self.pal;
        let sidebar = l.sidebar;
        let inner_x = sidebar.x + 10.0;
        let inner_w = (sidebar.w - 20.0).max(0.0);
        g.fill(sidebar.x, sidebar.y, sidebar.w, sidebar.h, pal.sidebar_bg);

        self.outline_hits.clear();
        self.outline_folds.clear();
        self.file_hits.clear();
        self.rename_rect = None;
        // The hit areas below are set only while their controls paint; a tab
        // that is not showing must not leave last frame's targets live.
        self.filter_rect = Rect::default();
        self.filter_clear = Rect::default();
        self.empty_open = Rect::default();
        // A fold, a filter or a tab switch can shrink the rows under the
        // current offset, so the scroll settles inside the new extent here.
        self.sidebar_scroll = self.sidebar_scroll.clamp(0.0, self.sidebar_max_scroll());
        self.draw_sidebar_tabs(g, l);

        // The header row sits between the two rules and names the panel; the
        // Files header also carries the sort and refresh controls.
        let header_y = sidebar.y + 51.0;
        let title = match self.sidebar_tab {
            SidebarTab::Files | SidebarTab::Outline => "工作区",
            SidebarTab::Git => "版本控制",
        };
        g.text(
            title,
            11.0,
            pal.subtle,
            inner_x + 2.0,
            header_y + 4.0,
            (inner_w - 4.0).max(8.0),
            15.0,
            true,
            false,
        );
        if self.sidebar_tab == SidebarTab::Files {
            self.draw_files_header(g, sidebar);
        } else {
            self.sort_btn = Rect::default();
            self.refresh_btn = Rect::default();
        }
        // The rule under the header closes the panel head.
        g.fill(inner_x, sidebar.y + 80.0, inner_w, 1.0, pal.tab_border);

        // Files and Outline scroll inside their own card, like the reference tree
        // container. The Git panel has no card: it starts right under the
        // header rule and runs to the sidebar's bottom padding.
        if self.sidebar_tab == SidebarTab::Git {
            let panel_y = sidebar.y + 81.0;
            let panel_h = (sidebar.bottom() - 10.0 - panel_y).max(0.0);
            g.push_clip(inner_x, panel_y, inner_w, panel_h);
            self.draw_git(g, l);
            g.pop_clip();
        } else if self.sidebar_tab == SidebarTab::Files {
            // Files own a filter row between the header rule and the card.
            self.draw_filter(g, sidebar);
            let tree_y = sidebar.y + FILES_TOP;
            let tree_h = (sidebar.bottom() - 10.0 - tree_y).max(0.0);
            g.fill(inner_x, tree_y, inner_w, tree_h, pal.tree_bg);
            g.push_clip(inner_x, tree_y, inner_w, tree_h);
            self.draw_files(g, l, tree_y, tree_h);
            g.pop_clip();
        } else {
            let tree_y = sidebar.y + 91.0;
            let tree_h = (sidebar.bottom() - 10.0 - tree_y).max(0.0);
            g.fill(inner_x, tree_y, inner_w, tree_h, pal.tree_bg);
            g.push_clip(inner_x, tree_y, inner_w, tree_h);
            self.draw_outline(g, l);
            g.pop_clip();
        }

        // The list's scrollbar floats over the card's right edge, only while
        // the rows overflow the tab's viewport.
        self.draw_sidebar_scrollbar(g);

        // The sidebar/editor rule owns its own column, the whole way down. It
        // doubles as the width handle: lit while hovered or dragged.
        let edge = if self.sidebar_drag || self.hover == Hover::SidebarEdge {
            pal.accent
        } else {
            pal.border
        };
        let edge_w = if self.sidebar_drag { 2.0 } else { 1.0 };
        g.fill(sidebar.right(), sidebar.y, edge_w, sidebar.h, edge);
    }

    /// The active list's scrollbar, styled like the editor's.
    fn draw_sidebar_scrollbar(&mut self, g: &mut Gfx) {
        let Some(bar) = self.sidebar_scrollbar() else {
            return;
        };
        let (track, thumb) = (bar.track, bar.thumb);
        let pal = self.pal;
        let radius = track.w * 0.5;
        g.round_fill(track.x, track.y, track.w, track.h, radius, pal.scroll_track);
        let color = if self.sidebar_scroll_drag.is_some() || self.sidebar_scroll_hover {
            pal.scroll_thumb_active
        } else {
            pal.scroll_thumb
        };
        g.round_fill(thumb.x, thumb.y, thumb.w, thumb.h, radius, color);
    }

    /// The Files filter field, between the header rule and the tree card.
    fn draw_filter(&mut self, g: &mut Gfx, sidebar: Rect) {
        let pal = self.pal;
        let radius = (self.theme.metrics.radius - 2.0).max(1.0);
        let inner_x = sidebar.x + 10.0;
        let inner_w = (sidebar.w - 20.0).max(0.0);
        let field = Rect::new(inner_x, sidebar.y + 86.0, inner_w, 24.0);
        self.filter_rect = field;
        let focused = self.filter_focused;
        let hovered = self.hover == Hover::Filter;
        let border = if focused {
            pal.input_focus_border
        } else if hovered {
            pal.tab_border
        } else {
            pal.input_border
        };
        g.round_fill(field.x, field.y, field.w, field.h, radius, pal.input_bg);
        g.round_stroke(field.x, field.y, field.w, field.h, radius, border, 1.0);
        g.icon(
            "\u{E721}",
            11.0,
            if focused {
                pal.input_text
            } else {
                pal.input_placeholder
            },
            field.x + 7.0,
            field.y + 6.0,
            12.0,
            12.0,
        );

        let text_x = field.x + 25.0;
        let clear_space = if self.filter.is_empty() { 8.0 } else { 26.0 };
        let text_w = (field.right() - text_x - clear_space).max(8.0);
        let preview = self.field_preview(&self.filter, Focus::Filter);
        let selected = self.filter.selection();
        if focused && !selected.is_empty() && self.composition.is_none() && self.window_focused {
            let x0 = text_x
                + g.measure(
                    &self.filter.text()[..self.filter.byte_at(selected.start)],
                    11.0,
                    true,
                    false,
                );
            let x1 = text_x
                + g.measure(
                    &self.filter.text()[..self.filter.byte_at(selected.end)],
                    11.0,
                    true,
                    false,
                );
            let x0 = x0.min(text_x + text_w);
            let x1 = x1.min(text_x + text_w);
            g.fill(
                x0,
                field.y + 5.0,
                (x1 - x0).max(1.0),
                field.h - 10.0,
                pal.selection,
            );
        }
        let (shown, color) = if preview.is_empty() {
            ("筛选文件", pal.input_placeholder)
        } else {
            (preview.as_str(), pal.input_text)
        };
        g.text(
            shown,
            11.0,
            color,
            text_x,
            field.y + 4.0,
            text_w,
            16.0,
            true,
            false,
        );
        if focused && self.window_focused && self.caret_on {
            let caret_x = self
                .field_caret_x(g, &self.filter, Focus::Filter, text_x, 11.0, false)
                .min(text_x + text_w);
            g.line(
                caret_x,
                field.y + 6.0,
                caret_x,
                field.y + field.h - 6.0,
                pal.accent,
                1.0,
            );
        }
        if !self.filter.is_empty() {
            let clear = Rect::new(field.right() - 24.0, field.y + 2.0, 20.0, 20.0);
            self.filter_clear = clear;
            if self.hover == Hover::FilterClear {
                g.round_fill(clear.x, clear.y, clear.w, clear.h, 4.0, pal.tab_hover_bg);
            }
            let gw = g.measure_icon("\u{E711}", 9.0);
            g.icon(
                "\u{E711}",
                9.0,
                pal.input_placeholder,
                clear.x + (clear.w - gw) * 0.5,
                clear.y + (clear.h - 9.0) * 0.5,
                gw,
                9.0,
            );
        }
    }

    /// The sort and refresh buttons in the Files header, flush right.
    fn draw_files_header(&mut self, g: &mut Gfx, sidebar: Rect) {
        let pal = self.pal;
        let radius = (self.theme.metrics.radius - 2.0).max(1.0);
        let inner_x = sidebar.x + 10.0;
        let inner_w = (sidebar.w - 20.0).max(0.0);
        let header_y = sidebar.y + 51.0;

        let refresh = Rect::new(inner_x + inner_w - 27.0, header_y, 27.0, 23.0);
        self.refresh_btn = refresh;
        if self.hover == Hover::Refresh {
            g.round_fill(
                refresh.x,
                refresh.y,
                refresh.w,
                refresh.h,
                radius,
                pal.tree_hover_bg,
            );
        }
        g.icon(
            "\u{E72C}",
            13.0,
            pal.tree_muted,
            refresh.x + 6.0,
            refresh.y + 4.0,
            15.0,
            15.0,
        );

        // The sort button reads "{order} ↓" and opens the sort panel, whose top
        // row picks the direction and whose list picks the order.
        let arrow = sort_glyph(self.sort, self.sort_reverse);
        let label = format!("{} {}", order_label(self.sort), arrow);
        let label_w = g.measure(&label, 11.0, true, false);
        let chevron_w = g.measure_icon("\u{E70D}", 10.0);
        let w = 8.0 + label_w + 3.0 + chevron_w + 6.0;
        let sort = Rect::new(refresh.x - 4.0 - w, header_y, w, 23.0);
        self.sort_btn = sort;
        let bg = if self.hover == Hover::Sort || self.sort_menu_open {
            pal.tab_active_bg
        } else {
            pal.tab_hover_bg
        };
        g.round_fill(sort.x, sort.y, sort.w, sort.h, radius, bg);
        g.round_stroke(sort.x, sort.y, sort.w, sort.h, radius, pal.tab_border, 1.0);
        g.text(
            &label,
            11.0,
            pal.tab_active_text,
            sort.x + 8.0,
            sort.y + 4.0,
            label_w.max(1.0),
            15.0,
            true,
            false,
        );
        let chevron_x = sort.x + 8.0 + label_w + 3.0;
        g.icon(
            "\u{E70D}",
            10.0,
            pal.tree_muted,
            chevron_x,
            sort.y + 6.0,
            chevron_w,
            11.0,
        );
    }

    /// The sort panel under the header button: a direction row (正向 / 反向)
    /// above a divider, then the three orders with the active one's arrow.
    fn draw_sort_menu(&mut self, g: &mut Gfx) {
        let pal = self.pal;
        self.sort_hits.clear();
        self.sort_card = None;
        if !self.sort_menu_open || self.sidebar_tab != SidebarTab::Files || !self.sidebar_open {
            self.sort_menu_open = false;
            return;
        }
        let button = self.sort_btn;
        let width = 140.0;
        let x = (button.x + button.w - width).max(6.0);
        let y = button.y + button.h + 4.0;
        let height = 8.0 + 26.0 + 9.0 + 3.0 * 26.0 + 4.0;
        let card = Rect::new(x, y, width, height);
        self.sort_card = Some(card);
        g.round_fill(
            card.x + 2.0,
            card.y + 4.0,
            card.w,
            card.h,
            10.0,
            theme::Color::rgba(0.0, 0.0, 0.0, 0.30),
        );
        g.round_fill(card.x, card.y, card.w, card.h, 8.0, pal.editor_bg);
        g.round_stroke(card.x, card.y, card.w, card.h, 8.0, pal.border, 1.0);

        // Direction chips: the natural order on the left, its flip on the right.
        let chip_gap = 4.0;
        let chip_w = (card.w - 8.0 - chip_gap) * 0.5;
        for (index, reverse) in [false, true].into_iter().enumerate() {
            let chip = Rect::new(
                card.x + 4.0 + index as f32 * (chip_w + chip_gap),
                card.y + 4.0,
                chip_w,
                26.0,
            );
            let active = self.sort_reverse == reverse;
            if active {
                g.round_fill(chip.x, chip.y, chip.w, chip.h, 5.0, pal.current);
            } else if self.hover == Hover::SortItem(index) {
                g.round_fill(chip.x, chip.y, chip.w, chip.h, 5.0, pal.hover);
            }
            let label = format!(
                "{} {}",
                sort_glyph(self.sort, reverse),
                if reverse { "反向" } else { "正向" }
            );
            let text_w = g.measure(&label, 11.0, active, false);
            g.text(
                &label,
                11.0,
                if active { pal.text } else { pal.subtle },
                chip.x + (chip.w - text_w) * 0.5,
                chip.y + 5.0,
                text_w.max(1.0),
                17.0,
                active,
                false,
            );
            self.sort_hits.push((chip, SortAction::Direction(reverse)));
        }
        g.fill(
            card.x + 8.0,
            card.y + 4.0 + 26.0 + 4.0,
            card.w - 16.0,
            1.0,
            pal.border,
        );

        let modes: [(SortMode, &str); 3] = [
            (SortMode::Name, "名称"),
            (SortMode::Modified, "时间"),
            (SortMode::Size, "大小"),
        ];
        let mut row_y = card.y + 4.0 + 26.0 + 9.0;
        for (index, (mode, label)) in modes.into_iter().enumerate() {
            let row = Rect::new(card.x + 4.0, row_y, card.w - 8.0, 26.0);
            let active = self.sort == mode;
            if self.hover == Hover::SortItem(2 + index) {
                g.round_fill(row.x, row.y, row.w, row.h, 5.0, pal.hover);
            }
            g.text(
                label,
                11.0,
                if active { pal.text } else { pal.subtle },
                row.x + 8.0,
                row.y + 5.0,
                (row.w - 16.0).max(8.0),
                17.0,
                active,
                false,
            );
            if active {
                let arrow = sort_glyph(mode, self.sort_reverse);
                let arrow_w = g.measure(arrow, 10.0, false, false);
                g.text(
                    arrow,
                    10.0,
                    pal.accent,
                    row.x + row.w - 10.0 - arrow_w,
                    row.y + 6.0,
                    arrow_w.max(1.0),
                    17.0,
                    false,
                    false,
                );
            }
            self.sort_hits.push((row, SortAction::Mode(mode)));
            row_y += 26.0;
        }
    }

    /// The 文件 / 大纲 / Git strip and the rule under it, at the reference tab
    /// geometry: 26 DIP cells, 12 DIP labels, a 22 DIP indicator.
    fn draw_sidebar_tabs(&mut self, g: &mut Gfx, l: &Layout) {
        let pal = self.pal;
        let radius = (self.theme.metrics.radius - 4.0).max(1.0);
        let tabs = [SidebarTab::Files, SidebarTab::Outline, SidebarTab::Git];
        for (index, tab) in tabs.into_iter().enumerate() {
            let rect = l.tabs[index];
            let selected = self.sidebar_tab == tab;
            let hovered = self.hover == Hover::Tab(tab);
            if hovered && !selected {
                g.round_fill(rect.x, rect.y, rect.w, rect.h, radius, pal.tab_hover_bg);
            }
            let (color, bold) = if selected {
                (pal.tab_active_text, true)
            } else if hovered {
                (pal.tab_text, true)
            } else {
                (pal.tab_text, false)
            };
            let label = tab_label(tab);
            let tw = g.measure(label, 12.0, bold, false);
            g.text(
                label,
                12.0,
                color,
                rect.x + (rect.w - tw) * 0.5,
                rect.y + 5.0,
                tw.max(1.0),
                16.0,
                bold,
                false,
            );
            if selected {
                g.round_fill(
                    rect.x + (rect.w - 22.0) * 0.5,
                    rect.y + 24.0,
                    22.0,
                    2.0,
                    1.0,
                    pal.tab_active_text,
                );
            }
        }
        // The rule right under the tab strip.
        g.fill(
            l.sidebar.x + 10.0,
            l.sidebar.y + 40.0,
            l.sidebar.w - 20.0,
            1.0,
            pal.tab_border,
        );
    }

    fn draw_outline(&mut self, g: &mut Gfx, l: &Layout) {
        let pal = self.pal;
        let sidebar = l.sidebar;
        let tree_x = sidebar.x + 10.0;
        let tree_w = (sidebar.w - 20.0).max(0.0);
        let tree_y = sidebar.y + 91.0;
        let outline = self.doc.outline();
        if outline.is_empty() {
            g.text(
                "还没有标题",
                11.0,
                pal.tree_muted,
                tree_x + 8.0,
                tree_y + 10.0,
                tree_w - 16.0,
                15.0,
                true,
                false,
            );
            return;
        }

        let head = self.doc.selection().head;
        let mut active = 0usize;
        for (index, item) in outline.iter().enumerate() {
            if item.byte <= head {
                active = index;
            }
        }

        let mut visible = Vec::new();
        let mut folded: Vec<u8> = Vec::new();
        for (index, item) in outline.iter().enumerate() {
            while folded.last().is_some_and(|level| item.level <= *level) {
                folded.pop();
            }
            if !folded.is_empty() {
                continue;
            }
            visible.push(index);
            if self.collapsed.contains(&item.byte) {
                folded.push(item.level);
            }
        }

        let radius = self.theme.metrics.radius;
        let mut offset = -self.sidebar_scroll;
        for index in visible {
            let item = &outline[index];
            let (size, bold): (f32, bool) = match item.level {
                1 => (13.0, true),
                2 => (12.0, false),
                _ => (11.5, false),
            };
            let line = (size * 1.336).round();
            let row_h = line + 2.0 * OUTLINE_PAD;
            let y = tree_y + offset;
            offset += row_h + OUTLINE_GAP;
            if y + row_h < tree_y || y > tree_y + (sidebar.h - 101.0) {
                continue;
            }
            let indent = OUTLINE_STEP * f32::from(item.level.saturating_sub(1));
            let has_children = outline
                .get(index + 1)
                .is_some_and(|next| next.level > item.level);
            let hovered = self.hover == Hover::Outline(index);
            let selected = index == active;
            // The label runs from the level's indent to the card's right
            // edge; a fold chevron, when present, sits inside its right end.
            let label_x = tree_x + indent;
            let label_w = (tree_w - indent).max(8.0);
            if selected {
                g.round_fill(label_x, y, label_w, row_h, radius, pal.tree_selected_bg);
            } else if hovered {
                g.round_fill(label_x, y, label_w, row_h, radius, pal.tree_hover_bg);
            }
            self.outline_hits
                .push((Rect::new(label_x, y, label_w, row_h), item.byte));
            if has_children {
                let fold = Rect::new(
                    label_x + label_w - OUTLINE_EDGE - OUTLINE_FOLD_W,
                    y,
                    OUTLINE_FOLD_W,
                    row_h,
                );
                self.outline_folds.push((fold, item.byte));
                let glyph = if self.collapsed.contains(&item.byte) {
                    "\u{E76C}"
                } else {
                    "\u{E70D}"
                };
                let gw = g.measure_icon(glyph, 10.0);
                g.icon(
                    glyph,
                    10.0,
                    pal.tree_muted,
                    fold.x + (OUTLINE_FOLD_W - gw) * 0.5,
                    y + (row_h - 13.0) * 0.5,
                    gw,
                    13.0,
                );
            }
            let color = if selected {
                pal.tree_selected_text
            } else {
                pal.tree_text
            };
            let text_w =
                label_w - OUTLINE_EDGE - 8.0 - if has_children { OUTLINE_FOLD_W } else { 0.0 };
            g.text(
                &item.text,
                size,
                color,
                label_x + 4.0,
                y + OUTLINE_PAD,
                text_w.max(8.0),
                line,
                bold,
                false,
            );
        }
    }

    fn draw_files(&mut self, g: &mut Gfx, l: &Layout, tree_y: f32, tree_h: f32) {
        let pal = self.pal;
        let sidebar = l.sidebar;
        self.hover_name = None;
        let tree_x = sidebar.x + 10.0;
        let tree_w = (sidebar.w - 20.0).max(0.0);
        self.tree_visible = self.visible_tree();
        let row_step = TREE_ROW_H + TREE_ROW_GAP;
        let max = (self.tree_visible.len() as f32 * row_step - tree_h).max(0.0);
        self.sidebar_scroll = self.sidebar_scroll.clamp(0.0, max);

        if self.tree.is_empty() {
            if self.tree_root.is_none() {
                self.draw_open_folder(g, tree_x, tree_y, tree_w);
            } else {
                g.text(
                    "这里没有 Markdown 文件",
                    11.0,
                    pal.tree_muted,
                    tree_x + 10.0,
                    tree_y + 10.0,
                    (tree_w - 20.0).max(8.0),
                    15.0,
                    true,
                    false,
                );
            }
            return;
        }
        if self.tree_visible.is_empty() {
            g.text(
                "没有匹配的文件",
                11.0,
                pal.tree_muted,
                tree_x + 10.0,
                tree_y + 10.0,
                (tree_w - 20.0).max(8.0),
                15.0,
                false,
                false,
            );
            return;
        }

        // Rows are 28 DIP tall with a 1 DIP gap — the reference tree's rhythm —
        // and the background spans the card's full width.
        let first_y = tree_y - self.sidebar_scroll;
        let current = self.doc.path().map(Path::to_path_buf);
        let cursor = self.tree_cursor.clone();
        let keyboard = self.files_focused || self.filter_focused;

        for (pos, &index) in self.tree_visible.iter().enumerate() {
            let y = first_y + row_step * pos as f32;
            if y + TREE_ROW_H < tree_y || y > tree_y + tree_h {
                continue;
            }
            let row_h = TREE_ROW_H;
            let entry = &self.tree[index];
            let active = !entry.is_dir && current.as_deref() == Some(entry.path.as_path());
            let code = if entry.is_dir {
                None
            } else {
                self.git.as_ref().and_then(|git| git.code(&entry.path))
            };
            let hovered = self.hover == Hover::File(index);
            let row = Rect::new(tree_x, y, tree_w, row_h);
            self.file_hits.push((row, index));
            if active {
                g.round_fill(
                    row.x,
                    row.y,
                    row.w,
                    row.h,
                    self.theme.metrics.radius,
                    pal.tree_selected_bg,
                );
            } else if hovered {
                g.round_fill(
                    row.x,
                    row.y,
                    row.w,
                    row.h,
                    self.theme.metrics.radius,
                    pal.tree_hover_bg,
                );
            }

            // Guides trace each nesting level down the row, so deep entries
            // keep their ancestry readable.
            for level in 1..=entry.depth {
                let gx = row.x + 4.0 + 12.0 * level as f32 - 6.0;
                g.fill(gx, y + 3.0, 1.0, row_h - 6.0, pal.tab_border);
            }
            if active {
                // A slim accent rail marks the open document.
                g.round_fill(row.x + 1.0, y + 6.0, 2.5, row_h - 12.0, 1.25, pal.accent);
            }
            if keyboard && cursor.as_deref() == Some(entry.path.as_path()) {
                g.round_stroke(
                    row.x + 0.5,
                    y + 0.5,
                    row.w - 1.0,
                    row.h - 1.0,
                    self.theme.metrics.radius,
                    pal.accent,
                    1.0,
                );
            }

            if self
                .rename
                .as_ref()
                .is_some_and(|rename| rename.path == entry.path)
            {
                self.rename_rect = Some(row);
                let edit = self
                    .rename
                    .as_ref()
                    .map(|rename| rename.edit.clone())
                    .unwrap_or_default();
                let selection = edit.selection();
                let field = Rect::new(row.x + 4.0, row.y + 2.0, row.w - 8.0, row.h - 4.0);
                let radius = self.theme.metrics.radius;
                g.round_fill(field.x, field.y, field.w, field.h, radius, pal.input_bg);
                g.round_stroke(
                    field.x,
                    field.y,
                    field.w,
                    field.h,
                    radius,
                    pal.input_focus_border,
                    1.0,
                );
                let text_x = field.x + 6.0 + entry.depth as f32 * 14.0;
                // The IME preview redraws the text around the caret, so the
                // plain value's offsets no longer line up with it.
                if !selection.is_empty() && self.composition.is_none() {
                    let start: String = edit.text().chars().take(selection.start).collect();
                    let end: String = edit.text().chars().take(selection.end).collect();
                    let x0 = text_x + g.measure(&start, 11.5, true, entry.is_dir);
                    let x1 = text_x + g.measure(&end, 11.5, true, entry.is_dir);
                    g.fill(x0, y + 5.0, (x1 - x0).max(1.0), row_h - 10.0, pal.selection);
                }
                let caret_x =
                    self.field_caret_x(g, &edit, Focus::Rename, text_x, 11.5, entry.is_dir);
                let shown = self.field_preview(&edit, Focus::Rename);
                g.text(
                    &shown,
                    11.5,
                    pal.text,
                    text_x,
                    y + 6.0,
                    (field.right() - text_x - 6.0).max(8.0),
                    16.0,
                    true,
                    entry.is_dir,
                );
                if self.window_focused && self.caret_on {
                    g.line(caret_x, y + 7.0, caret_x, y + row_h - 7.0, pal.accent, 1.0);
                }
                continue;
            }

            // indent → 14 DIP glyph cell → 4 DIP → name, the reference row's
            // padding left: `4 + 12 * depth`.
            let indent = 4.0 + 12.0 * entry.depth as f32;
            let glyph_x = row.x + indent;
            let glyph = if entry.is_dir {
                if self.expanded.contains(&entry.path) {
                    "\u{E70D}"
                } else {
                    "\u{E76C}"
                }
            } else {
                "\u{E8A5}"
            };
            let glyph_size = if entry.is_dir { 10.0 } else { 13.0 };
            let gw = g.measure_icon(glyph, glyph_size);
            g.icon(
                glyph,
                glyph_size,
                pal.tree_muted,
                glyph_x + (14.0 - gw) * 0.5,
                y + (row_h - glyph_size * 1.336).round() * 0.5,
                gw,
                (glyph_size * 1.336).round(),
            );
            let text_x = glyph_x + 18.0;
            let color = if active {
                pal.tree_selected_text
            } else {
                pal.tree_text
            };
            let name_w = (row.right() - text_x - if code.is_some() { 24.0 } else { 8.0 }).max(8.0);
            if hovered && g.measure(&entry.name, 12.0, true, entry.is_dir) > name_w {
                self.hover_name = Some(entry.name.clone());
            }
            g.text(
                &entry.name,
                12.0,
                color,
                text_x,
                y + 6.0,
                name_w,
                16.0,
                true,
                entry.is_dir,
            );
            if let Some(code) = code {
                // A Git change shows as a small lettered badge, coloured by
                // the porcelain status.
                let badge = Rect::new(row.right() - 20.0, y + (row_h - 14.0) * 0.5, 14.0, 14.0);
                g.round_fill(
                    badge.x,
                    badge.y,
                    badge.w,
                    badge.h,
                    3.0,
                    git_badge(code, pal),
                );
                let label = code.to_string();
                let lw = g.measure(&label, 8.5, true, true);
                g.text(
                    &label,
                    8.5,
                    theme::Color::rgb(1.0, 1.0, 1.0),
                    badge.x + (badge.w - lw) * 0.5,
                    badge.y + 1.5,
                    lw + 1.0,
                    11.0,
                    true,
                    true,
                );
            }
        }
    }

    /// The empty tree's call to action: a centred "open folder" button.
    fn draw_open_folder(&mut self, g: &mut Gfx, tree_x: f32, tree_y: f32, tree_w: f32) {
        let pal = self.pal;
        let w = 128.0;
        let h = 30.0;
        let rect = Rect::new(tree_x + (tree_w - w) * 0.5, tree_y + 26.0, w, h);
        self.empty_open = rect;
        let hovered = self.hover == Hover::OpenFolder;
        g.round_fill(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            self.theme.metrics.radius,
            if hovered {
                pal.button_hover_bg
            } else {
                pal.button_bg
            },
        );
        g.round_stroke(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            self.theme.metrics.radius,
            pal.button_border,
            1.0,
        );
        let gw = g.measure_icon("\u{ED25}", 11.0);
        g.icon(
            "\u{ED25}",
            11.0,
            pal.accent,
            rect.x + 12.0,
            rect.y + 9.0,
            gw,
            12.0,
        );
        g.text(
            "打开文件夹…",
            11.0,
            pal.button_text,
            rect.x + 28.0,
            rect.y + 7.0,
            (rect.w - 36.0).max(8.0),
            16.0,
            true,
            false,
        );
    }

    /// A small card naming the row under the pointer when its name is elided.
    fn draw_tooltip(&mut self, g: &mut Gfx, l: &Layout, text: &str) {
        let pad = 8.0;
        let w = (g.measure(text, 11.0, true, false) + pad * 2.0).min(360.0);
        let h = 24.0;
        let (px, py) = self.pointer;
        let x = (px + 14.0).min(l.w - w - 6.0).max(6.0);
        let y = (py + 20.0).min(l.h - h - 6.0).max(TITLE_H + 4.0);
        g.round_fill(
            x + 1.0,
            y + 2.0,
            w,
            h,
            6.0,
            theme::Color::rgba(0.0, 0.0, 0.0, 0.25),
        );
        g.round_fill(x, y, w, h, 6.0, self.pal.editor_bg);
        g.round_stroke(x, y, w, h, 6.0, self.pal.border, 1.0);
        g.text(
            text,
            11.0,
            self.pal.text,
            x + pad,
            y + 4.0,
            (w - pad * 2.0).max(8.0),
            16.0,
            true,
            false,
        );
    }

    /// The Git tab: the branch, the changed files and the commit box.
    fn draw_git(&mut self, g: &mut Gfx, l: &Layout) {
        let pal = self.pal;
        let radius = self.theme.metrics.radius;
        let sidebar = l.sidebar;
        let inner_x = sidebar.x + 10.0;
        let inner_w = (sidebar.w - 20.0).max(0.0);
        let y0 = sidebar.y + 81.0;
        self.git_hits.clear();
        self.git_field = None;
        self.git_button = None;
        self.git_stage = None;

        let Some(status) = self.git.clone() else {
            g.text(
                "当前工作区不在 Git 仓库中",
                11.0,
                pal.tree_muted,
                inner_x + 8.0,
                y0 + 10.0,
                (inner_w - 16.0).max(8.0),
                15.0,
                false,
                false,
            );
            return;
        };

        // Branch row: "分支" plus the name, the change count flush right.
        let count_label = format!("{} 个改动", status.modified.len());
        let count_w = g.measure(&count_label, 10.0, false, false);
        g.text(
            "分支",
            10.0,
            pal.tree_muted,
            inner_x,
            y0 + 1.0,
            40.0,
            13.0,
            false,
            false,
        );
        let branch_x = inner_x + g.measure("分支", 10.0, false, false) + 6.0;
        let branch_w = (inner_x + inner_w - count_w - 6.0 - branch_x).max(8.0);
        g.text(
            &status.branch,
            11.0,
            pal.tree_text,
            branch_x,
            y0,
            branch_w,
            15.0,
            false,
            false,
        );
        g.text(
            &count_label,
            10.0,
            pal.tree_muted,
            inner_x + inner_w - count_w,
            y0 + 1.0,
            count_w,
            13.0,
            false,
            false,
        );

        // The composer sits on the panel's bottom padding: the message input
        // over the two action buttons, like the reference column.
        let buttons_y = sidebar.bottom() - 33.0;
        let field = Rect::new(inner_x, buttons_y - 32.0, inner_w, 26.0);
        let list_top = y0 + 25.0;
        let list_bottom = field.y - 10.0;

        let mut paths: Vec<&PathBuf> = status.modified.iter().collect();
        paths.sort();
        if paths.is_empty() {
            g.text(
                "没有未提交的改动",
                11.0,
                pal.tree_muted,
                inner_x + 8.0,
                list_top + 10.0,
                (inner_w - 16.0).max(8.0),
                15.0,
                false,
                false,
            );
        }
        let row_h = 25.0;
        let first_y = list_top - self.sidebar_scroll;
        g.push_clip(
            inner_x,
            list_top,
            inner_w,
            (list_bottom - list_top).max(0.0),
        );
        for (index, path) in paths.iter().enumerate() {
            let y = first_y + (row_h + 1.0) * index as f32;
            if y + row_h < list_top || y > list_bottom {
                continue;
            }
            let row = Rect::new(inner_x, y, inner_w, row_h);
            self.git_hits.push((row, (*path).clone(), index));
            if self.hover == Hover::GitRow(index) {
                g.round_fill(row.x, row.y, row.w, row.h, radius, pal.tree_hover_bg);
            }
            let name = path
                .strip_prefix(&status.root)
                .unwrap_or(path)
                .display()
                .to_string()
                .replace('\\', "/");
            let code = status.code(path).unwrap_or('?');
            g.text(
                &code.to_string(),
                10.0,
                pal.status_accent,
                row.x + 4.0,
                row.y + 6.0,
                14.0,
                13.0,
                false,
                false,
            );
            g.text(
                &name,
                11.0,
                pal.tree_text,
                row.x + 22.0,
                row.y + 5.0,
                (row.right() - row.x - 28.0).max(8.0),
                15.0,
                false,
                false,
            );
        }
        g.pop_clip();

        // The commit message input in the theme's input style: the focus
        // border only while the field owns the keyboard.
        g.round_fill(field.x, field.y, field.w, field.h, radius, pal.input_bg);
        let border = if self.git_focused {
            pal.input_focus_border
        } else {
            pal.input_border
        };
        g.round_stroke(field.x, field.y, field.w, field.h, radius, border, 1.0);
        let preview = self.field_preview(&self.git_message, Focus::Git);
        let (shown, color) = if preview.is_empty() {
            ("提交信息", pal.input_placeholder)
        } else {
            (preview.as_str(), pal.input_text)
        };
        let selected = self.git_message.selection();
        if self.git_focused
            && !selected.is_empty()
            && self.composition.is_none()
            && self.window_focused
        {
            let x0 = field.x
                + 6.0
                + g.measure(
                    &self.git_message.text()[..self.git_message.byte_at(selected.start)],
                    12.0,
                    true,
                    false,
                );
            let x1 = field.x
                + 6.0
                + g.measure(
                    &self.git_message.text()[..self.git_message.byte_at(selected.end)],
                    12.0,
                    true,
                    false,
                );
            let right = field.right() - 6.0;
            let x0 = x0.min(right);
            let x1 = x1.min(right);
            g.fill(x0, field.y + 5.0, (x1 - x0).max(1.0), 16.0, pal.selection);
        }
        g.text(
            shown,
            12.0,
            color,
            field.x + 6.0,
            field.y + 5.0,
            (field.w - 12.0).max(8.0),
            16.0,
            true,
            false,
        );
        if self.window_focused && self.git_focused && self.caret_on {
            let caret_x = self
                .field_caret_x(g, &self.git_message, Focus::Git, field.x + 6.0, 12.0, false)
                .min(field.right() - 6.0);
            g.fill(caret_x, field.y + 5.0, 1.0, 16.0, pal.caret);
        }
        self.git_field = Some(field);

        // [暂存全部][提交] — the reference action_button pair.
        let labels = [("暂存全部", Hover::GitStage), ("提交", Hover::GitCommit)];
        let mut x = inner_x;
        for (label, hover) in labels {
            let text_w = g.measure(label, 11.0, false, false);
            let rect = Rect::new(x, buttons_y, 20.0 + text_w, 23.0);
            let bg = if self.hover == hover {
                pal.button_hover_bg
            } else {
                pal.button_bg
            };
            g.round_fill(rect.x, rect.y, rect.w, rect.h, radius, bg);
            g.round_stroke(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                radius,
                pal.button_border,
                1.0,
            );
            g.text(
                label,
                11.0,
                pal.button_text,
                rect.x + 10.0,
                rect.y + 4.0,
                text_w,
                15.0,
                false,
                false,
            );
            if hover == Hover::GitStage {
                self.git_stage = Some(rect);
            } else {
                self.git_button = Some(rect);
            }
            x = rect.right() + 6.0;
        }
    }

    fn draw_editor(&mut self, g: &mut Gfx, l: &Layout) {
        let pal = self.pal;
        let editor = l.editor;
        let content = l.content;
        g.fill(editor.x, editor.y, editor.w, editor.h, pal.editor_bg);
        g.push_clip(editor.x, editor.y, editor.w, editor.h);

        if self.doc.text().is_empty() {
            g.text(
                "开始写作。你输入的每个字符都会原样写回 Markdown 源码。",
                self.base(),
                pal.subtle,
                content.x,
                content.y,
                content.w,
                40.0,
                false,
                false,
            );
            self.task_hits.clear();
            self.lang_hits.clear();
            self.link_hits.clear();
            self.draw_composition(g, l);
            self.draw_caret(g, l);
            g.pop_clip();
            return;
        }

        let matches: &[(usize, usize)] = self
            .find
            .as_ref()
            .map_or(&[], |find| find.matches.as_slice());
        let current = self.find.as_ref().map_or(usize::MAX, |find| find.current);
        let frame = view::paint::editor(view::paint::Editor {
            lines: &self.lines,
            rows: &self.rows,
            visuals: &self.visuals,
            card_fences: &self.card_fences,
            palette: &pal,
            content,
            editor,
            top: content.y - self.scroll,
            base: self.base(),
            line_height: (self.base() * self.theme.fonts.line_height).round(),
            card_radius: self.theme.metrics.card_radius,
            mode: self.doc.mode(),
            selection: self.doc.selection(),
            focus: self.window_focused && self.focused,
            pointer: self.pointer,
            matches,
            current_match: current,
            measure: g,
        });
        crate::paint::replay(g, &frame);
        self.task_hits = frame
            .hits
            .tasks
            .iter()
            .map(|(rect, at)| (*rect, *at))
            .collect();
        self.lang_hits = frame
            .hits
            .langs
            .iter()
            .map(|(rect, range)| (*rect, range.clone()))
            .collect();
        self.link_hits = frame.hits.links.to_vec();

        self.draw_composition(g, l);
        self.draw_caret(g, l);
        g.pop_clip();
        self.draw_scrollbar(g, l);
    }

    /// Block cards, quote bands and rules, painted behind the text.
    fn draw_find_bar(&mut self, g: &mut Gfx, l: &Layout) {
        let Some(find) = self.find.clone() else {
            return;
        };
        let pal = self.pal;
        let bar = l.find;
        g.fill(bar.x, bar.y, bar.w, bar.h, pal.menubar_bg);
        g.fill(bar.x, bar.bottom() - 1.0, bar.w, 1.0, pal.border);
        self.find_hits.clear();

        let h = 28.0;
        let y = bar.y + (FIND_H - h) / 2.0;
        let mut cursor = bar.right() - 12.0;

        let close = Rect::new(cursor - 28.0, y, 28.0, h);
        self.find_button(g, close, "×", FindHit::Close);
        cursor = close.x - 6.0;

        let next = Rect::new(cursor - 28.0, y, 28.0, h);
        self.find_button(g, next, ">", FindHit::Next);
        let prev = Rect::new(next.x - 30.0, y, 28.0, h);
        self.find_button(g, prev, "<", FindHit::Prev);
        cursor = prev.x - 8.0;

        if find.show_replace {
            let all = Rect::new(cursor - 44.0, y, 44.0, h);
            self.find_button(g, all, "全部", FindHit::ReplaceAll);
            let replace = Rect::new(all.x - 52.0, y, 52.0, h);
            self.find_button(g, replace, "替换", FindHit::Replace);
            cursor = replace.x - 8.0;
        }

        let toggle_replace = Rect::new(cursor - 54.0, y, 54.0, h);
        self.find_button_active(
            g,
            toggle_replace,
            if find.show_replace {
                "收起"
            } else {
                "替换…"
            },
            FindHit::ToggleReplace,
            find.show_replace,
        );
        cursor = toggle_replace.x - 4.0;

        let toggle_case = Rect::new(cursor - 30.0, y, 30.0, h);
        self.find_button_active(
            g,
            toggle_case,
            "Aa",
            FindHit::ToggleCase,
            find.case_sensitive,
        );
        cursor = toggle_case.x - 8.0;

        let fields_x = bar.x + 12.0;
        let fields_w = (cursor - fields_x).max(80.0);
        let count = if find.matches.is_empty() {
            String::new()
        } else {
            format!("{}/{}", find.current + 1, find.matches.len())
        };
        if find.show_replace {
            let find_w = (fields_w * 0.45).max(60.0);
            let find_rect = Rect::new(fields_x, y, find_w, h);
            let replace_rect = Rect::new(
                fields_x + find_w + 6.0,
                y,
                (fields_w - find_w - 6.0).max(60.0),
                h,
            );
            self.find_field(g, find_rect, FindField::Find, &find.query, "查找", &count);
            self.find_field(
                g,
                replace_rect,
                FindField::Replace,
                &find.replace,
                "替换为",
                "",
            );
        } else {
            let rect = Rect::new(fields_x, y, fields_w, h);
            self.find_field(g, rect, FindField::Find, &find.query, "查找", &count);
        }
    }

    fn find_button(&mut self, g: &mut Gfx, rect: Rect, label: &str, hit: FindHit) {
        self.find_button_active(g, rect, label, hit, false);
    }

    fn find_button_active(
        &mut self,
        g: &mut Gfx,
        rect: Rect,
        label: &str,
        hit: FindHit,
        active: bool,
    ) {
        let pal = self.pal;
        let hovered = self.hover == Hover::Find(hit);
        if hovered {
            g.round_fill(rect.x, rect.y, rect.w, rect.h, 5.0, pal.hover);
        } else if active {
            g.round_fill(rect.x, rect.y, rect.w, rect.h, 5.0, pal.pressed);
        }
        let color = if hovered || active {
            pal.text
        } else {
            pal.muted
        };
        let width = g.measure(label, 11.5, true, false);
        g.text(
            label,
            11.5,
            color,
            rect.x + (rect.w - width) / 2.0,
            rect.y + 6.5,
            width + 2.0,
            16.0,
            true,
            false,
        );
        self.find_hits.push((hit, rect));
    }

    fn find_field(
        &mut self,
        g: &mut Gfx,
        rect: Rect,
        field: FindField,
        edit: &TextField,
        placeholder: &str,
        count: &str,
    ) {
        let pal = self.pal;
        let radius = self.theme.metrics.radius;
        let focused = self.find.as_ref().is_some_and(|find| find.focus == field);
        // The reference find fields use the shared input style: the card fill and
        // a border that turns to the focus accent while the field is focused.
        g.round_fill(rect.x, rect.y, rect.w, rect.h, radius, pal.input_bg);
        let border = if focused {
            pal.input_focus_border
        } else {
            pal.input_border
        };
        g.round_stroke(rect.x, rect.y, rect.w, rect.h, radius, border, 1.0);
        let count_w = if count.is_empty() {
            0.0
        } else {
            g.measure(count, 10.5, true, false) + 10.0
        };
        let text_x = rect.x + 8.0;
        let text_w = (rect.w - 16.0 - count_w).max(10.0);
        let preview = self.field_preview(edit, Focus::Find(field));
        let shown = if preview.is_empty() {
            placeholder
        } else {
            preview.as_str()
        };
        let color = if preview.is_empty() {
            pal.input_placeholder
        } else {
            pal.input_text
        };
        let selected = edit.selection();
        if focused && !selected.is_empty() && self.composition.is_none() && self.window_focused {
            let x0 = text_x
                + g.measure(
                    &edit.text()[..edit.byte_at(selected.start)],
                    12.0,
                    true,
                    false,
                );
            let x1 = text_x
                + g.measure(
                    &edit.text()[..edit.byte_at(selected.end)],
                    12.0,
                    true,
                    false,
                );
            let x0 = x0.min(text_x + text_w);
            let x1 = x1.min(text_x + text_w);
            g.fill(
                x0,
                rect.y + 6.0,
                (x1 - x0).max(1.0),
                rect.h - 12.0,
                pal.selection,
            );
        }
        g.text(
            shown,
            12.0,
            color,
            text_x,
            rect.y + 5.0,
            text_w,
            18.0,
            true,
            false,
        );
        if !count.is_empty() {
            g.text(
                count,
                10.5,
                pal.muted,
                rect.right() - count_w + 2.0,
                rect.y + 7.0,
                count_w,
                16.0,
                true,
                false,
            );
        }
        let caret = focused
            && self.window_focused
            && self.input_focus() == Some(Focus::Find(field))
            && self.caret_on;
        if caret {
            let x = self
                .field_caret_x(g, edit, Focus::Find(field), text_x, 12.0, false)
                .min(text_x + text_w);
            g.fill(x, rect.y + 6.0, 1.5, rect.h - 12.0, pal.caret);
        }
        self.find_hits.push((FindHit::Field(field), rect));
    }

    /// Draw the IME composition string inline at the caret, before it is committed.
    fn draw_composition(&mut self, g: &mut Gfx, l: &Layout) {
        // Only the document composes inline; a field paints its own preview.
        if !self.editor_focused() || !self.window_focused {
            return;
        }
        let Some(comp) = self.composition.as_ref() else {
            return;
        };
        let index = self.caret_line();
        let Some(line) = self.lines.get(index).cloned() else {
            return;
        };
        let head = self.doc.selection().head;
        let column = line.source_to_display(head);
        let (size, _, bold) = self.font_for(&line, l.content.w);
        let row = self.rows.row_of(index, column);
        let row_start = self.rows.rows.get(row).map_or(0, |row| row.display.start);
        let inset = view::geometry::row_inset(
            g,
            self.doc.mode(),
            &line,
            self.rows.rows.get(row).map_or(0, |row| row.indent),
            l.content.w,
            self.base(),
        );
        let x = l.content.x
            + inset
            + view::geometry::row_x(
                g,
                self.doc.mode(),
                &line,
                row_start,
                column,
                l.content.w,
                self.base(),
            );
        let y = self.row_text_top(row);
        let width = g.measure(&comp.text, size, false, bold).max(2.0);
        g.fill(x, y + 2.0, width, line.text_h - 4.0, self.pal.selection);
        g.text(
            &comp.text,
            size,
            self.pal.accent,
            x,
            y,
            width + 2.0,
            line.text_h,
            false,
            bold,
        );
        g.line(
            x,
            y + line.text_h - 3.0,
            x + width,
            y + line.text_h - 3.0,
            self.pal.accent,
            1.0,
        );
    }

    fn draw_caret(&mut self, g: &mut Gfx, l: &Layout) {
        if !self.window_focused || !self.focused || !self.caret_on {
            return;
        }
        // A range selection is covered by its own highlight band; the reference
        // widget only paints the caret bar for `Selection::Caret`.
        if !self.doc.selection().is_caret() {
            return;
        }
        let index = self.caret_line();
        let Some(line) = self.lines.get(index).cloned() else {
            return;
        };
        let head = self.doc.selection().head;
        let column = line.source_to_display(head);
        let (size, _, bold) = self.font_for(&line, l.content.w);
        let row = self.rows.row_of(index, column);
        let row_start = self.rows.rows.get(row).map_or(0, |row| row.display.start);
        let inset = view::geometry::row_inset(
            g,
            self.doc.mode(),
            &line,
            self.rows.rows.get(row).map_or(0, |row| row.indent),
            l.content.w,
            self.base(),
        );
        let mut x = l.content.x
            + inset
            + view::geometry::row_x(
                g,
                self.doc.mode(),
                &line,
                row_start,
                column,
                l.content.w,
                self.base(),
            );
        if let Some(comp) = &self.composition {
            let cursor = comp.cursor.min(comp.text.encode_utf16().count()) as u32;
            x += g.caret_x(&comp.text, size, false, bold, cursor);
        }
        // A 2 DIP bar straddling a pixel boundary antialiases into a grey
        // smear; snapping its x to the physical pixel grid keeps it crisp.
        let scale = self.dpi / 96.0;
        let x = (x * scale).round() / scale;
        let y = self.row_text_top(row);
        // A heading's face is taller than the row box; the caret has to grow
        // with it or it stops halfway down the glyphs.
        let (caret_top, caret_h) = view::geometry::glyph_box(y, line.text_h, size);
        let mut glow = self.pal.caret;
        glow.a *= 0.25;
        g.round_fill(x - 1.0, caret_top, 3.0, caret_h, 1.5, glow);
        g.round_fill(x, caret_top, 2.0, caret_h, 1.0, self.pal.caret);
    }

    fn draw_scrollbar(&mut self, g: &mut Gfx, _l: &Layout) {
        let Some(bar) = self.scrollbar_geometry() else {
            return;
        };
        let (track, thumb) = (bar.track, bar.thumb);
        g.round_fill(
            thumb.x,
            track.y,
            track.w,
            track.h,
            track.w * 0.5,
            self.pal.scroll_track,
        );
        let thumb_color = if self.scroll_drag.is_some() || self.scroll_hover {
            self.pal.scroll_thumb_active
        } else {
            self.pal.scroll_thumb
        };
        g.round_fill(
            thumb.x,
            thumb.y,
            thumb.w,
            thumb.h,
            thumb.w * 0.5,
            thumb_color,
        );
    }

    fn draw_status(&mut self, g: &mut Gfx, l: &Layout) {
        let pal = self.pal;
        let status = l.status;
        g.fill(status.x, status.y, status.w, status.h, pal.status_bg);
        // The divider owns its own pixel above the 28 DIP bar.
        g.fill(status.x, status.y, status.w, 1.0, pal.status_border);

        let center = status.y + 15.0;

        // Left: document name, the dirty dot and the branch.
        let name = self
            .doc
            .path()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未命名".to_owned());
        let mut x = 16.0;
        // A long file name must not run under the caret position, the notice
        // and the mode pill on the right; trim it with an ellipsis instead.
        let max_name = (l.w * 0.4).max(120.0).min(l.w - 32.0);
        let name = ellipsize(g, &name, 11.0, true, false, max_name);
        let name_w = g.measure(&name, 11.0, true, false);
        g.text(
            &name,
            11.0,
            pal.status_text,
            x,
            center - 7.5,
            name_w,
            15.0,
            true,
            false,
        );
        x += name_w + 6.0;
        if self.doc.dirty() {
            g.text(
                "●",
                7.0,
                pal.status_accent,
                x,
                center - 4.5,
                8.0,
                9.0,
                true,
                false,
            );
            x += g.measure("●", 7.0, true, false) + 6.0;
        }
        if let Some(git) = &self.git {
            let label = format!("· {}", git.branch);
            let max_git = (l.w * 0.25).max(80.0);
            let label = ellipsize(g, &label, 10.0, true, false, max_git);
            let label_w = g.measure(&label, 10.0, true, false);
            g.text(
                &label,
                10.0,
                pal.status_muted,
                x,
                center - 6.5,
                label_w,
                13.0,
                true,
                false,
            );
        }

        // Right: the mode pill flush right, then the notice and the caret
        // position, each 12 DIP apart like the reference meta row.
        let mut right = l.w - 12.0;
        // The reference status bar maps the mode to its own Chinese wording
        // instead of `ViewMode::label()`.
        let mode = match self.doc.mode() {
            ViewMode::Source => "源码",
            ViewMode::Projection => "预览",
        };
        let mode_w = g.measure(mode, 11.0, true, false);
        // The reference pill pads 10 DIP on each side; its 1 DIP border is painted
        // inside and does not add to the box, so the width is text + 20.
        let pill = Rect::new(right - (mode_w + 20.0), center - 11.5, mode_w + 20.0, 23.0);
        let pill_hover = self.hover == Hover::StatusPill;
        if pill_hover {
            g.round_fill(pill.x, pill.y, pill.w, pill.h, 11.5, pal.hover);
        }
        g.round_stroke(pill.x, pill.y, pill.w, pill.h, 11.5, pal.border, 1.0);
        let pill_text = if pill_hover { pal.text } else { pal.muted };
        g.text(
            mode,
            11.0,
            pill_text,
            pill.x + 10.0,
            center - 7.5,
            mode_w,
            15.0,
            true,
            false,
        );
        self.status_pill = pill;
        right = pill.x - 12.0;

        if let Some(notice) = &self.status {
            let notice_w = g.measure(notice, 10.0, true, false);
            g.text(
                notice,
                10.0,
                pal.status_muted,
                right - notice_w,
                center - 6.5,
                notice_w,
                13.0,
                true,
                false,
            );
            right -= notice_w + 12.0;
        }

        let (line, column) = self.doc.line_col();
        let position = format!("行 {line}, 列 {column}");
        let position_w = g.measure(&position, 11.0, true, false);
        g.text(
            &position,
            11.0,
            pal.status_muted,
            right - position_w,
            center - 7.5,
            position_w,
            15.0,
            true,
            false,
        );
    }

    /// The settings overlay: a dimmed page with a theme picker card.
    /// The centred card that gates an action on unsaved edits.
    fn draw_confirm(&mut self, g: &mut Gfx, l: &Layout) {
        let Some(pending) = self.confirm.as_ref() else {
            return;
        };
        let pal = self.pal;
        let title = match pending {
            Pending::New | Pending::NewIn(_) => "新建文档",
            Pending::Open | Pending::Load(_) => "打开其他文件",
            Pending::Close => "退出 Rusk",
        };
        let save_label = if self.doc.path().is_none() {
            "另存为…"
        } else {
            "保存"
        };

        g.fill(0.0, 0.0, l.w, l.h, theme::Color::rgba(0.0, 0.0, 0.0, 0.45));
        let w = 360.0_f32.min((l.w - 40.0).max(240.0));
        let h = 124.0;
        let card = Rect::new((l.w - w) / 2.0, (l.h - h) / 2.0, w, h);
        g.round_fill(
            card.x + 2.0,
            card.y + 8.0,
            card.w,
            card.h,
            12.0,
            theme::Color::rgba(0.0, 0.0, 0.0, 0.3),
        );
        g.round_fill(card.x, card.y, card.w, card.h, 12.0, pal.card_border);
        g.round_fill(
            card.x + 1.0,
            card.y + 1.0,
            card.w - 2.0,
            card.h - 2.0,
            11.0,
            pal.card_bg,
        );

        let inner = card.w - 44.0;
        g.text(
            title,
            15.0,
            pal.text,
            card.x + 22.0,
            card.y + 20.0,
            inner,
            22.0,
            true,
            false,
        );
        g.text(
            "当前文档有未保存的修改。",
            11.0,
            pal.muted,
            card.x + 22.0,
            card.y + 48.0,
            inner,
            18.0,
            false,
            false,
        );

        // Right-aligned, in the order the reference card lays them out.
        let button_h = 28.0;
        let button_y = card.bottom() - 18.0 - button_h;
        let buttons = [
            (save_label, ConfirmChoice::Save, true),
            ("不保存", ConfirmChoice::Discard, false),
            ("取消", ConfirmChoice::Cancel, false),
        ];
        let mut hits = Vec::with_capacity(buttons.len());
        let mut right = card.right() - 22.0;
        for (label, choice, primary) in buttons.into_iter().rev() {
            let width = g.measure(label, 10.5, false, false) + 28.0;
            let rect = Rect::new(right - width, button_y, width, button_h);
            right = rect.x - 8.0;
            let hovered = rect.contains(self.pointer.0, self.pointer.1);
            settings_action(g, pal, rect, label, hovered, primary);
            hits.push((rect, choice));
        }
        hits.reverse();
        self.confirm_hits = hits;
    }

    fn draw_settings(&mut self, g: &mut Gfx, l: &Layout) {
        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        let pal = self.pal;
        let tab = settings.tab;
        let selected = settings.selected;
        let auto_reload = self.auto_reload;
        let scroll = settings.scroll;
        let path = settings.path.clone();
        let panel_status = settings.status.clone();
        let dirty = self.theme != settings.base;
        let entries: Vec<(String, &'static str, Option<PathBuf>)> = settings
            .entries
            .iter()
            .map(|choice| (choice.label.clone(), choice.source, choice.path.clone()))
            .collect();
        let theme_name = self.theme.meta.name.clone();
        let status = self.status.clone().or(panel_status);
        let hover = self.hover;
        let is_hover = |index: usize| hover == Hover::Setting(index);
        let mut hits: Vec<(Rect, SettingAction)> = Vec::new();

        g.fill(0.0, 0.0, l.w, l.h, theme::Color::rgba(0.0, 0.0, 0.0, 0.45));
        let panel = self.settings_card(l);
        g.round_fill(
            panel.x + 2.0,
            panel.y + 6.0,
            panel.w,
            panel.h,
            12.0,
            theme::Color::rgba(0.0, 0.0, 0.0, 0.28),
        );
        g.round_fill(panel.x, panel.y, panel.w, panel.h, 12.0, pal.border);
        g.round_fill(
            panel.x + 1.0,
            panel.y + 1.0,
            panel.w - 2.0,
            panel.h - 2.0,
            11.0,
            pal.window_bg,
        );

        g.text(
            "设置",
            16.0,
            pal.text,
            panel.x + 28.0,
            panel.y + 18.0,
            panel.w - 120.0,
            24.0,
            false,
            true,
        );

        let close = Rect::new(panel.right() - 46.0, panel.y + 16.0, 30.0, 30.0);
        let index = hits.len();
        if is_hover(index) {
            g.round_fill(close.x, close.y, close.w, close.h, 6.0, pal.hover);
        }
        g.text(
            "×",
            18.0,
            pal.muted,
            close.x + 9.0,
            close.y + 3.0,
            16.0,
            20.0,
            true,
            false,
        );
        hits.push((close, SettingAction::Close));

        let tab_y = panel.y + 52.0;
        for (offset, (label, value)) in [
            ("外观", SettingsTab::Appearance),
            ("行为", SettingsTab::Behavior),
        ]
        .into_iter()
        .enumerate()
        {
            let rect = Rect::new(panel.x + 28.0 + offset as f32 * 92.0, tab_y, 84.0, 28.0);
            let index = hits.len();
            let active = tab == value;
            if active {
                g.round_fill(rect.x, rect.y, rect.w, rect.h, 6.0, pal.pressed);
            } else if is_hover(index) {
                g.round_fill(rect.x, rect.y, rect.w, rect.h, 6.0, pal.hover);
            }
            let width = g.measure(label, 12.0, true, active);
            g.text(
                label,
                12.0,
                if active { pal.text } else { pal.muted },
                rect.x + (rect.w - width) / 2.0,
                rect.y + 5.0,
                width + 2.0,
                18.0,
                true,
                active,
            );
            if active {
                g.fill(
                    rect.x + 10.0,
                    rect.bottom() - 2.0,
                    rect.w - 20.0,
                    2.0,
                    pal.accent,
                );
            }
            hits.push((rect, SettingAction::Tab(value)));
        }

        let content = Rect::new(
            panel.x + 28.0,
            panel.y + 94.0,
            panel.w - 56.0,
            panel.h - 164.0,
        );
        let footer = panel.y + panel.h - 62.0;
        g.push_clip(content.x, content.y, content.w, content.h);
        let mut y = content.y - scroll;
        let x = content.x;
        let w = content.w;

        let content_end = if tab == SettingsTab::Appearance {
            y = settings_section(g, pal, x, y, w, "当前主题");
            g.round_fill(x, y, w, 54.0, 8.0, pal.pressed);
            g.text(
                &theme_name,
                13.5,
                pal.text,
                x + 14.0,
                y + 9.0,
                w - 140.0,
                20.0,
                false,
                true,
            );
            let source = entries.get(selected).map_or("builtin", |entry| entry.1);
            let sw = g.measure(source, 9.5, true, false) + 16.0;
            g.round_fill(x + w - sw - 14.0, y + 9.0, sw, 18.0, 9.0, pal.pressed);
            g.text(
                source,
                9.5,
                pal.accent,
                x + w - sw - 6.0,
                y + 12.0,
                sw,
                15.0,
                true,
                false,
            );
            let detail = path
                .as_deref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "内置主题，随应用提供".to_owned());
            g.text(
                &detail,
                10.0,
                pal.subtle,
                x + 14.0,
                y + 32.0,
                w - 28.0,
                15.0,
                true,
                false,
            );
            y += 64.0;

            let refresh = Rect::new(x + w - 92.0, y - 2.0, 92.0, 22.0);
            let index = hits.len();
            if is_hover(index) {
                g.round_fill(refresh.x, refresh.y, refresh.w, refresh.h, 5.0, pal.hover);
            }
            g.text(
                "重新扫描",
                10.5,
                pal.muted,
                refresh.x + 20.0,
                refresh.y + 4.0,
                refresh.w,
                15.0,
                true,
                false,
            );
            hits.push((refresh, SettingAction::RefreshThemes));
            let workbench = Rect::new(x + w - 196.0, y - 2.0, 96.0, 22.0);
            let index = hits.len();
            if is_hover(index) {
                g.round_fill(
                    workbench.x,
                    workbench.y,
                    workbench.w,
                    workbench.h,
                    5.0,
                    pal.hover,
                );
            }
            g.text(
                "主题工作台",
                10.5,
                pal.muted,
                workbench.x + 16.0,
                workbench.y + 4.0,
                workbench.w,
                15.0,
                true,
                false,
            );
            hits.push((workbench, SettingAction::OpenStudio));
            g.text("主题", 11.0, pal.subtle, x, y + 5.0, w, 15.0, true, true);
            y += 24.0;

            for (entry_index, (label, source, file)) in entries.iter().enumerate() {
                let row = Rect::new(x, y, w, 30.0);
                let index = hits.len();
                let active = entry_index == selected;
                if active {
                    g.round_fill(row.x, row.y, row.w, row.h, 6.0, pal.pressed);
                    g.fill(row.x, row.y + 8.0, 3.0, row.h - 16.0, pal.accent);
                } else if is_hover(index) {
                    g.round_fill(row.x, row.y, row.w, row.h, 6.0, pal.hover);
                }
                g.text(
                    label,
                    11.5,
                    if active { pal.text } else { pal.muted },
                    row.x + 14.0,
                    row.y + 6.0,
                    row.w - 180.0,
                    17.0,
                    false,
                    active,
                );
                if let Some(file) = file {
                    let name = file
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    g.text(
                        &name,
                        9.5,
                        pal.subtle,
                        row.x + 14.0,
                        row.y + 20.0,
                        row.w - 180.0,
                        12.0,
                        true,
                        false,
                    );
                }
                let sw = g.measure(source, 9.0, true, false) + 14.0;
                g.round_fill(
                    row.right() - sw - 12.0,
                    row.y + 7.0,
                    sw,
                    16.0,
                    8.0,
                    pal.pressed,
                );
                g.text(
                    source,
                    9.0,
                    pal.subtle,
                    row.right() - sw - 5.0,
                    row.y + 9.5,
                    sw,
                    14.0,
                    true,
                    false,
                );
                hits.push((row, SettingAction::ApplyTheme(entry_index)));
                y += 32.0;
            }

            y += 8.0;
            y = settings_section(g, pal, x, y, w, "字体家族");
            y = settings_font_row(
                g,
                pal,
                x,
                y,
                w,
                "界面字体",
                self.theme.fonts.ui_family.as_deref(),
                is_hover(hits.len()),
            );
            hits.push((Rect::new(x, y - 34.0, w, 34.0), SettingAction::PickUiFont));
            y = settings_font_row(
                g,
                pal,
                x,
                y,
                w,
                "编辑器字体",
                self.theme.fonts.mono_family.as_deref(),
                is_hover(hits.len()),
            );
            hits.push((
                Rect::new(x, y - 34.0, w, 34.0),
                SettingAction::PickEditorFont,
            ));

            y += 8.0;
            y = settings_section(g, pal, x, y, w, "排版");
            y = settings_stepper(
                g,
                pal,
                x,
                y,
                w,
                "字号",
                &format!("{:.0} px", self.theme.fonts.size),
                is_hover(hits.len()),
            );
            hits.push((
                Rect::new(x + w - 98.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepFontSize(false),
            ));
            hits.push((
                Rect::new(x + w - 30.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepFontSize(true),
            ));
            y = settings_stepper(
                g,
                pal,
                x,
                y,
                w,
                "行高",
                &format!("{:.1}", self.theme.fonts.line_height),
                is_hover(hits.len()),
            );
            hits.push((
                Rect::new(x + w - 98.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepLineHeight(false),
            ));
            hits.push((
                Rect::new(x + w - 30.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepLineHeight(true),
            ));

            y += 8.0;
            y = settings_section(g, pal, x, y, w, "布局");
            y = settings_stepper(
                g,
                pal,
                x,
                y,
                w,
                "侧栏宽度",
                &format!("{:.0} px", self.theme.metrics.sidebar_width),
                is_hover(hits.len()),
            );
            hits.push((
                Rect::new(x + w - 98.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepSidebar(false),
            ));
            hits.push((
                Rect::new(x + w - 30.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepSidebar(true),
            ));
            y = settings_stepper(
                g,
                pal,
                x,
                y,
                w,
                "正文左右边距",
                &format!("{:.0} px", self.theme.metrics.content_padding_x),
                is_hover(hits.len()),
            );
            hits.push((
                Rect::new(x + w - 98.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepPaddingX(false),
            ));
            hits.push((
                Rect::new(x + w - 30.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepPaddingX(true),
            ));
            y = settings_stepper(
                g,
                pal,
                x,
                y,
                w,
                "正文顶部边距",
                &format!("{:.0} px", self.theme.metrics.content_padding_top),
                is_hover(hits.len()),
            );
            hits.push((
                Rect::new(x + w - 98.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepPaddingTop(false),
            ));
            hits.push((
                Rect::new(x + w - 30.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepPaddingTop(true),
            ));

            y += 8.0;
            y = settings_section(g, pal, x, y, w, "圆角");
            y = settings_stepper(
                g,
                pal,
                x,
                y,
                w,
                "控件圆角",
                &format!("{:.0} px", self.theme.metrics.radius),
                is_hover(hits.len()),
            );
            hits.push((
                Rect::new(x + w - 98.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepRadius(false),
            ));
            hits.push((
                Rect::new(x + w - 30.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepRadius(true),
            ));
            y = settings_stepper(
                g,
                pal,
                x,
                y,
                w,
                "卡片圆角",
                &format!("{:.0} px", self.theme.metrics.card_radius),
                is_hover(hits.len()),
            );
            hits.push((
                Rect::new(x + w - 98.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepCardRadius(false),
            ));
            hits.push((
                Rect::new(x + w - 30.0, y - 30.0, 26.0, 24.0),
                SettingAction::StepCardRadius(true),
            ));

            y += 8.0;
            y = settings_section(g, pal, x, y, w, "预览");
            let preview = Rect::new(x, y, w, 64.0);
            g.round_fill(
                preview.x,
                preview.y,
                preview.w,
                preview.h,
                8.0,
                pal.editor_bg,
            );
            g.fill(preview.x, preview.y, preview.w, 1.0, pal.border);
            g.text(
                "Aa 中文示例 AaBbCc 0123",
                self.theme.fonts.size.clamp(10.0, 26.0),
                pal.text,
                preview.x + 14.0,
                preview.y + 16.0,
                preview.w - 28.0,
                preview.h - 20.0,
                false,
                false,
            );
            y = preview.bottom() + 16.0;
            y
        } else {
            y = settings_section(g, pal, x, y, w, "重载");
            let toggle_row = Rect::new(x, y, w, 46.0);
            let index = hits.len();
            if is_hover(index) {
                g.round_fill(
                    toggle_row.x,
                    toggle_row.y,
                    toggle_row.w,
                    toggle_row.h,
                    6.0,
                    pal.hover,
                );
            }
            g.text(
                "自动重载主题文件",
                11.5,
                pal.text,
                x + 6.0,
                y + 8.0,
                w - 90.0,
                17.0,
                false,
                false,
            );
            g.text(
                "主题文件被外部保存后自动应用",
                9.5,
                pal.muted,
                x + 6.0,
                y + 25.0,
                w - 90.0,
                14.0,
                true,
                false,
            );
            let switch = Rect::new(x + w - 52.0, y + 12.0, 42.0, 22.0);
            g.round_fill(
                switch.x,
                switch.y,
                switch.w,
                switch.h,
                11.0,
                if auto_reload { pal.accent } else { pal.pressed },
            );
            let knob_x = if auto_reload {
                switch.right() - 20.0
            } else {
                switch.x + 2.0
            };
            g.round_fill(knob_x, switch.y + 2.0, 18.0, 18.0, 9.0, pal.window_bg);
            hits.push((toggle_row, SettingAction::ToggleAutoReload));
            y += 54.0;

            let reload = Rect::new(x, y, 150.0, 30.0);
            let index = hits.len();
            settings_action(g, pal, reload, "立即重载当前主题", is_hover(index), false);
            hits.push((reload, SettingAction::ReloadTheme));
            y += 48.0;

            y = settings_section(g, pal, x, y, w, "主题目录");
            let project = self
                .project_root()
                .map(|root| theme::project_dir(&root).display().to_string())
                .unwrap_or_else(|| "（未找到项目目录）".to_owned());
            y = settings_info(g, pal, x, y, w, "项目目录", &project);
            let global = theme::global_dir()
                .map(|dir| dir.display().to_string())
                .unwrap_or_else(|| "（不可用）".to_owned());
            y = settings_info(g, pal, x, y, w, "全局目录", &global);

            y += 8.0;
            y = settings_section(g, pal, x, y, w, "启动顺序");
            y = settings_info(
                g,
                pal,
                x,
                y,
                w,
                "主题选择顺序",
                "--theme / RUSK_THEME / builtin:dark",
            );
            y = settings_info(
                g,
                pal,
                x,
                y,
                w,
                "热重载",
                "设置对话框打开期间暂停；关闭后应用外部保存的主题。",
            );
            y += 16.0;
            y
        };
        g.pop_clip();

        let footer_y = footer;
        g.fill(
            panel.x + 28.0,
            footer_y - 8.0,
            panel.w - 56.0,
            1.0,
            pal.border,
        );
        let state_label = if dirty { "● 未保存" } else { "已同步" };
        g.text(
            state_label,
            10.0,
            if dirty { pal.accent } else { pal.subtle },
            panel.x + 28.0,
            footer_y + 20.0,
            120.0,
            15.0,
            true,
            false,
        );
        if let Some(status) = status {
            g.text(
                &status,
                10.0,
                pal.subtle,
                panel.x + 28.0,
                footer_y + 2.0,
                panel.w - 500.0,
                15.0,
                true,
                false,
            );
        }

        let base_index = hits.len();
        let mut hits_footer: Vec<(Rect, SettingAction)> = Vec::new();
        let mut bx = panel.right() - 28.0;
        for (label, action, primary, width) in [
            ("保存", SettingAction::Save, true, 64.0),
            ("另存为…", SettingAction::SaveAs, false, 84.0),
            ("保存到全局", SettingAction::SaveGlobal, false, 100.0),
            ("保存到项目", SettingAction::SaveProject, false, 100.0),
            ("还原", SettingAction::ResetDraft, false, 64.0),
        ] {
            bx -= width;
            let rect = Rect::new(bx, footer_y, width, 30.0);
            settings_action(
                g,
                pal,
                rect,
                label,
                is_hover(base_index + hits_footer.len()),
                primary,
            );
            hits_footer.push((rect, action));
            bx -= 8.0;
        }
        hits.extend(hits_footer);
        let height = (content_end - content.y) + scroll;
        let max_scroll = (height - content.h).max(0.0);
        if let Some(settings) = self.settings.as_mut() {
            settings.hits = hits;
            settings.max_scroll = max_scroll;
            settings.scroll = settings.scroll.min(max_scroll);
        }
    }
}
impl App {
    pub fn hover_at(&mut self, x: f32, y: f32) {
        let l = self.layout();
        if self.settings.is_some() {
            self.hover = self
                .settings
                .as_ref()
                .and_then(|settings| settings.hits.iter().position(|(row, _)| row.contains(x, y)))
                .map_or(Hover::None, Hover::Setting);
            return;
        }
        if self.open_menu.is_some() {
            let card = self
                .menu_card
                .unwrap_or_else(|| menu_card_rect(&l.menus, self.open_menu.expect("menu is open")));
            if card.contains(x, y) {
                self.hover = self
                    .menu_hits
                    .iter()
                    .position(|(row, _)| row.contains(x, y))
                    .map_or(Hover::None, Hover::MenuItem);
                return;
            }
        }
        if let Some(card) = self.context_card
            && card.contains(x, y)
        {
            self.hover = self
                .context_hits
                .iter()
                .position(|(row, _)| row.contains(x, y))
                .map_or(Hover::None, Hover::ContextItem);
            return;
        }
        if let Some(card) = self.sort_card
            && card.contains(x, y)
        {
            self.hover = self
                .sort_hits
                .iter()
                .position(|(row, _)| row.contains(x, y))
                .map_or(Hover::None, Hover::SortItem);
            return;
        }
        if let Some(index) = Menu::ALL
            .iter()
            .position(|menu| l.menus[menu.index()].1.contains(x, y))
        {
            let menu = Menu::ALL[index];
            if self.open_menu.is_some() && self.open_menu != Some(menu) {
                self.open_menu = Some(menu);
            }
            self.hover = Hover::Menu(menu);
            return;
        }
        if self.inspector.open {
            let inside = self.inspector.contains(x, y);
            let index = self.inspector.hover_at(x, y);
            if inside {
                self.hover = index.map_or(Hover::None, Hover::Inspector);
                return;
            }
        }
        self.hover = if l.close.contains(x, y) {
            Hover::Close
        } else if l.maximize.contains(x, y) {
            Hover::Maximize
        } else if l.minimize.contains(x, y) {
            Hover::Minimize
        } else if self.sidebar_edge_at(x, y) {
            Hover::SidebarEdge
        } else if self.sidebar_open && l.sidebar.contains(x, y) {
            if l.tabs[0].contains(x, y) {
                Hover::Tab(SidebarTab::Files)
            } else if l.tabs[1].contains(x, y) {
                Hover::Tab(SidebarTab::Outline)
            } else if l.tabs[2].contains(x, y) {
                Hover::Tab(SidebarTab::Git)
            } else if self.sidebar_tab == SidebarTab::Outline {
                self.outline_folds
                    .iter()
                    .find(|(rect, _)| rect.contains(x, y))
                    .map_or_else(
                        || {
                            self.outline_hits
                                .iter()
                                .find(|(rect, _)| rect.contains(x, y))
                                .map_or(Hover::None, |(_, index)| Hover::Outline(*index))
                        },
                        |(_, index)| Hover::Outline(*index),
                    )
            } else if self.sidebar_tab == SidebarTab::Git {
                if self.git_stage.is_some_and(|rect| rect.contains(x, y)) {
                    Hover::GitStage
                } else if self.git_button.is_some_and(|rect| rect.contains(x, y)) {
                    Hover::GitCommit
                } else {
                    self.git_hits
                        .iter()
                        .find(|(rect, _, _)| rect.contains(x, y))
                        .map_or(Hover::None, |(_, _, index)| Hover::GitRow(*index))
                }
            } else if self.filter_clear.contains(x, y) && !self.filter.is_empty() {
                Hover::FilterClear
            } else if self.filter_rect.contains(x, y) {
                Hover::Filter
            } else if self.empty_open.contains(x, y) && self.tree.is_empty() {
                Hover::OpenFolder
            } else if self.refresh_btn.contains(x, y) {
                Hover::Refresh
            } else if self.sort_btn.contains(x, y) {
                Hover::Sort
            } else {
                self.file_hits
                    .iter()
                    .find(|(rect, _)| rect.contains(x, y))
                    .map_or(Hover::None, |(_, index)| Hover::File(*index))
            }
        } else if self.find.is_some() && l.find.contains(x, y) {
            self.find_hits
                .iter()
                .find(|(_, rect)| rect.contains(x, y))
                .map_or(Hover::None, |(hit, _)| Hover::Find(*hit))
        } else if self.status_pill.contains(x, y) {
            Hover::StatusPill
        } else {
            Hover::None
        };
    }

    fn point_to_caret(&mut self, g: &mut Gfx, x: f32, y: f32) -> Option<usize> {
        let content = self.layout().content;
        view::geometry::source_at(
            g,
            self.doc.mode(),
            &self.lines,
            &self.rows,
            x,
            y,
            content.x,
            content.y,
            content.w,
            content.h,
            self.pad_top(),
            self.scroll,
            self.base(),
        )
    }

    /// Hand a link to the shell. Only web and mail schemes are followed: the
    /// editor may hold links to anything, but the shell should not launch
    /// arbitrary protocol handlers from a document.
    fn open_link(&mut self, url: &str) {
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("mailto:"))
        {
            self.status = Some(format!("无法打开链接：{url}"));
            return;
        }
        match platform::open_url(url) {
            Ok(()) => self.status = Some(format!("已打开 {url}")),
            Err(error) => self.status = Some(format!("无法打开链接：{error}")),
        }
    }

    /// Toggle a `[ ]` / `[x]` marker at `at`.
    ///
    /// Goes through the shared intent so the toggle rule lives in one place,
    /// but does not scroll: the pointer can be over a checkbox far from the
    /// caret, and snapping the view back to the caret would fight the click.
    fn toggle_task(&mut self, at: usize) {
        let intent = view::Intent::ToggleTask { at };
        if view::edit::apply(&mut self.doc, &self.lines, &self.rows, intent).changed {
            self.ensure_lines();
        }
    }

    pub fn mouse_down(&mut self, g: &mut Gfx, x: f32, y: f32, shift: bool, ctrl: bool, hwnd: HWND) {
        let l = self.layout();
        if self.studio.is_some() {
            let action = {
                let studio = self.studio.as_mut().expect("studio is open");
                studio.mouse_down(x, y, &mut self.theme, hwnd)
            };
            match action {
                studio::Action::None => {}
                studio::Action::Close => self.studio = None,
                studio::Action::Changed => {
                    self.pal = theme_ui::resolve(&self.theme);
                    self.default_size = self.theme.fonts.size;
                    self.relayout();
                    if let Some(status) = self.studio.as_ref().and_then(studio::Studio::status) {
                        self.status = Some(status.to_owned());
                    }
                }
                studio::Action::Saved(path) => {
                    self.pal = theme_ui::resolve(&self.theme);
                    self.default_size = self.theme.fonts.size;
                    self.relayout();
                    self.theme_request = Some(path.display().to_string());
                    self.status = Some(format!("主题已保存：{}", path.display()));
                }
            }
            return;
        }
        if self.confirm.is_some() {
            let choice = self
                .confirm_hits
                .iter()
                .find(|(rect, _)| rect.contains(x, y))
                .map(|(_, choice)| *choice);
            if let Some(choice) = choice {
                self.close_requested = self.resolve_confirm(choice, hwnd);
            }
            return;
        }
        if self.settings.is_some() {
            let action = self.settings.as_ref().and_then(|settings| {
                settings
                    .hits
                    .iter()
                    .find(|(row, _)| row.contains(x, y))
                    .map(|(_, action)| *action)
            });
            match action {
                Some(action) => self.apply_setting(action, hwnd),
                None => {
                    if !self.settings_card(&l).contains(x, y) {
                        self.close_settings();
                    }
                }
            }
            return;
        }
        if self.sort_menu_open {
            // The panel is a popup: a press on one of its rows applies the
            // choice, and a press anywhere else only dismisses it.
            let action = self
                .sort_hits
                .iter()
                .find(|(rect, _)| rect.contains(x, y))
                .map(|(_, action)| *action);
            match action {
                Some(action) => self.apply_sort(action),
                None => self.sort_menu_open = false,
            }
            return;
        }
        if self.context.is_some() {
            let action = self
                .context_hits
                .iter()
                .find(|(rect, _)| rect.contains(x, y))
                .map(|(_, action)| *action);
            let target = self.context.as_ref().and_then(|menu| menu.target.clone());
            self.context = None;
            self.context_card = None;
            if let Some(action) = action {
                self.run_context(action, target, hwnd);
            }
            return;
        }
        if self.rename.is_some() && !self.rename_rect.is_some_and(|rect| rect.contains(x, y)) {
            self.cancel_rename();
        }
        // A press gives the keyboard to the control under it. Start from a
        // clean slate so clicking the menu bar, a scrollbar, the status pill
        // or another sidebar tab can never leave a field silently holding the
        // keyboard. Controls that should take it back set their flag below.
        // Find-bar buttons keep the active field focused.
        if !(self.find.is_some() && l.find.contains(x, y))
            && let Some(find) = self.find.as_mut()
        {
            find.focus = FindField::None;
        }
        self.focused = false;
        self.git_focused = false;
        self.filter_focused = false;
        self.files_focused = false;
        if self.open_menu.is_some() && self.menu_card.is_some_and(|card| card.contains(x, y)) {
            if let Some((_, command)) = self
                .menu_hits
                .iter()
                .find(|(row, _)| row.contains(x, y))
                .copied()
            {
                self.pending = Some(command);
            }
            self.open_menu = None;
            return;
        }
        if l.menu.contains(x, y) {
            for (index, menu) in Menu::ALL.iter().enumerate() {
                if l.menus[index].1.contains(x, y) {
                    self.open_menu = if self.open_menu == Some(*menu) {
                        None
                    } else {
                        Some(*menu)
                    };
                    return;
                }
            }
        }
        if self.open_menu.is_some() {
            self.open_menu = None;
            return;
        }
        if self.inspector.open && self.inspector.contains(x, y) {
            if let Some(text) = self.inspector.click(x, y) {
                self.status = Some(format!("已复制 {text}"));
            }
            return;
        }
        if self.sidebar_edge_at(x, y) {
            // The rule between the panel and the editor is the width handle.
            self.sidebar_drag = true;
            self.focused = false;
            self.filter_focused = false;
            return;
        }
        if self.sidebar_open && l.sidebar.contains(x, y) {
            self.files_focused = false;
            self.filter_focused = false;
            if l.tabs[0].contains(x, y) {
                self.sidebar_tab = SidebarTab::Files;
                self.sidebar_scroll = 0.0;
                return;
            }
            if l.tabs[1].contains(x, y) {
                self.sidebar_tab = SidebarTab::Outline;
                self.sidebar_scroll = 0.0;
                return;
            }
            if l.tabs[2].contains(x, y) {
                self.sidebar_tab = SidebarTab::Git;
                self.sidebar_scroll = 0.0;
                self.git_focused = false;
                return;
            }
            if let Some(bar) = self.sidebar_scrollbar() {
                if bar.thumb.contains(x, y) {
                    self.sidebar_scroll_drag = Some(y - bar.thumb.y);
                    return;
                }
                if bar.track.contains(x, y) {
                    let (_, view) = self.sidebar_view();
                    let direction = if y < bar.thumb.y { -1.0 } else { 1.0 };
                    self.sidebar_scroll =
                        (self.sidebar_scroll + direction * view * 0.9).clamp(0.0, bar.max);
                    return;
                }
            }
            if self.sidebar_tab == SidebarTab::Git {
                if self.git_field.is_some_and(|rect| rect.contains(x, y)) {
                    // The commit box takes the keyboard from any field it
                    // competes with.
                    if let Some(find) = self.find.as_mut() {
                        find.focus = FindField::None;
                    }
                    self.focused = false;
                    self.git_focused = true;
                    self.caret_on = true;
                    if let Some(field) = self.git_field {
                        let (units, trailing) = g.hit(
                            self.git_message.text(),
                            12.0,
                            true,
                            false,
                            (field.w - 12.0).max(8.0),
                            x - (field.x + 6.0),
                            y - (field.y + 5.0),
                        );
                        let caret = char_at(self.git_message.text(), units, trailing);
                        self.git_message.move_to(caret, shift);
                    }
                } else if self.git_button.is_some_and(|rect| rect.contains(x, y)) {
                    self.commit_git();
                } else if self.git_stage.is_some_and(|rect| rect.contains(x, y)) {
                    self.stage_git();
                } else if let Some((_, path, _)) = self
                    .git_hits
                    .iter()
                    .find(|(rect, _, _)| rect.contains(x, y))
                    .cloned()
                {
                    self.git_focused = false;
                    // Only Markdown rows open, like the reference change row.
                    let opens = path
                        .file_name()
                        .is_some_and(|name| is_markdown(&name.to_string_lossy()));
                    if opens
                        && self.doc.path() != Some(path.as_path())
                        && self.confirm_discard(Pending::Load(path.clone()))
                    {
                        self.load(path);
                    }
                } else {
                    self.git_focused = false;
                }
                return;
            }
            if self.sidebar_tab == SidebarTab::Outline {
                if let Some((_, byte)) = self
                    .outline_folds
                    .iter()
                    .find(|(rect, _)| rect.contains(x, y))
                    .copied()
                {
                    self.toggle_outline(byte);
                } else if let Some((_, byte)) = self
                    .outline_hits
                    .iter()
                    .find(|(rect, _)| rect.contains(x, y))
                    .copied()
                {
                    self.doc.set_selection(Selection::caret(byte));
                    // Jumping from the outline hands the keyboard to the text:
                    // the caret is now live on screen, so typing has to land
                    // there instead of being dropped by the focus gate.
                    self.focus_editor();
                    self.caret_on = true;
                    self.center_caret();
                }
                return;
            }
            if self.filter_clear.contains(x, y) && !self.filter.is_empty() {
                self.filter.clear();
                self.sync_filter();
                self.focus_filter();
                return;
            }
            if self.filter_rect.contains(x, y) {
                self.focus_filter();
                let field = self.filter_rect;
                let clear_space = if self.filter.is_empty() { 8.0 } else { 26.0 };
                let text_x = field.x + 25.0;
                let text_w = (field.right() - text_x - clear_space).max(8.0);
                let (units, trailing) = g.hit(
                    self.filter.text(),
                    11.0,
                    true,
                    false,
                    text_w,
                    x - text_x,
                    y - (field.y + 4.0),
                );
                let caret = char_at(self.filter.text(), units, trailing);
                self.filter.move_to(caret, shift);
                return;
            }
            if self.empty_open.contains(x, y) && self.tree_root.is_none() {
                self.pending = Some(Command::OpenFolder);
                return;
            }
            if self.sort_btn.contains(x, y) {
                self.sort_menu_open = !self.sort_menu_open;
                return;
            }
            if self.refresh_btn.contains(x, y) {
                self.refresh_files();
                return;
            }
            if let Some(rect) = self.rename_rect
                && rect.contains(x, y)
            {
                // A press in the field moves its caret; it never opens the row.
                // Shift-click extends the selection, and holding the button
                // starts a drag from here.
                self.focused = false;
                if let Some(caret) = self.rename_caret_at(g, x, y)
                    && let Some(rename) = self.rename.as_mut()
                {
                    rename.edit.move_to(caret, shift);
                    self.rename_drag = true;
                }
                return;
            }
            if let Some((_, index)) = self
                .file_hits
                .iter()
                .find(|(rect, _)| rect.contains(x, y))
                .copied()
                && let Some(entry) = self.tree.get(index)
            {
                let path = entry.path.clone();
                let is_dir = entry.is_dir;
                self.tree_cursor = Some(path.clone());
                self.files_focused = true;
                if is_dir {
                    let now = Instant::now();
                    let repeated = self.dir_click.as_ref().is_some_and(|(last, at)| {
                        last == &path && now.duration_since(*at) < double_click_interval()
                    });
                    if repeated {
                        // The press was the second half of a double-click; the
                        // first one already toggled the folder.
                        self.dir_click = None;
                    } else {
                        self.dir_click = Some((path.clone(), now));
                        self.toggle_dir(&path);
                    }
                } else {
                    self.dir_click = None;
                    if self.doc.path() != Some(path.as_path())
                        && self.confirm_discard(Pending::Load(path.clone()))
                    {
                        self.load(path.clone());
                        // The loaded document stays quiet, but the row the user
                        // clicked keeps keyboard navigation for the next arrow.
                        self.files_focused = true;
                        self.tree_cursor = Some(path);
                    }
                }
            }
            return;
        }
        if self.find.is_some() && l.find.contains(x, y) {
            if let Some((hit, rect)) = self
                .find_hits
                .iter()
                .find(|(_, rect)| rect.contains(x, y))
                .map(|(hit, rect)| (*hit, *rect))
            {
                match hit {
                    FindHit::Field(field) => {
                        self.focused = false;
                        self.caret_on = true;
                        let text = self
                            .find
                            .as_ref()
                            .map(|find| {
                                if field == FindField::Replace {
                                    find.replace.text()
                                } else {
                                    find.query.text()
                                }
                            })
                            .unwrap_or("");
                        let (units, trailing) = g.hit(
                            text,
                            12.0,
                            true,
                            false,
                            (rect.w - 16.0).max(10.0),
                            x - (rect.x + 8.0),
                            y - (rect.y + 5.0),
                        );
                        let caret = char_at(text, units, trailing);
                        if let Some(find) = self.find.as_mut() {
                            find.focus = field;
                            if field == FindField::Replace {
                                find.replace.move_to(caret, shift);
                            } else {
                                find.query.move_to(caret, shift);
                            }
                        }
                    }
                    FindHit::ToggleCase => self.toggle_find_case(),
                    FindHit::ToggleReplace => self.toggle_find_replace(),
                    FindHit::Prev => self.find_step(false),
                    FindHit::Next => self.find_step(true),
                    FindHit::Replace => self.replace_current(),
                    FindHit::ReplaceAll => self.replace_all(),
                    FindHit::Close => self.close_find(),
                }
            }
            return;
        }
        if self.status_pill.contains(x, y) {
            self.pending = Some(Command::ToggleMode);
            return;
        }
        if l.editor.contains(x, y)
            && let Some(bar) = self.scrollbar_geometry()
        {
            if bar.thumb.contains(x, y) {
                self.scroll_drag = Some(y - bar.thumb.y);
                self.gestures.release();
                return;
            }
            if bar.track.contains(x, y) {
                let page = l.content.h * 0.9;
                let direction = if y < bar.thumb.y { -1.0 } else { 1.0 };
                self.scroll = (self.scroll + direction * page).clamp(0.0, bar.max);
                self.caret_on = true;
                return;
            }
        }
        if l.editor.contains(x, y) {
            // A press in the text is what makes the caret live again, and it
            // leaves every field behind.
            self.focus_editor();
        }
        if let Some((_, range)) = self
            .lang_hits
            .iter()
            .find(|(rect, _)| rect.contains(x, y))
            .cloned()
        {
            // Clicking the language badge selects the name so it can be
            // retyped, and deliberately leaves the scroll position alone: the
            // badge is already on screen, so jumping would be disorienting.
            let selection = if range.is_empty() {
                Selection::caret(range.start)
            } else {
                Selection::new(range.start, range.end)
            };
            self.doc.set_selection(selection);
            self.caret_on = true;
            self.gestures.reset_streak();
            self.commit_typing();
            return;
        }
        if let Some((_, byte)) = self
            .task_hits
            .iter()
            .find(|(rect, _)| rect.contains(x, y))
            .copied()
        {
            self.toggle_task(byte);
            return;
        }
        if let Some(byte) = self.point_to_caret(g, x, y) {
            let press = self.gestures.press(
                &mut self.doc,
                byte,
                view::session::PressOptions {
                    shift,
                    ctrl,
                    over_link: self.link_hits.iter().any(|rect| rect.contains(x, y)),
                    now: Instant::now(),
                    interval: double_click_interval(),
                },
            );
            match press {
                view::session::Press::OpenLink(url) => self.open_link(&url),
                view::session::Press::Ignored => {}
                view::session::Press::Caret | view::session::Press::Range => {
                    // Like the reference editor, a click never scrolls: the pointer
                    // is already over the target, and scrolling here used the
                    // layout from before the reveal, so the line jumped under
                    // the cursor.
                    self.commit_typing();
                    self.caret_on = true;
                }
            }
        }
    }

    pub fn mouse_move(&mut self, g: &mut Gfx, x: f32, y: f32) -> bool {
        self.pointer = (x, y);
        let previous = self.hover;
        if let Some(studio) = self.studio.as_mut() {
            return studio.update_hover(x, y);
        }
        self.hover_at(x, y);
        if self.settings.is_some() {
            return previous != self.hover;
        }
        if let Some(grab) = self.scroll_drag {
            if let Some(bar) = self.scrollbar_geometry() {
                self.scroll = bar.drag(grab, y);
            }
            return true;
        }
        if let Some(grab) = self.sidebar_scroll_drag {
            if let Some(bar) = self.sidebar_scrollbar() {
                self.sidebar_scroll = bar.drag(grab, y);
            }
            return true;
        }
        if self.sidebar_drag {
            self.set_sidebar_width(x);
            return true;
        }
        if self.rename_drag {
            // The press fixed the anchor; the pointer moves only the caret.
            if let Some(caret) = self.rename_caret_at(g, x, y)
                && let Some(rename) = self.rename.as_mut()
            {
                rename.edit.move_to(caret, true);
            }
            return true;
        }
        let mut repaint = previous != self.hover;
        let thumb_hover = self
            .scrollbar_geometry()
            .is_some_and(|bar| bar.thumb.contains(x, y));
        if self.scroll_hover != thumb_hover {
            self.scroll_hover = thumb_hover;
            repaint = true;
        }
        let sidebar_thumb_hover = self
            .sidebar_scrollbar()
            .is_some_and(|bar| bar.thumb.contains(x, y));
        if self.sidebar_scroll_hover != sidebar_thumb_hover {
            self.sidebar_scroll_hover = sidebar_thumb_hover;
            repaint = true;
        }
        let link_hover = self.link_hits.iter().any(|rect| rect.contains(x, y));
        if self.link_hover != link_hover {
            self.link_hover = link_hover;
            repaint = true;
        }
        if self.gestures.dragging() {
            let content = self.layout().content;
            let editor = self.layout().editor;
            // Auto-scroll proportionally to how far the pointer is dragged past
            // an edge, exactly like the reference editor: scrolling accelerates as
            // the pointer moves further out.
            let over = if y < editor.y {
                y - editor.y
            } else if y > editor.bottom() {
                y - editor.bottom()
            } else {
                0.0
            };
            if over != 0.0 {
                self.scroll = (self.scroll + over).clamp(0.0, self.max_scroll());
            }
            // Keep selecting while the pointer is outside the text column.
            let y = y.clamp(content.y + 1.0, content.bottom() - 1.0);
            // The previous move changed the selection, which changes what the
            // projection reveals, so hit-test against the lines for it.
            self.ensure_lines();
            if let Some(byte) = self.point_to_caret(g, x, y) {
                self.gestures.drag(&mut self.doc, byte);
                self.caret_on = true;
            }
            repaint = true;
        }
        repaint
    }

    pub fn mouse_up(&mut self) {
        self.gestures.release();
        self.scroll_drag = None;
        self.sidebar_scroll_drag = None;
        self.sidebar_drag = false;
        self.rename_drag = false;
    }

    pub fn wheel(&mut self, delta: i32, x: f32, y: f32, ctrl: bool) {
        if let Some(studio) = self.studio.as_mut() {
            studio.wheel(x, y, f32::from(delta as i16) / 120.0);
            return;
        }
        if self.settings.is_some() {
            let notches = f32::from(delta as i16) / 120.0;
            if let Some(settings) = self.settings.as_mut() {
                settings.scroll =
                    (settings.scroll - notches * 46.0).clamp(0.0, settings.max_scroll);
            }
            return;
        }
        let notches = f32::from(delta as i16) / 120.0;
        if ctrl {
            self.zoom(notches);
            return;
        }
        let l = self.layout();
        if self.inspector.open && self.inspector.contains(x, y) {
            self.inspector.wheel(notches);
            return;
        }
        if self.sidebar_open && l.sidebar.contains(x, y) {
            // Three rows a notch, at the active tab's own pitch.
            let step = match self.sidebar_tab {
                SidebarTab::Files => TREE_ROW_H + TREE_ROW_GAP,
                SidebarTab::Git => 26.0,
                SidebarTab::Outline => 26.0,
            };
            let max = self.sidebar_max_scroll();
            self.sidebar_scroll = (self.sidebar_scroll - notches * 3.0 * step).clamp(0.0, max);
        } else {
            let step = self.base() * self.theme.fonts.line_height * 3.0;
            self.scroll = (self.scroll - notches * step).clamp(0.0, self.max_scroll());
            self.caret_on = true;
        }
    }

    /// Advance the 530 ms caret timer. Returns whether anything on screen
    /// actually changed: with no field holding the keyboard no caret is
    /// painted, so toggling the phase alone must not trigger a repaint.
    pub fn blink(&mut self) -> bool {
        self.caret_on = !self.caret_on;
        let status_before = self.status.clone();
        self.tick_status();
        let status_changed = self.status != status_before;
        let reloaded = self.poll_document();
        status_changed || reloaded || (self.window_focused && self.input_focus().is_some())
    }

    /// Stamp the document file's current modification time.
    fn stamp_document_mtime(&mut self) {
        self.doc_mtime = self.doc.path().and_then(|path| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
        });
    }

    /// Notice an edit made elsewhere. A clean buffer reloads silently; a dirty
    /// one keeps its text and says why the disk copy was not applied.
    fn poll_document(&mut self) -> bool {
        let Some(path) = self.doc.path().map(Path::to_path_buf) else {
            return false;
        };
        let modified = std::fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok();
        if modified.is_none() || modified == self.doc_mtime {
            return false;
        }
        self.doc_mtime = modified;
        if self.doc.dirty() {
            self.status = Some("文件已在外部修改；已保留你的编辑".to_owned());
            return true;
        }
        match Document::open(&path) {
            Ok(doc) => {
                self.doc = doc;
                self.reset_view();
                self.status = Some("已从磁盘重新载入".to_owned());
            }
            Err(error) => self.status = Some(format!("重载失败：{error}")),
        }
        true
    }

    /// Whether the pointer is over a link label, for the hand cursor.
    pub fn over_link(&self, x: f32, y: f32) -> bool {
        self.link_hits.iter().any(|rect| rect.contains(x, y))
    }

    /// The pointer left the window: no row can stay hovered.
    pub fn pointer_left(&mut self) {
        self.hover = Hover::None;
        self.hover_name = None;
        self.scroll_hover = false;
        self.sidebar_scroll_hover = false;
        self.link_hover = false;
    }

    /// The window gained or lost the keyboard focus.
    ///
    /// The caret only comes back when it held the keyboard before the window
    /// went away, so a document opened without focus stays unfocused.
    pub fn set_focus(&mut self, focused: bool) {
        self.window_focused = focused;
        if focused {
            self.focused = self.restore_focus;
            self.caret_on = true;
            // Files and Git change behind the editor's back, so coming back
            // from another window re-reads both.
            self.refresh_tree();
            self.refresh_git();
        } else {
            self.restore_focus = self.focused;
            self.focused = false;
        }
        self.gestures.release();
        self.gestures.reset_streak();
        self.scroll_drag = None;
        self.sidebar_scroll_drag = None;
        self.sidebar_drag = false;
        self.context = None;
    }

    /// Whichever control currently holds the keyboard.
    ///
    /// An open panel, drop-down or dialog answers for everything, so a
    /// keystroke can never reach a field the user has navigated away from.
    pub fn input_focus(&self) -> Option<Focus> {
        if self.settings.is_some()
            || self.studio.is_some()
            || self.open_menu.is_some()
            || self.context.is_some()
            || self.pending.is_some()
        {
            return None;
        }
        if self.rename.is_some() {
            return Some(Focus::Rename);
        }
        if let Some(find) = &self.find
            && find.focus != FindField::None
        {
            return Some(Focus::Find(find.focus));
        }
        if self.filter_focused {
            return Some(Focus::Filter);
        }
        if self.files_focused && self.sidebar_open && self.sidebar_tab == SidebarTab::Files {
            return Some(Focus::Files);
        }
        if self.sidebar_tab == SidebarTab::Git && self.git_focused {
            return Some(Focus::Git);
        }
        self.focused.then_some(Focus::Editor)
    }

    /// Whether the document itself holds the keyboard.
    pub fn editor_focused(&self) -> bool {
        self.input_focus() == Some(Focus::Editor)
    }

    /// Move the keyboard to the document, leaving every field behind.
    pub fn focus_editor(&mut self) {
        self.focused = true;
        self.caret_on = true;
        self.git_focused = false;
        self.filter_focused = false;
        self.files_focused = false;
        if let Some(find) = self.find.as_mut() {
            find.focus = FindField::None;
        }
    }

    /// Take the keyboard from the document and remember who had it, for the
    /// window to hand back if it loses and then regains the focus.
    pub fn blur_editor(&mut self) {
        self.restore_focus = self.focused;
        self.focused = false;
        self.caret_on = true;
    }

    /// The field's text with the in-progress IME composition spliced in at the
    /// caret, so the field paints exactly what a commit would insert.
    fn field_preview(&self, field: &TextField, focus: Focus) -> String {
        let composition = if self.input_focus() == Some(focus) {
            self.composition.as_ref()
        } else {
            None
        };
        let Some(composition) = composition else {
            return field.text().to_owned();
        };
        let caret = field.byte_at(field.caret());
        format!(
            "{}{}{}",
            &field.text()[..caret],
            composition.text,
            &field.text()[caret..]
        )
    }

    /// Screen X of a field's caret, including any IME composition that will
    /// land at that position. Callers clamp the result to the field's visible
    /// text width.
    fn field_caret_x(
        &self,
        g: &mut Gfx,
        field: &TextField,
        focus: Focus,
        x: f32,
        size: f32,
        bold: bool,
    ) -> f32 {
        let caret = field.byte_at(field.caret());
        let mut before = field.text()[..caret].to_owned();
        if self.input_focus() == Some(focus)
            && let Some(composition) = &self.composition
        {
            before.push_str(&composition.text);
        }
        x + g.measure(&before, size, true, bold)
    }

    /// The rename field's caret for a point inside its row, as a character
    /// index. Mirrors where the field paints the text.
    fn rename_caret_at(&self, g: &mut Gfx, x: f32, y: f32) -> Option<usize> {
        let rect = self.rename_rect?;
        let rename = self.rename.as_ref()?;
        let entry = self.tree.iter().find(|entry| entry.path == rename.path);
        let depth = entry.map_or(0, |entry| entry.depth);
        // Folders paint their name bold, so the hit has to measure bold too,
        // or the glyph widths drift from what the user sees.
        let bold = entry.is_some_and(|entry| entry.is_dir);
        let text_x = rect.x + 10.0 + depth as f32 * 14.0;
        let (units, trailing) = g.hit(
            rename.edit.text(),
            11.5,
            true,
            bold,
            (rect.right() - text_x).max(8.0),
            x - text_x,
            y - (rect.y + 6.0),
        );
        Some(char_at(rename.edit.text(), units, trailing))
    }

    fn edit(&mut self, text: &str, kind: EditKind) {
        let range = self.doc.selection().range();
        let after = range.start + text.len();
        let transaction = Transaction::new(
            vec![Edit::replace(range, text)],
            Selection::caret(after),
            kind,
        );
        if self.apply_edit(transaction) {
            self.caret_on = true;
            self.scroll_to_caret();
        }
    }

    /// Apply an insertion the way the reference shell does: an empty code block
    /// keeps its closing fence on its own line, and a line that reads as a
    /// fence stays literal until the caret leaves it.
    fn apply_edit(&mut self, transaction: Transaction) -> bool {
        let transaction = structure::normalize_empty_code_insertion(&mut self.doc, transaction);
        let edits_fence = transaction
            .edits
            .iter()
            .any(|edit| edit.replacement.chars().any(|c| c == '`' || c == '~'));
        let edits_newline = transaction
            .edits
            .iter()
            .any(|edit| edit.replacement.contains('\n'));
        let changed = self.doc.apply_transaction(transaction);
        if edits_newline {
            self.doc.set_typing_line(None);
        } else if edits_fence {
            let text = self.doc.text();
            let head = self.doc.selection().head.min(text.len());
            let line_start = text[..head].rfind('\n').map_or(0, |index| index + 1);
            let line_end = text[line_start..]
                .find('\n')
                .map_or(text.len(), |offset| line_start + offset);
            if structure::fence_line(&text[line_start..line_end]).is_some() {
                self.doc.set_typing_line(Some(line_start));
            }
        }
        if changed {
            self.ensure_lines();
        }
        changed
    }

    /// Drop a provisional fence once the caret has left its line or the line no
    /// longer reads as a fence, appending the closer that keeps it from pairing
    /// with an unrelated block below.
    fn commit_typing(&mut self) {
        structure::commit_typing_line(&mut self.doc);
        self.ensure_lines();
    }

    /// Apply one editing intent through the shared view core, then refresh the
    /// projection and scroll only when something actually happened.
    fn intent(&mut self, intent: view::Intent) {
        // Text goes through the insertion rules so code fences echo literally
        // and an empty block keeps its closer on its own line.
        if let view::Intent::InsertText(text) = intent {
            self.edit(&text, EditKind::Insert);
            self.commit_typing();
            return;
        }
        self.ensure_lines();
        let outcome = view::edit::apply(&mut self.doc, &self.lines, &self.rows, intent);
        if outcome.changed {
            self.ensure_lines();
        }
        if outcome.changed || outcome.moved {
            self.caret_on = true;
            self.scroll_to_caret();
        }
        self.commit_typing();
    }

    /// Indent or outdent every line the selection touches.
    pub fn indent_lines(&mut self, outdent: bool) {
        self.intent(view::Intent::Indent { outdent });
    }

    pub fn on_char(&mut self, c: char) {
        self.caret_on = true;
        if let Some(studio) = self.studio.as_mut() {
            studio.on_char(c);
            return;
        }
        if self.swallow_return {
            self.swallow_return = false;
            if c == '\r' || c == '\n' {
                return;
            }
        }
        // Whichever control holds the keyboard owns the character; anything
        // else drops it on the floor.
        match self.input_focus() {
            Some(Focus::Rename) => {
                if !c.is_control()
                    && let Some(rename) = self.rename.as_mut()
                {
                    // Typing over a selection replaces it, as in any field.
                    let mut buf = [0u8; 4];
                    rename.edit.replace_selection(c.encode_utf8(&mut buf));
                }
            }
            Some(Focus::Git) => match c {
                '\r' => self.commit_git(),
                c if !c.is_control() => {
                    let mut buffer = [0u8; 4];
                    self.git_message.insert(c.encode_utf8(&mut buffer));
                }
                _ => {}
            },
            Some(Focus::Find(focus)) => match c {
                '\t' => {
                    if let Some(find) = self.find.as_mut() {
                        find.focus = if focus == FindField::Find {
                            FindField::Replace
                        } else {
                            FindField::Find
                        };
                        if find.focus == FindField::Replace {
                            find.show_replace = true;
                            find.replace.select_all();
                        } else {
                            find.query.select_all();
                        }
                    }
                }
                c if !c.is_control() => {
                    let mut buf = [0u8; 4];
                    let text = c.encode_utf8(&mut buf);
                    if let Some(find) = self.find.as_mut() {
                        let field = focus;
                        find.insert(&self.doc, field, text);
                    }
                    self.find_select_current();
                }
                _ => {}
            },
            Some(Focus::Filter) => {
                if !c.is_control() {
                    let mut buffer = [0u8; 4];
                    self.filter.insert(c.encode_utf8(&mut buffer));
                    self.sync_filter();
                }
            }
            Some(Focus::Files) => {
                // Typing anywhere on the focused tree starts a filter, the way
                // an explorer's type-ahead search does.
                if !c.is_control() {
                    let mut buffer = [0u8; 4];
                    self.filter.insert(c.encode_utf8(&mut buffer));
                    self.files_focused = false;
                    self.filter_focused = true;
                    self.sync_filter();
                }
            }
            Some(Focus::Editor) => match c {
                '\r' => self.intent(view::Intent::Newline),
                '\t' => self.intent(view::Intent::Indent { outdent: false }),
                '\u{8}' | '\u{7f}' => self.intent(view::Intent::Backspace),
                c if !c.is_control() => {
                    let mut buffer = [0u8; 4];
                    let text = c.encode_utf8(&mut buffer);
                    self.intent(view::Intent::InsertText(text.to_owned()));
                }
                _ => {}
            },
            None => {}
        }
    }

    /// Update the inline IME preview. `None` ends the composition.
    pub fn set_composition(&mut self, text: Option<String>, cursor: u32) {
        self.caret_on = true;
        // With nowhere to compose into, there is nothing to preview.
        let focus = self.input_focus();
        self.composition = if focus.is_some() {
            text.filter(|text| !text.is_empty())
                .map(|text| Composition {
                    text,
                    cursor: cursor as usize,
                })
        } else {
            None
        };
        if self.composition.is_some() && focus == Some(Focus::Editor) {
            self.scroll_to_caret();
        }
    }

    pub fn clear_composition(&mut self) {
        self.composition = None;
    }

    pub fn composition_active(&self) -> bool {
        self.composition.is_some()
    }

    /// Route the string the IME committed to whichever control holds the
    /// keyboard, then drop the preview.
    pub fn commit_composition(&mut self, text: &str) {
        self.composition = None;
        if text.is_empty() {
            return;
        }
        match self.input_focus() {
            Some(Focus::Editor) => self.intent(view::Intent::InsertText(text.to_owned())),
            Some(Focus::Rename) => {
                if let Some(rename) = self.rename.as_mut() {
                    rename.edit.replace_selection(text);
                }
            }
            Some(Focus::Git) => {
                self.git_message.insert(text);
            }
            Some(Focus::Filter) | Some(Focus::Files) => {
                self.filter.insert(text);
                self.files_focused = false;
                self.filter_focused = true;
                self.sync_filter();
            }
            Some(Focus::Find(field)) => {
                if let Some(find) = self.find.as_mut() {
                    find.insert(&self.doc, field, text);
                }
                self.find_select_current();
            }
            None => {}
        }
    }

    pub fn delete_word_backward(&mut self) {
        self.intent(view::Intent::DeleteWord { forward: false });
    }

    pub fn key(
        &mut self,
        vk: u16,
        ctrl: bool,
        shift: bool,
        alt: bool,
        hwnd: HWND,
    ) -> Option<Command> {
        self.caret_on = true;
        if self.confirm.is_some() {
            let choice = if vk == VK_ESCAPE.0 {
                Some(ConfirmChoice::Cancel)
            } else if vk == VK_RETURN.0 {
                Some(ConfirmChoice::Save)
            } else {
                None
            };
            if let Some(choice) = choice {
                self.close_requested = self.resolve_confirm(choice, hwnd);
            }
            return None;
        }
        if self.sort_menu_open {
            // Esc closes the sort panel; every other key leaves it up, like a
            // native popup that never forwards keystrokes.
            if vk == VK_ESCAPE.0 {
                self.sort_menu_open = false;
            }
            return None;
        }
        if self.context.is_some() {
            // Esc closes the tree menu; every other key leaves it up, like a
            // native popup that never forwards keystrokes.
            if vk == VK_ESCAPE.0 {
                self.context = None;
            }
            return None;
        }
        if self.rename.is_some() {
            if vk == VK_ESCAPE.0 {
                self.cancel_rename();
                return None;
            }
            if vk == VK_RETURN.0 {
                self.commit_rename();
                self.swallow_return = true;
                return None;
            }
            if let Some(rename) = self.rename.as_mut() {
                field_key(&mut rename.edit, vk, ctrl, shift);
            }
            return None;
        }
        if self.open_menu.is_some() {
            if vk == VK_ESCAPE.0 {
                self.open_menu = None;
            }
            return None;
        }
        if self.settings.is_some() {
            if vk == VK_ESCAPE.0 {
                self.close_settings();
            } else if ctrl && vk == VK_S.0 {
                let path = self
                    .settings
                    .as_ref()
                    .and_then(|settings| settings.path.clone())
                    .or_else(|| self.reload_path.clone());
                match path {
                    Some(path) => self.write_theme(path),
                    None => {
                        if let Some(settings) = self.settings.as_mut() {
                            settings.status = Some("请使用「另存为」选择主题文件".to_owned());
                        }
                    }
                }
            }
            return None;
        }
        if self.studio.is_some() {
            let action = {
                let theme = &mut self.theme;
                self.studio.as_mut().map_or(studio::Action::None, |studio| {
                    studio.key(vk, ctrl, shift, theme)
                })
            };
            match action {
                studio::Action::Close => self.studio = None,
                studio::Action::Saved(path) => {
                    self.theme_request = Some(path.to_string_lossy().into_owned());
                    self.note_theme_path();
                    self.status = Some(format!("已保存 {}", path.display()));
                }
                studio::Action::Changed | studio::Action::None => {}
            }
            return None;
        }
        // Alt+C flips case-sensitive matching wherever the focus is.
        if alt && !ctrl && vk == VK_C.0 {
            self.toggle_find_case();
            return None;
        }
        // F5 re-reads the sidebar tree, for files changed outside the editor.
        if vk == VK_F5.0 && !ctrl {
            self.refresh_files();
            return None;
        }
        if ctrl && vk == VK_OEM_COMMA.0 {
            self.open_settings();
            return None;
        }
        if ctrl && vk == VK_F.0 {
            if shift {
                self.focus_filter();
            } else {
                self.open_find(false);
            }
            return None;
        }
        if ctrl && vk == VK_H.0 {
            self.open_find(true);
            return None;
        }
        // The find bar's own keys: they fire wherever the keyboard is, the
        // way the reference shell's global listener does.
        if self.find.is_some() {
            if vk == VK_ESCAPE.0 {
                self.close_find();
                return None;
            }
            if vk == VK_F3.0 {
                self.find_step(!shift);
                return None;
            }
        }
        if vk == VK_F2.0 && !ctrl {
            // On the tree, F2 renames the row under the keyboard cursor.
            let target = match self.input_focus() {
                Some(Focus::Files | Focus::Filter) => self.tree_cursor.clone(),
                _ => None,
            };
            if let Some(path) = target {
                self.rename_path(path);
                return None;
            }
            return Some(Command::Rename);
        }
        // Document-level commands belong to the document, not to whichever
        // control holds the keyboard: Save, Open, New and the zoom keys fire
        // from the tree, the outline and every field alike. Editing commands
        // stay below the focus gate so a field keeps its own clipboard.
        // Ctrl+Alt is left to the editor's node commands below.
        if ctrl && !alt {
            let command = if vk == VK_S.0 {
                Some(if shift {
                    Command::SaveAs
                } else {
                    Command::Save
                })
            } else if vk == VK_O.0 {
                Some(if shift {
                    Command::OpenFolder
                } else {
                    Command::Open
                })
            } else if vk == VK_N.0 {
                Some(Command::New)
            } else if vk == VK_OEM_PLUS.0 || vk == VK_ADD.0 {
                Some(Command::ZoomIn)
            } else if vk == VK_OEM_MINUS.0 || vk == VK_SUBTRACT.0 {
                Some(Command::ZoomOut)
            } else if vk == VK_0.0 || vk == VK_NUMPAD0.0 {
                Some(Command::ZoomReset)
            } else if vk == VK_M.0 {
                Some(if shift {
                    Command::ToggleMeasure
                } else {
                    Command::ToggleMode
                })
            } else {
                None
            };
            if command.is_some() {
                return command;
            }
        }
        // From here on only the document itself reaches the editing keys. A
        // field holding the keyboard keeps every keystroke for itself.
        if let Some(Focus::Find(field)) = self.input_focus() {
            if vk == VK_RETURN.0 {
                if field == FindField::Replace {
                    if shift {
                        self.find_step(true);
                    } else {
                        self.replace_current();
                    }
                } else if shift {
                    self.find_step(false);
                } else {
                    self.find_step(true);
                }
                // Enter also arrives as WM_CHAR; the key-down already did the
                // work, so consume that trailing character.
                self.swallow_return = true;
                return None;
            }
            let changed = self.find.as_mut().is_some_and(|find| {
                let target = if field == FindField::Replace {
                    &mut find.replace
                } else {
                    &mut find.query
                };
                field_key(target, vk, ctrl, shift)
            });
            if changed && field == FindField::Find {
                if let Some(find) = self.find.as_mut() {
                    find.current = 0;
                    find.sync(&self.doc);
                }
                self.find_select_current();
            }
            return None;
        }
        if self.input_focus() == Some(Focus::Git) {
            if vk == VK_ESCAPE.0 {
                self.focus_editor();
            } else {
                field_key(&mut self.git_message, vk, ctrl, shift);
            }
            return None;
        }
        if self.input_focus() == Some(Focus::Filter) {
            match vk {
                v if v == VK_ESCAPE.0 => {
                    self.filter_focused = false;
                    self.files_focused = true;
                }
                v if v == VK_RETURN.0 => self.activate_visible(),
                v if v == VK_UP.0 => self.move_tree_cursor(-1),
                v if v == VK_DOWN.0 => self.move_tree_cursor(1),
                _ => {
                    if field_key(&mut self.filter, vk, ctrl, shift) {
                        self.sync_filter();
                    }
                }
            }
            return None;
        }
        if self.input_focus() == Some(Focus::Files) {
            match vk {
                v if v == VK_ESCAPE.0 => self.focus_editor(),
                v if v == VK_RETURN.0 => self.tree_activate(),
                v if v == VK_UP.0 => self.move_tree_cursor(-1),
                v if v == VK_DOWN.0 => self.move_tree_cursor(1),
                v if v == VK_LEFT.0 => self.tree_step_out(),
                v if v == VK_RIGHT.0 => self.tree_step_in(),
                _ => {}
            }
            return None;
        }
        if !self.editor_focused() {
            return None;
        }

        // Classic Windows editing keys.
        if vk == VK_INSERT.0 {
            return Some(if shift { Command::Paste } else { Command::Copy });
        }
        if vk == VK_DELETE.0 && shift && !ctrl {
            return Some(Command::Cut);
        }
        // Ctrl+Alt drives the block-level node commands: digits set the
        // heading level (0 for body text), arrows promote/demote, U strips
        // the block's syntax.
        if ctrl && alt {
            let handled = if vk == VK_0.0 || vk == VK_NUMPAD0.0 {
                self.node(view::NodeCommand::SetHeading(None));
                true
            } else if (VK_1.0..=VK_6.0).contains(&vk) {
                self.node(view::NodeCommand::SetHeading(Some((vk - VK_1.0 + 1) as u8)));
                true
            } else if vk == VK_UP.0 {
                self.node(view::NodeCommand::PromoteHeading);
                true
            } else if vk == VK_DOWN.0 {
                self.node(view::NodeCommand::DemoteHeading);
                true
            } else if vk == VK_U.0 {
                self.node(view::NodeCommand::Unwrap);
                true
            } else {
                false
            };
            if handled {
                return None;
            }
        }
        // Ctrl+Enter adds a table row / list item; Ctrl+Shift+Enter removes it.
        if vk == VK_RETURN.0 && ctrl {
            self.intent(view::Intent::Structural { remove: shift });
            return None;
        }

        if ctrl {
            let command = if vk == VK_A.0 {
                Some(Command::SelectAll)
            } else if vk == VK_C.0 {
                Some(Command::Copy)
            } else if vk == VK_X.0 {
                Some(Command::Cut)
            } else if vk == VK_V.0 {
                Some(Command::Paste)
            } else if vk == VK_Z.0 {
                Some(if shift { Command::Redo } else { Command::Undo })
            } else if vk == VK_Y.0 {
                Some(Command::Redo)
            } else if vk == VK_B.0 {
                Some(Command::Bold)
            } else if vk == VK_I.0 {
                Some(Command::Italic)
            } else if vk == VK_K.0 {
                Some(Command::Link)
            } else {
                None
            };
            if command.is_some() {
                return command;
            }
            let motion = if vk == VK_DELETE.0 {
                self.intent(view::Intent::DeleteWord { forward: true });
                return None;
            } else if vk == VK_LEFT.0 {
                Some(view::Motion::WordLeft)
            } else if vk == VK_RIGHT.0 {
                Some(view::Motion::WordRight)
            } else if vk == VK_HOME.0 {
                Some(view::Motion::DocStart)
            } else if vk == VK_END.0 {
                Some(view::Motion::DocEnd)
            } else {
                None
            };
            if let Some(motion) = motion {
                self.intent(view::Intent::Move {
                    motion,
                    extend: shift,
                });
                return None;
            }
        }

        let motion = if vk == VK_LEFT.0 {
            Some(view::Motion::CharLeft)
        } else if vk == VK_RIGHT.0 {
            Some(view::Motion::CharRight)
        } else if vk == VK_UP.0 {
            Some(view::Motion::LineUp)
        } else if vk == VK_DOWN.0 {
            Some(view::Motion::LineDown)
        } else if vk == VK_HOME.0 {
            Some(view::Motion::LineStart)
        } else if vk == VK_END.0 {
            Some(view::Motion::LineEnd)
        } else {
            None
        };
        if let Some(motion) = motion {
            self.intent(view::Intent::Move {
                motion,
                extend: shift,
            });
        } else if vk == VK_DELETE.0 {
            self.intent(view::Intent::DeleteForward);
        } else if vk == VK_PRIOR.0 || vk == VK_NEXT.0 {
            // A page moves the caret, not just the viewport, exactly like the
            // reference editor: the row count comes from the visible height.
            let line_height = (self.base() * self.theme.fonts.line_height).max(1.0);
            let page = (self.layout().content.h / line_height).floor().max(1.0) as usize;
            self.ensure_lines();
            if view::edit::page_move(
                &mut self.doc,
                &self.lines,
                &self.rows,
                page,
                vk == VK_NEXT.0,
                shift,
            ) {
                self.ensure_lines();
                self.caret_on = true;
                self.scroll_to_caret();
            }
        } else if vk == VK_ESCAPE.0 {
            self.intent(view::Intent::Escape);
        }
        None
    }

    fn reset_view(&mut self) {
        self.scroll = 0.0;
        // The sidebar keeps its scroll position: switching documents within the
        // same folder must not yank the file list back to the top.
        self.caret_on = true;
        self.composition = None;
        self.status = None;
        // A document opened from disk starts unfocused: no caret, no keyboard
        // until the user clicks into the text. The focus must drop before the
        // projection below, or the new document would echo its first marker.
        self.focused = false;
        self.git_focused = false;
        self.filter_focused = false;
        self.files_focused = false;
        self.context = None;
        self.tree_cursor = self.doc.path().map(Path::to_path_buf);
        if let Some(find) = self.find.as_mut() {
            // The matches are byte ranges into the old buffer; detaching them
            // keeps highlights and Replace off the new text until it is
            // searched again.
            find.detach();
        }
        // A freshly opened document restarts at revision 0 and may share the
        // old one's selection, so the cache must be dropped: otherwise the
        // projection below could be mistaken for a no-op and keep the previous
        // document's lines on screen.
        text::invalidate(&mut self.render_cache);
        self.lines_rev = u64::MAX;
        self.ensure_lines();
        self.refresh_tree();
    }

    /// Wrap or unwrap the selection with the requested inline markers.
    fn wrap(&mut self, kind: Inline) {
        let kind = match kind {
            Inline::Bold => view::edit::Inline::Bold,
            Inline::Italic => view::edit::Inline::Italic,
            Inline::Link => view::edit::Inline::Link,
        };
        self.intent(view::Intent::Wrap(kind));
    }

    /// Apply a node-level command through the shared intent, re-projecting
    /// when the document changed.
    fn node(&mut self, command: view::NodeCommand) {
        if view::edit::apply(
            &mut self.doc,
            &self.lines,
            &self.rows,
            view::Intent::Node(command),
        )
        .changed
        {
            self.ensure_lines();
            self.scroll_to_caret();
        }
    }

    /// Grow or shrink the base font size and re-lay out the document.
    fn zoom(&mut self, delta: f32) {
        let size = (self.theme.fonts.size + delta).clamp(10.0, 32.0);
        if (size - self.theme.fonts.size).abs() < f32::EPSILON {
            return;
        }
        self.theme.fonts.size = size;
        self.relayout();
        self.scroll_to_caret();
        self.status = Some(format!("字号 {size:.0}"));
    }

    pub fn load(&mut self, path: std::path::PathBuf) {
        match Document::open(path) {
            Ok(doc) => {
                self.doc = doc;
                self.stamp_document_mtime();
                self.reset_view();
            }
            Err(error) => self.status = Some(format!("打开失败：{error}")),
        }
    }

    /// Open a file or folder dropped on the window. A file goes through the
    /// unsaved-changes gate; a folder becomes the sidebar root without
    /// disturbing the document already open.
    pub fn drop_path(&mut self, path: PathBuf, _hwnd: HWND) {
        if path.is_dir() {
            self.open_folder(path);
        } else if path.is_file()
            && self.doc.path() != Some(path.as_path())
            && self.confirm_discard(Pending::Load(path.clone()))
        {
            self.load(path);
        }
    }

    /// Point the sidebar at `folder`, keeping the open document selected when
    /// it lives inside.
    pub fn open_folder(&mut self, folder: PathBuf) {
        self.tree_root = Some(folder.clone());
        self.expanded.clear();
        self.sidebar_scroll = 0.0;
        self.sidebar_open = true;
        self.sidebar_tab = SidebarTab::Files;
        // A filter belongs to the folder it was typed for. Carrying it into
        // another workspace can make the whole new tree look empty.
        self.filter.clear();
        if let Some(path) = self.doc.path() {
            let mut dir = path.parent();
            while let Some(current) = dir {
                if current == folder.as_path() || !current.starts_with(&folder) {
                    break;
                }
                self.expanded.insert(current.to_path_buf());
                dir = current.parent();
            }
        }
        self.rebuild_tree();
        self.refresh_git();
    }

    /// Save a clipboard image beside the document and insert its Markdown
    /// link on its own paragraph.
    fn insert_image(&mut self, image: crate::clipboard_image::Data) {
        let Some(path) = self.doc.path().map(Path::to_path_buf) else {
            self.status = Some("请先保存文档，再粘贴图片".to_owned());
            return;
        };
        let directory = path.parent().unwrap_or(Path::new("")).join("assets");
        if let Err(error) = std::fs::create_dir_all(&directory) {
            self.status = Some(format!("无法创建图片目录：{error}"));
            return;
        }
        let (extension, bytes) = match image {
            crate::clipboard_image::Data::Png(bytes) => ("png", bytes),
            crate::clipboard_image::Data::Bmp(bytes) => ("bmp", bytes),
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis());
        let mut name = format!("image-{stamp}.{extension}");
        let mut file = directory.join(&name);
        let mut suffix = 1;
        while file.exists() {
            name = format!("image-{stamp}-{suffix}.{extension}");
            file = directory.join(&name);
            suffix += 1;
        }
        if let Err(error) = std::fs::write(&file, &bytes) {
            self.status = Some(format!("无法保存图片：{error}"));
            return;
        }

        let link = format!("![image](assets/{name})");
        let range = self.doc.selection().range();
        let text = self.doc.text().to_owned();
        let leading = if range.start == 0 || text[..range.start].ends_with("\n\n") {
            ""
        } else if text[..range.start].ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        let rest = &text[range.end..];
        let trailing = if rest.is_empty() || rest.starts_with('\n') {
            ""
        } else {
            "\n\n"
        };
        let insertion = format!("{leading}{link}{trailing}");
        let caret = range.start + leading.len() + link.len();
        self.doc.apply_transaction(Transaction::new(
            vec![Edit::replace(range, insertion)],
            Selection::caret(caret),
            EditKind::Structural,
        ));
        self.ensure_lines();
        self.scroll_to_caret();
        self.status = Some("已粘贴图片".to_owned());
    }

    /// Edit the open document's name in the tree.
    fn rename_document(&mut self) {
        let Some(path) = self.doc.path().map(Path::to_path_buf) else {
            self.status = Some("请先保存文档，再重命名".to_owned());
            return;
        };
        self.rename_path(path);
    }

    /// Begin an inline rename of a file or folder in the tree.
    pub fn rename_path(&mut self, path: PathBuf) {
        let value = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        // The field takes the keyboard; `commit_rename`/`cancel_rename` give
        // it back to the document.
        if let Some(find) = self.find.as_mut() {
            find.focus = FindField::None;
        }
        self.git_focused = false;
        self.filter_focused = false;
        self.files_focused = false;
        // A renamed row must be on screen, so a filter hiding it is dropped.
        if !self.filter.is_empty() {
            self.filter.clear();
        }
        self.tree_cursor = Some(path.clone());
        self.blur_editor();
        self.rename = Some(Rename::new(path.clone(), value, !path.is_dir()));
        self.reveal_in_tree(&path);
    }

    /// Show the Files tab, expand the folders above `path` and scroll its row
    /// into view, so an inline rename has somewhere to appear.
    fn reveal_in_tree(&mut self, path: &Path) {
        self.sidebar_open = true;
        self.sidebar_tab = SidebarTab::Files;
        if let Some(root) = self.tree_root.clone()
            && path.starts_with(&root)
        {
            let mut dir = path.parent();
            while let Some(current) = dir {
                if current == root.as_path() || !current.starts_with(&root) {
                    break;
                }
                self.expanded.insert(current.to_path_buf());
                dir = current.parent();
            }
        }
        self.rebuild_tree();
        self.scroll_to_rename();
    }

    /// Scroll the Files list so the rename row is inside the viewport.
    fn scroll_to_rename(&mut self) {
        let Some(path) = self.rename.as_ref().map(|rename| rename.path.clone()) else {
            return;
        };
        let Some(pos) = self.visible_pos(&path) else {
            return;
        };
        let row_step = TREE_ROW_H + TREE_ROW_GAP;
        let top = pos as f32 * row_step;
        let viewport = self.tree_viewport();
        let rows = self.tree_visible.len() as f32 * row_step;
        let max = (rows - viewport).max(0.0);
        if top < self.sidebar_scroll {
            self.sidebar_scroll = top;
        } else if top + TREE_ROW_H > self.sidebar_scroll + viewport {
            self.sidebar_scroll = (top + TREE_ROW_H - viewport).clamp(0.0, max);
        }
    }

    /// Apply the inline rename, then follow the entry to its new path.
    fn commit_rename(&mut self) {
        let Some(rename) = self.rename.take() else {
            return;
        };
        self.rename_rect = None;
        self.rename_drag = false;
        // The field is gone, so the document takes the keyboard back.
        self.focus_editor();
        let name = rename.edit.text().trim();
        let original = rename
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.is_empty() || name == original {
            return;
        }
        let target = rename.path.with_file_name(name);
        if target.exists() {
            self.status = Some(format!("同名文件已存在：{}", target.display()));
            return;
        }
        match std::fs::rename(&rename.path, &target) {
            Ok(()) => {
                let mut document_moved = false;
                if let Some(path) = self.doc.path().map(Path::to_path_buf)
                    && let Some(moved) = moved_path(&path, &rename.path, &target)
                {
                    self.doc.relocate(moved);
                    document_moved = true;
                }
                if document_moved {
                    self.stamp_document_mtime();
                }
                // Everything the UI remembers about the old subtree follows
                // the folder, not just the folder's own expanded flag.
                if let Some(root) = self.tree_root.clone()
                    && let Some(moved) = moved_path(&root, &rename.path, &target)
                {
                    self.tree_root = Some(moved);
                }
                let expanded = std::mem::take(&mut self.expanded);
                for path in expanded {
                    self.expanded
                        .insert(moved_path(&path, &rename.path, &target).unwrap_or(path));
                }
                if let Some(cursor) = self.tree_cursor.clone()
                    && let Some(moved) = moved_path(&cursor, &rename.path, &target)
                {
                    self.tree_cursor = Some(moved);
                } else if self.tree_cursor.as_deref() == Some(rename.path.as_path()) {
                    self.tree_cursor = Some(target.clone());
                }
                self.refresh_tree();
                if document_moved {
                    // Relative links in the document resolve against its new
                    // folder, so drop the cached projection and image paths.
                    text::invalidate(&mut self.render_cache);
                    self.lines_rev = u64::MAX;
                    self.ensure_lines();
                }
                self.status = Some("已重命名".to_owned());
            }
            Err(error) => self.status = Some(format!("重命名失败：{error}")),
        }
    }

    /// Abandon the inline rename.
    fn cancel_rename(&mut self) {
        self.rename = None;
        self.rename_rect = None;
        self.rename_drag = false;
        // The field is gone, so the document takes the keyboard back.
        self.focus_editor();
    }

    /// Create a new Markdown file beside `path` and open it.
    pub fn new_file_beside(&mut self, path: &Path, hwnd: HWND) {
        let dir = if path.is_dir() {
            path.to_path_buf()
        } else {
            path.parent()
                .map_or_else(|| path.to_path_buf(), Path::to_path_buf)
        };
        let suggested = dir.join("未命名.md").to_string_lossy().into_owned();
        let Some(target) = platform::save_dialog(hwnd, &suggested) else {
            return;
        };
        let target = if target.extension().is_none() {
            target.with_extension("md")
        } else {
            target
        };
        if target.exists() {
            self.status = Some(format!("同名文件已存在：{}", target.display()));
            return;
        }
        match std::fs::write(&target, b"") {
            Ok(()) => {
                self.refresh_tree();
                self.load(target);
                self.status = Some("已新建文档".to_owned());
                self.focus_editor();
            }
            Err(error) => self.status = Some(format!("创建失败：{error}")),
        }
    }

    /// Create a folder beside `path`.
    pub fn new_folder_beside(&mut self, path: &Path) {
        let dir = if path.is_dir() {
            path.to_path_buf()
        } else {
            path.parent()
                .map_or_else(|| path.to_path_buf(), Path::to_path_buf)
        };
        let mut target = dir.join("新建文件夹");
        let mut suffix = 2;
        while target.exists() {
            target = dir.join(format!("新建文件夹 {suffix}"));
            suffix += 1;
        }
        match std::fs::create_dir(&target) {
            Ok(()) => {
                self.expanded.insert(target.clone());
                self.refresh_tree();
                self.status = Some("已新建文件夹".to_owned());
                self.rename_path(target);
            }
            Err(error) => self.status = Some(format!("创建失败：{error}")),
        }
    }

    /// Delete a file or folder after confirmation.
    pub fn delete_path(&mut self, path: PathBuf, hwnd: HWND) {
        let closes_document = self.doc.path().is_some_and(|doc| doc.starts_with(&path));
        let warning = if closes_document && self.doc.dirty() {
            "\n\n此位置有正在编辑且尚未保存的文档，继续删除将丢失这些更改。"
        } else if closes_document {
            "\n\n删除后，正在从此位置打开的文档将被关闭。"
        } else {
            ""
        };
        let prompt = format!(
            "确定删除 {} 吗？{warning}\n\n此操作无法撤销。",
            path.display()
        );
        if !platform::confirm(hwnd, "删除", &prompt) {
            return;
        }
        let result = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        match result {
            Ok(()) => {
                if closes_document {
                    self.doc = Document::default();
                    self.stamp_document_mtime();
                    self.reset_view();
                    self.status = Some("已删除；当前文档已关闭".to_owned());
                } else {
                    self.status = Some("已删除".to_owned());
                    self.refresh_tree();
                }
            }
            Err(error) => self.status = Some(format!("删除失败：{error}")),
        }
    }

    /// Show a path in File Explorer.
    pub fn reveal_path(&mut self, path: &Path) {
        let _ = std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn();
    }

    pub fn copy_path(&mut self, path: &Path) {
        let text = path.display().to_string();
        platform::clipboard_set(&text);
        self.status = Some("已复制路径".to_owned());
    }

    /// Right-click inside the studio resets a colour token.
    pub fn studio_right_click(&mut self, x: f32, y: f32) -> bool {
        let Some(studio) = self.studio.as_mut() else {
            return false;
        };
        if studio.right_click(x, y, &mut self.theme) {
            self.pal = theme_ui::resolve(&self.theme);
            self.relayout();
            true
        } else {
            false
        }
    }

    /// The file or folder under a point in the tree. Used by the right-click
    /// menu, which offers the same operations for both kinds of entry.
    pub fn entry_at(&self, x: f32, y: f32) -> Option<PathBuf> {
        self.file_hits
            .iter()
            .find(|(rect, _)| rect.contains(x, y))
            .and_then(|(_, index)| self.tree.get(*index))
            .map(|entry| entry.path.clone())
    }

    /// Open the tree's themed right-click menu at a point.
    pub fn right_click(&mut self, x: f32, y: f32) {
        let l = self.layout();
        // A right-click dismisses the sort panel, like any other press.
        self.sort_menu_open = false;
        let on_files = self.sidebar_open
            && self.sidebar_tab == SidebarTab::Files
            && l.sidebar.contains(x, y)
            && y >= l.sidebar.y + 40.0;
        if !on_files {
            self.context = None;
            return;
        }
        // The menu takes the keyboard from every field but restores nothing
        // itself: an outside click closes it and the document stays unfocused.
        self.rename = None;
        self.rename_rect = None;
        self.rename_drag = false;
        self.focused = false;
        self.git_focused = false;
        self.filter_focused = false;
        self.files_focused = false;
        if let Some(find) = self.find.as_mut() {
            find.focus = FindField::None;
        }
        let target = self.entry_at(x, y);
        if target.is_some() {
            self.tree_cursor = target.clone();
        }
        self.context = Some(ContextMenu { at: (x, y), target });
    }

    /// Run one row of the tree's context menu.
    fn run_context(&mut self, action: ContextAction, target: Option<PathBuf>, hwnd: HWND) {
        let anchor = target.clone().or_else(|| self.tree_root.clone());
        match action {
            ContextAction::Open => {
                if let Some(path) = target
                    && path.is_file()
                    && self.doc.path() != Some(path.as_path())
                    && self.confirm_discard(Pending::Load(path.clone()))
                {
                    self.load(path);
                }
            }
            ContextAction::NewDoc => {
                let dir = anchor.as_deref().map(|path| {
                    if path.is_dir() {
                        path.to_path_buf()
                    } else {
                        path.parent()
                            .map_or_else(|| path.to_path_buf(), Path::to_path_buf)
                    }
                });
                match dir {
                    Some(dir) => {
                        if self.confirm_discard(Pending::NewIn(dir.clone())) {
                            self.new_document_in(&dir);
                        }
                    }
                    None => {
                        if self.confirm_discard(Pending::New) {
                            self.new_document(hwnd);
                        }
                    }
                }
            }
            ContextAction::NewFolder => {
                if let Some(anchor) = anchor {
                    self.new_folder_beside(&anchor);
                }
            }
            ContextAction::Rename => {
                if let Some(path) = target {
                    self.rename_path(path);
                }
            }
            ContextAction::Reveal => {
                if let Some(path) = target {
                    self.reveal_path(&path);
                }
            }
            ContextAction::CopyPath => {
                if let Some(path) = target {
                    self.copy_path(&path);
                }
            }
            ContextAction::Delete => {
                if let Some(path) = target {
                    self.delete_path(path, hwnd);
                }
            }
            ContextAction::Refresh => self.refresh_files(),
        }
    }

    /// Create a uniquely named empty Markdown file in `dir`, open it and put
    /// its name in an inline rename so it can be typed over at once.
    fn new_document_in(&mut self, dir: &Path) {
        // Renaming a fresh file in place only makes sense when a folder tree
        // is on screen; for a standalone file the document just opens beside
        // it, matching the old shell's behaviour.
        let show_tree = self.tree_root.as_deref().is_some_and(Path::is_dir);
        let mut target = dir.join("未命名.md");
        let mut suffix = 2;
        while target.exists() {
            target = dir.join(format!("未命名 {suffix}.md"));
            suffix += 1;
        }
        match std::fs::write(&target, b"") {
            Ok(()) => {
                self.load(target.clone());
                self.status = Some("已新建文档".to_owned());
                if show_tree {
                    self.rename_path(target);
                } else {
                    // No inline name field is about to take the keyboard, so
                    // the new document should accept typing straight away.
                    self.focus_editor();
                }
            }
            Err(error) => self.status = Some(format!("创建失败：{error}")),
        }
    }

    /// What to remember for the next launch.
    pub fn session(&self) -> crate::session::Session {
        crate::session::Session {
            file: self.doc.path().map(Path::to_path_buf),
            // Only a browsed folder is remembered; a single file reopens on
            // its own and must not turn into a tree root next launch.
            folder: self.tree_root.clone().filter(|root| root.is_dir()),
            theme: self.theme_request.clone(),
            sidebar_width: Some(self.theme.metrics.sidebar_width),
        }
    }

    fn save_as(&mut self, hwnd: HWND) {
        let Some(path) = platform::save_dialog(hwnd, &self.doc.title()) else {
            return;
        };
        let shown = path.display().to_string();
        match self.doc.save_to(path) {
            Ok(()) => {
                self.stamp_document_mtime();
                self.status = Some("已保存".to_owned());
                self.refresh_tree();
            }
            Err(error) => self.status = Some(format!("保存失败：{shown}：{error}")),
        }
    }

    /// Export the current Markdown as a standalone, themed HTML document.
    fn export_html(&mut self, hwnd: HWND) {
        let suggested = self.doc.path().and_then(Path::file_stem).map_or_else(
            || "未命名.html".to_owned(),
            |stem| format!("{}.html", stem.to_string_lossy()),
        );
        let Some(path) = platform::save_html_dialog(hwnd, &suggested) else {
            return;
        };
        let path = if path.extension().is_none() {
            path.with_extension("html")
        } else {
            path
        };
        if self.doc.path() == Some(path.as_path()) {
            self.status = Some("不能覆盖当前 Markdown 文档".to_owned());
            return;
        }
        let title = self.doc.path().and_then(Path::file_stem).map_or_else(
            || "Rusk".to_owned(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        let html = view::export::html_document(&title, self.doc.text(), &self.theme);
        match std::fs::write(&path, html) {
            Ok(()) => self.status = Some(format!("已导出 HTML：{}", path.display())),
            Err(error) => self.status = Some(format!("导出 HTML 失败：{error}")),
        }
    }

    /// Start an empty document, beside the current file when there is one.
    fn new_document(&mut self, hwnd: HWND) {
        // Prefer the open workspace; otherwise a new file belongs next to the
        // current document. Both cases create a uniquely named file in place
        // instead of making the user choose a path before they can type.
        let directory = self
            .tree_root
            .clone()
            .filter(|root| root.is_dir())
            .or_else(|| {
                self.doc
                    .path()
                    .and_then(Path::parent)
                    .map(Path::to_path_buf)
            });
        if let Some(directory) = directory {
            self.new_document_in(&directory);
            return;
        }
        let anchor = std::env::current_dir().ok();
        if let Some(anchor) = anchor {
            self.new_file_beside(&anchor, hwnd);
        } else {
            self.doc = Document::new();
            self.stamp_document_mtime();
            self.reset_view();
        }
    }

    /// Offer to save pending edits before `pending` runs. `true` means the
    /// document is clean and the caller may proceed; `false` means the card is
    /// now up and the caller must stop.
    fn confirm_discard(&mut self, pending: Pending) -> bool {
        if !self.doc.dirty() {
            return true;
        }
        self.confirm = Some(pending);
        false
    }

    /// The window is asking to close. `true` means it may close right away.
    pub fn request_close(&mut self) -> bool {
        self.confirm_discard(Pending::Close)
    }

    /// Whether the unsaved-changes card is up and owns the keyboard.
    pub fn confirm_open(&self) -> bool {
        self.confirm.is_some()
    }

    /// Answer the unsaved-changes card. Returns `true` when the resolved
    /// action was `Pending::Close` and the window should now be destroyed.
    pub fn resolve_confirm(&mut self, choice: ConfirmChoice, hwnd: HWND) -> bool {
        let Some(pending) = self.confirm.take() else {
            return false;
        };
        self.confirm_hits.clear();
        if choice == ConfirmChoice::Cancel {
            return false;
        }
        if choice == ConfirmChoice::Save {
            self.command(Command::Save, hwnd);
            // A cancelled save dialog or a failed write leaves the edits in
            // place, so the action stays pending rather than losing them.
            if self.doc.dirty() {
                return false;
            }
        }
        match pending {
            Pending::New => self.new_document(hwnd),
            Pending::NewIn(dir) => self.new_document_in(&dir),
            Pending::Open => {
                if let Some(path) = platform::open_dialog(hwnd) {
                    self.load(path);
                }
            }
            Pending::Load(path) => self.load(path),
            Pending::Close => return true,
        }
        false
    }

    pub fn command(&mut self, command: Command, hwnd: HWND) -> bool {
        match command {
            Command::New => {
                if self.confirm_discard(Pending::New) {
                    self.new_document(hwnd);
                }
            }
            Command::Open => {
                if !self.confirm_discard(Pending::Open) {
                    return false;
                }
                if let Some(path) = platform::open_dialog(hwnd) {
                    self.load(path);
                }
            }
            Command::OpenFolder => {
                if let Some(folder) = platform::folder_dialog(hwnd) {
                    self.open_folder(folder);
                }
            }
            Command::Rename => self.rename_document(),
            Command::Save => {
                if self.doc.path().is_none() {
                    self.save_as(hwnd);
                } else if let Err(error) = self.doc.save() {
                    let path = self
                        .doc
                        .path()
                        .map(|path| path.display().to_string())
                        .unwrap_or_default();
                    self.status = Some(format!("保存失败：{path}：{error}"));
                } else {
                    self.stamp_document_mtime();
                    self.status = Some("已保存".to_owned());
                    self.refresh_git();
                }
            }
            Command::SaveAs => self.save_as(hwnd),
            Command::ExportHtml => self.export_html(hwnd),
            Command::Settings => self.open_settings(),
            Command::OpenStudio => self.open_theme_studio(),
            Command::OpenThemeLab => self.open_theme_lab(),
            Command::ToggleInspector => self.inspector.toggle(),
            Command::RefreshFiles => self.refresh_files(),
            Command::SortName => self.set_sort(SortMode::Name),
            Command::SortModified => self.set_sort(SortMode::Modified),
            Command::SortSize => self.set_sort(SortMode::Size),
            Command::Undo => {
                if self.doc.undo() {
                    self.ensure_lines();
                    self.scroll_to_caret();
                }
            }
            Command::Redo => {
                if self.doc.redo() {
                    self.ensure_lines();
                    self.scroll_to_caret();
                }
            }
            Command::SelectAll => {
                // Expand the selection without scrolling: the view keeps its
                // place and only the next frame re-projects the reveal state.
                view::edit::apply(
                    &mut self.doc,
                    &self.lines,
                    &self.rows,
                    view::Intent::SelectAll,
                );
            }
            Command::Copy => {
                let text = self.doc.selection_text();
                if !text.is_empty() {
                    platform::clipboard_set(&text);
                }
            }
            Command::Cut => {
                let text = self.doc.selection_text();
                if !text.is_empty() {
                    platform::clipboard_set(&text);
                    if self.doc.delete_selection(EditKind::Delete) {
                        self.ensure_lines();
                        self.scroll_to_caret();
                    }
                }
            }
            Command::Paste => {
                // Text wins when the clipboard carries both: a copied range
                // often ships a bitmap rendition beside the text, and pasting
                // that rendition would be a surprise.
                let text = platform::clipboard_get();
                if !text.is_empty() {
                    self.edit(&text, EditKind::Paste);
                } else if let Some(image) = crate::clipboard_image::read() {
                    // Images live in an `assets` folder beside the document.
                    // Ask for a path first instead of rejecting the paste, so
                    // pasting into a fresh document works in one step.
                    if self.doc.path().is_none() {
                        self.save_as(hwnd);
                    }
                    if self.doc.path().is_some() {
                        self.insert_image(image);
                    }
                }
            }
            Command::Find => self.open_find(false),
            Command::Replace => self.open_find(true),
            Command::ToggleSidebar => self.sidebar_open = !self.sidebar_open,
            Command::ToggleMode => {
                self.doc.toggle_mode();
                self.relayout();
            }
            Command::ToggleMeasure => {
                self.measure = !self.measure;
                self.clamp_scroll();
                self.scroll_to_caret();
            }
            Command::Bold => self.wrap(Inline::Bold),
            Command::Italic => self.wrap(Inline::Italic),
            Command::Link => self.wrap(Inline::Link),
            Command::Heading(level) => self.node(view::NodeCommand::SetHeading(level)),
            Command::PromoteHeading => self.node(view::NodeCommand::PromoteHeading),
            Command::DemoteHeading => self.node(view::NodeCommand::DemoteHeading),
            Command::Unwrap => self.node(view::NodeCommand::Unwrap),
            Command::ZoomIn => self.zoom(1.0),
            Command::ZoomOut => self.zoom(-1.0),
            Command::ZoomReset => self.zoom(self.default_size - self.theme.fonts.size),
            Command::Shortcuts => {
                platform::message(
                    hwnd,
                    "快捷键",
                    "Ctrl+N / Ctrl+O / Ctrl+S          新建、打开、保存\n\
                     Ctrl+Shift+O / Ctrl+Shift+S       打开文件夹、另存为\n\
                     Ctrl+B / Ctrl+I / Ctrl+K          粗体、斜体、链接\n\
                     Ctrl+Alt+1…6 / Ctrl+Alt+0         设置标题级别、正文\n\
                     Ctrl+Alt+↑ / Ctrl+Alt+↓           升级、降级标题\n\
                     Ctrl+Alt+U                        移除块格式\n\
                     Ctrl+F / Ctrl+H                   查找、替换\n\
                     Ctrl+Shift+F                      筛选文件\n\
                     F3 / Shift+F3                     下一处、上一处匹配\n\
                     Alt+C                             区分大小写\n\
                     Ctrl+Z / Ctrl+Y                   撤销、重做\n\
                     Ctrl+A / C / X / V                全选、复制、剪切、粘贴\n\
                     Ctrl+M / Ctrl+Shift+M             源码与投影切换、阅读宽度\n\
                     Ctrl++ / Ctrl+- / Ctrl+0          放大、缩小、重置缩放\n\
                     Ctrl+,                            设置\n\
                     F2                                重命名\n\
                     Ctrl+Enter / Ctrl+Shift+Enter     新增、删除表格行或列表项\n\
                     Ctrl+Home / Ctrl+End              文档开头、结尾",
                );
            }
            Command::About => {
                platform::message(
                    hwnd,
                    "Rusk",
                    "Rusk — a native, source-first Markdown editor.\n\nRust · Win32 · Direct2D · DirectWrite",
                );
            }
            Command::Quit => return true,
        }
        false
    }
}

/// How long a second press on the same spot still counts as a double click,
/// following the user's system setting.
fn double_click_interval() -> Duration {
    Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }))
}

/// Held Control key, used to ignore the backspace that Ctrl+H generates.
/// Launch `--theme-studio` in a second instance of this executable.
fn spawn_theme_studio(theme_request: &Option<String>) -> bool {
    use std::os::windows::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut command = std::process::Command::new(exe);
    command.arg("--theme-studio");
    if let Some(request) = theme_request {
        command.arg("--theme").arg(request);
    }
    // Never flash a console window beside the editor.
    command.creation_flags(0x0800_0000);
    command.spawn().is_ok()
}

/// The badge tint for a porcelain status letter.
fn git_badge(code: char, pal: Palette) -> theme::Color {
    match code {
        '?' => pal.tree_muted,
        'A' => pal.link,
        'D' => pal.close_hover,
        'R' => pal.code_keyword,
        'U' => pal.quote_bar,
        _ => pal.status_accent,
    }
}

fn settings_section(g: &mut Gfx, pal: Palette, x: f32, y: f32, w: f32, label: &str) -> f32 {
    g.text(label, 10.0, pal.subtle, x, y + 4.0, w, 14.0, true, true);
    y + 24.0
}

fn settings_action(
    g: &mut Gfx,
    pal: Palette,
    rect: Rect,
    label: &str,
    hovered: bool,
    primary: bool,
) {
    let bg = if primary {
        pal.accent
    } else if hovered {
        pal.hover
    } else {
        pal.pressed
    };
    g.round_fill(rect.x, rect.y, rect.w, rect.h, 5.0, bg);
    let color = if primary { pal.window_bg } else { pal.text };
    let width = g.measure(label, 10.5, hovered, false);
    g.text(
        label,
        10.5,
        color,
        rect.x + (rect.w - width) / 2.0,
        rect.y + 7.0,
        width + 2.0,
        17.0,
        hovered,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
fn settings_font_row(
    g: &mut Gfx,
    pal: Palette,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    value: Option<&str>,
    hovered: bool,
) -> f32 {
    let row = Rect::new(x, y, w, 34.0);
    if hovered {
        g.round_fill(row.x, row.y, row.w, row.h, 6.0, pal.hover);
    }
    g.text(
        label,
        11.5,
        pal.text,
        x + 6.0,
        y + 9.0,
        110.0,
        17.0,
        true,
        false,
    );
    g.text(
        value.unwrap_or("（系统默认）"),
        10.5,
        pal.muted,
        x + 124.0,
        y + 10.0,
        (w - 230.0).max(20.0),
        16.0,
        true,
        false,
    );
    let button = Rect::new(x + w - 88.0, y + 6.0, 82.0, 22.0);
    settings_action(g, pal, button, "选择…", hovered, false);
    y + 34.0
}

#[allow(clippy::too_many_arguments)]
fn settings_stepper(
    g: &mut Gfx,
    pal: Palette,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    value: &str,
    hovered: bool,
) -> f32 {
    g.text(
        label,
        11.5,
        pal.text,
        x + 6.0,
        y + 9.0,
        (w - 130.0).max(20.0),
        17.0,
        false,
        false,
    );
    let minus = Rect::new(x + w - 98.0, y + 5.0, 26.0, 24.0);
    let plus = Rect::new(x + w - 30.0, y + 5.0, 26.0, 24.0);
    for (rect, glyph) in [(minus, "−"), (plus, "+")] {
        g.round_fill(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            4.0,
            if hovered { pal.hover } else { pal.pressed },
        );
        g.text(
            glyph,
            13.0,
            pal.muted,
            rect.x + 9.0,
            rect.y + 2.0,
            14.0,
            18.0,
            true,
            false,
        );
    }
    let width = g.measure(value, 10.5, true, false);
    g.text(
        value,
        10.5,
        pal.muted,
        x + w - 66.0 + (30.0 - width) / 2.0,
        y + 10.0,
        width + 4.0,
        16.0,
        true,
        false,
    );
    y + 34.0
}

fn settings_info(
    g: &mut Gfx,
    pal: Palette,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    value: &str,
) -> f32 {
    g.text(
        label,
        9.5,
        pal.muted,
        x + 6.0,
        y + 3.0,
        w,
        14.0,
        true,
        false,
    );
    g.text(
        value,
        10.5,
        pal.text,
        x + 6.0,
        y + 18.0,
        w - 12.0,
        16.0,
        true,
        false,
    );
    y + 42.0
}

/// The wrap budget for a text column of `width` DIPs at the given body size.
///
/// `table_width` is how much room a table card may use: the editor's full
/// width instead of the narrower reading measure, because the card already
/// runs into the side margin.
pub(crate) fn wrap_cols_for(width: f32, table_width: f32, base: f32, cells: Cells) -> text::Wrap {
    text::Wrap {
        cols: view::geometry::cell_columns(width, base, cells.narrow),
        wide: cells.wide / cells.narrow,
        table_cols: view::geometry::cell_columns(table_width, base, cells.narrow),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App::new(Document::default(), theme::LoadedTheme::builtin().theme)
    }

    fn temp_dir(label: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rusk-native-{label}-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create test directory");
        dir
    }

    #[test]
    fn new_documents_are_created_in_place_and_get_a_unique_name() {
        let dir = temp_dir("new-doc");
        std::fs::write(dir.join("未命名.md"), "already here").expect("seed file");
        let mut app = app();
        app.sidebar_open = true;
        app.tree_root = Some(dir.clone());
        app.refresh_tree();

        app.new_document_in(&dir);

        let target = dir.join("未命名 2.md");
        assert_eq!(app.doc.path(), Some(target.as_path()));
        assert_eq!(app.doc.text(), "");
        let rename = app.rename.as_ref().expect("inline rename");
        assert_eq!(rename.edit.text(), "未命名 2.md");
        assert_eq!(rename.edit.selection(), 0.."未命名 2".chars().count());
        assert!(app.sidebar_open);
        assert_eq!(app.sidebar_tab, SidebarTab::Files);

        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn new_document_next_to_a_standalone_file_does_not_force_a_rename() {
        let dir = temp_dir("standalone-new");
        let original = dir.join("note.md");
        std::fs::write(&original, "# note").expect("seed document");
        let doc = Document::open(&original).expect("open document");
        let mut app = App::new(doc, theme::LoadedTheme::builtin().theme);

        app.new_document(HWND(std::ptr::null_mut()));

        assert_eq!(app.doc.path(), Some(dir.join("未命名.md").as_path()));
        assert!(app.rename.is_none());
        assert!(app.editor_focused());

        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn context_new_document_respects_unsaved_changes() {
        let dir = temp_dir("dirty-new");
        let original = dir.join("note.md");
        std::fs::write(&original, "# note").expect("seed document");
        let doc = Document::open(&original).expect("open document");
        let mut app = App::new(doc, theme::LoadedTheme::builtin().theme);
        app.focus_editor();
        app.edit("!", EditKind::Insert);
        let hwnd = HWND(std::ptr::null_mut());

        app.run_context(ContextAction::NewDoc, Some(dir.clone()), hwnd);
        assert!(matches!(app.confirm, Some(Pending::NewIn(_))));
        assert_eq!(app.doc.path(), Some(original.as_path()));
        app.resolve_confirm(ConfirmChoice::Cancel, hwnd);
        assert!(app.confirm.is_none());
        assert_eq!(app.doc.path(), Some(original.as_path()));

        app.run_context(ContextAction::NewDoc, Some(dir.clone()), hwnd);
        app.resolve_confirm(ConfirmChoice::Discard, hwnd);
        assert!(app.confirm.is_none());
        assert_eq!(app.doc.path(), Some(dir.join("未命名.md").as_path()));
        assert!(dir.join("未命名.md").is_file());

        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn renaming_a_folder_follows_the_open_document_and_tree_state() {
        let dir = temp_dir("folder-rename");
        let old_folder = dir.join("old");
        std::fs::create_dir_all(&old_folder).expect("old folder");
        let old_file = old_folder.join("note.md");
        std::fs::write(&old_file, "# note").expect("seed document");
        let doc = Document::open(&old_file).expect("open document");
        let mut app = App::new(doc, theme::LoadedTheme::builtin().theme);
        app.open_folder(dir.clone());

        app.rename_path(old_folder.clone());
        app.rename
            .as_mut()
            .expect("rename field")
            .edit
            .set_text("new");
        app.commit_rename();

        let new_file = dir.join("new").join("note.md");
        assert_eq!(app.doc.path(), Some(new_file.as_path()));
        assert!(new_file.is_file());
        assert!(!old_folder.exists());
        assert_eq!(app.tree_root, Some(dir.clone()));
        assert!(app.expanded.contains(&dir.join("new")));

        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn creating_a_folder_starts_its_inline_rename() {
        let dir = temp_dir("new-folder");
        let mut app = app();
        app.open_folder(dir.clone());

        app.new_folder_beside(&dir);

        let created = dir.join("新建文件夹");
        assert!(created.is_dir());
        let rename = app.rename.as_ref().expect("inline rename");
        assert_eq!(rename.path, created);
        assert_eq!(rename.edit.text(), "新建文件夹");
        assert!(app.sidebar_open);
        assert_eq!(app.sidebar_tab, SidebarTab::Files);

        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn dropping_a_folder_opens_it_as_the_workspace() {
        let dir = temp_dir("drop-folder");
        let mut app = app();

        app.drop_path(dir.clone(), HWND(std::ptr::null_mut()));

        assert_eq!(app.tree_root, Some(dir.clone()));
        assert!(app.sidebar_open);
        assert_eq!(app.sidebar_tab, SidebarTab::Files);
        assert!(app.rename.is_none());

        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn moved_path_only_follows_whole_path_components() {
        assert_eq!(
            moved_path(
                Path::new("root/a/note.md"),
                Path::new("root/a"),
                Path::new("root/z")
            ),
            Some(PathBuf::from("root/z/note.md"))
        );
        assert_eq!(
            moved_path(
                Path::new("root/a-old/note.md"),
                Path::new("root/a"),
                Path::new("root/z")
            ),
            None
        );
    }

    #[test]
    fn find_fields_replace_the_seeded_selection_and_support_tab_and_replace() {
        let mut app = App::new(
            Document::from_text("alpha x alpha"),
            theme::LoadedTheme::builtin().theme,
        );
        app.doc.set_selection(Selection::new(0, 5));
        app.open_find(false);
        let find = app.find.as_ref().expect("find bar");
        assert_eq!(find.query.text(), "alpha");
        assert_eq!(find.query.selection(), 0..5);
        assert_eq!(find.matches.len(), 2);

        app.on_char('x');
        let find = app.find.as_ref().expect("find bar");
        assert_eq!(find.query.text(), "x", "typing replaces the seeded word");
        assert_eq!(find.matches.len(), 1);

        app.on_char('\t');
        assert_eq!(
            app.find.as_ref().expect("find bar").focus,
            FindField::Replace
        );
        app.on_char('y');
        let hwnd = HWND(std::ptr::null_mut());
        app.key(VK_RETURN.0, false, false, false, hwnd);
        assert_eq!(app.doc.text(), "alpha y alpha");
        assert_eq!(app.find.as_ref().expect("find bar").query.text(), "x");

        app.key(VK_BACK.0, false, false, false, hwnd);
        assert_eq!(app.find.as_ref().expect("find bar").replace.text(), "");
        app.key(VK_ESCAPE.0, false, false, false, hwnd);
        assert!(app.find.is_none());
    }

    #[test]
    fn find_enter_and_shift_enter_follow_the_documented_actions() {
        let mut app = App::new(
            Document::from_text("x x x"),
            theme::LoadedTheme::builtin().theme,
        );
        app.open_find(false);
        app.on_char('x');
        assert_eq!(app.find.as_ref().expect("find bar").current, 0);
        let hwnd = HWND(std::ptr::null_mut());

        app.key(VK_RETURN.0, false, false, false, hwnd);
        // Windows also delivers the Enter as WM_CHAR; it must not step twice.
        app.on_char('\r');
        assert_eq!(app.find.as_ref().expect("find bar").current, 1);

        app.on_char('\t');
        app.on_char('y');
        app.key(VK_RETURN.0, false, false, false, hwnd);
        app.on_char('\r');
        assert_eq!(app.doc.text(), "x y x");

        app.key(VK_RETURN.0, false, true, false, hwnd);
        app.on_char('\r');
        assert_eq!(app.doc.text(), "x y x", "Shift+Enter only moves");
        assert_eq!(app.find.as_ref().expect("find bar").current, 0);
    }

    #[test]
    fn typed_spaces_reach_the_display_immediately() {
        // The projection re-adds the blanks pulldown drops at the end of a
        // line, a tight list item's included, so a space typed at the end
        // shows before any following character arrives.
        let mut app = app();
        app.focus_editor();
        app.edit("abc", EditKind::Insert);
        app.edit(" ", EditKind::Insert);
        assert_eq!(app.lines[0].text, "abc ", "trailing space");

        let mut app = App::new(
            Document::from_text("- abc"),
            theme::LoadedTheme::builtin().theme,
        );
        app.focus_editor();
        app.doc.set_selection(Selection::caret(5));
        app.ensure_lines();
        app.edit(" ", EditKind::Insert);
        assert_eq!(app.lines[0].text, "• abc ", "trailing space in a list");
    }

    #[test]
    fn rename_selection_edits_like_a_text_field() {
        let mut app = app();
        app.rename = Some(Rename::new(
            PathBuf::from("notes.md"),
            "notes.md".to_owned(),
            true,
        ));
        let hwnd = HWND(std::ptr::null_mut());

        // A fresh file field has the stem selected, extension untouched.
        assert_eq!(app.rename.as_ref().unwrap().edit.selection(), 0..5);

        // Typing replaces the selection instead of appending to it.
        app.on_char('d');
        assert_eq!(app.rename.as_ref().unwrap().edit.text(), "d.md");
        assert_eq!(app.rename.as_ref().unwrap().edit.caret(), 1);

        app.on_char('i');
        assert_eq!(app.rename.as_ref().unwrap().edit.text(), "di.md");

        // Ctrl+A selects the whole name, and Backspace removes it.
        app.key(VK_A.0, true, false, false, hwnd);
        assert_eq!(app.rename.as_ref().unwrap().edit.selection(), 0..5);
        app.key(VK_BACK.0, false, false, false, hwnd);
        assert_eq!(app.rename.as_ref().unwrap().edit.text(), "");

        app.on_char('a');
        app.on_char('b');
        // Shift+Left grows a selection; a plain Left collapses it.
        app.key(VK_LEFT.0, false, true, false, hwnd);
        assert_eq!(app.rename.as_ref().unwrap().edit.selection(), 1..2);
        app.key(VK_LEFT.0, false, false, false, hwnd);
        assert_eq!(app.rename.as_ref().unwrap().edit.selection(), 1..1);

        // Escape drops the field without touching the name.
        app.key(VK_ESCAPE.0, false, false, false, hwnd);
        assert!(app.rename.is_none());
    }

    #[test]
    fn a_downloaded_remote_html_image_replaces_its_tag() {
        // Stand in for a finished download so the test stays off the network.
        let dir = std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../target/remote-image-test"
        ));
        // Safety: no other test reads or writes this variable.
        unsafe { std::env::set_var("RUSK_REMOTE_CACHE", &dir) };
        // The shell initializes COM at startup; the WIC decoder needs it here.
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
            );
        }
        let url = "https://rusk.invalid/cover.png";
        let file = crate::images::cached_file(url);
        std::fs::create_dir_all(file.parent().expect("cache dir")).expect("cache dir");
        let png = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../samples/assets/cover.png"
        ))
        .expect("cover.png");
        std::fs::write(&file, png).expect("seed download");

        let source = format!("<img src='{url}' />");
        let mut app = App::new(
            Document::from_text(&source),
            theme::LoadedTheme::builtin().theme,
        );
        app.focus_editor();
        app.doc.set_selection(Selection::caret(source.len()));
        app.ensure_lines();
        let preview = app.lines[0].image.as_ref().expect("picture");
        assert_eq!(
            preview.path,
            std::path::PathBuf::from(format!("rusk-remote:{url}"))
        );

        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn composition_is_previewed_until_committed() {
        let mut app = app();
        // The document only takes text once it holds the keyboard.
        app.focus_editor();
        app.set_composition(Some("ni hao".to_owned()), 3);
        assert!(app.composition_active());
        assert!(app.doc.text().is_empty());

        app.commit_composition("你好");
        assert!(!app.composition_active());
        assert_eq!(app.doc.text(), "你好");
        assert!(app.doc.dirty());
    }

    #[test]
    fn an_empty_composition_leaves_the_document_alone() {
        let mut app = app();
        app.set_composition(Some(String::new()), 0);
        assert!(!app.composition_active());
        app.commit_composition("");
        assert!(!app.doc.dirty());
    }

    #[test]
    fn markdown_extensions_are_recognised() {
        assert!(is_markdown("notes.md"));
        assert!(is_markdown("README.MARKDOWN"));
        assert!(is_markdown("todo.txt"));
        assert!(!is_markdown("image.png"));
        assert!(!is_markdown("no-extension"));
    }

    #[test]
    fn bold_command_wraps_and_unwraps_the_selection() {
        let mut app = app();
        app.doc.insert_text("abc", EditKind::Insert);
        app.doc.set_selection(Selection::new(0, 3));
        app.wrap(Inline::Bold);
        assert_eq!(app.doc.text(), "**abc**");
        assert_eq!(app.doc.selection(), Selection::new(2, 5));
        app.wrap(Inline::Bold);
        assert_eq!(app.doc.text(), "abc");
    }

    #[test]
    fn link_command_wraps_the_selection_in_brackets() {
        let mut app = app();
        app.doc.insert_text("docs", EditKind::Insert);
        app.doc.set_selection(Selection::new(0, 4));
        app.wrap(Inline::Link);
        assert_eq!(app.doc.text(), "[docs]()");
    }

    #[test]
    fn a_fence_line_stays_literal_until_enter_completes_it() {
        let mut app = app();
        app.edit("```", EditKind::Insert);
        assert_eq!(app.doc.text(), "```");
        assert_eq!(app.doc.typing_line(), Some(0));

        app.intent(view::Intent::Newline);
        assert_eq!(app.doc.text(), "```\n\n```");
        assert_eq!(app.doc.selection().head, 4);
        assert_eq!(app.doc.typing_line(), None);
    }

    #[test]
    fn typing_into_a_two_line_empty_fence_adds_a_content_line() {
        let mut app = App::new(
            Document::from_text("```rust\n```\n"),
            theme::LoadedTheme::builtin().theme,
        );
        app.doc.set_selection(Selection::caret(8));
        app.edit("hello", EditKind::Insert);
        assert_eq!(app.doc.text(), "```rust\nhello\n```\n");
        assert_eq!(app.doc.selection().head, 13);
    }

    #[test]
    fn leaving_an_unclosed_fence_commits_a_closer() {
        let mut app = App::new(
            Document::from_text("```\n```rust\nfn x() {}\n```\n"),
            theme::LoadedTheme::builtin().theme,
        );
        app.doc.set_typing_line(Some(0));
        app.doc.set_selection(Selection::caret(10));

        app.commit_typing();
        assert_eq!(app.doc.typing_line(), None);
        assert_eq!(app.doc.text(), "```\n```\n```rust\nfn x() {}\n```\n");
    }

    #[test]
    fn an_opened_document_stays_quiet_until_focused() {
        // Switching documents while the editor held the keyboard used to echo
        // the new document's first heading even though reset_view blurs: the
        // projection must not reveal markers for an unfocused editor.
        // The temp directory is not writable in this sandbox; the workspace
        // target directory is.
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-fixtures");
        std::fs::create_dir_all(&dir).expect("fixture dir");
        let path = dir.join(format!("rusk-unfocused-{}.md", std::process::id()));
        let other = dir.join(format!("rusk-second-{}.md", std::process::id()));
        std::fs::write(&path, "# Title\n\nbody\n").expect("write fixture");
        std::fs::write(&other, "# Beta\n\nother\n").expect("write fixture");

        let mut app = app();
        app.focus_editor();
        app.ensure_lines();
        app.load(path.clone());
        assert!(!app.focused);
        assert_eq!(app.lines[0].text, "Title");

        app.focus_editor();
        app.ensure_lines();
        assert_eq!(app.lines[0].text, "# Title");

        app.blur_editor();
        app.ensure_lines();
        assert_eq!(app.lines[0].text, "Title");

        // A different document restarts at revision 0 with the same selection;
        // the switch must still re-project.
        app.load(other.clone());
        assert_eq!(app.lines[0].text, "Beta");

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&other);
    }

    #[test]
    fn a_browsed_folder_survives_refocus_without_a_document() {
        // Regaining window focus refreshes the tree; with no document open the
        // browsed folder must stay rather than collapse to the empty hint.
        let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
        let mut app = app();
        app.open_folder(docs);
        assert!(!app.tree.is_empty());
        app.refresh_tree();
        assert!(app.tree_root.is_some());
        assert!(!app.tree.is_empty());
    }

    #[test]
    fn reading_width_centres_a_narrow_column() {
        let theme = theme::LoadedTheme::builtin().theme;
        // `measure: false` is the default reading column, `true` the wide one.
        let narrow = Layout::compute(1200.0, 800.0, 248.0, 0.0, &theme.metrics, false);
        let wide = Layout::compute(1200.0, 800.0, 248.0, 0.0, &theme.metrics, true);
        assert!(narrow.content.w < wide.content.w);
        assert!(narrow.content.w <= view::layout::MEASURE + 0.5);
        // The column is centred: the extra room splits evenly and the
        // scrollbar gutter is the only asymmetry, reserved on the right.
        let left = narrow.content.x - narrow.editor.x;
        let right = narrow.editor.right() - narrow.content.right();
        assert!(((right - left) - theme.metrics.scrollbar_gutter).abs() < 1.0);
    }

    #[test]
    fn the_filter_keeps_only_matching_rows() {
        let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
        let mut app = app();
        app.open_folder(docs);
        assert!(app.tree.len() >= 2);

        app.filter = TextField::new("arch");
        app.sync_filter();
        assert_eq!(app.tree_visible.len(), 1);
        let kept = &app.tree[app.tree_visible[0]];
        assert_eq!(kept.name, "ARCHITECTURE.md");

        app.filter = TextField::new("no-such-document");
        app.sync_filter();
        assert!(app.tree_visible.is_empty());

        // Clearing the filter brings every row back.
        app.filter.clear();
        app.sync_filter();
        assert_eq!(app.tree_visible.len(), app.tree.len());
    }

    #[test]
    fn the_tree_cursor_walks_the_visible_rows() {
        let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
        let mut app = app();
        app.open_folder(docs);
        let visible = app.tree_visible.clone();
        assert!(visible.len() >= 2);

        // Opening a folder parks the cursor on the first row; stepping from
        // there walks down the list.
        app.tree_cursor = None;
        app.move_tree_cursor(1);
        assert_eq!(
            app.tree_cursor.as_deref(),
            Some(app.tree[visible[0]].path.as_path())
        );
        app.move_tree_cursor(1);
        assert_eq!(
            app.tree_cursor.as_deref(),
            Some(app.tree[visible[1]].path.as_path())
        );
        app.move_tree_cursor(-1);
        assert_eq!(
            app.tree_cursor.as_deref(),
            Some(app.tree[visible[0]].path.as_path())
        );
        // The cursor stops at the ends rather than wrapping.
        app.move_tree_cursor(-1);
        assert_eq!(
            app.tree_cursor.as_deref(),
            Some(app.tree[visible[0]].path.as_path())
        );
    }

    #[test]
    fn switching_documents_keeps_the_file_list_scroll() {
        // Opening a document used to reset the Files scroll to the top before
        // the cursor was brought back into view, so the list visibly jumped on
        // every click.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-fixtures")
            .join(format!("scroll-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("fixture dir");
        for index in 0..60 {
            std::fs::write(dir.join(format!("f{index:02}.md")), "# doc\n").expect("write fixture");
        }
        let mut app = app();
        app.open_folder(dir.clone());
        assert!(
            app.sidebar_max_scroll() > 200.0,
            "the fixture must overflow the viewport"
        );
        app.sidebar_scroll = 100.0;

        let target = dir.join("f07.md");
        app.load(target.clone());
        assert_eq!(
            app.sidebar_scroll, 100.0,
            "the file list must not jump when a document opens"
        );
        assert_eq!(app.tree_cursor.as_deref(), Some(target.as_path()));

        for index in 0..60 {
            let _ = std::fs::remove_file(dir.join(format!("f{index:02}.md")));
        }
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn the_sidebar_width_is_bounded_and_remembered() {
        let mut app = app();
        app.set_sidebar_width(10.0);
        assert!((app.theme.metrics.sidebar_width - SIDEBAR_MIN_W).abs() < f32::EPSILON);
        app.set_sidebar_width(9999.0);
        assert!((app.theme.metrics.sidebar_width - SIDEBAR_MAX_W).abs() < f32::EPSILON);
        assert_eq!(app.session().sidebar_width, Some(SIDEBAR_MAX_W));
    }

    #[test]
    fn heading_commands_set_promote_and_clear_the_level() {
        let mut app = app();
        app.doc.insert_text("Title", EditKind::Insert);
        app.doc.set_selection(Selection::caret(2));
        app.node(view::NodeCommand::SetHeading(Some(2)));
        assert_eq!(app.doc.text(), "## Title");
        assert_eq!(app.doc.selection().head, 5, "the caret keeps its text");
        app.node(view::NodeCommand::PromoteHeading);
        assert_eq!(app.doc.text(), "# Title");
        app.node(view::NodeCommand::SetHeading(None));
        assert_eq!(app.doc.text(), "Title");
    }

    #[test]
    fn the_format_menu_exposes_the_node_commands() {
        let rows = menu_rows(Menu::Format);
        assert!(rows.contains(&MenuRow::Command(Command::Heading(Some(1)))));
        assert!(rows.contains(&MenuRow::Command(Command::Heading(None))));
        assert!(rows.contains(&MenuRow::Command(Command::PromoteHeading)));
        assert!(rows.contains(&MenuRow::Command(Command::DemoteHeading)));
        assert!(rows.contains(&MenuRow::Command(Command::Unwrap)));
    }
}
