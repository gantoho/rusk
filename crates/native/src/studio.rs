//! The Theme Studio: a read-only sample preview beside every editable token.
//!
//! The main editor keeps its real document; the studio renders
//! `samples/full-markdown.md` with the draft theme so colour and metric work
//! never touches the user's file.

use std::path::PathBuf;

use core::{Document, Selection, ViewMode};
use theme::{Color, Theme};

use crate::app::Rect;
use crate::gfx::Gfx;
use crate::platform;
use crate::text::{self, Line};
use crate::text_input::field_key;
use crate::theme_fields::{ColorField, FIELDS, group_title};
use crate::theme_ui::Palette;
use view::TextField;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL};

const SAMPLE: &str = include_str!("../../../samples/full-markdown.md");
const ROW_H: f32 = 26.0;
const HEADER_H: f32 = 24.0;

struct MetricField {
    label: &'static str,
    min: f32,
    max: f32,
    step: f32,
    suffix: &'static str,
    get: fn(&Theme) -> f32,
    set: fn(&mut Theme, f32),
}

static METRICS: &[MetricField] = &[
    MetricField {
        label: "控件圆角",
        min: 0.0,
        max: 24.0,
        step: 1.0,
        suffix: "px",
        get: |theme| theme.metrics.radius,
        set: |theme, value| theme.metrics.radius = value,
    },
    MetricField {
        label: "卡片圆角",
        min: 0.0,
        max: 32.0,
        step: 1.0,
        suffix: "px",
        get: |theme| theme.metrics.card_radius,
        set: |theme, value| theme.metrics.card_radius = value,
    },
    MetricField {
        label: "侧栏宽度",
        min: 160.0,
        max: 480.0,
        step: 10.0,
        suffix: "px",
        get: |theme| theme.metrics.sidebar_width,
        set: |theme, value| theme.metrics.sidebar_width = value,
    },
    MetricField {
        label: "正文左右边距",
        min: 0.0,
        max: 120.0,
        step: 2.0,
        suffix: "px",
        get: |theme| theme.metrics.content_padding_x,
        set: |theme, value| theme.metrics.content_padding_x = value,
    },
    MetricField {
        label: "正文顶部边距",
        min: 0.0,
        max: 120.0,
        step: 2.0,
        suffix: "px",
        get: |theme| theme.metrics.content_padding_top,
        set: |theme, value| theme.metrics.content_padding_top = value,
    },
    MetricField {
        label: "正文底部边距",
        min: 0.0,
        max: 120.0,
        step: 2.0,
        suffix: "px",
        get: |theme| theme.metrics.content_padding_bottom,
        set: |theme, value| theme.metrics.content_padding_bottom = value,
    },
    MetricField {
        label: "滚动条宽度",
        min: 2.0,
        max: 16.0,
        step: 1.0,
        suffix: "px",
        get: |theme| theme.metrics.scrollbar_width,
        set: |theme, value| theme.metrics.scrollbar_width = value,
    },
    MetricField {
        label: "字号",
        min: 8.0,
        max: 48.0,
        step: 1.0,
        suffix: "px",
        get: |theme| theme.fonts.size,
        set: |theme, value| theme.fonts.size = value,
    },
    MetricField {
        label: "行高",
        min: 1.0,
        max: 3.0,
        step: 0.1,
        suffix: "×",
        get: |theme| theme.fonts.line_height,
        set: |theme, value| theme.fonts.line_height = value,
    },
];

/// The current token filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    /// A region of the interface, such as the sidebar.
    Group(&'static str),
    /// One Markdown node sample in the document map.
    Node(usize),
}

/// Which inspector the left panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelTab {
    Style,
    Tokens,
}

/// A component the style inspector can describe.
struct ComponentSpec {
    label: &'static str,
    fill: Option<&'static str>,
    text: Option<&'static str>,
    muted: Option<&'static str>,
    border: Option<&'static str>,
    /// Index into [`METRICS`] when the component has its own corner radius.
    radius: Option<usize>,
}

static COMPONENTS: &[ComponentSpec] = &[
    ComponentSpec {
        label: "窗口",
        fill: Some("shell.window_bg"),
        text: Some("shell.text"),
        muted: Some("shell.muted"),
        border: Some("shell.border"),
        radius: None,
    },
    ComponentSpec {
        label: "菜单栏",
        fill: Some("toolbar.background"),
        text: Some("toolbar.text"),
        muted: Some("toolbar.muted"),
        border: Some("toolbar.border"),
        radius: None,
    },
    ComponentSpec {
        label: "侧栏",
        fill: Some("sidebar.background"),
        text: Some("sidebar.text"),
        muted: Some("sidebar.muted"),
        border: Some("sidebar.border"),
        radius: None,
    },
    ComponentSpec {
        label: "标签",
        fill: Some("tabs.background"),
        text: Some("tabs.text"),
        muted: None,
        border: Some("tabs.border"),
        radius: Some(0),
    },
    ComponentSpec {
        label: "文件树",
        fill: Some("tree.background"),
        text: Some("tree.text"),
        muted: Some("tree.muted"),
        border: None,
        radius: None,
    },
    ComponentSpec {
        label: "编辑器",
        fill: Some("editor.background"),
        text: Some("editor.text"),
        muted: Some("shell.muted"),
        border: None,
        radius: None,
    },
    ComponentSpec {
        label: "标题",
        fill: None,
        text: Some("heading.1"),
        muted: None,
        border: None,
        radius: None,
    },
    ComponentSpec {
        label: "输入框",
        fill: Some("input.background"),
        text: Some("input.text"),
        muted: Some("input.placeholder"),
        border: Some("input.border"),
        radius: Some(0),
    },
    ComponentSpec {
        label: "按钮",
        fill: Some("button.background"),
        text: Some("button.text"),
        muted: None,
        border: Some("button.border"),
        radius: Some(0),
    },
    ComponentSpec {
        label: "状态栏",
        fill: Some("status_bar.background"),
        text: Some("status_bar.text"),
        muted: Some("status_bar.muted"),
        border: None,
        radius: None,
    },
    ComponentSpec {
        label: "卡片",
        fill: Some("editor.card_bg"),
        text: None,
        muted: None,
        border: Some("editor.card_border"),
        radius: Some(1),
    },
];

/// A Markdown node the document map can isolate.
struct MarkdownNode {
    label: &'static str,
    keys: &'static [&'static str],
}

static MARKDOWN_NODES: &[MarkdownNode] = &[
    MarkdownNode {
        label: "一级标题",
        keys: &["heading.1"],
    },
    MarkdownNode {
        label: "二级标题",
        keys: &["heading.2"],
    },
    MarkdownNode {
        label: "三级标题",
        keys: &["heading.3"],
    },
    MarkdownNode {
        label: "四级标题",
        keys: &["heading.4"],
    },
    MarkdownNode {
        label: "五级标题",
        keys: &["heading.5"],
    },
    MarkdownNode {
        label: "六级标题",
        keys: &["heading.6"],
    },
    MarkdownNode {
        label: "正文",
        keys: &["editor.text"],
    },
    MarkdownNode {
        label: "粗体",
        keys: &["editor.bold"],
    },
    MarkdownNode {
        label: "强调",
        keys: &["editor.emphasis"],
    },
    MarkdownNode {
        label: "删除线",
        keys: &["editor.strike"],
    },
    MarkdownNode {
        label: "行内代码",
        keys: &["editor.code", "editor.code_bg"],
    },
    MarkdownNode {
        label: "链接",
        keys: &["editor.link"],
    },
    MarkdownNode {
        label: "引用块",
        keys: &["editor.quote_bg", "editor.quote_bar"],
    },
    MarkdownNode {
        label: "列表符号",
        keys: &["editor.bullet"],
    },
    MarkdownNode {
        label: "表格",
        keys: &["editor.table_header_bg", "editor.table_rule"],
    },
    MarkdownNode {
        label: "图片占位",
        keys: &["editor.image"],
    },
    MarkdownNode {
        label: "分隔线",
        keys: &["editor.rule"],
    },
];

pub enum Action {
    None,
    Close,
    Changed,
    Saved(PathBuf),
}

/// The right-hand preview: the sample document, or a map of the UI regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewTab {
    Document,
    Map,
}

