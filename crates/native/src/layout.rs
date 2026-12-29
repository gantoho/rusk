//! Window chrome geometry: where the title row, sidebar, editor, status bar
//! and overlays sit. Pure arithmetic over DIPs; the shell only reads it.

use view::paint::Rect;

use crate::menu::Menu;

/// The single chrome row: title, menu and window controls share it, like the
/// reference shell's 28 DIP bar.
pub const TITLE_H: f32 = 28.0;
pub(crate) const STATUS_H: f32 = 29.0;
pub(crate) const FIND_H: f32 = 44.0;
pub(crate) const BUTTON_W: f32 = 46.0;
pub const RESIZE_BORDER: f32 = 8.0;

/// The sidebar width the drag handle allows, in DIPs.
pub(crate) const SIDEBAR_MIN_W: f32 = 180.0;
pub(crate) const SIDEBAR_MAX_W: f32 = 480.0;
/// Where the Files card starts below the sidebar top: tabs end at 40, the
/// header rule sits at 80, the filter field occupies 86–110 and the card
/// begins 4 DIP under it.
pub(crate) const FILES_TOP: f32 = 114.0;
/// The Files rows: 28 DIP tall with a 1 DIP gap, the reference tree's rhythm.
pub(crate) const TREE_ROW_H: f32 = 28.0;
pub(crate) const TREE_ROW_GAP: f32 = 1.0;
/// The Outline text indents 12 DIP per level from the card's edge, so a
/// level-1 heading starts flush; rows that fold carry their chevron at the
/// row's right end instead of reserving an empty gutter before the text.
pub(crate) const OUTLINE_STEP: f32 = 12.0;
pub(crate) const OUTLINE_FOLD_W: f32 = 16.0;
/// Right margin the chevron keeps from the card's edge, clear of the
/// list's scrollbar.
pub(crate) const OUTLINE_EDGE: f32 = 12.0;
pub(crate) const OUTLINE_PAD: f32 = 3.0;
pub(crate) const OUTLINE_GAP: f32 = 1.0;

/// Where every piece of chrome sits, in DIPs.
pub struct Layout {
    pub w: f32,
    pub h: f32,
    pub menu: Rect,
    pub sidebar: Rect,
    pub editor: Rect,
    pub status: Rect,
    pub content: Rect,
    pub minimize: Rect,
    pub maximize: Rect,
    pub close: Rect,
    /// The find/replace strip at the top of the editor. Zero-height when hidden.
    pub find: Rect,
    pub menus: [(&'static str, Rect); 5],
    /// The Outline, Files and Git tabs at the top of the sidebar.
    pub tabs: [Rect; 3],
}

impl Layout {
    pub fn compute(
        w: f32,
        h: f32,
        sidebar: f32,
        find_h: f32,
        metrics: &view::theme::Metrics,
        measure: bool,
    ) -> Self {
        let menu = Rect::new(0.0, 0.0, w, TITLE_H);
        let body = Rect::new(0.0, TITLE_H, w, (h - TITLE_H - STATUS_H).max(0.0));
        let status = Rect::new(0.0, h - STATUS_H, w, STATUS_H);
        let sidebar_rect = Rect::new(0.0, body.y, sidebar.min(w), body.h);
        // The sidebar's 1px rule owns its own column, so the editor starts
        // right after it — the same row the reference layout hands to the editor.
        let editor_x = if sidebar > 0.0 {
            sidebar_rect.right() + 1.0
        } else {
            0.0
        };
        let editor = Rect::new(editor_x, body.y, (w - editor_x).max(0.0), body.h);
        let find = Rect::new(editor.x, editor.y, editor.w, find_h.min(editor.h));
        // The reading column is core layout: every shell centres the same
        // measure between the same padding and scrollbar gutter.
        let content = view::layout::column(editor, find_h, metrics, measure);
        let button = |index: f32| Rect::new(w - BUTTON_W * (index + 1.0), 0.0, BUTTON_W, TITLE_H);
        // The menu sits on the chrome row, 74 DIP in with 48 DIP cells and
        // a 2 DIP gap — the reference menu bar's exact rhythm.
        let menus = std::array::from_fn(|i| {
            (
                Menu::ALL[i].label(),
                Rect::new(74.0 + 50.0 * i as f32, 0.0, 48.0, TITLE_H),
            )
        });
        // The tab strip lives inside the sidebar's top/left padding: three
        // equal cells with 4 DIP gaps, files first like the reference shell.
        let inner_x = 10.0;
        let inner_w = (sidebar_rect.w - 20.0).max(0.0);
        let tab_w = ((inner_w - 8.0) / 3.0).max(0.0);
        let tabs = std::array::from_fn(|i| {
            Rect::new(
                inner_x + (tab_w + 4.0) * i as f32,
                sidebar_rect.y + 14.0,
                tab_w,
                26.0,
            )
        });
        Self {
            w,
            h,
            menu,
            sidebar: sidebar_rect,
            editor,
            status,
            content,
            minimize: button(2.0),
            maximize: button(1.0),
            close: button(0.0),
            find,
            menus,
            tabs,
        }
    }
}