pub struct Studio {
    doc: Document,
    lines: Vec<Line>,
    /// Column budget the preview lines were wrapped for.
    wrap: text::Wrap,
    /// Visual rows derived from the display lines.
    rows: text::Rows,
    visuals: Vec<text::Visual>,
    card_fences: Vec<usize>,
    /// The theme the studio opened with, used by Reset.
    base: Theme,
    path: Option<PathBuf>,
    /// The project root, for saving into `.rusk/themes`.
    root: Option<PathBuf>,
    scroll: f32,
    status: Option<String>,
    hover: Option<Rect>,
    search: TextField,
    search_focus: bool,
    /// The draft theme name, applied when the field loses focus or saves.
    name: TextField,
    name_focus: bool,
    tab: PreviewTab,
    /// The left panel inspector, and the component it describes.
    panel_tab: PanelTab,
    component: usize,
    /// What the token list is narrowed to: a UI region or a Markdown node.
    focus: Option<Focus>,
    panel: Rect,
    close: Rect,
    save: Rect,
    save_as: Rect,
    save_project: Rect,
    save_global: Rect,
    reset: Rect,
    name_rect: Rect,
    list: Rect,
    search_rect: Rect,
    filter_rect: Rect,
    preview: Rect,
    tab_document: Rect,
    tab_map: Rect,
    tab_style: Rect,
    tab_tokens: Rect,
    reset_component: Rect,
    fields: Vec<(Rect, usize)>,
    metrics: Vec<(Rect, usize, bool)>,
    /// Font rows: the bool marks the UI family (true) or the editor family.
    fonts: Vec<(Rect, bool)>,
    /// Group headers, for narrowing the list by region.
    groups: Vec<(Rect, &'static str)>,
    /// Chooseable components in the style inspector.
    component_hits: Vec<(Rect, usize)>,
    /// Markdown nodes in the document map.
    node_hits: Vec<(Rect, usize)>,
    /// Scroll offset, area and content height of the document map.
    nodes_scroll: f32,
    nodes_area: Rect,
    nodes_content: f32,
    /// The chip that clears the region filter, when one is active.
    clear_filter: Option<Rect>,
}

impl Studio {
    pub fn new(theme: &Theme, path: Option<PathBuf>, root: Option<PathBuf>) -> Self {
        let mut doc = Document::from_text(SAMPLE);
        doc.set_mode(ViewMode::Projection);
        // Park the caret on a blank separator line so every node is rendered:
        // a caret inside the first heading would reveal its `#` markers.
        let idle = SAMPLE.find("\n\n").map_or(0, |at| at + 1);
        doc.set_selection(Selection::caret(idle));
        let rendered = text::build(&mut doc, theme, &crate::images::SIZING);
        let rows = text::rows(&rendered.lines, text::Wrap::none());
        let lines = rendered.lines;
        let name = if theme.meta.name.trim().is_empty() {
            path.as_deref()
                .and_then(|path| path.file_stem())
                .and_then(|stem| stem.to_str())
                .unwrap_or("theme")
                .to_owned()
        } else {
            theme.meta.name.clone()
        };
        Self {
            doc,
            lines,
            wrap: text::Wrap::none(),
            rows,
            visuals: rendered.visuals,
            card_fences: rendered.card_fences,
            base: theme.clone(),
            path,
            root,
            scroll: 0.0,
            status: None,
            hover: None,
            search: TextField::default(),
            search_focus: false,
            name: TextField::new(name),
            name_focus: false,
            tab: PreviewTab::Document,
            panel_tab: PanelTab::Style,
            component: 0,
            focus: None,
            panel: Rect::default(),
            close: Rect::default(),
            save: Rect::default(),
            save_as: Rect::default(),
            save_project: Rect::default(),
            save_global: Rect::default(),
            reset: Rect::default(),
            name_rect: Rect::default(),
            list: Rect::default(),
            search_rect: Rect::default(),
            filter_rect: Rect::default(),
            preview: Rect::default(),
            tab_document: Rect::default(),
            tab_map: Rect::default(),
            tab_style: Rect::default(),
            tab_tokens: Rect::default(),
            reset_component: Rect::default(),
            fields: Vec::new(),
            metrics: Vec::new(),
            fonts: Vec::new(),
            groups: Vec::new(),
            component_hits: Vec::new(),
            node_hits: Vec::new(),
            nodes_scroll: 0.0,
            nodes_area: Rect::default(),
            nodes_content: 0.0,
            clear_filter: None,
        }
    }

    pub fn relayout(&mut self, theme: &Theme) {
        let rendered = text::build(&mut self.doc, theme, &crate::images::SIZING);
        self.lines = rendered.lines;
        self.visuals = rendered.visuals;
        self.card_fences = rendered.card_fences;
        self.rows = text::rows(&self.lines, self.wrap);
    }

    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }

    pub fn dirty(&self, theme: &Theme) -> bool {
        *theme != self.base
    }

    pub fn draw(&mut self, g: &mut Gfx, w: f32, h: f32, theme: &Theme, pal: &Palette) {
        self.fields.clear();
        self.metrics.clear();
        self.fonts.clear();
        g.fill(0.0, 0.0, w, h, Color::rgba(0.0, 0.0, 0.0, 0.45));

        let pw = 980.0_f32.min((w - 48.0).max(560.0));
        let ph = 700.0_f32.min((h - 48.0).max(420.0));
        let panel = Rect::new((w - pw) / 2.0, (h - ph) / 2.0, pw, ph);
        self.panel = panel;
        g.round_fill(panel.x, panel.y, panel.w, panel.h, 10.0, pal.editor_bg);
        g.line(
            panel.x + 16.0,
            panel.y + 52.0,
            panel.right() - 16.0,
            panel.y + 52.0,
            pal.border,
            1.0,
        );

        let title = if self.dirty(theme) {
            "主题工作台 •"
        } else {
            "主题工作台"
        };
        g.text(
            title,
            14.5,
            pal.text,
            panel.x + 18.0,
            panel.y + 16.0,
            panel.w - 100.0,
            22.0,
            true,
            true,
        );

        let close = Rect::new(panel.right() - 38.0, panel.y + 12.0, 26.0, 26.0);
        self.close = close;
        if self.hover == Some(close) {
            g.round_fill(close.x, close.y, close.w, close.h, 5.0, pal.hover);
        }
        g.text(
            "×",
            16.0,
            pal.muted,
            close.x + 8.0,
            close.y + 3.0,
            14.0,
            18.0,
            true,
            false,
        );

        let list = Rect::new(panel.x + 16.0, panel.y + 62.0, 340.0, panel.h - 124.0);
        let preview = Rect::new(
            list.right() + 16.0,
            panel.y + 62.0,
            panel.right() - list.right() - 32.0,
            panel.h - 124.0,
        );
        self.name_rect = Rect::new(list.x, list.y, list.w, 28.0);
        self.search_rect = Rect::new(list.x, list.y + 34.0, list.w, 28.0);
        self.filter_rect = Rect::new(list.x, list.y + 68.0, list.w, 22.0);
        self.list = Rect::new(list.x, list.y + 126.0, list.w, (list.h - 126.0).max(1.0));
        self.tab_style = Rect::new(list.x, list.y + 96.0, 80.0, 24.0);
        self.tab_tokens = Rect::new(list.x + 84.0, list.y + 96.0, 100.0, 24.0);
        self.tab_document = Rect::new(preview.x, preview.y, 96.0, 28.0);
        self.tab_map = Rect::new(preview.x + 100.0, preview.y, 96.0, 28.0);
        self.preview = Rect::new(
            preview.x,
            preview.y + 34.0,
            preview.w,
            (preview.h - 34.0).max(1.0),
        );

        self.draw_name(g, pal);
        self.draw_search(g, pal);
        self.draw_filter(g, pal);
        self.draw_preview_header(g, pal);
        match self.tab {
            PreviewTab::Document => {
                // A narrow map of the Markdown nodes sits beside the sample.
                let map_w = 200.0_f32.min(self.preview.w * 0.34);
                let doc_area = Rect::new(
                    self.preview.x,
                    self.preview.y,
                    (self.preview.w - map_w - 10.0).max(80.0),
                    self.preview.h,
                );
                let nodes = Rect::new(
                    doc_area.right() + 10.0,
                    self.preview.y,
                    map_w,
                    self.preview.h,
                );
                self.draw_preview(g, pal, theme, doc_area);
                self.draw_nodes(g, pal, theme, nodes);
            }
            PreviewTab::Map => self.draw_map(g, pal),
        }
        self.draw_panel_tabs(g, pal);
        match self.panel_tab {
            PanelTab::Tokens => self.draw_list(g, pal, theme),
            PanelTab::Style => self.draw_style(g, pal, theme),
        }

        let footer = panel.y + panel.h - 50.0;
        let gap = 6.0;
        let mut x = panel.right() - 16.0;
        let save = Rect::new(x - 64.0, footer, 64.0, 30.0);
        x = save.x - gap;
        let save_as = Rect::new(x - 88.0, footer, 88.0, 30.0);
        x = save_as.x - gap;
        let save_global = Rect::new(x - 96.0, footer, 96.0, 30.0);
        x = save_global.x - gap;
        let save_project = Rect::new(x - 96.0, footer, 96.0, 30.0);
        x = save_project.x - gap;
        let reset = Rect::new(x - 64.0, footer, 64.0, 30.0);
        self.save_as = save_as;
        self.save = save;
        self.save_global = save_global;
        self.save_project = save_project;
        self.reset = reset;
        draw_button(g, pal, save, "保存", true, self.hover == Some(save), false);
        draw_button(
            g,
            pal,
            save_as,
            "另存为…",
            false,
            self.hover == Some(save_as),
            false,
        );
        draw_button(
            g,
            pal,
            save_global,
            "保存到全局",
            false,
            self.hover == Some(save_global),
            false,
        );
        draw_button(
            g,
            pal,
            save_project,
            "保存到项目",
            false,
            self.hover == Some(save_project),
            false,
        );
        draw_button(
            g,
            pal,
            reset,
            "重置",
            false,
            self.hover == Some(reset),
            false,
        );

        let warnings = theme::contrast_warnings(theme);
        let detail = if !warnings.is_empty() {
            format!("对比度：{} 项警告", warnings.len())
        } else {
            self.path
                .as_deref()
                .map(|path| path.display().to_string())
                .or_else(|| self.status.clone())
                .unwrap_or_default()
        };
        g.text(
            &detail,
            10.5,
            pal.subtle,
            panel.x + 18.0,
            footer + 8.0,
            (reset.x - panel.x - 34.0).max(40.0),
            16.0,
            true,
            false,
        );
    }

    /// The theme name field above the search box.
    fn draw_name(&mut self, g: &mut Gfx, pal: &Palette) {
        let rect = self.name_rect;
        g.round_fill(rect.x, rect.y, rect.w, rect.h, 6.0, pal.window_bg);
        if self.name_focus {
            g.line(
                rect.x + 6.0,
                rect.bottom() - 1.0,
                rect.right() - 6.0,
                rect.bottom() - 1.0,
                pal.accent,
                1.5,
            );
        }
        let (text, color) = if self.name.is_empty() {
            ("主题名称", pal.subtle)
        } else {
            (self.name.text(), pal.text)
        };
        let selected = self.name.selection();
        if self.name_focus && !selected.is_empty() {
            let x0 = rect.x
                + 8.0
                + g.measure(
                    &self.name.text()[..self.name.byte_at(selected.start)],
                    11.0,
                    true,
                    false,
                );
            let x1 = rect.x
                + 8.0
                + g.measure(
                    &self.name.text()[..self.name.byte_at(selected.end)],
                    11.0,
                    true,
                    false,
                );
            g.fill(
                x0.min(rect.right() - 8.0),
                rect.y + 6.0,
                (x1 - x0).max(1.0),
                rect.h - 12.0,
                pal.selection,
            );
        }
        g.text(
            text,
            11.0,
            color,
            rect.x + 8.0,
            rect.y + 7.0,
            rect.w - 16.0,
            17.0,
            true,
            false,
        );
        if self.name_focus {
            let prefix = &self.name.text()[..self.name.byte_at(self.name.caret())];
            let width = g.measure(prefix, 11.0, true, false);
            g.fill(
                (rect.x + 8.0 + width).min(rect.right() - 8.0),
                rect.y + 6.0,
                1.5,
                rect.h - 12.0,
                pal.caret,
            );
        }
    }

    /// The chip that clears the region filter, or a hint when none is active.
    fn draw_filter(&mut self, g: &mut Gfx, pal: &Palette) {
        let rect = self.filter_rect;
        self.clear_filter = None;
        if let Some(label) = self.focus_label() {
            let label = format!("筛选：{label}");
            let width = g.measure(&label, 10.5, true, false);
            let chip = Rect::new(rect.x, rect.y + 1.0, width + 34.0, rect.h - 2.0);
            g.round_fill(chip.x, chip.y, chip.w, chip.h, 4.0, pal.accent);
            g.text(
                &label,
                10.5,
                pal.window_bg,
                chip.x + 8.0,
                chip.y + 2.0,
                width + 2.0,
                15.0,
                true,
                false,
            );
            g.text(
                "×",
                12.0,
                pal.window_bg,
                chip.right() - 16.0,
                chip.y + 1.0,
                12.0,
                15.0,
                true,
                false,
            );
            self.clear_filter = Some(chip);
        } else {
            g.text(
                "点击分组标题或节点可只看该样式",
                10.0,
                pal.subtle,
                rect.x + 2.0,
                rect.y + 2.0,
                rect.w - 4.0,
                15.0,
                true,
                false,
            );
        }
    }

    /// The Document / Map switch above the preview.
    fn draw_preview_header(&mut self, g: &mut Gfx, pal: &Palette) {
        for (rect, tab, label) in [
            (self.tab_document, PreviewTab::Document, "文档预览"),
            (self.tab_map, PreviewTab::Map, "界面映射"),
        ] {
            let active = self.tab == tab;
            if active {
                g.round_fill(rect.x, rect.y, rect.w, rect.h, 4.0, pal.pressed);
            } else if self.hover == Some(rect) {
                g.round_fill(rect.x, rect.y, rect.w, rect.h, 4.0, pal.hover);
            }
            g.text(
                label,
                10.5,
                if active { pal.text } else { pal.muted },
                rect.x + 10.0,
                rect.y + 6.0,
                rect.w - 16.0,
                16.0,
                true,
                active,
            );
        }
        let name_x = self.tab_map.right() + 12.0;
        g.text(
            self.name.text(),
            10.5,
            pal.muted,
            name_x,
            self.tab_map.y + 6.0,
            (self.preview.right() - name_x).max(20.0),
            16.0,
            true,
            false,
        );
    }

    fn draw_search(&mut self, g: &mut Gfx, pal: &Palette) {
        let rect = self.search_rect;
        g.round_fill(rect.x, rect.y, rect.w, rect.h, 6.0, pal.window_bg);
        if self.search_focus {
            g.line(
                rect.x + 6.0,
                rect.bottom() - 1.0,
                rect.right() - 6.0,
                rect.bottom() - 1.0,
                pal.accent,
                1.5,
            );
        }
        let (text, color) = if self.search.is_empty() {
            ("搜索主题字段…", pal.subtle)
        } else {
            (self.search.text(), pal.text)
        };
        let selected = self.search.selection();
        if self.search_focus && !selected.is_empty() {
            let x0 = rect.x
                + 8.0
                + g.measure(
                    &self.search.text()[..self.search.byte_at(selected.start)],
                    10.5,
                    true,
                    false,
                );
            let x1 = rect.x
                + 8.0
                + g.measure(
                    &self.search.text()[..self.search.byte_at(selected.end)],
                    10.5,
                    true,
                    false,
                );
            g.fill(
                x0.min(rect.right() - 8.0),
                rect.y + 6.0,
                (x1 - x0).max(1.0),
                rect.h - 12.0,
                pal.selection,
            );
        }
        g.text(
            text,
            10.5,
            color,
            rect.x + 8.0,
            rect.y + 7.0,
            rect.w - 16.0,
            16.0,
            true,
            false,
        );
        if self.search_focus {
            let prefix = &self.search.text()[..self.search.byte_at(self.search.caret())];
            let width = g.measure(prefix, 10.5, true, false);
            g.fill(
                (rect.x + 8.0 + width).min(rect.right() - 8.0),
                rect.y + 6.0,
                1.5,
                rect.h - 12.0,
                pal.caret,
            );
        }
    }

    fn draw_preview(&mut self, g: &mut Gfx, pal: &Palette, theme: &Theme, area: Rect) {
        g.round_fill(area.x, area.y, area.w, area.h, 6.0, pal.window_bg);
        g.push_clip(area.x, area.y, area.w, area.h);
        let pad = theme.metrics.content_padding_x.min(area.w * 0.1);
        let x = area.x + pad;
        let width = (area.w - pad * 2.0).max(20.0);
        let wrap = crate::app::wrap_cols_for(width, width, theme.fonts.size, g.cells());
        if wrap != self.wrap {
            self.wrap = wrap;
            let rendered = text::build(&mut self.doc, theme, &crate::images::SIZING);
            self.lines = rendered.lines;
            self.visuals = rendered.visuals;
            self.card_fences = rendered.card_fences;
            self.rows = text::rows(&self.lines, wrap);
        }
        let lh = (theme.fonts.size * theme.fonts.line_height).round();
        // The preview is a read-only page: no caret, selection, focus or find
        // hits. Its shapes come from the same display list as the real editor,
        // so a theme looks identical in the studio and the document.
        let frame = view::paint::editor(view::paint::Editor {
            lines: &self.lines,
            rows: &self.rows,
            visuals: &self.visuals,
            card_fences: &self.card_fences,
            palette: pal,
            content: view::paint::Rect::new(x, area.y, width, area.h),
            editor: view::paint::Rect::new(area.x, area.y, area.w, area.h),
            top: area.y + 12.0,
            base: theme.fonts.size,
            line_height: lh,
            card_radius: theme.metrics.card_radius,
            mode: ViewMode::Projection,
            selection: Selection::caret(usize::MAX),
            focus: false,
            pointer: (-1.0, -1.0),
            matches: &[],
            current_match: usize::MAX,
            measure: g,
        });
        crate::paint::replay(g, &frame);
        g.pop_clip();
    }

    /// A scrollable, clickable list of fully rendered Markdown samples beside
    /// the document preview.
    fn draw_nodes(&mut self, g: &mut Gfx, pal: &Palette, theme: &Theme, area: Rect) {
        self.node_hits.clear();
        self.nodes_area = area;
        g.round_fill(area.x, area.y, area.w, area.h, 6.0, pal.sidebar_bg);
        g.text(
            "Markdown 节点",
            10.0,
            pal.text,
            area.x + 10.0,
            area.y + 10.0,
            area.w - 20.0,
            15.0,
            true,
            true,
        );
        g.text(
            "点击只看该样式",
            9.0,
            pal.subtle,
            area.x + 10.0,
            area.y + 28.0,
            area.w - 20.0,
            14.0,
            true,
            false,
        );

        let rows_top = area.y + 48.0;
        let rows_h = (area.h - 48.0).max(1.0);
        let pad = 6.0;
        let label_h = 13.0;
        let gap = 3.0;
        let keys_h = 12.0;
        let mut content = 12.0;
        for index in 0..MARKDOWN_NODES.len() {
            content += pad * 2.0 + label_h + gap + node_sample_height(index);
            if self.focus == Some(Focus::Node(index)) {
                content += keys_h;
            }
        }
        self.nodes_scroll = self.nodes_scroll.clamp(0.0, (content - rows_h).max(0.0));
        self.nodes_content = content;

        g.push_clip(area.x, rows_top, area.w, rows_h);
        let mut y = rows_top + 6.0 - self.nodes_scroll;
        for (index, node) in MARKDOWN_NODES.iter().enumerate() {
            let active = self.focus == Some(Focus::Node(index));
            let row_h = pad * 2.0
                + label_h
                + gap
                + node_sample_height(index)
                + if active { keys_h } else { 0.0 };
            let row = Rect::new(area.x + 6.0, y, area.w - 12.0, row_h);
            let visible = row.bottom() > rows_top && row.y < rows_top + rows_h;
            if visible {
                if active {
                    g.round_fill(row.x, row.y, row.w, row.h, 8.0, pal.hover);
                } else if self.hover == Some(row) {
                    g.round_fill(row.x, row.y, row.w, row.h, 8.0, pal.pressed);
                }
                if active {
                    g.line(
                        row.x + 0.5,
                        row.y + 2.0,
                        row.x + 0.5,
                        row.bottom() - 2.0,
                        pal.accent,
                        1.5,
                    );
                }
                g.text(
                    node.label,
                    9.0,
                    pal.muted,
                    row.x + 8.0,
                    row.y + pad,
                    row.w - 16.0,
                    label_h,
                    true,
                    false,
                );
                let sample_h = node_sample_height(index);
                draw_node_sample(
                    g,
                    theme,
                    index,
                    Rect::new(
                        row.x + 8.0,
                        row.y + pad + label_h + gap,
                        row.w - 16.0,
                        sample_h,
                    ),
                );
                if active {
                    g.text(
                        &node.keys.join(" · "),
                        8.0,
                        pal.subtle,
                        row.x + 8.0,
                        row.bottom() - keys_h - 2.0,
                        row.w - 16.0,
                        keys_h,
                        true,
                        false,
                    );
                }
                self.node_hits.push((row, index));
            }
            y += row_h + 2.0;
        }
        g.pop_clip();
    }

    /// The Style / Color tokens switch above the left panel content.
    fn draw_panel_tabs(&mut self, g: &mut Gfx, pal: &Palette) {
        for (rect, tab, label) in [
            (self.tab_style, PanelTab::Style, "样式"),
            (self.tab_tokens, PanelTab::Tokens, "颜色令牌"),
        ] {
            let active = self.panel_tab == tab;
            if active {
                g.round_fill(rect.x, rect.y, rect.w, rect.h, 4.0, pal.pressed);
            } else if self.hover == Some(rect) {
                g.round_fill(rect.x, rect.y, rect.w, rect.h, 4.0, pal.hover);
            }
            g.text(
                label,
                10.0,
                if active { pal.text } else { pal.muted },
                rect.x + 8.0,
                rect.y + 5.0,
                rect.w - 12.0,
                15.0,
                true,
                active,
            );
        }
    }

    /// The Figma-style component inspector.
    fn draw_style(&mut self, g: &mut Gfx, pal: &Palette, theme: &Theme) {
        let area = self.list;
        self.component_hits.clear();
        self.fields.clear();
        self.metrics.clear();
        self.fonts.clear();
        self.groups.clear();
        g.push_clip(area.x, area.y, area.w, area.h);
        let mut y = area.y;
        g.text(
            "组件样式",
            10.0,
            pal.subtle,
            area.x + 4.0,
            y + 2.0,
            area.w - 8.0,
            15.0,
            true,
            true,
        );
        y += 20.0;
        let chip_w = (area.w - 4.0) / 2.0;
        for (index, spec) in COMPONENTS.iter().enumerate() {
            let col = index % 2;
            let row = index / 2;
            let rect = Rect::new(
                area.x + col as f32 * (chip_w + 4.0),
                y + row as f32 * 28.0,
                chip_w,
                24.0,
            );
            let active = self.component == index;
            let fill = if active {
                pal.accent
            } else if self.hover == Some(rect) {
                pal.hover
            } else {
                pal.pressed
            };
            g.round_fill(rect.x, rect.y, rect.w, rect.h, 4.0, fill);
            g.text(
                spec.label,
                10.0,
                if active { pal.window_bg } else { pal.text },
                rect.x + 8.0,
                rect.y + 5.0,
                rect.w - 12.0,
                15.0,
                true,
                active,
            );
            self.component_hits.push((rect, index));
        }
        y += COMPONENTS.len().div_ceil(2) as f32 * 28.0 + 8.0;
        let spec = &COMPONENTS[self.component];
        g.text(
            spec.label,
            11.0,
            pal.text,
            area.x + 4.0,
            y,
            area.w - 8.0,
            16.0,
            true,
            true,
        );
        y += 24.0;
        for (label, key) in [
            ("填充", spec.fill),
            ("文字", spec.text),
            ("次要", spec.muted),
            ("边框", spec.border),
        ] {
            let Some(key) = key else {
                continue;
            };
            let color = field_color(theme, key);
            g.round_fill(area.x + 4.0, y + 2.0, 16.0, 16.0, 3.0, color);
            g.text(
                label,
                9.5,
                pal.muted,
                area.x + 26.0,
                y + 3.0,
                50.0,
                14.0,
                true,
                false,
            );
            g.text(
                key,
                9.0,
                pal.subtle,
                area.x + 76.0,
                y + 3.0,
                (area.w - 144.0).max(20.0),
                14.0,
                false,
                false,
            );
            g.text(
                &color_hex(color),
                9.0,
                pal.text,
                area.right() - 66.0,
                y + 3.0,
                62.0,
                14.0,
                false,
                false,
            );
            y += 22.0;
        }
        if let Some(index) = spec.radius {
            let field = &METRICS[index];
            g.text(
                &format!("{}  {:.0}{}", field.label, (field.get)(theme), field.suffix),
                9.5,
                pal.muted,
                area.x + 4.0,
                y + 4.0,
                area.w - 8.0,
                14.0,
                true,
                false,
            );
            y += 22.0;
        }
        self.reset_component = Rect::new(area.x, y + 6.0, 110.0, 26.0);
        draw_button(
            g,
            pal,
            self.reset_component,
            "重置该组件",
            false,
            self.hover == Some(self.reset_component),
            false,
        );
        g.pop_clip();
    }

    /// A mock window painted with the theme's chrome, editor and control
    /// colours, so the non-document tokens have a live preview too.
    fn draw_map(&mut self, g: &mut Gfx, pal: &Palette) {
        let area = self.preview;
        g.round_fill(area.x, area.y, area.w, area.h, 6.0, pal.window_bg);
        g.push_clip(area.x, area.y, area.w, area.h);
        let inset = 12.0;
        let frame = Rect::new(
            area.x + inset,
            area.y + inset,
            area.w - inset * 2.0,
            area.h - inset * 2.0,
        );
        g.round_fill(frame.x, frame.y, frame.w, frame.h, 8.0, pal.editor_bg);

        let title_h = 30.0;
        g.round_fill(frame.x, frame.y, frame.w, title_h, 8.0, pal.titlebar_bg);
        g.fill(
            frame.x,
            frame.y + title_h - 8.0,
            frame.w,
            8.0,
            pal.titlebar_bg,
        );
        g.text(
            "Rusk",
            10.0,
            pal.muted,
            frame.x + 12.0,
            frame.y + 8.0,
            80.0,
            15.0,
            true,
            false,
        );
        for (index, color) in [pal.muted, pal.muted, pal.close_hover]
            .into_iter()
            .enumerate()
        {
            let cx = frame.right() - 16.0 - index as f32 * 20.0;
            g.round_fill(cx, frame.y + 11.0, 8.0, 8.0, 4.0, color);
        }

        let menu_h = 22.0;
        g.fill(frame.x, frame.y + title_h, frame.w, menu_h, pal.menubar_bg);
        g.text(
            "文件    编辑    格式    视图    主题    帮助",
            9.5,
            pal.muted,
            frame.x + 12.0,
            frame.y + title_h + 4.0,
            frame.w - 24.0,
            14.0,
            true,
            false,
        );

        let status_h = 20.0;
        let status_y = frame.bottom() - status_h;
        g.fill(frame.x, status_y, frame.w, status_h, pal.status_bg);
        g.text(
            "第 1 行，第 1 列 · Markdown · UTF-8",
            9.0,
            pal.muted,
            frame.x + 12.0,
            status_y + 3.0,
            frame.w - 24.0,
            13.0,
            true,
            false,
        );

        let body_y = frame.y + title_h + menu_h;
        let body_h = status_y - body_y;
        let side_w = (frame.w * 0.3).min(150.0);
        g.fill(frame.x, body_y, side_w, body_h, pal.sidebar_bg);
        g.text(
            "文件",
            9.5,
            pal.subtle,
            frame.x + 10.0,
            body_y + 8.0,
            side_w - 20.0,
            13.0,
            true,
            true,
        );
        for (index, label) in ["docs", "notes", "today.md", "theme.toml"]
            .into_iter()
            .enumerate()
        {
            let ry = body_y + 26.0 + index as f32 * 22.0;
            if index == 2 {
                g.fill(frame.x, ry, side_w, 20.0, pal.hover);
            }
            let indent = if index < 2 { 10.0 } else { 18.0 };
            g.text(
                label,
                9.5,
                if index == 2 {
                    pal.accent
                } else if index == 3 {
                    pal.muted
                } else {
                    pal.text
                },
                frame.x + indent,
                ry + 3.0,
                side_w - indent - 4.0,
                13.0,
                true,
                false,
            );
        }

        let editor = Rect::new(
            frame.x + side_w + 1.0,
            body_y,
            frame.w - side_w - 1.0,
            body_h,
        );
        g.fill(editor.x, editor.y, editor.w, editor.h, pal.editor_bg);
        let ex = editor.x + 18.0;
        let ew = (editor.w - 36.0).max(20.0);
        g.text(
            "Rusk",
            17.0,
            pal.heading[0],
            ex,
            editor.y + 14.0,
            ew,
            22.0,
            false,
            true,
        );
        g.text(
            "原生 Markdown 编辑器",
            10.5,
            pal.text,
            ex,
            editor.y + 42.0,
            ew,
            15.0,
            false,
            false,
        );
        g.text(
            "Projection keeps the source visible.",
            10.5,
            pal.muted,
            ex,
            editor.y + 58.0,
            ew,
            15.0,
            false,
            false,
        );
        let code = Rect::new(ex, editor.y + 80.0, ew.min(280.0), 34.0);
        g.round_fill(code.x, code.y, code.w, code.h, 4.0, pal.code_bg);
        g.text(
            "let theme = Theme::load();",
            9.5,
            pal.code_text,
            code.x + 8.0,
            code.y + 9.0,
            code.w - 16.0,
            14.0,
            false,
            false,
        );
        g.text(
            "View the docs ↗",
            10.0,
            pal.link,
            ex,
            code.bottom() + 10.0,
            ew,
            14.0,
            false,
            false,
        );

        let controls = code.bottom() + 32.0;
        let primary = Rect::new(ex, controls, 70.0, 24.0);
        g.round_fill(primary.x, primary.y, primary.w, primary.h, 5.0, pal.accent);
        g.text(
            "打开",
            10.0,
            pal.window_bg,
            primary.x + 22.0,
            primary.y + 5.0,
            40.0,
            14.0,
            true,
            false,
        );
        let ghost = Rect::new(primary.right() + 8.0, controls, 70.0, 24.0);
        g.round_fill(ghost.x, ghost.y, ghost.w, ghost.h, 5.0, pal.pressed);
        g.text(
            "取消",
            10.0,
            pal.text,
            ghost.x + 22.0,
            ghost.y + 5.0,
            40.0,
            14.0,
            true,
            false,
        );
        let input = Rect::new(ex, controls + 32.0, ew.min(240.0), 24.0);
        g.round_fill(input.x, input.y, input.w, input.h, 5.0, pal.window_bg);
        g.text(
            "搜索…",
            9.5,
            pal.subtle,
            input.x + 8.0,
            input.y + 5.0,
            input.w - 16.0,
            14.0,
            true,
            false,
        );

        // Outline the region that the style inspector is describing.
        let side = Rect::new(frame.x, body_y, side_w, body_h);
        let menu = Rect::new(frame.x, frame.y + title_h, frame.w, menu_h);
        let status = Rect::new(frame.x, status_y, frame.w, status_h);
        let title = Rect::new(ex - 4.0, editor.y + 8.0, (ew * 0.6).min(240.0), 32.0);
        let band = match self.component {
            0 => Some(frame),
            1 => Some(menu),
            2 => Some(side),
            3 => Some(Rect::new(side.x, side.y, side.w, 22.0)),
            4 => Some(Rect::new(side.x, side.y + 22.0, side.w, side.h - 22.0)),
            5 => Some(editor),
            6 => Some(title),
            7 => Some(input),
            8 => Some(Rect::new(
                primary.x,
                primary.y,
                ghost.right() - primary.x,
                primary.h,
            )),
            9 => Some(status),
            _ => Some(code),
        };
        if let Some(band) = band {
            g.line(
                band.x + 1.0,
                band.y + 1.0,
                band.right() - 1.0,
                band.y + 1.0,
                pal.accent,
                1.5,
            );
            g.line(
                band.x + 1.0,
                band.bottom() - 1.0,
                band.right() - 1.0,
                band.bottom() - 1.0,
                pal.accent,
                1.5,
            );
            g.line(
                band.x + 1.0,
                band.y + 1.0,
                band.x + 1.0,
                band.bottom() - 1.0,
                pal.accent,
                1.5,
            );
            g.line(
                band.right() - 1.0,
                band.y + 1.0,
                band.right() - 1.0,
                band.bottom() - 1.0,
                pal.accent,
                1.5,
            );
        }
        g.pop_clip();
    }

    fn draw_list(&mut self, g: &mut Gfx, pal: &Palette, theme: &Theme) {
        let area = self.list;
        self.groups.clear();
        self.component_hits.clear();
        self.reset_component = Rect::default();
        g.push_clip(area.x, area.y, area.w, area.h);
        let mut y = area.y - self.scroll;
        let query = self.search.text().trim().to_lowercase();
        let focus = self.focus;
        // Metrics and fonts only make sense when no token filter is active.
        let matches = |text: &str| {
            focus.is_none() && (query.is_empty() || text.to_lowercase().contains(&query))
        };
        let query_field = query.clone();
        let matches_field = move |field: &ColorField| {
            let narrowed = match focus {
                None => true,
                Some(Focus::Group(group)) => field.group == group,
                Some(Focus::Node(index)) => MARKDOWN_NODES
                    .get(index)
                    .is_some_and(|node| node.keys.contains(&field.key)),
            };
            narrowed && (query_field.is_empty() || field.key.to_lowercase().contains(&query_field))
        };
        if focus.is_none() {
            g.text(
                "数值",
                10.0,
                pal.subtle,
                area.x + 4.0,
                y + 4.0,
                area.w - 8.0,
                16.0,
                true,
                true,
            );
            y += HEADER_H;
        }

        for (index, field) in METRICS.iter().enumerate() {
            if !matches(field.label) {
                continue;
            }
            if y + ROW_H >= area.y && y <= area.bottom() {
                let row = Rect::new(area.x, y, area.w, ROW_H);
                g.text(
                    field.label,
                    11.5,
                    pal.text,
                    row.x + 6.0,
                    y + 5.0,
                    row.w - 120.0,
                    17.0,
                    true,
                    false,
                );
                let value = (field.get)(theme);
                let shown = format_metric(value, field.step) + field.suffix;
                let minus = Rect::new(row.right() - 104.0, y + 3.0, 26.0, 20.0);
                let plus = Rect::new(row.right() - 30.0, y + 3.0, 26.0, 20.0);
                let value_rect = Rect::new(minus.right(), y + 3.0, 44.0, 20.0);
                for (rect, active) in [
                    (minus, self.hover == Some(minus)),
                    (plus, self.hover == Some(plus)),
                ] {
                    if active {
                        g.round_fill(rect.x, rect.y, rect.w, rect.h, 4.0, pal.hover);
                    }
                    g.text(
                        if rect == minus { "−" } else { "+" },
                        13.0,
                        pal.muted,
                        rect.x + 8.0,
                        rect.y + 1.0,
                        12.0,
                        18.0,
                        true,
                        false,
                    );
                }
                g.text(
                    &shown,
                    11.0,
                    pal.muted,
                    value_rect.x,
                    value_rect.y + 2.0,
                    value_rect.w,
                    16.0,
                    true,
                    false,
                );
                self.metrics.push((minus, index, false));
                self.metrics.push((plus, index, true));
            }
            y += ROW_H;
        }

        y += 6.0;
        let fonts_visible = matches("界面字体") || matches("编辑器字体") || matches("字体");
        if fonts_visible {
            if y + HEADER_H >= area.y && y <= area.bottom() {
                g.text(
                    "字体",
                    10.0,
                    pal.subtle,
                    area.x + 4.0,
                    y + 4.0,
                    area.w - 8.0,
                    16.0,
                    true,
                    true,
                );
            }
            y += HEADER_H;
        }
        for ui in [true, false] {
            let label = if ui {
                "界面字体"
            } else {
                "编辑器字体"
            };
            if !matches(label) {
                continue;
            }
            if y + ROW_H >= area.y && y <= area.bottom() {
                let row = Rect::new(area.x, y, area.w, ROW_H);
                g.text(
                    label,
                    11.5,
                    pal.text,
                    row.x + 6.0,
                    y + 5.0,
                    row.w - 120.0,
                    17.0,
                    true,
                    false,
                );
                let family = if ui {
                    theme.fonts.ui_family.as_deref()
                } else {
                    theme.fonts.mono_family.as_deref()
                };
                g.text(
                    family.unwrap_or("Default"),
                    10.5,
                    pal.muted,
                    row.right() - 124.0,
                    y + 6.0,
                    118.0,
                    16.0,
                    true,
                    false,
                );
                self.fonts.push((row, ui));
            }
            y += ROW_H;
        }

        let mut group = "";
        for (index, field) in FIELDS.iter().enumerate() {
            if !matches_field(field) {
                continue;
            }
            if field.group != group {
                group = field.group;
                y += 6.0;
                if y + HEADER_H >= area.y && y <= area.bottom() {
                    let header = Rect::new(area.x, y, area.w, HEADER_H);
                    let active = focus == Some(Focus::Group(field.group));
                    if active {
                        g.round_fill(header.x, header.y, header.w, header.h, 3.0, pal.hover);
                    }
                    g.text(
                        group_title(field.group),
                        10.0,
                        if active { pal.accent } else { pal.subtle },
                        area.x + 4.0,
                        y + 4.0,
                        area.w - 8.0,
                        16.0,
                        true,
                        true,
                    );
                    self.groups.push((header, field.group));
                }
                y += HEADER_H;
            }
            if y + ROW_H >= area.y && y <= area.bottom() {
                self.draw_field_row(g, pal, theme, field, index, y, area);
            }
            y += ROW_H;
        }

        y += 12.0;
        let warnings = theme::contrast_warnings(theme);
        if warnings.is_empty() {
            if y + ROW_H >= area.y && y <= area.bottom() {
                g.text(
                    "无对比度警告",
                    10.5,
                    pal.subtle,
                    area.x + 4.0,
                    y + 5.0,
                    area.w - 8.0,
                    16.0,
                    true,
                    false,
                );
            }
        } else {
            if y + HEADER_H >= area.y && y <= area.bottom() {
                g.text(
                    "对比度警告",
                    10.0,
                    pal.subtle,
                    area.x + 4.0,
                    y + 4.0,
                    area.w - 8.0,
                    16.0,
                    true,
                    true,
                );
            }
            y += HEADER_H;
            for warning in warnings {
                let height = 28.0;
                if y + height >= area.y && y <= area.bottom() {
                    g.text(
                        &warning,
                        9.5,
                        pal.code_text,
                        area.x + 4.0,
                        y + 2.0,
                        area.w - 8.0,
                        height - 4.0,
                        true,
                        false,
                    );
                }
                y += height;
            }
        }
        g.pop_clip();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_field_row(
        &mut self,
        g: &mut Gfx,
        pal: &Palette,
        theme: &Theme,
        field: &ColorField,
        index: usize,
        y: f32,
        area: Rect,
    ) {
        let row = Rect::new(area.x, y, area.w, ROW_H);
        if self.hover == Some(row) {
            g.round_fill(row.x, row.y, row.w, row.h, 4.0, pal.hover);
        }
        let color = field.effective(theme);
        let swatch = Rect::new(row.x + 6.0, y + 6.0, 14.0, 14.0);
        g.round_fill(swatch.x, swatch.y, swatch.w, swatch.h, 3.0, color);
        g.text(
            field.key,
            11.0,
            pal.text,
            swatch.right() + 8.0,
            y + 5.0,
            row.w - 110.0,
            17.0,
            true,
            false,
        );
        let hex = color_hex(color);
        g.text(
            &hex,
            10.5,
            pal.muted,
            row.right() - 72.0,
            y + 6.0,
            66.0,
            16.0,
            true,
            false,
        );
        if field.is_overridden(theme) {
            g.fill(
                swatch.right() - 4.0,
                swatch.bottom() - 4.0,
                4.0,
                4.0,
                pal.accent,
            );
        }
        self.fields.push((row, index));
    }

    /// Right-clicking a token restores the value the studio opened with.
    pub fn right_click(&mut self, x: f32, y: f32, theme: &mut Theme) -> bool {
        let Some((_, index)) = self
            .fields
            .iter()
            .find(|(rect, _)| rect.contains(x, y))
            .copied()
        else {
            return false;
        };
        let field = &FIELDS[index];
        field.reset(theme, &self.base);
        self.relayout(theme);
        self.status = Some(format!("{} 已重置", field.key));
        true
    }

    pub fn wheel(&mut self, x: f32, y: f32, notches: f32) {
        if self.tab == PreviewTab::Document && self.nodes_area.contains(x, y) {
            let rows_h = (self.nodes_area.h - 48.0).max(1.0);
            let max = (self.nodes_content - rows_h).max(0.0);
            self.nodes_scroll = (self.nodes_scroll - notches * 46.0).clamp(0.0, max);
            return;
        }
        let content =
            METRICS.len() as f32 * ROW_H + FIELDS.len() as f32 * ROW_H + 12.0 * HEADER_H + 80.0;
        let max = (content - self.list.h).max(0.0);
        self.scroll = (self.scroll - notches * 46.0).clamp(0.0, max);
    }

    /// Update the hovered row and report whether the repaint target changed.
    /// Whether the pointer sits over one of the editable text fields, so a
    /// standalone window can show the text caret there.
    pub fn over_field(&self, x: f32, y: f32) -> bool {
        self.name_rect.contains(x, y) || self.search_rect.contains(x, y)
    }

    pub fn update_hover(&mut self, x: f32, y: f32) -> bool {
        let before = self.hover;
        self.hover_at(x, y);
        self.hover != before
    }

    pub fn hover_at(&mut self, x: f32, y: f32) -> Option<Rect> {
        let hit = if self.close.contains(x, y) {
            Some(self.close)
        } else if self.save.contains(x, y) {
            Some(self.save)
        } else if self.save_as.contains(x, y) {
            Some(self.save_as)
        } else if self.save_project.contains(x, y) {
            Some(self.save_project)
        } else if self.save_global.contains(x, y) {
            Some(self.save_global)
        } else if self.reset.contains(x, y) {
            Some(self.reset)
        } else if self.name_rect.contains(x, y) {
            Some(self.name_rect)
        } else if self.search_rect.contains(x, y) {
            Some(self.search_rect)
        } else if self.tab_document.contains(x, y) {
            Some(self.tab_document)
        } else if self.tab_map.contains(x, y) {
            Some(self.tab_map)
        } else if self.tab_style.contains(x, y) {
            Some(self.tab_style)
        } else if self.tab_tokens.contains(x, y) {
            Some(self.tab_tokens)
        } else if self.clear_filter.is_some_and(|chip| chip.contains(x, y)) {
            self.clear_filter
        } else if self.list.contains(x, y) {
            self.component_hits
                .iter()
                .find(|(rect, _)| rect.contains(x, y))
                .map(|(rect, _)| *rect)
                .or_else(|| {
                    if self.reset_component.contains(x, y) {
                        Some(self.reset_component)
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    if self.tab == PreviewTab::Document {
                        self.node_hits
                            .iter()
                            .find(|(rect, _)| rect.contains(x, y))
                            .map(|(rect, _)| *rect)
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    self.groups
                        .iter()
                        .find(|(rect, _)| rect.contains(x, y))
                        .map(|(rect, _)| *rect)
                })
                .or_else(|| {
                    self.metrics
                        .iter()
                        .find(|(rect, _, _)| rect.contains(x, y))
                        .map(|(rect, _, _)| *rect)
                })
                .or_else(|| {
                    self.fonts
                        .iter()
                        .find(|(rect, _)| rect.contains(x, y))
                        .map(|(rect, _)| *rect)
                })
                .or_else(|| {
                    self.fields
                        .iter()
                        .find(|(rect, _)| rect.contains(x, y))
                        .map(|(rect, _)| *rect)
                })
        } else {
            None
        };
        self.hover = hit;
        hit
    }

    pub fn mouse_down(
        &mut self,
        x: f32,
        y: f32,
        theme: &mut Theme,
        hwnd: windows::Win32::Foundation::HWND,
    ) -> Action {
        if self.close.contains(x, y) {
            return Action::Close;
        }
        if self.name_rect.contains(x, y) {
            if !self.name_focus {
                self.name.select_all();
            }
            self.name_focus = true;
            self.search_focus = false;
            return Action::None;
        }
        if self.name_focus {
            self.name_focus = false;
            self.apply_name(theme);
        }
        if self.search_rect.contains(x, y) {
            if !self.search_focus {
                self.search.select_all();
            }
            self.search_focus = true;
            return Action::None;
        }
        self.search_focus = false;
        if self.tab_document.contains(x, y) {
            self.tab = PreviewTab::Document;
            self.focus = None;
            return Action::None;
        }
        if self.tab_map.contains(x, y) {
            self.tab = PreviewTab::Map;
            self.focus = None;
            return Action::None;
        }
        if self.tab_style.contains(x, y) {
            self.panel_tab = PanelTab::Style;
            self.focus = None;
            self.scroll = 0.0;
            return Action::None;
        }
        if self.tab_tokens.contains(x, y) {
            self.panel_tab = PanelTab::Tokens;
            self.focus = None;
            self.scroll = 0.0;
            return Action::None;
        }
        if self.clear_filter.is_some_and(|chip| chip.contains(x, y)) {
            self.focus = None;
            self.scroll = 0.0;
            return Action::None;
        }
        if self.tab == PreviewTab::Document
            && let Some((_, index)) = self
                .node_hits
                .iter()
                .find(|(rect, _)| rect.contains(x, y))
                .copied()
        {
            self.focus = if self.focus == Some(Focus::Node(index)) {
                None
            } else {
                Some(Focus::Node(index))
            };
            self.component = if MARKDOWN_NODES
                .get(index)
                .and_then(|node| node.keys.first())
                .is_some_and(|key| key.starts_with("heading."))
            {
                6
            } else {
                5
            };
            return Action::None;
        }
        if self.panel_tab == PanelTab::Style {
            if let Some((_, index)) = self
                .component_hits
                .iter()
                .find(|(rect, _)| rect.contains(x, y))
                .copied()
            {
                self.component = index;
                return Action::None;
            }
            if self.reset_component.contains(x, y) {
                self.reset_component_style(theme);
                self.relayout(theme);
                return Action::Changed;
            }
        }
        if let Some((_, group)) = self
            .groups
            .iter()
            .find(|(rect, _)| rect.contains(x, y))
            .copied()
        {
            self.focus = if self.focus == Some(Focus::Group(group)) {
                None
            } else {
                Some(Focus::Group(group))
            };
            self.component = component_for_group(group);
            self.scroll = 0.0;
            // Editor colours live on the document preview, chrome colours on
            // the map, so selecting a group follows it to the right tab.
            self.tab = if matches!(group, "editor" | "heading") {
                PreviewTab::Document
            } else {
                PreviewTab::Map
            };
            return Action::None;
        }
        if self.save.contains(x, y) {
            return self.save_current(theme, hwnd);
        }
        if self.save_as.contains(x, y) {
            return self.save_as_dialog(theme, hwnd);
        }
        if self.save_project.contains(x, y) {
            let dir = self.root.as_deref().map(theme::project_dir);
            return self.save_to_dir(theme, dir, "项目");
        }
        if self.save_global.contains(x, y) {
            return self.save_to_dir(theme, theme::global_dir(), "全局");
        }
        if self.reset.contains(x, y) {
            *theme = self.base.clone();
            self.name.set_text(self.base.meta.name.clone());
            self.focus = None;
            self.scroll = 0.0;
            self.relayout(theme);
            self.status = Some("已还原为打开时的主题".to_owned());
            return Action::Changed;
        }
        if let Some((_, ui)) = self
            .fonts
            .iter()
            .find(|(rect, _)| rect.contains(x, y))
            .copied()
        {
            let current = if ui {
                theme.fonts.ui_family.clone()
            } else {
                theme.fonts.mono_family.clone()
            };
            if let Some((family, points)) = platform::font_dialog(hwnd, current.as_deref()) {
                if ui {
                    theme.fonts.ui_family = Some(family.clone());
                } else {
                    theme.fonts.mono_family = Some(family.clone());
                    if points >= 6.0 {
                        theme.fonts.size = (points * 96.0 / 72.0).clamp(8.0, 48.0);
                    }
                }
                self.relayout(theme);
                self.status = Some(format!("字体已设为 {family}"));
                return Action::Changed;
            }
            return Action::None;
        }
        if let Some((_, index, plus)) = self
            .metrics
            .iter()
            .find(|(rect, _, _)| rect.contains(x, y))
            .copied()
        {
            let field = &METRICS[index];
            let current = (field.get)(theme);
            let next = if plus {
                current + field.step
            } else {
                current - field.step
            }
            .clamp(field.min, field.max);
            (field.set)(theme, next);
            self.relayout(theme);
            return Action::Changed;
        }
        if let Some((_, index)) = self
            .fields
            .iter()
            .find(|(rect, _)| rect.contains(x, y))
            .copied()
        {
            let field = &FIELDS[index];
            let current = field.effective(theme);
            if unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 {
                let text = format!("{}: {}", field.key, color_hex(current));
                platform::clipboard_set(&text);
                self.status = Some(format!("已复制 {text}"));
                return Action::Changed;
            }
            if let Some(color) = platform::color_dialog(hwnd, current) {
                field.set(theme, color);
                self.relayout(theme);
                self.status = Some(format!("{} 已修改", field.key));
                return Action::Changed;
            }
            return Action::None;
        }
        if !self.panel.contains(x, y) {
            return Action::Close;
        }
        Action::None
    }

    /// The label shown in the filter chip for the active token focus.
    fn focus_label(&self) -> Option<String> {
        match self.focus {
            Some(Focus::Group(group)) => Some(group_title(group).to_owned()),
            Some(Focus::Node(index)) => MARKDOWN_NODES.get(index).map(|node| node.label.to_owned()),
            None => None,
        }
    }

    /// Restore every colour token of the selected component.
    fn reset_component_style(&mut self, theme: &mut Theme) {
        let spec = &COMPONENTS[self.component];
        for key in [spec.fill, spec.text, spec.muted, spec.border]
            .into_iter()
            .flatten()
        {
            if let Some(field) = FIELDS.iter().find(|field| field.key == key) {
                field.reset(theme, &self.base);
            }
        }
        self.status = Some(format!("已重置{}", spec.label));
    }

    /// Keep the draft theme's name in sync with the name field.
    fn apply_name(&mut self, theme: &mut Theme) {
        let name = self.name.text().trim();
        if name.is_empty() {
            self.name.set_text(theme.meta.name.clone());
        } else {
            theme.meta.name = name.to_owned();
        }
    }

    /// Save the draft into a theme directory, named after the draft.
    fn save_to_dir(&mut self, theme: &Theme, dir: Option<PathBuf>, label: &str) -> Action {
        let Some(dir) = dir else {
            self.status = Some(format!("未找到{label}主题目录"));
            return Action::None;
        };
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.status = Some(format!("保存失败：{error}"));
            return Action::None;
        }
        let stem = if self.name.text().trim().is_empty() {
            "theme".to_owned()
        } else {
            theme::slug(self.name.text())
        };
        let path = dir.join(format!("{stem}.toml"));
        let mut snapshot = theme.clone();
        if snapshot.meta.name.trim().is_empty() {
            snapshot.meta.name = stem;
        }
        snapshot.meta.extends = None;
        match theme::save_file(&path, &snapshot) {
            Ok(()) => {
                self.name.set_text(snapshot.meta.name.clone());
                self.base = snapshot;
                self.path = Some(path.clone());
                self.status = Some(format!("已保存到{label}：{}", path.display()));
                Action::Saved(path)
            }
            Err(error) => {
                self.status = Some(format!("保存失败：{error}"));
                Action::None
            }
        }
    }

    /// Save over the file this theme came from, falling back to Save As.
    fn save_current(&mut self, theme: &Theme, hwnd: windows::Win32::Foundation::HWND) -> Action {
        let Some(path) = self.path.clone() else {
            return self.save_as_dialog(theme, hwnd);
        };
        let mut snapshot = theme.clone();
        if snapshot.meta.name.trim().is_empty() {
            snapshot.meta.name = self.name.text().trim().to_owned();
        }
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
                self.name.set_text(snapshot.meta.name.clone());
                self.base = snapshot;
                self.status = Some(format!("已保存 {}", path.display()));
                Action::Saved(path)
            }
            Err(error) => {
                self.status = Some(format!("保存失败：{error}"));
                Action::None
            }
        }
    }

    /// Handle a key press while the studio is open.
    pub fn key(&mut self, vk: u16, ctrl: bool, shift: bool, theme: &mut Theme) -> Action {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_F, VK_RETURN};
        if self.name_focus {
            if vk == VK_ESCAPE.0 {
                self.name_focus = false;
                return Action::None;
            }
            if vk == VK_RETURN.0 {
                self.name_focus = false;
                let before = theme.meta.name.clone();
                self.apply_name(theme);
                if theme.meta.name != before {
                    return Action::Changed;
                }
                return Action::None;
            }
            if ctrl && vk == VK_F.0 {
                self.name_focus = false;
                self.search_focus = true;
                self.search.select_all();
                return Action::None;
            }
            field_key(&mut self.name, vk, ctrl, shift);
            return Action::None;
        }
        if self.search_focus {
            if vk == VK_ESCAPE.0 {
                self.search_focus = false;
                return Action::None;
            }
            if ctrl && vk == VK_F.0 {
                self.search.select_all();
                return Action::None;
            }
            crate::text_input::field_key(&mut self.search, vk, ctrl, shift);
            return Action::None;
        }
        if vk == VK_ESCAPE.0 {
            return Action::Close;
        }
        if ctrl && vk == VK_F.0 {
            self.search_focus = true;
            self.name_focus = false;
            self.search.select_all();
            return Action::None;
        }
        Action::None
    }

    /// Append a typed character to the name or search field.
    pub fn on_char(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        if self.name_focus {
            let mut buffer = [0u8; 4];
            self.name.insert(c.encode_utf8(&mut buffer));
        } else if self.search_focus {
            let mut buffer = [0u8; 4];
            self.search.insert(c.encode_utf8(&mut buffer));
        }
    }

    fn save_as_dialog(&mut self, theme: &Theme, hwnd: windows::Win32::Foundation::HWND) -> Action {
        let suggested = self
            .path
            .as_deref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("theme.toml");
        let Some(mut path) = platform::save_theme_dialog(hwnd, suggested) else {
            return Action::None;
        };
        if path.extension().is_none() {
            path.set_extension("toml");
        }
        let mut snapshot = theme.clone();
        if snapshot.meta.name.trim().is_empty() {
            snapshot.meta.name = self.name.text().trim().to_owned();
        }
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
                self.name.set_text(snapshot.meta.name.clone());
                self.base = snapshot;
                self.path = Some(path.clone());
                self.status = Some(format!("已保存 {}", path.display()));
                Action::Saved(path)
            }
            Err(error) => {
                self.status = Some(format!("保存失败：{error}"));
                Action::None
            }
        }
    }
}

impl std::fmt::Debug for Studio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Studio").field("path", &self.path).finish()
    }
}

/// One footer button, centred in its rectangle.
#[allow(clippy::too_many_arguments)]
fn draw_button(
    g: &mut Gfx,
    pal: &Palette,
    rect: Rect,
    label: &str,
    primary: bool,
    hovered: bool,
    bold: bool,
) {
    let fill = if primary {
        pal.accent
    } else if hovered {
        pal.hover
    } else {
        pal.pressed
    };
    g.round_fill(rect.x, rect.y, rect.w, rect.h, 5.0, fill);
    let strong = primary || bold;
    let color = if primary { pal.window_bg } else { pal.text };
    let width = g.measure(label, 10.5, true, strong);
    g.text(
        label,
        10.5,
        color,
        rect.x + (rect.w - width) / 2.0,
        rect.y + 7.0,
        width + 2.0,
        16.0,
        true,
        strong,
    );
}

/// The component that best represents a token group.
fn component_for_group(group: &str) -> usize {
    match group {
        "toolbar" => 1,
        "sidebar" => 2,
        "tabs" => 3,
        "tree" => 4,
        "editor" => 5,
        "heading" => 6,
        "input" => 7,
        "button" => 8,
        "status_bar" => 9,
        _ => 0,
    }
}

/// A token's resolved colour, for the style inspector swatches.
fn field_color(theme: &Theme, key: &str) -> Color {
    FIELDS
        .iter()
        .find(|field| field.key == key)
        .map_or(theme.colors.shell.text, |field| field.effective(theme))
}

/// The height of one node sample.
fn node_sample_height(index: usize) -> f32 {
    match index {
        0 => 28.0,
        1 => 24.0,
        2 => 22.0,
        3 => 19.0,
        4 => 18.0,
        5 => 17.0,
        6..=9 => 15.0,
        10 => 18.0,
        11 => 15.0,
        12 => 26.0,
        13 => 16.0,
        14 => 30.0,
        15 => 26.0,
        _ => 2.0,
    }
}

/// A fully rendered sample of one Markdown node in the document map.
fn draw_node_sample(g: &mut Gfx, theme: &Theme, index: usize, rect: Rect) {
    let editor = &theme.colors.editor;
    match index {
        0..=5 => {
            let size = [20.0, 17.0, 15.0, 13.0, 12.0, 11.0][index];
            g.text(
                &format!("标题 {}", index + 1),
                size,
                theme.colors.heading[index],
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                false,
                true,
            );
        }
        6 => sample_text(g, "正文文本", editor.text, rect),
        7 => sample_text(g, "粗体文本", editor.bold, rect),
        8 => sample_text(g, "强调文本", editor.emphasis, rect),
        9 => sample_text(g, "删除线文本", editor.strike, rect),
        10 => {
            let width = (g.measure("inline code", 10.0, false, false) + 12.0).min(rect.w);
            g.round_fill(rect.x, rect.y, width, 18.0, 4.0, editor.code_bg);
            g.text(
                "inline code",
                10.0,
                editor.code,
                rect.x + 6.0,
                rect.y + 2.0,
                (width - 12.0).max(8.0),
                14.0,
                false,
                false,
            );
        }
        11 => sample_text(g, "链接文本", editor.link, rect),
        12 => {
            g.round_fill(rect.x, rect.y, rect.w, rect.h, 4.0, editor.quote_bg);
            g.round_fill(
                rect.x + 8.0,
                rect.y + 4.0,
                3.0,
                rect.h - 8.0,
                2.0,
                editor.quote_bar,
            );
            g.text(
                "引用文本",
                11.0,
                editor.text,
                rect.x + 18.0,
                rect.y + 5.0,
                rect.w - 24.0,
                16.0,
                false,
                false,
            );
        }
        13 => {
            g.text(
                "•",
                12.0,
                editor.bullet,
                rect.x + 2.0,
                rect.y,
                14.0,
                rect.h,
                false,
                false,
            );
            g.text(
                "列表项",
                11.0,
                editor.text,
                rect.x + 18.0,
                rect.y,
                rect.w - 20.0,
                rect.h,
                false,
                false,
            );
        }
        14 => {
            g.round_fill(rect.x, rect.y, rect.w, 14.0, 3.0, editor.table_header_bg);
            g.text(
                "表头",
                9.0,
                editor.text,
                rect.x + 4.0,
                rect.y + 1.0,
                rect.w - 8.0,
                12.0,
                false,
                false,
            );
            g.fill(rect.x, rect.y + 15.0, rect.w, 1.0, editor.table_rule);
            g.text(
                "单元格",
                9.0,
                editor.text,
                rect.x + 4.0,
                rect.y + 18.0,
                rect.w - 8.0,
                12.0,
                false,
                false,
            );
        }
        15 => g.round_fill(rect.x, rect.y, rect.w, rect.h.min(26.0), 4.0, editor.image),
        _ => g.fill(rect.x, rect.y + rect.h * 0.5, rect.w, 1.0, editor.rule),
    }
}

fn sample_text(g: &mut Gfx, text: &str, color: Color, rect: Rect) {
    g.text(
        text, 11.0, color, rect.x, rect.y, rect.w, rect.h, false, false,
    );
}

fn color_hex(color: Color) -> String {
    format!(
        "#{:02X}{:02X}{:02X}",
        (color.r * 255.0).round() as u8,
        (color.g * 255.0).round() as u8,
        (color.b * 255.0).round() as u8
    )
}

fn format_metric(value: f32, step: f32) -> String {
    if step < 0.1 {
        format!("{value:.2}")
    } else if step < 1.0 {
        format!("{value:.1}")
    } else if value.fract().abs() < 0.05 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

/// The palette entry for a token, for previews that draw outside the editor.
#[allow(dead_code)]
fn token_color(theme: &Theme) -> Color {
    theme.colors.editor.text
}
