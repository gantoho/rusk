//! Source editor widget.
//!
//! The `Document` is the single source of truth. The editable text stays
//! byte-for-byte identical to the source, so caret movement, newlines, blank
//! lines, undo and selection all behave natively. The Markdown parse is applied
//! purely as *styling* on top: syntax markers are dimmed, bold/italic/code/links
//! are coloured, and block objects (code cards, tables, rules, images) get a
//! visual treatment. This widget renders the source, maps hit-tests and the
//! cursor, and emits [`Message`]s that the application applies back onto the
//! document.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use core::markdown::{
    Alignment, Block, BlockKind, CodeBlockInfo, ImageInfo, InlineStyle, ListKind, ListMarker,
    ParsedDocument, PrefixKind, TokenKind,
};
use core::nodes::{EchoStrategy, line_of, line_starts, segment};
use core::projection::project;
use core::structure::indent_transaction;
use core::text::{line_range, word_range};
use core::{Document, Edit, EditKind, Selection, Transaction};

pub(crate) use core::edit::{Inline, inline_transaction};
use iced::advanced::clipboard::Kind as ClipboardKind;
use iced::advanced::image::{Handle as ImageHandle, Image as IcedImage, Renderer as _};
use iced::advanced::input_method::{self, InputMethod, Purpose};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::text::editor::{self, Cursor, Editor as _, Position};
use iced::advanced::text::highlighter::{Format, Highlighter, PlainText};
use iced::advanced::text::{self, LineHeight, Renderer as _, Wrapping};
use iced::advanced::widget::{self, Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::border::Radius;
use iced::font::Weight;
use iced::keyboard::{self, Key, key};
use iced::mouse;
use iced::window;
use iced::{Border, Color, Event, Font, Length, Pixels, Point, Rectangle, Size};

use crate::theme_ui::ui;

type Renderer = iced::Renderer;
type TextEngine = <Renderer as text::Renderer>::Editor;

/// The line height used for the editor text.
///
/// Rounded to a whole logical pixel: a fractional line height (for example
/// `15 × 1.65 = 24.75`) puts every other baseline on a half pixel, which
/// renders each line's glyphs slightly blurred.
fn line_height() -> LineHeight {
    LineHeight::Absolute(Pixels(line_height_px()))
}

/// The line height in logical pixels for the current font size.
fn line_height_px() -> f32 {
    (ui().font_size * ui().line_height).round()
}

/// A box tall enough that the text engine never scrolls on its own. Wrapped
/// layout is resolved by this widget, including decorations and hit-testing.
const LAYOUT_HEIGHT: f32 = 1_000_000.0;

/// How many recently viewed documents keep their shaped layout in memory.
/// Switching back to one of them costs nothing instead of re-shaping every
/// line.
const CACHED_DOCS: usize = 4;

/// The expensive part of the editor for a document that was open before: the
/// shaped text engine plus the inputs its layout was built from.
struct DocCache {
    engine: TextEngine,
    text: String,
    styled_runs: Vec<(std::ops::Range<usize>, Run)>,
    layout_font: Font,
    layout_size: f32,
    layout_width: f32,
    layout_height: f32,
}

/// The widest comfortable text column, in logical pixels. Wider windows grow
/// their gutters instead of stretching the measure, which keeps paragraphs at a
/// readable line length on large displays.
pub const MEASURE: f32 = 780.0;

/// The text column used by wide mode: large displays get a wider measure, still
/// centred with a gutter so it never runs edge to edge.
pub const WIDE_MEASURE: f32 = 1100.0;

/// The width of the text column, toggled from the View menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Measure {
    /// The comfortable reading measure.
    #[default]
    Narrow,
    /// Uses more of a wide window.
    Wide,
}

impl Measure {
    /// The column width in logical pixels.
    #[must_use]
    pub fn width(self) -> f32 {
        match self {
            Measure::Narrow => MEASURE,
            Measure::Wide => WIDE_MEASURE,
        }
    }
}

/// Cap on how many find matches are resolved into rectangles per layout.
pub const FIND_MAX: usize = 500;

/// Horizontal inset for the text column; `content_padding_x` is the minimum.
///
/// Snapped to a whole pixel: the centering term `(available - MEASURE) * 0.5`
/// lands on a half pixel for odd widths, and a half-pixel text origin blurs
/// every glyph horizontally.
/// Left inset for a card or rule nested in a quote. The rules live in the
/// strip between the band and the text, so the card only has to clear the
/// first few of them to keep its own text inside the box.
fn quote_inset(depth: usize) -> f32 {
    (depth as f32 * 6.0).min(8.0)
}

fn content_padding(width: f32, measure: f32) -> f32 {
    let metrics = ui().metrics;
    let base = metrics.content_padding_x;
    let available = (width - base * 2.0 - metrics.scrollbar_gutter).max(1.0);
    let padding = if available <= measure {
        base
    } else {
        base + (available - measure) * 0.5
    };
    padding.round()
}

/// The maximum vertical scroll for a viewport of the given height.
fn scroll_limit(viewport_height: f32, content: f32) -> f32 {
    let metrics = ui().metrics;
    (content + metrics.content_padding_bottom - (viewport_height - metrics.content_padding_top))
        .max(0.0)
}

/// The scrollbar track and thumb for the current scroll position.
struct Scrollbar {
    track: Rectangle,
    thumb: Rectangle,
    max_scroll: f32,
}

/// Compute the scrollbar geometry, if the content overflows the viewport.
fn scrollbar(bounds: Rectangle, scroll: f32, content: f32) -> Option<Scrollbar> {
    let metrics = ui().metrics;
    let total = content + metrics.content_padding_top + metrics.content_padding_bottom;
    if total <= bounds.height + 0.5 {
        return None;
    }

    let track = Rectangle::new(
        Point::new(
            bounds.x + bounds.width
                - metrics.scrollbar_gutter * 0.5
                - metrics.scrollbar_width * 0.5,
            bounds.y + 6.0,
        ),
        Size::new(metrics.scrollbar_width, (bounds.height - 12.0).max(1.0)),
    );

    let ratio = (bounds.height / total).clamp(0.0, 1.0);
    let thumb_height = (track.height * ratio).max(metrics.scrollbar_min_thumb);
    let travel = (track.height - thumb_height).max(0.0);
    let max_scroll = scroll_limit(bounds.height, content);
    let offset = if max_scroll > 0.0 {
        (scroll / max_scroll).clamp(0.0, 1.0) * travel
    } else {
        0.0
    };

    Some(Scrollbar {
        track,
        thumb: Rectangle::new(
            Point::new(track.x, track.y + offset),
            Size::new(track.width, thumb_height),
        ),
        max_scroll,
    })
}

/// Fill a rounded, hairline-bordered card.
fn fill_card(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    renderer.fill_quad(
        renderer::Quad {
            bounds,
            border: Border {
                color: ui().editor.card_border,
                width: 1.0,
                radius: Radius::from(8.0),
            },
            ..renderer::Quad::default()
        },
        color,
    );
}

/// Probe the vertical position of a text position. Used to place decorations
/// against the wrapped layout.
///
/// The caller must clear any live selection first: `move_to` with
/// `selection: None` does not drop an existing cosmic-text selection, and a
/// range selection would make every probe report the selection's own line.
fn probe_line(engine: &mut TextEngine, position: Position) -> f32 {
    probe_point(engine, position).y
}

/// Probe the caret point of a text position. Used to place decorations against
/// the wrapped layout and to measure a line's painted width.
fn probe_point(engine: &mut TextEngine, position: Position) -> Point {
    engine.move_to(Cursor {
        position,
        selection: None,
    });
    match engine.selection() {
        editor::Selection::Caret(point) => point,
        editor::Selection::Range(rectangles) => rectangles
            .first()
            .map_or(Point::ORIGIN, |rect| Point::new(rect.x, rect.y)),
    }
}

/// How much of `old` a new text replaced, measured by the shared prefix and
/// suffix. A whole-document swap scores near 1.0; typing a character scores
/// near 0. Only used to decide whether a style pass can wait one frame.
fn changed_ratio(old: &str, new: &str) -> f32 {
    let (old, new) = (old.as_bytes(), new.as_bytes());
    let longest = old.len().max(new.len());
    if longest == 0 {
        return 0.0;
    }
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let old_rest = old.get(prefix..).unwrap_or_default();
    let new_rest = new.get(prefix..).unwrap_or_default();
    let suffix = old_rest
        .iter()
        .rev()
        .zip(new_rest.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let unchanged = (prefix + suffix).min(old.len().min(new.len()));
    (longest - unchanged) as f32 / longest as f32
}

/// Step one display character forward or backward.
fn step_display(text: &str, byte: usize, forward: bool) -> Option<usize> {
    if forward {
        let ch = text.get(byte..)?.chars().next()?;
        Some(byte + ch.len_utf8())
    } else {
        let ch = text.get(..byte)?.chars().next_back()?;
        Some(byte - ch.len_utf8())
    }
}

/// The vertical span of the caret, or of the moving end of a selection.
fn caret_span(
    engine: &TextEngine,
    projected: &Projected,
    selection: Selection,
    line_height: f32,
) -> (f32, f32) {
    match engine.selection() {
        editor::Selection::Caret(point) => (point.y, point.y + line_height),
        editor::Selection::Range(rectangles) => {
            // Keep the head of the selection in view.
            let head_after = projected.source_to_display(selection.head)
                >= projected.source_to_display(selection.anchor);
            let rect = if head_after {
                rectangles.last()
            } else {
                rectangles.first()
            };
            match rect {
                Some(rect) => (rect.y, rect.y + line_height),
                None => (0.0, line_height),
            }
        }
    }
}

/// The window-space rectangle of the caret, so the input method can place its
/// candidate window next to it. The engine's coordinates are shifted the same
/// way [`Widget::draw`] shifts its text.
fn caret_rect(bounds: Rectangle, state: &State, measure: f32) -> Rectangle {
    let padding = content_padding(bounds.width, measure);
    let origin = Point::new(
        bounds.x + padding,
        bounds.y + ui().metrics.content_padding_top - state.scroll,
    );
    let (x, y) = match state.engine.selection() {
        editor::Selection::Caret(position) => (position.x, position.y),
        editor::Selection::Range(rectangles) => rectangles
            .last()
            .map_or((0.0, 0.0), |rect| (rect.x, rect.y)),
    };
    // Keep the input-method window beside the painted caret on headings too.
    let x = x * heading_scale_at_y(&state.headings, y);
    Rectangle::new(
        Point::new(origin.x + x, origin.y + y),
        Size::new(1.0, line_height_px()),
    )
}

/// A message produced by the editor, to be applied to the `Document`.
#[derive(Debug, Clone)]
pub enum Message {
    /// Apply a content edit (insert/delete/replace) to the source.
    Edit(Transaction),
    /// Move the selection (caret or range) without editing.
    Select(Selection),
    /// Toggle between projection and raw-source rendering.
    ToggleMode,
    /// Undo the last edit.
    Undo,
    /// Redo the last undone edit.
    Redo,
    /// Save to the current file (or open a save dialog when untitled).
    Save,
    /// Save to a new file chosen by a dialog.
    SaveAs,
    /// Open a file chosen by a dialog.
    Open,
    /// Start an empty document.
    NewDocument,
    /// Insert a newline, continuing a list or blockquote when appropriate.
    Enter,
    /// Add a table row or list item at the caret (Ctrl+Enter). Rendered blocks
    /// cannot be edited as their raw source, so this inserts the structural line
    /// into the document directly.
    InsertStructuralLine,
    /// Remove the table row or list item at the caret (Ctrl+Shift+Enter).
    DeleteStructuralLine,
    /// Toggle the checkbox of the task item starting at this source byte.
    ToggleTask(usize),
    /// Wrap the selection in an inline marker; the menu reaches the same edit
    /// the Ctrl+B / Ctrl+I / Ctrl+K shortcuts perform.
    WrapInline(Inline),
    /// Change the editor font size by `step` points (Ctrl+wheel).
    AdjustFontSize(f32),
    /// Paste the image on the clipboard as a file plus a Markdown link.
    PasteImage,
}

/// A mapping from a display byte range to the source byte range it shows.
#[derive(Clone, Debug)]
struct MapSeg {
    display: std::ops::Range<usize>,
    source: std::ops::Range<usize>,
    atomic: bool,
    /// A rendered structural prefix (quote bar, bullet, ordered number, task
    /// box). The source marker it consumes and the glyphs it draws both map to
    /// the content *after* the prefix, so a caret can never sit before or
    /// inside it.
    prefix: bool,
    /// A task list box: clicking it toggles the item instead of moving the
    /// caret.
    task: bool,
}

/// The projected document: the display text plus the mapping back to source.
///
/// This is a pure function of `(source, selection)`, computed by the
/// application and handed to the editor for rendering and hit-testing.
pub struct Projected {
    text: String,
    map: Vec<MapSeg>,
    runs: Vec<(std::ops::Range<usize>, Run)>,
    line_starts: Vec<usize>,
    /// Display line ranges that need a block visual (background/bar/rule).
    blocks: Vec<(usize, usize, BlockVisual)>,
    /// Source line index -> display line index. A rendered image reserves blank
    /// display lines above its own line, so the two indices are not identical.
    #[cfg(test)]
    line_map: Vec<usize>,
    /// Bitmap images resolved against the document's folder.
    images: Vec<ImageSpec>,
    /// Language tags of rendered fenced code blocks, drawn as a small badge at
    /// the card's top-left instead of as a text run on the hidden fence row.
    code_labels: Vec<CodeLabel>,
    /// Display lines that are the bare closing fence of a fenced code block.
    /// The card stops just before them so the empty fence row does not read as
    /// a trailing blank line inside the block.
    card_fences: Vec<usize>,
}

/// A fenced code block's language tag.
#[derive(Clone, Debug)]
pub struct CodeLabel {
    /// Display line span of the code card (the same span as its `Code` visual).
    pub from: usize,
    pub to: usize,
    /// The non-empty language name, or empty for a block without one.
    pub text: String,
    /// True when the block has no language. Such a block shows no badge at
    /// all; the blank opener row is trimmed to a normal padding.
    pub hint: bool,
    /// Source bytes of the name, or the insertion point after the opening
    /// fence when there is none.
    pub source: Range<usize>,
    /// Whether the caret sits on the fence line, where the raw fence is echoed
    /// so the language can be edited. The badge is hidden then: the fence text
    /// itself is the editable language.
    pub editing: bool,
}

/// A resolvable local image block, addressed by display lines.
#[derive(Clone, Debug)]
struct ImageSpec {
    path: PathBuf,
    /// Intrinsic pixel size, used to keep the aspect ratio when drawing.
    size: (u32, u32),
    /// Source line of the image markup.
    source_line: usize,
    /// Blank display lines reserved above the caption line for the bitmap.
    lines: usize,
}

/// A per-block visual drawn behind or over the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockVisual {
    Code,
    /// A YAML front-matter card: metadata, not code, so it gets its own accent.
    FrontMatter,
    Table,
    /// The thin horizontal separator under a table's header row.
    TableRule,
    Rule,
    /// A blockquote background band; the payload is the nesting depth, used to
    /// draw one left rule per level.
    Quote(usize),
    /// A heading level marker: a left accent bar whose colour steps with H1-H6.
    Heading(u8),
    /// The underline row of a setext heading, drawn as a hairline.
    HeadingUnderline(u8),
    /// A display-math block (`$$ … $$`), framed like a code card.
    Math,
    /// A rendered bitmap; the payload indexes [`Projected::images`].
    Image(usize),
}

impl Projected {
    /// Build the live-preview projection for a parse.
    ///
    /// This is driven entirely by [`core::nodes::segment`]: the source is
    /// partitioned into nodes (leaf blocks), each with its own echo strategy.
    /// A node under the caret presents itself according to that strategy, while
    /// every other node renders. The display is built one source line at a time,
    /// so it always keeps the source line count and visuals line up exactly.
    /// Build the live-preview projection without a document folder.
    #[cfg(test)]
    #[must_use]
    pub fn new(source: &str, parsed: &ParsedDocument, selection: Selection) -> Self {
        Self::build(source, parsed, selection, None)
    }

    /// Build the live-preview projection, resolving image paths against
    /// `base_dir` (the folder of the file being edited). Without a folder,
    /// images stay as textual placeholders.
    #[must_use]
    pub fn new_with_base_dir(
        source: &str,
        parsed: &ParsedDocument,
        selection: Selection,
        base_dir: Option<&Path>,
    ) -> Self {
        Self::build(source, parsed, selection, base_dir)
    }

    fn build(
        source: &str,
        parsed: &ParsedDocument,
        selection: Selection,
        base_dir: Option<&Path>,
    ) -> Self {
        let node_map = segment(source, parsed);
        let source_line_starts = &node_map.line_starts;
        let line_count = node_map.line_count();
        let active_node = node_map.active(selection.head);
        let caret_line = node_map.line_of(selection.head.min(source.len()));

        let block_lines: Vec<Vec<Line>> = parsed
            .blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                let node = &node_map.nodes[index];
                let active = (active_node == Some(index)).then_some(selection);
                block_display_lines(
                    block,
                    source,
                    source_line_starts,
                    node.start_line,
                    node.end_line,
                    active,
                    node.strategy,
                )
            })
            .collect();

        let mut text = String::with_capacity(source.len());
        let mut map: Vec<MapSeg> = Vec::new();
        let mut runs: Vec<(std::ops::Range<usize>, Run)> = Vec::new();

        // Resolve local images before laying out the display text: a bitmap
        // needs blank display lines of its own, which shifts every later line.
        let mut reservations = vec![0usize; line_count];
        let mut images: Vec<ImageSpec> = Vec::new();
        if let Some(base_dir) = base_dir {
            for (index, block) in parsed.blocks.iter().enumerate() {
                let node = &node_map.nodes[index];
                if active_node == Some(index) && node.strategy == EchoStrategy::Source {
                    continue;
                }
                let BlockKind::Image(info) = &block.kind else {
                    continue;
                };
                let Some(path) = resolve_image_path(base_dir, &info.url) else {
                    continue;
                };
                let Some(size) = image_size(&path) else {
                    continue;
                };
                let lines = image_line_count(size);
                if lines == 0 {
                    continue;
                }
                reservations[node.start_line] = reservations[node.start_line].max(lines);
                images.push(ImageSpec {
                    path,
                    size,
                    source_line: node.start_line,
                    lines,
                });
            }
        }

        let mut line_map = vec![0usize; line_count];
        let mut display_line = 0usize;
        for line in 0..line_count {
            // Reserved rows belong to the image, not to any source byte, so no
            // map segment is emitted for them.
            for _ in 0..reservations[line] {
                text.push('\n');
            }
            display_line += reservations[line];
            line_map[line] = display_line;

            let (line_start, content_end, newline) = line_bounds(source, source_line_starts, line);
            let rendered = match node_map.line_nodes[line] {
                Some(index) => {
                    let node = &node_map.nodes[index];
                    let offset = line.saturating_sub(node.start_line);
                    block_lines[index].get(offset).cloned().unwrap_or_default()
                }
                None => {
                    // Link reference definitions render to nothing, just like
                    // in CommonMark — unless the caret sits on the line, where
                    // the raw definition must be visible so it can be edited.
                    if is_link_definition(&source[line_start..content_end]) && line != caret_line {
                        Line::default()
                    } else if quote_only_depth(&source[line_start..content_end]).is_some() {
                        // A line that is only quote markers (`> `) belongs to no
                        // block, but it is still inside the quote: the band and
                        // left rules are drawn as block visuals. One blank
                        // placeholder keeps the line addressable for the caret
                        // without painting a stray bar glyph in the text.
                        let mut line = Line::default();
                        line.pieces.push(Piece {
                            display: " ".to_owned(),
                            source: line_start..content_end,
                            style: InlineStyle::default(),
                            tone: Tone::QuoteMark,
                            atomic: true,
                        });
                        line
                    } else {
                        raw_line(
                            source,
                            line_start,
                            content_end,
                            InlineStyle::default(),
                            false,
                        )
                    }
                }
            };
            append_line(&mut text, &mut map, &mut runs, &rendered, newline);
            if newline.is_some() {
                display_line += 1;
            }
        }

        let line_starts = line_starts(&text);

        // Visuals (code cards, table grids, rules) are addressed by display
        // line number: a rendered image above a line may shift it down. Only
        // nodes echoed as raw source lose their decoration; structured nodes
        // keep it even when active.
        let mut blocks: Vec<(usize, usize, BlockVisual)> = Vec::new();
        let mut code_labels: Vec<CodeLabel> = Vec::new();
        let mut card_fences: Vec<usize> = Vec::new();
        for (index, block) in parsed.blocks.iter().enumerate() {
            let node = &node_map.nodes[index];
            if active_node == Some(index) && node.strategy == EchoStrategy::Source {
                continue;
            }
            let visual = visual_for(block)
                .or_else(|| is_math_block(block, source).then_some(BlockVisual::Math));
            // A nested block (code card, table, rule) still belongs to its
            // quote: lay the band down first so the card paints on top of it
            // and the quote never looks cut in two.
            if block.quote_depth > 0 && visual != Some(BlockVisual::Quote(block.quote_depth)) {
                blocks.push((
                    line_map[node.start_line],
                    line_map[node.end_line],
                    BlockVisual::Quote(block.quote_depth),
                ));
            }
            if let Some(visual) = visual {
                // The stored span covers the whole fence, closing line
                // included, so labels and hit-testing keep one row per source
                // line. The renderer crops the blank closing row (see
                // `card_fences`); the opener row stays as header padding.
                let start = line_map[node.start_line];
                let mut end = line_map[node.end_line];
                // A setext underline row is marks, not heading text: the accent
                // bar stops above it instead of running alongside the marks.
                if matches!(visual, BlockVisual::Heading(_))
                    && setext_underline(block, source_line_starts) == Some(node.end_line)
                {
                    end = end.saturating_sub(1).max(start);
                }
                blocks.push((start, end, visual));
                if visual == BlockVisual::Code
                    && let BlockKind::CodeBlock(info) = &block.kind
                    && info.fenced
                {
                    let (text, hint, source_range) = code_label_info(block, source, info);
                    let active = active_node == Some(index);
                    // Only a caret inside the language bytes (or on the bare
                    // fence of an untagged block) turns the header row into
                    // editable text. Merely starting a document on a code block
                    // must not expose the language as source.
                    let editing = active
                        && if hint {
                            selection.head == source_range.start
                        } else {
                            source_range.start <= selection.head
                                && selection.head <= source_range.end
                        };
                    code_labels.push(CodeLabel {
                        from: start,
                        to: end,
                        text,
                        hint,
                        source: source_range,
                        editing,
                    });
                    if let Some(line) = closing_fence_line(block, source_line_starts)
                        && line_map[line] > start
                    {
                        card_fences.push(line_map[line]);
                    }
                }
                // The delimiter row is drawn as a crisp hairline instead of a
                // row of `─` glyphs, which never align across fonts.
                if visual == BlockVisual::Table && start < end {
                    blocks.push((start + 1, start + 1, BlockVisual::TableRule));
                }
                // A setext underline is a second source line that renders as a
                // blank row. Idle, draw it as a hairline in its own row so the
                // gap reads as part of the heading; while the block is edited
                // the marks themselves are shown and the rule yields.
                if let BlockKind::Heading(level) = &block.kind
                    && active_node != Some(index)
                    && let Some(line) = setext_underline(block, source_line_starts)
                {
                    let display = line_map[line];
                    blocks.push((display, display, BlockVisual::HeadingUnderline(*level)));
                }
            }
        }

        // A line holding only quote markers (`> `) belongs to no block, but it
        // is still part of the quote: give it the same background band.
        for line in 0..line_count {
            let start = source_line_starts[line];
            let end = source_line_starts
                .get(line + 1)
                .copied()
                .unwrap_or(source.len());
            let text_line = source[start..end].trim_end_matches(['\n', '\r']);
            if quote_only_depth(text_line).is_none() {
                continue;
            }
            let display = line_map[line];
            let depth = quote_only_depth(text_line).unwrap_or(0);
            let covered = blocks.iter().any(|&(from, to, visual)| {
                visual == BlockVisual::Quote(depth) && from <= display && display <= to
            });
            if !covered {
                blocks.push((display, display, BlockVisual::Quote(depth)));
            }
        }

        // Quote bands are a single shape per contiguous nested run. Without
        // merging, every paragraph and every blank `>` line contributes its own
        // rounded rectangle, so the left edge looks scalloped (and a card in
        // between cuts the band in half). Merge touching runs of the same depth
        // and paint them before every other decoration.
        let mut quotes: Vec<(usize, usize, usize)> = blocks
            .iter()
            .filter_map(|&(from, to, visual)| match visual {
                BlockVisual::Quote(depth) => Some((from, to, depth)),
                _ => None,
            })
            .collect();
        quotes.sort_unstable();
        let mut merged: Vec<(usize, usize, usize)> = Vec::new();
        for (from, to, depth) in quotes {
            if let Some(last) = merged.last_mut()
                && last.2 == depth
                && from <= last.1 + 1
            {
                last.1 = last.1.max(to);
            } else {
                merged.push((from, to, depth));
            }
        }
        blocks.retain(|&(_, _, visual)| !matches!(visual, BlockVisual::Quote(_)));
        for (from, to, depth) in merged.into_iter().rev() {
            blocks.insert(0, (from, to, BlockVisual::Quote(depth)));
        }

        // Painterly visuals above the caption line reserved for each bitmap.
        for (index, image) in images.iter().enumerate() {
            let caption = line_map[image.source_line];
            let first = caption.saturating_sub(image.lines);
            blocks.push((first, caption, BlockVisual::Image(index)));
        }

        Self {
            text,
            map,
            runs,
            line_starts,
            blocks,
            #[cfg(test)]
            line_map,
            images,
            code_labels,
            card_fences,
        }
    }

    /// Build a source-mode projection: the raw text with an identity map.
    #[must_use]
    pub fn from_source(source: &str) -> Self {
        let mut map = Vec::new();
        if !source.is_empty() {
            map.push(MapSeg {
                display: 0..source.len(),
                source: 0..source.len(),
                atomic: false,
                prefix: false,
                task: false,
            });
        }
        let mut line_starts = vec![0];
        for (index, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                line_starts.push(index + 1);
            }
        }
        #[cfg(test)]
        let line_map = (0..line_starts.len()).collect();
        Self {
            text: source.to_owned(),
            map,
            runs: Vec::new(),
            line_starts,
            blocks: Vec::new(),
            #[cfg(test)]
            line_map,
            images: Vec::new(),
            code_labels: Vec::new(),
            card_fences: Vec::new(),
        }
    }

    /// The bytes currently shown.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The display text of one line, without its trailing newline.
    #[must_use]
    pub fn line(&self, index: usize) -> &str {
        let start = self.line_starts.get(index).copied().unwrap_or(0);
        let end = self
            .line_starts
            .get(index + 1)
            .copied()
            .unwrap_or(self.text.len());
        self.text
            .get(start..end)
            .unwrap_or("")
            .trim_end_matches('\n')
    }

    /// The display line showing `source_line`, for the cross-shell parity test.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn display_line_of(&self, source_line: usize) -> Option<usize> {
        self.line_map.get(source_line).copied()
    }

    /// Whether the code card spanning these display lines shows no language
    /// badge, so its opener row is nothing but blank padding.
    #[must_use]
    fn code_card_is_headerless(&self, from: usize, to: usize) -> bool {
        self.code_labels
            .iter()
            .any(|label| label.from == from && label.to == to && label.hint && !label.editing)
    }

    /// Every invariant a projection of `source` must satisfy.
    ///
    /// The projection is a pure function of `(source, selection)` and keeps one
    /// display line per source line, so any violation here is a real rendering
    /// or caret-mapping bug rather than a matter of taste.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn invariant_failures(&self, source: &str, selection: Selection) -> Vec<String> {
        let mut failures = Vec::new();
        let source_lines = line_starts(source);
        let head = selection.head.min(source.len());
        let source_line = line_of(&source_lines, head);

        if self.line_starts.len() < source_lines.len() {
            failures.push(format!(
                "display has {} lines but source has {}",
                self.line_starts.len(),
                source_lines.len()
            ));
        }

        if self.line_map.len() != source_lines.len() {
            failures.push(format!(
                "line map has {} entries but source has {} lines",
                self.line_map.len(),
                source_lines.len()
            ));
        }

        let display_byte = self.source_to_display(head);
        let display_line = self.position(display_byte).line;
        let expected_line = self
            .line_map
            .get(source_line)
            .copied()
            .unwrap_or(source_line);
        if display_line != expected_line {
            failures.push(format!(
                "caret maps to display line {display_line} but its source line {source_line} shows on {expected_line}"
            ));
        }

        for &(start, end, visual) in &self.blocks {
            if end < start || end >= self.line_starts.len() {
                failures.push(format!(
                    "{visual:?} visual has a bad line span {start}..={end}"
                ));
            }
        }

        failures
    }

    /// A deterministic, human-diffable snapshot of how `source` renders for
    /// `selection`.
    ///
    /// Two runs of the same build (or a known-good and a suspect build) fed the
    /// same `(source, selection)` must produce identical text. Any difference
    /// pinpoints the changed block, mapping segment or caret position; every
    /// `FAIL` line is a live invariant violation.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn render_snapshot(
        &self,
        source: &str,
        selection: Selection,
        label: &str,
    ) -> String {
        let source_lines = line_starts(source);
        let head = selection.head.min(source.len());
        let source_line = line_of(&source_lines, head);
        let display_byte = self.source_to_display(head);
        let display_pos = self.position(display_byte);
        let back = self.display_to_source(display_byte);

        let mut out = String::new();
        out.push_str(&format!("label: {label}\n"));
        out.push_str(&format!(
            "selection: anchor={} head={} (source line {source_line})\n",
            selection.anchor, selection.head
        ));
        out.push_str(&format!(
            "caret: source={head} -> display={display_byte} -> line {} col {} -> back={back}\n",
            display_pos.line, display_pos.column
        ));

        let failures = self.invariant_failures(source, selection);
        if failures.is_empty() {
            out.push_str("invariants: OK\n");
        } else {
            for failure in &failures {
                out.push_str(&format!("FAIL: {failure}\n"));
            }
        }

        let visuals: Vec<String> = self
            .blocks
            .iter()
            .map(|(start, end, visual)| format!("{visual:?}({start}..={end})"))
            .collect();
        out.push_str(&format!("visuals: {}\n", visuals.join(" ")));

        out.push_str("--- source ---\n");
        for (index, line) in source.split('\n').enumerate() {
            let mark = if index == source_line { '>' } else { ' ' };
            out.push_str(&format!("{mark}{index:>3}|{line}\n"));
        }

        out.push_str("--- display ---\n");
        for (index, line) in self.text.split('\n').enumerate() {
            let mark = if index == display_pos.line { '>' } else { ' ' };
            out.push_str(&format!("{mark}{index:>3}|{line}\n"));
        }

        // Show the mapping segments that touch either caret line: this is where
        // a main-axis/caret mismatch becomes visible.
        out.push_str("--- map (caret lines) ---\n");
        let (source_start, source_end, _) = line_bounds(source, &source_lines, source_line);
        let display_start = self.line_starts[display_pos.line];
        let display_end = self
            .line_starts
            .get(display_pos.line + 1)
            .copied()
            .unwrap_or(self.text.len());
        for segment in &self.map {
            let touches_source =
                segment.source.start <= source_end && segment.source.end >= source_start;
            let touches_display =
                segment.display.start <= display_end && segment.display.end >= display_start;
            if touches_source || touches_display {
                out.push_str(&format!(
                    "d[{}..{}] <-> s[{}..{}]{}\n",
                    segment.display.start,
                    segment.display.end,
                    segment.source.start,
                    segment.source.end,
                    if segment.atomic { " atomic" } else { "" }
                ));
            }
        }

        out
    }

    fn display_byte(&self, position: Position) -> usize {
        let start = self.line_starts.get(position.line).copied().unwrap_or(0);
        (start + position.column).min(self.text.len())
    }

    /// The source start of the task item whose checkbox covers `display_byte`.
    fn task_at(&self, display_byte: usize) -> Option<usize> {
        self.map
            .iter()
            .find(|seg| seg.task && seg.display.contains(&display_byte))
            .map(|seg| seg.source.start)
    }

    fn position(&self, display_byte: usize) -> Position {
        let display_byte = display_byte.min(self.text.len());
        let line = self
            .line_starts
            .partition_point(|&start| start <= display_byte)
            .saturating_sub(1);
        let column = display_byte - self.line_starts[line];
        Position { line, column }
    }

    fn source_to_display(&self, source_byte: usize) -> usize {
        let mut boundary = 0;
        for (index, seg) in self.map.iter().enumerate() {
            if source_byte < seg.source.start {
                return boundary;
            }
            if seg.source.start == seg.source.end {
                // Zero-length, display-only decorations (quote bars, table
                // padding, list continuation indent) must not claim a source
                // position. Skipping them makes a source caret land on the
                // real content after the decoration instead of inside it.
                continue;
            }
            // A source byte that sits exactly on a line boundary belongs to the
            // next segment, not to the newline before it. This matters for an
            // image caption: the blank rows reserved for the bitmap precede the
            // caption's display bytes, so the start of the image line must map
            // to the caption, never to the first blank row.
            let last = index + 1 == self.map.len();
            let within = seg.source.start <= source_byte
                && (source_byte < seg.source.end || (last && source_byte <= seg.source.end));
            if within {
                if seg.prefix {
                    // A structural prefix consumes its marker bytes: a caret
                    // anywhere in them belongs to the content after the whole
                    // prefix run (quote bars and the list marker may follow one
                    // another on the same line).
                    return self.prefix_run(index).0;
                }
                if seg.atomic {
                    return if source_byte <= seg.source.start {
                        seg.display.start
                    } else {
                        seg.display.end
                    };
                }
                let delta = source_byte - seg.source.start;
                return (seg.display.start + delta).min(seg.display.end);
            }
            boundary = seg.display.end;
        }
        boundary
    }

    /// The end of the structural prefix run starting at `index`:
    /// `(display_end, source_end)`. A quote bar may be followed by a list
    /// bullet, so the caret must resolve to the end of the whole run rather
    /// than to the first glyph.
    fn prefix_run(&self, index: usize) -> (usize, usize) {
        let mut end = index;
        let mut display_end = self.map[index].display.end;
        let mut source_end = self.map[index].source.end;
        while let Some(next) = self.map.get(end + 1) {
            if !next.prefix || next.display.start != display_end || next.source.start > source_end {
                break;
            }
            display_end = next.display.end;
            source_end = next.source.end;
            end += 1;
        }
        (display_end, source_end)
    }

    fn display_to_source(&self, display_byte: usize) -> usize {
        let mut boundary = 0;
        let len = self.map.len();
        for (index, seg) in self.map.iter().enumerate() {
            // Bytes inside a display gap (the blank rows reserved for a bitmap)
            // map to the source position just before the gap.
            if display_byte < seg.display.start {
                return boundary;
            }
            let contains = if index + 1 == len {
                seg.display.start <= display_byte && display_byte <= seg.display.end
            } else {
                seg.display.start <= display_byte && display_byte < seg.display.end
            };
            if contains {
                if seg.prefix {
                    // Clicking or homing onto a rendered prefix lands on the
                    // content that follows it, never before the glyph.
                    return self.prefix_run(index).1;
                }
                if seg.atomic {
                    return if display_byte <= seg.display.start {
                        seg.source.start
                    } else {
                        seg.source.end
                    };
                }
                let delta = display_byte - seg.display.start;
                return (seg.source.start + delta).min(seg.source.end);
            }
            boundary = seg.source.end;
        }
        boundary
    }
}

/// The background visual a block needs, if any.
fn visual_for(block: &Block) -> Option<BlockVisual> {
    match &block.kind {
        BlockKind::CodeBlock(_) => Some(BlockVisual::Code),
        BlockKind::FrontMatter => Some(BlockVisual::FrontMatter),
        // An HTML block is shown verbatim; frame it like a code card so it
        // reads as an object rather than as loose prose.
        BlockKind::Html => Some(BlockVisual::Code),
        BlockKind::Table => Some(BlockVisual::Table),
        BlockKind::Rule => Some(BlockVisual::Rule),
        _ if block.quote_depth > 0 => Some(BlockVisual::Quote(block.quote_depth)),
        BlockKind::Heading(level) => Some(BlockVisual::Heading(*level)),
        _ => None,
    }
}

/// The language name of a fenced code block and the source bytes that hold it
/// (or the insertion point after the opening fence when there is none).
fn code_label_info(
    block: &Block,
    source: &str,
    info: &CodeBlockInfo,
) -> (String, bool, Range<usize>) {
    // The opener may sit inside a blockquote, so its physical line starts
    // before any `> ` markers. Locate the fence run on that line instead of
    // trusting the block range to start at the backticks.
    let line_start = source[..block.range.start.min(source.len())]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let line_end = source[line_start..]
        .find('\n')
        .map_or(source.len(), |offset| line_start + offset);
    let opener = &source[line_start..line_end];
    let fence_offset = opener.find(['`', '~']).unwrap_or(0);
    let fence_len = opener[fence_offset..]
        .chars()
        .take_while(|c| *c == '`' || *c == '~')
        .count();
    let info_start = line_start + fence_offset + fence_len;
    let language = info.language.as_deref().map(str::trim).unwrap_or("");
    if language.is_empty() {
        let at = info_start.min(source.len());
        return (String::new(), true, at..at);
    }
    let start = opener[fence_offset + fence_len..]
        .find(language)
        .map_or(info_start, |offset| info_start + offset)
        .min(source.len());
    let end = (start + language.len()).min(source.len());
    (language.to_owned(), false, start..end)
}

/// Whether the block's display text is painted inside a card.
fn card_contains_text(block: &Block, source: &str) -> bool {
    matches!(
        block.kind,
        BlockKind::CodeBlock(_) | BlockKind::Html | BlockKind::FrontMatter
    ) || is_math_block(block, source)
}

/// Whether a paragraph is really a display-math block (`$$` on its own lines).
/// pulldown reports display math as an inline event, so the paragraph around it
/// must be recognized by its single math token and its `$$` delimiters.
fn is_math_block(block: &Block, source: &str) -> bool {
    matches!(block.kind, BlockKind::Paragraph)
        && block.quote_depth == 0
        && block.list_marker.is_none()
        && block.tokens.len() == 1
        && block.tokens[0].kind == TokenKind::Math
        && source
            .get(block.content.clone())
            .is_some_and(|raw| raw.trim().starts_with("$$"))
}

/// The source line holding a setext heading's underline, if this is one.
fn setext_underline(block: &Block, starts: &[usize]) -> Option<usize> {
    block
        .prefix
        .iter()
        .filter(|prefix| prefix.kind == PrefixKind::HeadingUnderline)
        .map(|prefix| line_of(starts, prefix.range.start))
        .find(|&line| line > line_of(starts, block.range.start))
}

/// The source line of a fenced code block's closing fence, if it is closed.
/// The fence is recorded as a prefix on the block, so the closing one is the
/// fence prefix past the opener line.
fn closing_fence_line(block: &Block, starts: &[usize]) -> Option<usize> {
    let opener = line_of(starts, block.range.start);
    block
        .prefix
        .iter()
        .filter(|prefix| prefix.kind == PrefixKind::Fence)
        .map(|prefix| line_of(starts, prefix.range.start))
        .filter(|&line| line > opener)
        .max()
}

/// A semantic tint applied on top of the inline style, used purely for the
/// visual polish of rendered blocks (headings, list bullets, etc.).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tone {
    #[default]
    Plain,
    Heading(u8),
    /// A heading line drawn by the renderer at its own size. The engine still
    /// lays the line out (so wrapping and hit-testing stay exact) but paints
    /// nothing for it.
    HeadingScaled(u8),
    Bullet,
    /// A structural placeholder for a quote-only line: it consumes the `>`
    /// bytes for caret mapping but paints no glyph (the band and rules are
    /// block visuals).
    QuoteMark,
    TableHeader {
        /// The header row contains double-width characters. Its bold fallback
        /// face has a wider advance than two ASCII cells, so the bold weight is
        /// dropped to keep the monospace grid aligned.
        wide: bool,
    },
    /// The `" │ "` run between two table cells. It stays in the display text so
    /// the caret maps back to the source, but paints nothing: the flat table
    /// style has no vertical rules.
    TableSeparator,
    /// Inner padding at a table line's left edge. The caret snaps past it, so
    /// it behaves like any other structural prefix.
    TablePad,
    /// A fenced-code token class (comment, keyword, string, number).
    CodeComment,
    CodeKeyword,
    CodeString,
    CodeNumber,
    /// A task list checkbox (`☐` / `☑`); clicking it toggles the item.
    Task,
}

/// Keep recently viewed documents' shaped layouts around for instant returns.
impl State {
    /// Stash the live layout so returning to this document costs nothing.
    fn remember(&mut self, path: PathBuf) {
        let cache = DocCache {
            engine: std::mem::replace(&mut self.engine, TextEngine::with_text("")),
            text: std::mem::take(&mut self.text),
            styled_runs: std::mem::take(&mut self.styled_runs),
            layout_font: self.layout_font,
            layout_size: self.layout_size,
            layout_width: self.layout_width,
            layout_height: self.layout_height,
        };
        self.cached_docs.push((path, cache));
        if self.cached_docs.len() > CACHED_DOCS {
            self.cached_docs.remove(0);
        }
    }

    /// Put a cached layout back, or clear the engine so a first visit shapes
    /// from scratch.
    fn restore(&mut self, path: &std::path::Path) {
        if let Some(index) = self.cached_docs.iter().position(|(p, _)| p == path) {
            let (_, cache) = self.cached_docs.remove(index);
            self.engine = cache.engine;
            self.text = cache.text;
            self.styled_runs = cache.styled_runs;
            self.layout_font = cache.layout_font;
            self.layout_size = cache.layout_size;
            self.layout_width = cache.layout_width;
            self.layout_height = cache.layout_height;
            self.restyle_pending = false;
        } else {
            self.text.clear();
            self.styled_runs.clear();
            self.layout_width = 0.0;
            self.restyle_pending = false;
        }
    }
}

/// An inline style plus an optional visual tone.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Run {
    style: InlineStyle,
    tone: Tone,
}

/// A run of display text on one line, with the source bytes it came from.
#[derive(Clone, Default)]
struct Piece {
    display: String,
    source: std::ops::Range<usize>,
    style: InlineStyle,
    tone: Tone,
    atomic: bool,
}

/// One rendered display line.
///
/// `runs` holds extra style spans relative to the line's own display bytes;
/// they are used when the block is shown as raw source (the node under the
/// caret), so the markers keep their syntax/inline styling.
#[derive(Clone, Default)]
struct Line {
    pieces: Vec<Piece>,
    runs: Vec<(std::ops::Range<usize>, Run)>,
}

/// Move a line's raw run ranges right by a display-only prefix spliced in
/// front of the pieces.
fn shift_runs(line: &mut Line, by: usize) {
    if by == 0 {
        return;
    }
    for (range, _) in &mut line.runs {
        range.start += by;
        range.end += by;
    }
}

fn syntax_style() -> InlineStyle {
    InlineStyle {
        syntax: true,
        ..InlineStyle::default()
    }
}

fn code_style() -> InlineStyle {
    InlineStyle {
        code: true,
        ..InlineStyle::default()
    }
}

fn image_style() -> InlineStyle {
    InlineStyle {
        image: true,
        ..InlineStyle::default()
    }
}

/// The byte bounds of a source line: `(start, content_end, newline)`, where
/// `content_end` excludes a trailing `\r` and `newline` is the index of the
/// terminating `\n` (if the line has one).
fn line_bounds(source: &str, starts: &[usize], line: usize) -> (usize, usize, Option<usize>) {
    let start = starts[line];
    if let Some(&next) = starts.get(line + 1) {
        let newline = next - 1;
        let mut end = newline;
        if end > start && source.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
        (start, end, Some(newline))
    } else {
        let mut end = source.len();
        if end > start && source.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
        (start, end, None)
    }
}

/// Whether a source line is a CommonMark link reference definition, which is
/// not part of the rendered output.
fn is_link_definition(line: &str) -> bool {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return false;
    }
    let rest = &line[indent..];
    if !rest.starts_with('[') {
        return false;
    }
    rest.find("]:").is_some_and(|close| close > 1)
}

/// The fence run that opens a line, if the line is a fenced-code opener: at
/// least three backticks or tildes, optionally followed by an info string that
/// does not itself contain the fence character.
pub(crate) fn fence_line(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start();
    let fence = trimmed.chars().next()?;
    if fence != '`' && fence != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == fence).count();
    if count < 3 || trimmed[count..].contains(fence) {
        return None;
    }
    Some((fence, count))
}

/// The quote depth of a line that holds nothing but blockquote markers, e.g.
/// `> ` or `> > `. Returns `None` for any line with content.
fn quote_only_depth(line: &str) -> Option<usize> {
    let mut rest = line;
    let mut depth = 0;
    loop {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        if !trimmed.starts_with('>') {
            break;
        }
        depth += 1;
        rest = &trimmed[1..];
    }
    (depth > 0 && rest.trim().is_empty()).then_some(depth)
}

/// A line that shows the source verbatim, optionally in a single style.
fn raw_line(source: &str, start: usize, end: usize, style: InlineStyle, atomic: bool) -> Line {
    let mut line = Line::default();
    line.pieces.push(Piece {
        display: source[start..end].to_owned(),
        source: start..end,
        style,
        tone: Tone::Plain,
        atomic,
    });
    line
}

/// Build the rows of a YAML front-matter block. Keys, values and the `---`
/// delimiter rows get separate tones, so the card reads as document metadata
/// rather than as a code block.
fn front_matter_lines(source: &str, starts: &[usize], start: usize, end: usize) -> Vec<Line> {
    (start..=end)
        .map(|line| {
            let (line_start, content_end, _) = line_bounds(source, starts, line);
            let raw = &source[line_start..content_end];
            let body = raw.trim_start();
            let body_start = line_start + raw.len() - body.len();
            let mut out = Line::default();
            let mut push = |from: usize, to: usize, tone: Tone| {
                out.pieces.push(Piece {
                    display: source[from..to].to_owned(),
                    source: from..to,
                    style: code_style(),
                    tone,
                    atomic: false,
                });
            };
            if body_start > line_start {
                push(line_start, body_start, Tone::Plain);
            }
            if body.is_empty() {
                return out;
            }
            // Both YAML delimiters and comments are structure, not data.
            if body == "---" || body == "..." || body.starts_with('#') {
                push(body_start, content_end, Tone::CodeComment);
                return out;
            }
            match yaml_key_end(body) {
                Some(length) => {
                    push(body_start, body_start + length, Tone::CodeKeyword);
                    push(body_start + length, content_end, Tone::Plain);
                }
                None => push(body_start, content_end, Tone::Plain),
            }
            out
        })
        .collect()
}

/// The byte length of a plain `key:` opener at the start of `line`, colon
/// included. Values that merely contain a colon (`url: https://…`) still
/// report their leading key.
fn yaml_key_end(line: &str) -> Option<usize> {
    let colon = line.find(':')?;
    let key = &line[..colon];
    if key.is_empty()
        || key.len() > 64
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return None;
    }
    Some(colon + 1)
}

/// Show one source line of a block verbatim, painting the inline styles and
/// syntax markers on top. Used for the node that contains the caret.
fn raw_block_line(block: &Block, source: &str, starts: &[usize], line: usize) -> Line {
    let (line_start, content_end, _) = line_bounds(source, starts, line);
    let mut out = raw_line(
        source,
        line_start,
        content_end,
        InlineStyle::default(),
        false,
    );
    for token in &block.tokens {
        // Every marker of this block is on screen, so the line is literal
        // Markdown: painting the bold face on top of the visible `**` would
        // count the emphasis twice. Other inline styles stay, they carry
        // meaning the markers alone do not (links, code).
        let style = InlineStyle {
            bold: false,
            ..token.style
        };
        if token.text.is_empty() || style.is_plain() {
            continue;
        }
        add_run(&mut out, &token.source, style, line_start, content_end);
    }
    let syntax = syntax_style();
    for marker in &block.markers {
        add_run(&mut out, &marker.range, syntax, line_start, content_end);
    }
    for prefix in &block.prefix {
        add_run(&mut out, &prefix.range, syntax, line_start, content_end);
    }
    out
}

fn add_run(
    line: &mut Line,
    range: &std::ops::Range<usize>,
    style: InlineStyle,
    start: usize,
    end: usize,
) {
    let from = range.start.max(start);
    let to = range.end.min(end);
    if from < to {
        line.runs.push((
            from - start..to - start,
            Run {
                style,
                tone: Tone::Plain,
            },
        ));
    }
}

/// Turn a block projection into display lines. Tokens may themselves contain
/// newlines (soft breaks), so each segment is split line by line.
fn projection_lines(projection: &core::projection::Projection) -> Vec<Line> {
    let mut lines = vec![Line::default()];
    for segment in &projection.segments {
        if segment.style.image {
            let line = lines.last_mut().expect("non-empty");
            if !line.pieces.iter().any(|piece| piece.display == "[image] ") {
                line.pieces.push(Piece {
                    display: "[image] ".to_owned(),
                    source: segment.source.start..segment.source.start,
                    style: image_style(),
                    tone: Tone::Plain,
                    atomic: true,
                });
            }
        }
        let (start, end) = (segment.display_bytes.start, segment.display_bytes.end);
        if start >= end || end > projection.text.len() {
            continue;
        }
        let text = &projection.text[start..end];
        let mut offset = 0usize;
        for part in text.split_inclusive('\n') {
            let has_newline = part.ends_with('\n');
            let content = part.strip_suffix('\n').unwrap_or(part);
            if !content.is_empty() {
                let source = if segment.atomic {
                    if offset == 0 {
                        segment.source.clone()
                    } else {
                        segment.source.end..segment.source.end
                    }
                } else {
                    let from = (segment.source.start + offset).min(segment.source.end);
                    let to = (from + content.len()).min(segment.source.end);
                    from..to
                };
                lines.last_mut().expect("non-empty").pieces.push(Piece {
                    display: content.to_owned(),
                    source,
                    style: segment.style,
                    tone: Tone::Plain,
                    atomic: segment.atomic,
                });
            }
            offset += part.len();
            if has_newline {
                lines.push(Line::default());
            }
        }
    }
    lines
}

/// Pad (or, defensively, fold) rendered lines so the block keeps exactly the
/// number of source lines it covers.
fn fit_lines(mut lines: Vec<Line>, count: usize) -> Vec<Line> {
    if lines.len() > count {
        let extra = lines.split_off(count);
        if let Some(last) = lines.last_mut() {
            for line in extra {
                last.pieces.extend(line.pieces);
            }
        }
    }
    while lines.len() < count {
        lines.push(Line::default());
    }
    lines
}

fn push_atomic(line: &mut Line, text: &str, source: std::ops::Range<usize>) {
    if text.is_empty() {
        return;
    }
    line.pieces.push(Piece {
        display: text.to_owned(),
        source,
        style: syntax_style(),
        tone: Tone::Plain,
        atomic: true,
    });
}

/// Build the display lines for a block. The returned vector always has exactly
/// `end - start + 1` entries, one per source line.
///
/// Nodes are the unit of the live preview and each has an [`EchoStrategy`]:
///
/// - `Source`: the node under the caret is shown as its raw source. Used when
///   the block *is* the markdown node (HTML block, rule, image). Its
///   decoration is suppressed, so `---` never appears together with a drawn
///   rule.
/// - `Content`: structure stays rendered (`•`, quote band, heading face) and only the
///   inline node under the caret reveals its markers. Paragraphs and headings
///   use this so a `**bold**` elsewhere on the line stays hidden while the
///   caret is on plain text.
/// - `Rendered`: structured nodes (code, tables, front matter) always render;
///   they are never replaced by raw markup.
fn block_display_lines(
    block: &Block,
    source: &str,
    starts: &[usize],
    start: usize,
    end: usize,
    active: Option<Selection>,
    strategy: EchoStrategy,
) -> Vec<Line> {
    let count = end - start + 1;

    if active.is_some() && strategy == EchoStrategy::Source {
        return (start..=end)
            .map(|line| raw_block_line(block, source, starts, line))
            .collect();
    }

    // `Content` nodes reveal inline markers only while active; everything else
    // always hides them.
    let text_reveal = if strategy == EchoStrategy::Content {
        active.unwrap_or_else(|| Selection::caret(usize::MAX))
    } else {
        Selection::caret(usize::MAX)
    };
    let mut lines = match &block.kind {
        BlockKind::CodeBlock(_) => code_lines(block, source, starts, start, end, active),
        BlockKind::Table if block.table.is_some() => table_lines(block, count),
        BlockKind::Heading(_) => {
            let mut lines = heading_lines(block, source, count, text_reveal);
            // The underline's marks only show while the block is being edited;
            // idle rows draw a thin rule under the heading instead.
            if active.is_some() {
                show_setext_underline(block, source, starts, start, &mut lines);
            }
            lines
        }
        // HTML is shown verbatim in a code card.
        BlockKind::Html => (start..=end)
            .map(|line| {
                let (line_start, content_end, _) = line_bounds(source, starts, line);
                raw_line(source, line_start, content_end, code_style(), false)
            })
            .collect(),
        // Front matter is YAML metadata, so its keys and delimiters are toned
        // instead of being painted as one flat code run.
        BlockKind::FrontMatter => front_matter_lines(source, starts, start, end),
        BlockKind::Image(info) => image_lines(info, count),
        BlockKind::Rule => Vec::new(),
        _ if block.quote_depth > 0 => quote_lines(block, source, count, text_reveal),
        _ => paragraph_lines(block, source, count, text_reveal),
    };

    // A checked task item reads as completed: GitHub-style strike-through on
    // the content. The marker prefixes are inserted after this pass, so the
    // checkbox itself never gets struck.
    if block
        .list_marker
        .as_ref()
        .is_some_and(|m| m.checked == Some(true))
    {
        for line in &mut lines {
            for piece in &mut line.pieces {
                if !matches!(piece.tone, Tone::Bullet | Tone::Task) {
                    piece.style.strikethrough = true;
                }
            }
        }
    }

    if let Some(marker) = &block.list_marker {
        if let Some(first) = lines.first_mut() {
            // Quote nesting is drawn as a block visual, so the bullet is simply
            // the first piece of the line.
            // The marker plus any indentation before it is structure: a caret
            // on any of those bytes belongs to the content after the prefix.
            let (line_start, line_end, _) = line_bounds(source, starts, start);
            let item_start = (line_start + quote_prefix_len(&source[line_start..line_end]))
                .min(marker.source.start);
            let prefix = list_prefix(marker, block.list_depth);
            shift_runs(first, prefix.len());
            first.pieces.insert(
                0,
                Piece {
                    display: prefix,
                    source: item_start..marker.source.end,
                    style: InlineStyle::default(),
                    tone: if marker.checked.is_some() {
                        Tone::Task
                    } else {
                        Tone::Bullet
                    },
                    atomic: true,
                },
            );
        }
        // Continuation lines of a list item align with its content column,
        // which follows the width of the rendered marker (`10. ` is wider than
        // `• `), not a fixed two spaces per level.
        let indent = " ".repeat(list_prefix(marker, block.list_depth).chars().count());
        for (offset, line) in lines.iter_mut().enumerate().skip(1) {
            // Each continuation indent maps to its own source line, so the
            // mapping stays monotonic and vertical movement can cross lines.
            let anchor = starts
                .get(start + offset)
                .copied()
                .unwrap_or(block.range.start);
            shift_runs(line, indent.len());
            line.pieces.insert(
                0,
                Piece {
                    display: indent.clone(),
                    source: anchor..anchor,
                    style: InlineStyle::default(),
                    tone: Tone::Plain,
                    atomic: true,
                },
            );
        }
    } else if block.list_depth > 0
        && (matches!(block.kind, BlockKind::Paragraph | BlockKind::Heading(_))
            || block.quote_depth > 0)
    {
        // A continuation block inside a list keeps the list's indentation: it
        // sits at the item's content column, one marker per open list.
        let indent = "  ".repeat(block.list_depth);
        if let Some(first) = lines.first_mut() {
            shift_runs(first, indent.len());
            first.pieces.insert(
                0,
                Piece {
                    display: indent,
                    source: block.range.start..block.range.start,
                    style: InlineStyle::default(),
                    tone: Tone::Plain,
                    atomic: true,
                },
            );
        }
    }

    // Quote text steps in past the nesting rules, which are drawn inside the
    // band rather than in the page margin. Two spaces per level clear a rule
    // and its pitch; the depth marker keeps nested quotes readable. The blank
    // stand-in covers the hidden `>` markers, so a caret on them lands on the
    // content, never before the band.
    if block.quote_depth > 0 && matches!(block.kind, BlockKind::Paragraph | BlockKind::Heading(_)) {
        let indent = " ".repeat(block.quote_depth * 2);
        for (offset, line) in lines.iter_mut().enumerate() {
            let (line_start, line_end, _) = line_bounds(source, starts, start + offset);
            let markers =
                (line_start + quote_prefix_len(&source[line_start..line_end])).min(line_end);
            shift_runs(line, indent.len());
            line.pieces.insert(
                0,
                Piece {
                    display: indent.clone(),
                    source: line_start..markers,
                    style: InlineStyle::default(),
                    tone: Tone::QuoteMark,
                    atomic: true,
                },
            );
        }
    }

    // A card hugs the prose column now, so its contents move in from the
    // card's edge: one cell of padding keeps glyphs off the rounded fill, and
    // a block nested in a quote also clears the rules drawn inside its band.
    if card_contains_text(block, source) {
        let pad = " ".repeat(block.quote_depth + 1);
        for (offset, line) in lines.iter_mut().enumerate() {
            if line.pieces.iter().all(|piece| piece.display.is_empty()) {
                continue;
            }
            let anchor = starts
                .get(start + offset)
                .copied()
                .unwrap_or(block.range.start);
            shift_runs(line, pad.len());
            line.pieces.insert(
                0,
                Piece {
                    display: pad.clone(),
                    source: anchor..anchor,
                    style: InlineStyle::default(),
                    tone: Tone::Plain,
                    atomic: true,
                },
            );
        }
    }

    fit_lines(lines, count)
}

/// The byte offset just past exactly `depth` leading blockquote markers of a
/// line. Used for code content, where a `>` that belongs to the code must not
/// be mistaken for another quote level.
fn quote_prefix_bytes(line: &str, depth: usize) -> usize {
    let bytes = line.as_bytes();
    let mut index = 0;
    for _ in 0..depth {
        let mut cursor = index;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if cursor >= bytes.len() || bytes[cursor] != b'>' {
            break;
        }
        cursor += 1;
        if cursor < bytes.len() && bytes[cursor] == b' ' {
            cursor += 1;
        }
        index = cursor;
    }
    index
}

/// The byte offset just past the leading blockquote markers of a line.
fn quote_prefix_len(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut index = 0;
    loop {
        let mut cursor = index;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if cursor < bytes.len() && bytes[cursor] == b'>' {
            cursor += 1;
            if cursor < bytes.len() && bytes[cursor] == b' ' {
                cursor += 1;
            }
            index = cursor;
        } else {
            break;
        }
    }
    index
}

fn paragraph_lines(block: &Block, source: &str, count: usize, reveal: Selection) -> Vec<Line> {
    let projection = project(block, source, reveal);
    fit_lines(projection_lines(&projection), count)
}

fn heading_lines(block: &Block, source: &str, count: usize, reveal: Selection) -> Vec<Line> {
    let level = block.heading_level().unwrap_or(1);
    // Headings render with their `#` run hidden unless the node is active
    // (`Content`), in which case the caller passes the real selection so the
    // marker and any inline markers under the caret can be seen. The heading
    // face, colour and accent bar stay on while editing.
    let projection = project(block, source, reveal);
    let mut lines = projection_lines(&projection);
    for line in &mut lines {
        for piece in &mut line.pieces {
            if piece.style.syntax {
                continue;
            }
            piece.style.bold = true;
            piece.tone = Tone::Heading(level);
        }
    }
    fit_lines(lines, count)
}

/// Replace the fitted row holding a setext underline with the marks as they
/// were written (`===`, `---`), toned like syntax.
///
/// The underline lives on its own source line, so hiding it would leave an
/// empty row that cannot be edited; the heading keeps its rendered face above
/// the marks, the way Typora shows a setext heading.
fn show_setext_underline(
    block: &Block,
    source: &str,
    starts: &[usize],
    start: usize,
    lines: &mut [Line],
) {
    let Some(line) = setext_underline(block, starts) else {
        return;
    };
    let Some(slot) = line
        .checked_sub(start)
        .and_then(|offset| lines.get_mut(offset))
    else {
        return;
    };
    let (line_start, content_end, _) = line_bounds(source, starts, line);
    let mut marks = Line::default();
    marks.pieces.push(Piece {
        display: source[line_start..content_end].to_owned(),
        source: line_start..content_end,
        style: syntax_style(),
        tone: Tone::Plain,
        atomic: false,
    });
    *slot = marks;
}

fn quote_lines(block: &Block, source: &str, count: usize, reveal: Selection) -> Vec<Line> {
    let projection = project(block, source, reveal);
    // The quote band, left rules and padding are block visuals; the text itself
    // stays flush with the content column so wrapped rows align with the first
    // row instead of hanging back to the page margin.
    fit_lines(projection_lines(&projection), count)
}

fn image_lines(info: &ImageInfo, count: usize) -> Vec<Line> {
    // The bitmap sits on the reserved rows above; this row is the image's own
    // source line, kept as a quiet caption so the block can still be clicked
    // and edited without showing `![alt](url)` next to the rendered picture.
    let label = if info.alt.trim().is_empty() {
        info.url.clone()
    } else {
        info.alt.clone()
    };
    let mut line = Line::default();
    line.pieces.push(Piece {
        display: label,
        source: info.source.clone(),
        style: image_style(),
        tone: Tone::Plain,
        atomic: true,
    });
    fit_lines(vec![line], count)
}

/// Resolve a Markdown image URL against the document folder. Only plain local
/// paths are supported; remote and inline-data URLs keep the placeholder.
fn resolve_image_path(base_dir: &Path, url: &str) -> Option<PathBuf> {
    let url = url.trim();
    let url = url
        .strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'))
        .unwrap_or(url);
    if url.is_empty() {
        return None;
    }
    let lower = url.to_ascii_lowercase();
    if lower.contains("://") || lower.starts_with("data:") {
        return None;
    }
    let path = Path::new(url);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    };
    let resolved = joined.canonicalize().ok()?;
    resolved.is_file().then_some(resolved)
}

/// The intrinsic size of an image file, cached so typing never re-reads it.
type SizeCache = OnceLock<Mutex<HashMap<PathBuf, Option<(u32, u32)>>>>;

fn image_size(path: &Path) -> Option<(u32, u32)> {
    static CACHE: SizeCache = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(sizes) = cache.lock()
        && let Some(size) = sizes.get(path)
    {
        return *size;
    }
    let size = ::image::image_dimensions(path).ok();
    if let Ok(mut sizes) = cache.lock() {
        sizes.insert(path.to_path_buf(), size);
    }
    size
}

/// How many display rows an image needs at the nominal content width.
fn image_line_count((width, height): (u32, u32)) -> usize {
    if width == 0 || height == 0 {
        return 0;
    }
    const NOMINAL_WIDTH: f32 = 720.0;
    let target = NOMINAL_WIDTH * height as f32 / width as f32;
    let rows = (target / line_height_px()).round() as usize;
    rows.clamp(2, 24)
}

fn code_lines(
    block: &Block,
    source: &str,
    starts: &[usize],
    start: usize,
    end: usize,
    active: Option<Selection>,
) -> Vec<Line> {
    // The scanner keeps state across lines, so it has to see the content lines
    // in order; fence lines are skipped and never feed it.
    let language = match &block.kind {
        BlockKind::CodeBlock(info) => info.language.as_deref(),
        _ => None,
    };
    let mut highlighter = crate::highlight::Highlighter::new(language);

    // The fence line carries the language, which is the only editable fence
    // data. It stays hidden except while the caret is inside the language bytes
    // (or on the bare fence of an untagged block): then the opener row echoes
    // just the language name so it edits like ordinary text.
    let caret_line = active.map(|selection| line_of(starts, selection.head.min(source.len())));
    let label = match &block.kind {
        BlockKind::CodeBlock(info) => Some(code_label_info(block, source, info)),
        _ => None,
    };
    let fence_edited = active.is_some_and(|selection| {
        let head = selection.head.min(source.len());
        match &label {
            Some((text, true, range)) => !text.is_empty() || head == range.start,
            Some((_, false, range)) => range.start <= head && head <= range.end,
            None => false,
        }
    });
    // CommonMark strips up to the opening fence's indentation from every
    // content line. Without it a fenced block nested in a list stays shifted
    // right inside its card. Indented blocks have no fence; their content is
    // defined as the line minus exactly four structural spaces.
    let fenced = matches!(&block.kind, BlockKind::CodeBlock(info) if info.fenced);
    let fence_indent = if fenced {
        let (opener_start, opener_end, _) = line_bounds(source, starts, start);
        let anchor = (opener_start
            + quote_prefix_bytes(&source[opener_start..opener_end], block.quote_depth))
        .min(opener_end);
        source[anchor..opener_end]
            .bytes()
            .take_while(|byte| *byte == b' ')
            .count()
    } else {
        4
    };

    let lines: Vec<Line> = (start..=end)
        .map(|line| {
            let (line_start, content_end, _) = line_bounds(source, starts, line);
            let is_fence = block.prefix.iter().any(|prefix| {
                prefix.kind == PrefixKind::Fence
                    && prefix.range.start <= line_start
                    && line_start < prefix.range.end
            });
            if is_fence {
                if line == start {
                    if fence_edited {
                        // A tagged opener shows only its language, mapped one
                        // to one, so the badge edits like ordinary text. An
                        // untagged one still needs the fence glyphs for an
                        // insertion point.
                        if let Some((text, false, range)) = &label
                            && !text.is_empty()
                        {
                            let mut rendered = Line::default();
                            rendered.pieces.push(Piece {
                                display: text.clone(),
                                source: range.clone(),
                                style: code_style(),
                                tone: Tone::Plain,
                                atomic: false,
                            });
                            return rendered;
                        }
                        // Echo the fence without the quote markers so the
                        // editable row lines up with the code, just like
                        // content rows.
                        let anchor = (line_start
                            + quote_prefix_bytes(
                                &source[line_start..content_end],
                                block.quote_depth,
                            ))
                        .min(content_end);
                        return raw_line(source, anchor, content_end, code_style(), false);
                    }
                    return Line::default();
                }
                // The closing fence is inside the card's footer padding; show it
                // only while its own row carries the caret.
                if caret_line == Some(line) {
                    let anchor = (line_start
                        + quote_prefix_bytes(&source[line_start..content_end], block.quote_depth))
                    .min(content_end);
                    return raw_line(source, anchor, content_end, code_style(), false);
                }
                return Line::default();
            }
            // Inside a blockquote every code line still carries its `> `
            // markers in the source. They are structure, not code: hide exactly
            // the block's own markers so a code line that starts with `>` keeps
            // its own glyph.
            let mut anchor = (line_start
                + quote_prefix_bytes(&source[line_start..content_end], block.quote_depth))
            .min(content_end);
            let strip = source[anchor..content_end]
                .bytes()
                .take_while(|byte| *byte == b' ')
                .count()
                .min(fence_indent);
            anchor += strip;
            let content = &source[anchor..content_end];
            let mut line = raw_line(source, anchor, content_end, InlineStyle::default(), false);
            for (range, kind) in highlighter.line(content) {
                let tone = match kind {
                    crate::highlight::Kind::Comment => Tone::CodeComment,
                    crate::highlight::Kind::Keyword => Tone::CodeKeyword,
                    crate::highlight::Kind::String => Tone::CodeString,
                    crate::highlight::Kind::Number => Tone::CodeNumber,
                };
                line.runs.push((
                    range,
                    Run {
                        style: InlineStyle::default(),
                        tone,
                    },
                ));
            }
            line
        })
        .collect();

    lines
}

/// Approximate width of a short label in the editor's monospace face. ASCII
/// takes roughly 0.62 em, CJK and other wide glyphs a full em.
fn label_width(text: &str, size: f32) -> f32 {
    text.chars()
        .map(|c| if c.is_ascii() { size * 0.62 } else { size })
        .sum()
}

/// How much larger than body text each heading level is drawn.
///
/// The editor's text engine has a single global font size, so headings are
/// painted separately with `fill_text`. The scales stay inside the body line
/// box so a heading never collides with the lines above or below it.
fn heading_scale(level: u8) -> f32 {
    match level {
        1 => 1.38,
        2 => 1.28,
        3 => 1.18,
        4 => 1.10,
        5 => 1.05,
        _ => 1.0,
    }
}

/// The size at which a heading line can be drawn across `available` pixels, or
/// `None` when even a readable size would not fit. A line that does not fit is
/// left to the engine at body size, so long headings degrade to plain text
/// instead of clipping or overlapping their neighbours.
fn heading_draw_size(text: &str, level: u8, available: f32) -> Option<f32> {
    let units = label_width(text, 1.0);
    if units <= 0.0 || available <= 0.0 {
        return None;
    }
    let ui = ui();
    let size = (ui.font_size * heading_scale(level)).min(available / units);
    (size >= ui.font_size * 0.85).then_some(size)
}

/// The x scale of the heading line covering `y`, `1.0` for ordinary lines.
/// `y` is measured from the top of the text, like the engine's coordinates.
/// Looking the line up by its stored top avoids rounding a fractional pointer
/// position onto the next line, which would miss the heading's scale.
fn heading_scale_at_y(headings: &[(u8, f32, usize, f32)], y: f32) -> f32 {
    let line_height = line_height_px();
    headings
        .iter()
        .find(|(_, top, _, _)| y >= *top - 0.5 && y < *top + line_height - 0.5)
        .map_or(1.0, |entry| entry.3)
}

/// Display lines whose heading text the renderer paints itself.
///
/// This mirrors [`heading_draw_size`] exactly: the engine hides a line's glyphs
/// only when the renderer can draw the replacement at a readable size, so a
/// heading too long for the column stays visible at body size.
fn scaled_heading_lines(projected: &Projected, available: f32) -> Vec<bool> {
    let mut hidden = vec![false; projected.line_starts.len()];
    for &(start, end, visual) in &projected.blocks {
        let BlockVisual::Heading(level) = visual else {
            continue;
        };
        for line in start..=end.min(hidden.len().saturating_sub(1)) {
            let text = projected.line(line);
            if text.trim().is_empty() {
                continue;
            }
            if heading_draw_size(text, level, available).is_some() {
                hidden[line] = true;
            }
        }
    }
    hidden
}

/// Approximate monospace width of a character: East Asian wide/fullwidth
/// characters occupy two cells.
fn char_width(c: char) -> usize {
    match c as u32 {
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE10..=0xFE19
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// The display width of a string in monospace cells.
fn text_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// Render a table as a flat, borderless cell grid: padded cells joined by a
/// `│` that paints nothing but keeps caret mapping, with the header band and
/// underline drawn as block visuals. One display line per source row.
fn table_lines(block: &Block, count: usize) -> Vec<Line> {
    let Some(table) = &block.table else {
        return vec![Line::default(); count];
    };

    let columns = table
        .rows
        .iter()
        .map(|row| row.cells.len())
        .max()
        .unwrap_or(0);

    let mut widths = vec![0usize; columns];
    for row in &table.rows {
        for (index, cell) in row.cells.iter().enumerate() {
            widths[index] = widths[index].max(text_width(&cell.text));
        }
    }

    let mut lines = Vec::with_capacity(count);
    // A bold header whose text falls back to CJK is set in a different face
    // whose advance is wider than two ASCII cells, which visibly drifts the
    // `│` grid away from the data rows. Keep the bold face only when the
    // header is pure ASCII; otherwise the band and rule carry the emphasis and
    // the text stays on the regular (column-accurate) face.
    let header_wide = table.rows.first().is_some_and(|row| {
        row.cells
            .iter()
            .any(|cell| text_width(&cell.text) > cell.text.chars().count())
    });

    for row in 0..count {
        let mut line = Line::default();
        if row == 1 {
            // The source delimiter row is drawn by `BlockVisual::TableRule` as
            // a real hairline; the display row itself stays empty.
        } else {
            let data = if row == 0 { 0 } else { row - 1 };
            if let Some(data) = table.rows.get(data) {
                for (index, &width) in widths.iter().enumerate() {
                    if index > 0 {
                        // Map the separator to the source bytes between the two
                        // cells, so caret movement crosses it instead of
                        // collapsing onto a zero-length anchor.
                        let prev_end = data
                            .cells
                            .get(index - 1)
                            .map_or(block.range.start, |cell| cell.range.end);
                        let next_start = data
                            .cells
                            .get(index)
                            .map_or(prev_end, |cell| cell.range.start)
                            .max(prev_end);
                        line.pieces.push(Piece {
                            display: " │ ".to_owned(),
                            source: prev_end..next_start,
                            style: syntax_style(),
                            tone: Tone::TableSeparator,
                            atomic: true,
                        });
                    }
                    match data.cells.get(index) {
                        Some(cell) => {
                            let tone = if row == 0 {
                                Tone::TableHeader { wide: header_wide }
                            } else {
                                Tone::Plain
                            };
                            let padding = width.saturating_sub(text_width(&cell.text));
                            // Honor the GFM alignment markers: `:--` right,
                            // `:-:` center, otherwise left.
                            let (left, right) = match table.alignments.get(index) {
                                Some(Alignment::Right) => (padding, 0),
                                Some(Alignment::Center) => (padding / 2, padding - padding / 2),
                                _ => (0, padding),
                            };
                            if left > 0 {
                                line.pieces.push(Piece {
                                    display: " ".repeat(left),
                                    source: cell.range.start..cell.range.start,
                                    style: InlineStyle::default(),
                                    tone: Tone::Plain,
                                    atomic: true,
                                });
                            }
                            if cell.spans.is_empty() {
                                if !cell.text.is_empty() {
                                    line.pieces.push(Piece {
                                        display: cell.text.clone(),
                                        source: cell.range.clone(),
                                        style: InlineStyle::default(),
                                        tone,
                                        atomic: false,
                                    });
                                }
                            } else {
                                // Each styled run keeps its own source range, so
                                // inline markup stays styled *and* the caret maps
                                // back to the bytes that produced it.
                                for span in &cell.spans {
                                    line.pieces.push(Piece {
                                        display: span.text.clone(),
                                        source: span.source.clone(),
                                        style: span.style,
                                        tone,
                                        atomic: span.atomic,
                                    });
                                }
                            }
                            if right > 0 {
                                line.pieces.push(Piece {
                                    display: " ".repeat(right),
                                    source: cell.range.end..cell.range.end,
                                    style: InlineStyle::default(),
                                    tone: Tone::Plain,
                                    atomic: true,
                                });
                            }
                        }
                        None => {
                            let end = data
                                .cells
                                .last()
                                .map_or(block.range.start, |cell| cell.range.end);
                            push_atomic(&mut line, &" ".repeat(width), end..end);
                        }
                    }
                }
                // Two cells of inner padding on both sides: the card spans the
                // whole prose column, so without it the edge cells would touch
                // the border. The leading pad is a structural prefix, which
                // keeps a caret on the card's edge from parking before the
                // first cell.
                if let Some(first) = data.cells.first() {
                    line.pieces.insert(
                        0,
                        Piece {
                            display: "  ".to_owned(),
                            source: first.range.start..first.range.start,
                            style: syntax_style(),
                            tone: Tone::TablePad,
                            atomic: true,
                        },
                    );
                }
                if let Some(last) = data.cells.last() {
                    line.pieces.push(Piece {
                        display: "  ".to_owned(),
                        source: last.range.end..last.range.end,
                        style: InlineStyle::default(),
                        tone: Tone::Plain,
                        atomic: true,
                    });
                }
            }
        }
        lines.push(line);
    }
    lines
}

/// Append one display line (plus its terminating newline) to the projection.
fn append_line(
    text: &mut String,
    map: &mut Vec<MapSeg>,
    runs: &mut Vec<(std::ops::Range<usize>, Run)>,
    line: &Line,
    newline: Option<usize>,
) {
    let base = text.len();
    for piece in &line.pieces {
        if piece.display.is_empty() {
            continue;
        }
        let start = text.len();
        text.push_str(&piece.display);
        let end = text.len();
        if !piece.style.is_plain() || piece.tone != Tone::Plain {
            runs.push((
                start..end,
                Run {
                    style: piece.style,
                    tone: piece.tone,
                },
            ));
        }
        map.push(MapSeg {
            display: start..end,
            source: piece.source.clone(),
            atomic: piece.atomic,
            prefix: matches!(
                piece.tone,
                Tone::QuoteMark | Tone::Bullet | Tone::Task | Tone::TablePad
            ),
            task: piece.tone == Tone::Task,
        });
    }
    let line_end = text.len();
    for (range, run) in &line.runs {
        let start = (base + range.start).min(line_end);
        let end = (base + range.end).min(line_end);
        if start < end {
            runs.push((start..end, *run));
        }
    }
    if let Some(newline) = newline {
        let start = text.len();
        text.push('\n');
        map.push(MapSeg {
            display: start..start + 1,
            source: newline..newline + 1,
            atomic: false,
            prefix: false,
            task: false,
        });
    }
}

/// A rendered list prefix: bullet, ordered number, or task checkbox.
fn list_prefix(marker: &ListMarker, depth: usize) -> String {
    let depth = depth.max(1);
    let indent = "  ".repeat(depth.saturating_sub(1));
    let bullet = match (&marker.kind, marker.checked) {
        (_, Some(true)) => "☑".to_owned(),
        (_, Some(false)) => "☐".to_owned(),
        (ListKind::Ordered(number), _) => number.clone(),
        (ListKind::Bullet(_), _) => match depth {
            0 | 1 => "•".to_owned(),
            2 => "◦".to_owned(),
            _ => "▪".to_owned(),
        },
    };
    format!("{indent}{bullet} ")
}

/// A highlighter that paints the projection's inline styles.
///
/// `Highlighter` requires `'static`, so the runs are owned.
struct StyleHighlighter {
    runs: Vec<(std::ops::Range<usize>, Run)>,
    line_starts: Vec<usize>,
    /// Display lines the renderer paints itself (scaled headings). The engine
    /// still lays them out but must not paint their glyphs.
    hidden: Vec<bool>,
    current: usize,
}

impl Highlighter for StyleHighlighter {
    type Settings = ();
    type Highlight = Run;
    type Iterator<'a>
        = std::vec::IntoIter<(std::ops::Range<usize>, Run)>
    where
        Self: 'a;

    fn new(_settings: &()) -> Self {
        Self {
            runs: Vec::new(),
            line_starts: Vec::new(),
            hidden: Vec::new(),
            current: 0,
        }
    }

    fn update(&mut self, _settings: &()) {}

    fn change_line(&mut self, line: usize) {
        self.current = line;
    }

    fn current_line(&self) -> usize {
        self.current
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        let index = self.current;
        let start = self.line_starts.get(index).copied().unwrap_or(0);
        let end = start + line.len();
        self.current += 1;
        let hidden = self.hidden.get(index).copied().unwrap_or(false);

        let mut out = Vec::new();
        for (run, highlight) in &self.runs {
            if run.end <= start || run.start >= end {
                continue;
            }
            let from = run.start.max(start) - start;
            let to = run.end.min(end) - start;
            if from < to {
                let highlight = if hidden {
                    let level = match highlight.tone {
                        Tone::Heading(level) => level,
                        _ => 1,
                    };
                    Run {
                        tone: Tone::HeadingScaled(level),
                        ..*highlight
                    }
                } else {
                    *highlight
                };
                out.push((from..to, highlight));
            }
        }
        out.into_iter()
    }
}

/// The font used to draw task checkboxes. In the editor's font stack `☐` and
/// `☑` fall back to faces with different advance widths (Consolas links them
/// at 23px vs 31px), which would shift the text after the box when a task is
/// toggled; `Segoe UI Symbol` draws both with one width.
fn task_box_font() -> Option<Font> {
    #[cfg(target_os = "windows")]
    {
        Some(Font::with_name("Segoe UI Symbol"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        // No known equal-width pair off Windows; inherit the editor font so
        // the behaviour matches the previous rendering.
        None
    }
}

/// Map a styled run to a renderer format.
fn format_style(run: &Run) -> Format<Font> {
    let style = &run.style;
    let ui = ui();

    match run.tone {
        // The renderer paints the heading itself at a level-dependent size
        // (`fill_text`); the engine's copy only reserves the line and keeps
        // caret/hit-test geometry exact, so it stays invisible.
        Tone::HeadingScaled(_) => {
            return Format {
                color: Some(Color::TRANSPARENT),
                font: None,
            };
        }
        // The pipe between table cells only exists for caret mapping; the flat
        // style keeps its cell advance but paints no grid line.
        Tone::TableSeparator => {
            return Format {
                color: Some(Color::TRANSPARENT),
                font: None,
            };
        }
        Tone::Heading(level) => {
            let index = (level.saturating_sub(1) as usize).min(ui.heading.len() - 1);
            let mut font = ui.font;
            font.weight = Weight::Bold;
            return Format {
                color: Some(ui.heading[index]),
                font: Some(font),
            };
        }
        Tone::Bullet => {
            return Format {
                color: Some(ui.editor.bullet),
                font: None,
            };
        }
        Tone::Task => {
            // The checkbox glyphs fall back per character in the editor's font
            // stack (Consolas advances ☐ by 23px but ☑ by 31px), so toggling a
            // task would shift the text after the box. Pin the whole prefix to
            // a face where both boxes share one advance width.
            return Format {
                color: Some(ui.editor.bullet),
                font: task_box_font(),
            };
        }
        Tone::CodeComment => {
            return Format {
                color: Some(ui.editor.code_comment),
                font: None,
            };
        }
        Tone::CodeKeyword => {
            return Format {
                color: Some(ui.editor.code_keyword),
                font: None,
            };
        }
        Tone::CodeString => {
            return Format {
                color: Some(ui.editor.code_string),
                font: None,
            };
        }
        Tone::CodeNumber => {
            return Format {
                color: Some(ui.editor.code_number),
                font: None,
            };
        }
        Tone::QuoteMark | Tone::TableHeader { .. } | Tone::TablePad | Tone::Plain => {}
    }

    if style.syntax {
        return Format {
            color: Some(ui.editor.syntax),
            font: None,
        };
    }
    if style.image {
        return Format {
            color: Some(ui.editor.image),
            font: None,
        };
    }
    if style.code {
        return Format {
            color: Some(ui.editor.code),
            font: Some(ui.font),
        };
    }
    if style.link {
        return Format {
            color: Some(ui.editor.link),
            font: None,
        };
    }
    if style.math {
        // Math is shown in the code accent but keeps a proportional italic
        // face: LaTeX reads as math, while the colour sets it apart from prose
        // the same way inline code is set apart.
        let mut font = ui.font;
        font.style = iced::font::Style::Italic;
        if style.bold {
            font.weight = Weight::Bold;
        }
        return Format {
            color: Some(ui.editor.code),
            font: Some(font),
        };
    }
    if style.footnote {
        // A footnote reference is a jump to its definition, so it borrows the
        // link colour; the superscript glyph itself already marks it.
        return Format {
            color: Some(ui.editor.link),
            font: None,
        };
    }

    // A CJK header is drawn on the regular face: its bold fallback would drift
    // the `│` grid, so the band and rule mark the row instead and the text is
    // only brightened.
    if run.tone == (Tone::TableHeader { wide: true }) {
        return Format {
            color: Some(ui.editor.bold),
            font: None,
        };
    }
    let header = run.tone == (Tone::TableHeader { wide: false });
    let mut font = ui.font;
    let mut changed = header;
    if header {
        font.weight = Weight::Bold;
    }
    if style.bold {
        font.weight = Weight::Bold;
        changed = true;
    }
    if style.italic {
        changed = true;
    }

    if changed {
        Format {
            // A monospace face often lacks a bold variant, so brighten it too.
            // Table headers stay on the normal colour so the header band reads
            // as the emphasis instead of turning every cell white.
            color: if style.italic && !header {
                Some(ui.editor.emphasis)
            } else if style.bold && !header {
                Some(ui.editor.bold)
            } else {
                None
            },
            font: Some(font),
        }
    } else {
        Format::default()
    }
}

/// A one-shot keyboard request from the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusRequest {
    /// Hand the keyboard back to the document.
    Focus,
    /// Drop the caret, e.g. when another document opens.
    Blur,
}

/// A source editor widget.
pub struct Editor<'a, AppMessage> {
    doc: &'a Document,
    projected: &'a Projected,
    /// The find matches to highlight; empty while the find bar is closed.
    /// Owned (not borrowed): the element outlives the frame that builds it.
    /// Resolved by the app (and memoised there), so the editor never scans.
    find: Vec<std::ops::Range<usize>>,
    /// One-shot ask from the app: scroll back to the caret on the next layout.
    reveal: &'a Cell<bool>,
    /// One-shot ask from the app: take or drop the keyboard.
    focus_request: &'a Cell<Option<FocusRequest>>,
    /// While the find input holds the keyboard, the editor must not act on
    /// key events: every widget sees every event, so this flag is the only
    /// thing keeping typing out of the document.
    find_keys: &'a Cell<bool>,
    /// The width of the text column.
    measure: Measure,
    on_message: Box<dyn Fn(Message) -> AppMessage + 'a>,
}

impl<'a, AppMessage> Editor<'a, AppMessage> {
    /// Create an editor that renders `doc` through `projected`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        doc: &'a Document,
        projected: &'a Projected,
        find: Vec<std::ops::Range<usize>>,
        reveal: &'a Cell<bool>,
        focus_request: &'a Cell<Option<FocusRequest>>,
        find_keys: &'a Cell<bool>,
        measure: Measure,
        on_message: impl Fn(Message) -> AppMessage + 'a,
    ) -> Self {
        Self {
            doc,
            projected,
            find,
            reveal,
            focus_request,
            find_keys,
            measure,
            on_message: Box::new(on_message),
        }
    }

    fn publish(&self, shell: &mut Shell<'_, AppMessage>, message: Message) {
        shell.publish((self.on_message)(message));
    }

    fn edit_insert(&self, shell: &mut Shell<'_, AppMessage>, text: &str) {
        let selection = self.doc.selection();
        let transaction = Transaction::replace(selection.range(), text, EditKind::Insert);
        self.publish(shell, Message::Edit(transaction));
    }

    fn edit_backspace(&self, shell: &mut Shell<'_, AppMessage>) {
        let selection = self.doc.selection();
        let transaction = if selection.is_caret() {
            let end = selection.head;
            let start = self.doc.buffer().prev_grapheme(end);
            Transaction::delete(start..end)
        } else {
            Transaction::delete(selection.range())
        };
        self.publish(shell, Message::Edit(transaction));
    }

    fn edit_delete(&self, shell: &mut Shell<'_, AppMessage>) {
        let selection = self.doc.selection();
        let transaction = if selection.is_caret() {
            let start = selection.head;
            let end = self.doc.buffer().next_grapheme(start);
            Transaction::delete(start..end)
        } else {
            Transaction::delete(selection.range())
        };
        self.publish(shell, Message::Edit(transaction));
    }

    /// Indent (or outdent) every line the selection touches.
    fn indent_lines(&self, shell: &mut Shell<'_, AppMessage>, outdent: bool) {
        if let Some(transaction) =
            indent_transaction(self.doc.text(), self.doc.selection(), outdent)
        {
            self.publish(shell, Message::Edit(transaction));
        }
    }

    /// Wrap the selection in an inline marker, or unwrap it when it is already
    /// wrapped.
    fn wrap_inline(&self, shell: &mut Shell<'_, AppMessage>, kind: Inline) {
        if let Some(transaction) = inline_transaction(self.doc.text(), self.doc.selection(), kind) {
            self.publish(shell, Message::Edit(transaction));
        }
    }

    /// Complete a fence line that is still being typed into an empty, closed
    /// code block, leaving the caret on the blank content line inside it.
    ///
    /// Without this, Enter just inserts a newline: the typed opener then either
    /// swallows the fence of a neighbouring block or leaves the caret with
    /// nowhere valid to type. Returns `true` when it published the edit.
    fn close_fence_line(&self, shell: &mut Shell<'_, AppMessage>) -> bool {
        let Some(line_start) = self.doc.typing_line() else {
            return false;
        };
        let text = self.doc.text();
        let Some(rest) = text.get(line_start..) else {
            return false;
        };
        let head = self.doc.selection().head;
        let line_end = line_start + rest.find('\n').unwrap_or(rest.len());
        if head != line_end {
            return false;
        }
        let Some((fence, count)) = fence_line(&text[line_start..line_end]) else {
            return false;
        };
        let closer = fence.to_string().repeat(count.max(3));
        let transaction = Transaction::new(
            vec![Edit::replace(head..head, format!("\n\n{closer}"))],
            Selection::caret(head + 1),
            EditKind::Structural,
        );
        self.publish(shell, Message::Edit(transaction));
        true
    }

    fn move_cursor(
        &self,
        state: &mut State,
        shell: &mut Shell<'_, AppMessage>,
        motion: editor::Motion,
        extend: bool,
    ) {
        let selection = self.doc.selection();
        self.sync_engine(&mut state.engine, selection);

        // Rendered decorations may occupy display columns that map back to the
        // same source byte (table padding, separators, quote bars). Letting the
        // engine move one column at a time would publish an unchanged source
        // selection, and the next layout would snap the caret back, so the
        // caret would appear stuck. Step through the display until the source
        // position actually advances in the requested direction.
        if matches!(motion, editor::Motion::Left | editor::Motion::Right) {
            let projected = self.projected;
            let text = projected.text();
            let mut display = projected.display_byte(state.engine.cursor().position);
            let forward = matches!(motion, editor::Motion::Right);
            let mut target = None;
            while let Some(next) = step_display(text, display, forward) {
                display = next;
                let candidate = projected.display_to_source(next);
                if (forward && candidate > selection.head)
                    || (!forward && candidate < selection.head)
                {
                    target = Some(candidate);
                    break;
                }
                if next == 0 || next >= text.len() {
                    break;
                }
            }
            if let Some(head) = target {
                let selection = if extend {
                    Selection::new(selection.anchor, head)
                } else {
                    Selection::caret(head)
                };
                self.publish(shell, Message::Select(selection));
            }
            return;
        }

        let projected = self.projected;
        let vertical = matches!(motion, editor::Motion::Up | editor::Motion::Down);
        let mut attempts = 0usize;
        loop {
            let before = state.engine.cursor().position;
            state.engine.perform(if extend {
                editor::Action::Select(motion)
            } else {
                editor::Action::Move(motion)
            });

            // cosmic-text can leave the cursor on the same byte when moving
            // vertically from a soft-wrap boundary (Up and/or Down become
            // no-ops). Nudge one character sideways and retry so the caret can
            // leave the wrapped line instead of appearing stuck.
            if !extend && vertical {
                let after = state.engine.cursor().position;
                if projected.display_byte(after) == projected.display_byte(before) {
                    let has_target = match motion {
                        editor::Motion::Down => before.line + 1 < projected.line_starts.len(),
                        editor::Motion::Up => before.line > 0,
                        _ => false,
                    };
                    if !has_target {
                        break;
                    }
                    let nudge = if matches!(motion, editor::Motion::Down) {
                        editor::Motion::Right
                    } else {
                        editor::Motion::Left
                    };
                    state.engine.perform(editor::Action::Move(nudge));
                    state.engine.perform(editor::Action::Move(motion));
                }
            }

            attempts += 1;
            if !vertical || attempts >= 64 {
                break;
            }
            // A rendered bitmap reserves blank display rows that hold no source
            // byte. Movement across them must keep going until the source head
            // actually changes, otherwise the next layout snaps the caret back
            // to where it started.
            let head =
                projected.display_to_source(projected.display_byte(state.engine.cursor().position));
            if head != selection.head {
                break;
            }
        }

        let projected = self.projected;
        let cursor = state.engine.cursor();
        let head = projected.display_to_source(projected.display_byte(cursor.position));
        let selection = match cursor.selection {
            Some(anchor) => Selection::new(
                projected.display_to_source(projected.display_byte(anchor)),
                head,
            ),
            None => Selection::caret(head),
        };
        self.publish(shell, Message::Select(selection));
    }

    fn sync_engine(&self, engine: &mut TextEngine, selection: Selection) {
        let projected = self.projected;
        let head = projected.position(projected.source_to_display(selection.head));
        if selection.is_caret() {
            // `move_to(selection: None)` does not clear an existing cosmic-text
            // selection. Without this, a grid probe or an earlier drag can leave
            // a highlighted range behind a plain caret (a single click would
            // appear to select a chunk of text).
            engine.perform(editor::Action::Move(editor::Motion::DocumentStart));
            engine.move_to(Cursor {
                position: head,
                selection: None,
            });
        } else {
            engine.move_to(Cursor {
                position: head,
                selection: Some(projected.position(projected.source_to_display(selection.anchor))),
            });
        }
    }
}

/// Internal widget state cached in the widget tree.
struct State {
    engine: TextEngine,
    text: String,
    /// The runs the engine was last highlighted with. Comparing them lets a
    /// frame skip the full restyle when the projection is unchanged.
    styled_runs: Vec<(std::ops::Range<usize>, Run)>,
    /// Set when a whole-document swap deferred its style pass to the next
    /// frame, so that frame knows to finish it.
    restyle_pending: bool,
    /// Which document the live engine belongs to, so switching away can stash
    /// it and switching back can restore it.
    current_doc: Option<PathBuf>,
    /// Layouts of documents that were open recently, most recent last.
    cached_docs: Vec<(PathBuf, DocCache)>,
    /// The font and box the engine was last shaped for, so resizing or a theme
    /// change triggers a reshape and nothing else does.
    layout_font: Font,
    layout_size: f32,
    layout_width: f32,
    layout_height: f32,
    focused: bool,
    /// Whether the caret owned the keyboard when the window lost focus, so
    /// returning to the window restores it only in that case.
    restore_focus: bool,
    /// The IME composition preview, drawn by the runtime over the caret.
    preedit: Option<(String, Option<Range<usize>>)>,
    dragging: bool,
    drag_anchor: usize,
    /// Vertical scroll offset, in logical pixels.
    scroll: f32,
    /// Set when the caret moved, so the next layout keeps it in view.
    follow_caret: bool,
    /// Set alongside `follow_caret` by a find reveal: scroll the caret to the
    /// middle of the viewport instead of only bringing it into view. Taken by
    /// the layout that consumes it, so a later plain caret motion never
    /// centres by accident.
    center_caret: bool,
    /// The active scrollbar drag, if any.
    scrollbar: Option<ScrollbarDrag>,
    /// The previous press: its instant, the source byte it hit and how many
    /// presses landed there in a row. Two select a word, three a line.
    last_press: Option<(Instant, usize, u8)>,
    /// Whether Ctrl is held. The wheel event does not carry modifiers, so the
    /// keyboard event keeps this up to date for the zoom shortcut.
    ctrl: bool,
    /// Total height of the wrapped text, in logical pixels.
    content_px: f32,
    /// Block decorations, resolved against the wrapped layout.
    visuals: Vec<(BlockVisual, f32, f32)>,
    /// Hairlines between a table's data rows: `(visual index, top)`. The header
    /// keeps its band and underline instead of a row of its own.
    table_rules: Vec<(usize, f32)>,
    /// Heading lines painted by the renderer at their own size:
    /// `(level, top, display line index, painted x scale)`. The scale is the
    /// heading size over the base size: the engine lays the line out at the
    /// base size, so caret and selection coordinates on it need the same
    /// scale to land on the painted glyphs.
    headings: Vec<(u8, f32, usize, f32)>,
    /// Pre-resolved lines to draw through struck-through text.
    strikes: Vec<Rectangle>,
    /// Pre-resolved backgrounds behind inline code.
    code_chips: Vec<Rectangle>,
    /// Pre-resolved backgrounds behind `==highlighted==` text.
    highlights: Vec<Rectangle>,
    /// Pre-resolved underlines below link text.
    underlines: Vec<Rectangle>,
    /// Pre-resolved language tags of fenced code blocks, drawn at the card's
    /// bottom-right. Their rectangles double as click targets for editing the
    /// name in place.
    lang_hits: Vec<LangHit>,
    /// Pre-resolved find-match rectangles, `(rect, is_current)`.
    find_hits: Vec<(Rectangle, bool)>,
}

/// A clickable language tag drawn over a code card.
#[derive(Clone, Debug)]
struct LangHit {
    rect: Rectangle,
    /// The language bytes, selected when the badge is clicked.
    source: std::ops::Range<usize>,
    text: String,
}

/// A scrollbar drag in progress.
#[derive(Clone, Copy, Debug)]
struct ScrollbarDrag {
    /// The vertical offset of the grab point inside the thumb.
    grab: f32,
    /// The absolute y of the track.
    track_y: f32,
    /// The distance the thumb can travel.
    travel: f32,
    /// The maximum scroll the drag maps to.
    max_scroll: f32,
}

impl State {
    fn new() -> Self {
        Self {
            engine: TextEngine::with_text(""),
            text: String::new(),
            focused: false,
            restore_focus: false,
            preedit: None,
            dragging: false,
            drag_anchor: 0,
            scroll: 0.0,
            follow_caret: true,
            center_caret: false,
            scrollbar: None,
            last_press: None,
            ctrl: false,
            styled_runs: Vec::new(),
            restyle_pending: false,
            current_doc: None,
            cached_docs: Vec::new(),
            layout_font: Font::default(),
            layout_size: 0.0,
            layout_width: 0.0,
            layout_height: 0.0,
            content_px: line_height_px(),
            visuals: Vec::new(),
            table_rules: Vec::new(),
            headings: Vec::new(),
            strikes: Vec::new(),
            code_chips: Vec::new(),
            highlights: Vec::new(),
            underlines: Vec::new(),
            lang_hits: Vec::new(),
            find_hits: Vec::new(),
        }
    }
}

impl<AppMessage> Widget<AppMessage, iced::Theme, Renderer> for Editor<'_, AppMessage> {
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::new())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        // A reveal request is one-shot: consume it before the caret span is
        // computed so the viewport follows the match we are about to select.
        // Reveals come from find navigation, which reads best centred.
        if self.reveal.replace(false) {
            state.follow_caret = true;
            state.center_caret = true;
        }
        // Switching documents must not re-shape every line again. Stash the
        // layout of the document being left, then restore the one being
        // opened (or clear the engine for a first visit).
        let identity = self.doc.path().map(std::path::Path::to_path_buf);
        if state.current_doc != identity {
            if let Some(previous) = state.current_doc.take() {
                state.remember(previous);
            }
            state.current_doc = identity;
            if let Some(path) = state.current_doc.clone() {
                state.restore(&path);
            }
        }

        let display = self.projected.text();
        let bounds = limits.max();
        let ui = ui();

        // Soft-wrap long lines so the text never spills past the viewport. The
        // engine is given a very tall box so it lays out (and shapes) every
        // line; scrolling stays under this widget's control.
        let padding = content_padding(bounds.width, self.measure.width());
        let engine_size = Size::new(
            (bounds.width - padding * 2.0 - ui.metrics.scrollbar_gutter).max(1.0),
            LAYOUT_HEIGHT,
        );

        // Shaping a whole document is the single most expensive thing the
        // editor does, so it must not run on frames that changed nothing
        // visible. The engine still holds the last layout: a blink, a hover or
        // a caret move must not pay for it again, or the event queue backs up
        // and clicks feel seconds late.
        let text_changed = state.text != display;
        let restyle = state.styled_runs.as_slice() != self.projected.runs.as_slice();
        let reshape = text_changed
            || state.layout_font != ui.font
            || state.layout_size != ui.font_size
            || state.layout_width != engine_size.width
            || state.layout_height != engine_size.height;

        // Opening a file replaces the whole document. Restyling the visible
        // lines costs as much as shaping them, so a whole-document swap paints
        // the plain text first and restyles on the next frame (the blink timer
        // guarantees one within 530ms). Small edits keep both passes in one
        // frame, so typing never flashes unstyled text.
        let defer_style =
            text_changed && !state.restyle_pending && changed_ratio(&state.text, display) > 0.5;

        // Heading lines the renderer paints itself at a scaled size. The engine
        // keeps their layout but not their glyphs, so the two must agree.
        let hidden_headings = scaled_heading_lines(self.projected, engine_size.width);

        if text_changed {
            state.engine = TextEngine::with_text(display);
            state.text = display.to_owned();
        }

        if reshape || restyle {
            state.engine.update(
                engine_size,
                ui.font,
                Pixels(ui.font_size),
                line_height(),
                Wrapping::WordOrGlyph,
                &mut PlainText,
            );

            if defer_style {
                state.restyle_pending = true;
            } else {
                // Paint the projection's inline styles (bold/italic/code/link/syntax).
                let mut highlighter = StyleHighlighter {
                    runs: self.projected.runs.clone(),
                    line_starts: self.projected.line_starts.clone(),
                    hidden: hidden_headings.clone(),
                    current: 0,
                };
                state
                    .engine
                    .highlight(ui.font, &mut highlighter, format_style);

                state.styled_runs.clone_from(&self.projected.runs);
                state.restyle_pending = false;
            }

            state.layout_font = ui.font;
            state.layout_size = ui.font_size;
            state.layout_width = engine_size.width;
            state.layout_height = engine_size.height;
        } else if state.restyle_pending {
            let mut highlighter = StyleHighlighter {
                runs: self.projected.runs.clone(),
                line_starts: self.projected.line_starts.clone(),
                hidden: hidden_headings.clone(),
                current: 0,
            };
            state
                .engine
                .highlight(ui.font, &mut highlighter, format_style);

            state.styled_runs.clone_from(&self.projected.runs);
            state.restyle_pending = false;
        }

        let selection = self.doc.selection();
        self.sync_engine(&mut state.engine, selection);

        let lh = line_height_px();

        // Resolve the caret's wrapped position before probing, because probes
        // move the engine cursor around.
        let caret_span = if state.follow_caret {
            Some(caret_span(&state.engine, self.projected, selection, lh))
        } else {
            None
        };

        // Resolve block decorations and the total content height against the
        // wrapped layout. Probing moves the engine cursor, and a live range
        // selection would make every probe report the selection's own line —
        // collapsing all decorations onto it. Clear the selection first, then
        // restore the caret once the probes are done.
        let saved_cursor = state.engine.cursor();
        state
            .engine
            .perform(editor::Action::Move(editor::Motion::DocumentStart));
        let line_count = self.projected.line_starts.len();
        let mut visuals = Vec::with_capacity(self.projected.blocks.len());
        state.headings.clear();
        state.table_rules.clear();
        for &(start, end, visual) in &self.projected.blocks {
            // The closing fence row of a code block is blank: its text is
            // hidden. Letting the card cover that whole row makes the block
            // end with an empty line. Stop the card at the last content line
            // and keep only a sliver of footer padding instead.
            let mut span_end = end;
            let mut footer = 0.0;
            if visual == BlockVisual::Code
                && span_end > start
                && self.projected.card_fences.contains(&span_end)
            {
                span_end -= 1;
                footer = lh * 0.55;
            }
            let mut top = probe_line(
                &mut state.engine,
                Position {
                    line: start.min(line_count - 1),
                    column: 0,
                },
            );
            let bottom = if span_end + 1 < line_count {
                probe_line(
                    &mut state.engine,
                    Position {
                        line: span_end + 1,
                        column: 0,
                    },
                )
            } else {
                let last = line_count - 1;
                probe_line(
                    &mut state.engine,
                    Position {
                        line: last,
                        column: self.display_line_len(last),
                    },
                ) + lh
            };
            let mut height = ((bottom - top).max(lh) + footer).max(lh);
            // A card with no language badge spends its whole opener row on
            // blank padding. Trim that row down to the footer height so an
            // unlabelled block has equal space above and below its code.
            if visual == BlockVisual::Code
                && footer > 0.0
                && self.projected.code_card_is_headerless(start, end)
            {
                let trim = lh - footer;
                top += trim;
                height -= trim;
            }
            visuals.push((visual, top, height));

            if visual == BlockVisual::Table {
                // Hairlines between data rows. `start + 2` is the first data
                // row, so separators begin at `start + 3` and never double the
                // header underline that closes the band.
                for line in (start + 3)..=end.min(line_count - 1) {
                    let line_top = probe_line(&mut state.engine, Position { line, column: 0 });
                    state.table_rules.push((visuals.len() - 1, line_top));
                }
            }

            // Remember where the renderer must paint a scaled heading line.
            if let BlockVisual::Heading(level) = visual {
                for line in start..=end.min(line_count - 1) {
                    if hidden_headings.get(line).copied().unwrap_or(false) {
                        let text = self.projected.line(line);
                        let Some(size) = heading_draw_size(text, level, engine_size.width) else {
                            continue;
                        };
                        let line_top = probe_line(&mut state.engine, Position { line, column: 0 });
                        state
                            .headings
                            .push((level, line_top, line, size / ui.font_size));
                    }
                }
            }
        }
        state.visuals = visuals;

        let last = line_count - 1;
        state.content_px = probe_line(
            &mut state.engine,
            Position {
                line: last,
                column: self.display_line_len(last),
            },
        ) + lh;

        // Language tags are UI chrome, not text: they sit as a small badge at
        // the card's top-left, in the otherwise-blank fence row. The fence row
        // echoes the raw fence while its caret is on it, so the badge yields to
        // that editable text.
        state.lang_hits.clear();
        for label in &self.projected.code_labels {
            // A block without a language gets no header chrome at all: no
            // placeholder badge, just the code. Only a real language name is
            // shown as a badge, and only while its fence is not being edited.
            if label.editing || label.hint {
                continue;
            }
            let Some(index) = self
                .projected
                .blocks
                .iter()
                .position(|&(start, end, visual)| {
                    visual == BlockVisual::Code && start == label.from && end == label.to
                })
            else {
                continue;
            };
            let (_, top, _) = state.visuals[index];
            // A card nested in a quote is inset past the quote's left rules, so
            // the badge follows the card's left edge rather than the text's.
            let quote_depth = state
                .visuals
                .iter()
                .filter_map(|&(other, other_top, other_height)| match other {
                    BlockVisual::Quote(depth)
                        if other_top <= top + 0.5 && top < other_top + other_height =>
                    {
                        Some(depth)
                    }
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            let inset = quote_inset(quote_depth);
            let text = label.text.clone();
            let font_size = (ui.font_size * 0.78).round();
            let chip_h = (lh - 8.0).max(15.0);
            let chip_w = label_width(&text, font_size) + 12.0;
            // Text-origin coordinates: the card now starts at the text column.
            let x = inset + 7.0;
            let y = top + 4.0;
            state.lang_hits.push(LangHit {
                rect: Rectangle::new(Point::new(x, y), Size::new(chip_w, chip_h)),
                source: label.source.clone(),
                text,
            });
        }

        // Resolve inline-code chips, link underlines and struck-through runs
        // into drawable rectangles. The text engine supports none of them, so
        // all are painted by this widget: chips and underlines under the text,
        // strike lines over it. Language tags were resolved above as chrome.
        state.strikes.clear();
        state.code_chips.clear();
        state.highlights.clear();
        state.underlines.clear();
        let code_visuals: Vec<(usize, usize)> = self
            .projected
            .blocks
            .iter()
            .filter(|(_, _, visual)| {
                matches!(
                    visual,
                    BlockVisual::Code | BlockVisual::FrontMatter | BlockVisual::Math
                )
            })
            .map(|(start, end, _)| (*start, *end))
            .collect();
        for (range, run) in &self.projected.runs {
            if range.start >= range.end {
                continue;
            }
            let in_code_card = || {
                code_visuals.iter().any(|(start, end)| {
                    let line = line_of(&self.projected.line_starts, range.start);
                    *start <= line && line <= *end
                })
            };
            if run.style.highlight && !in_code_card() {
                let start = self.projected.position(range.start);
                let end = self.projected.position(range.end);
                if start.line != end.line || start.column != end.column {
                    state.engine.move_to(Cursor {
                        position: end,
                        selection: Some(start),
                    });
                    if let editor::Selection::Range(rectangles) = state.engine.selection() {
                        for rect in rectangles {
                            state.highlights.push(Rectangle::new(
                                Point::new(rect.x - 1.0, rect.y + 1.0),
                                Size::new(rect.width + 2.0, (rect.height - 2.0).max(1.0)),
                            ));
                        }
                    }
                }
            }
            if (run.style.code || run.style.math) && !in_code_card() {
                let start = self.projected.position(range.start);
                let end = self.projected.position(range.end);
                if start.line != end.line || start.column != end.column {
                    state.engine.move_to(Cursor {
                        position: end,
                        selection: Some(start),
                    });
                    if let editor::Selection::Range(rectangles) = state.engine.selection() {
                        for rect in rectangles {
                            let chip = Rectangle::new(
                                Point::new(rect.x - 2.0, rect.y + 1.0),
                                Size::new(rect.width + 4.0, (rect.height - 2.0).max(1.0)),
                            );
                            state.code_chips.push(chip);
                        }
                    }
                }
            }
            if run.style.link && !run.style.code && !run.style.image {
                let start = self.projected.position(range.start);
                let end = self.projected.position(range.end);
                if start.line != end.line || start.column != end.column {
                    state.engine.move_to(Cursor {
                        position: end,
                        selection: Some(start),
                    });
                    if let editor::Selection::Range(rectangles) = state.engine.selection() {
                        for rect in rectangles {
                            state.underlines.push(Rectangle::new(
                                Point::new(rect.x, rect.y + rect.height - 2.0),
                                Size::new(rect.width.max(1.0), 1.0),
                            ));
                        }
                    }
                }
            }
            if !run.style.strikethrough {
                continue;
            }
            let start = self.projected.position(range.start);
            let end = self.projected.position(range.end);
            if start.line == end.line && start.column == end.column {
                continue;
            }
            state.engine.move_to(Cursor {
                position: end,
                selection: Some(start),
            });
            if let editor::Selection::Range(rectangles) = state.engine.selection() {
                for rect in rectangles {
                    state.strikes.push(Rectangle::new(
                        Point::new(rect.x, rect.y + rect.height * 0.55 - 0.5),
                        Size::new(rect.width.max(1.0), 1.0),
                    ));
                }
            }
        }

        // Resolve find matches into drawable rectangles, capped so a huge
        // query cannot stall the layout pass.
        state.find_hits.clear();
        if !self.find.is_empty() {
            let current = crate::find::find_current(&self.find, self.doc.selection());
            // Cap the rectangles so a huge query cannot stall the layout
            // pass, but never at the cost of the current match: stepping
            // past the cap must still highlight where the selection is.
            let cap = FIND_MAX.max(current.map_or(0, |index| index + 1));
            for (index, range) in self.find.iter().enumerate().take(cap) {
                if index >= FIND_MAX && Some(index) != current {
                    continue;
                }
                let start = self
                    .projected
                    .position(self.projected.source_to_display(range.start));
                let end = self
                    .projected
                    .position(self.projected.source_to_display(range.end));
                if start.line == end.line && start.column == end.column {
                    continue;
                }
                state.engine.move_to(Cursor {
                    position: end,
                    selection: Some(start),
                });
                if let editor::Selection::Range(rectangles) = state.engine.selection() {
                    let is_current = current == Some(index);
                    for rect in rectangles {
                        state.find_hits.push((
                            Rectangle::new(
                                Point::new(rect.x, rect.y),
                                Size::new(rect.width, rect.height),
                            ),
                            is_current,
                        ));
                    }
                }
            }
        }

        // The probe selections above must not survive: `move_to` with
        // `selection: None` does not clear an existing cosmic-text range, which
        // would leave a chunk of text highlighted after a plain click.
        state
            .engine
            .perform(editor::Action::Move(editor::Motion::DocumentStart));
        state.engine.move_to(saved_cursor);

        // Keep the caret in view after cursor motions and edits.
        if let Some((top, bottom)) = caret_span {
            state.follow_caret = false;
            let visible = (bounds.height
                - ui.metrics.content_padding_top
                - ui.metrics.content_padding_bottom)
                .max(lh);
            if std::mem::take(&mut state.center_caret) {
                // A find reveal parks the match in the middle of the
                // viewport; the clamp below bounds it at both ends.
                state.scroll = ((top + bottom) * 0.5 - visible * 0.5).max(0.0);
            } else if top < state.scroll {
                state.scroll = top;
            } else if bottom > state.scroll + visible {
                state.scroll = bottom - visible;
            }
        }

        state.scroll = state
            .scroll
            .clamp(0.0, scroll_limit(bounds.height, state.content_px));

        layout::Node::new(bounds)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let ui = ui();
        let metrics = ui.metrics;
        let line_height = line_height_px();
        let scroll = state.scroll;
        let padding = content_padding(bounds.width, self.measure.width());
        let text_origin = Point::new(
            bounds.x + padding,
            bounds.y + metrics.content_padding_top - scroll,
        );
        let translation = text_origin - Point::ORIGIN;

        renderer.with_layer(bounds, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    ..renderer::Quad::default()
                },
                ui.editor.background,
            );

            // Block visuals: rounded cards, quote bands and rules. Their
            // positions come from the wrapped layout, so they stay glued to
            // the text even when lines wrap. Every decoration stays inside the
            // prose column; only a heading's accent bar may spill past it.
            let base_x = bounds.x + padding;
            let base_width = (bounds.width - 2.0 * padding - metrics.scrollbar_gutter).max(0.0);
            for (index, &(visual, top, height)) in state.visuals.iter().enumerate() {
                let y = bounds.y + metrics.content_padding_top + top - scroll;
                if height <= 0.0 || y + height < bounds.y || y > bounds.y + bounds.height {
                    continue;
                }

                // A card/rule nested in a quote is inset past the quote's left
                // rules, so the nesting stays visible instead of being painted
                // over by the card.
                let quote_depth = if matches!(visual, BlockVisual::Quote(_)) {
                    0
                } else {
                    state
                        .visuals
                        .iter()
                        .filter_map(|&(other, other_top, other_height)| match other {
                            BlockVisual::Quote(depth)
                                if other_top <= top + 0.5 && top < other_top + other_height =>
                            {
                                Some(depth)
                            }
                            _ => None,
                        })
                        .max()
                        .unwrap_or(0)
                };
                let inset = quote_inset(quote_depth);
                let card_x = base_x + inset;
                let card_width = (base_width - inset).max(0.0);

                match visual {
                    BlockVisual::Code => {
                        fill_card(
                            renderer,
                            Rectangle::new(Point::new(card_x, y), Size::new(card_width, height)),
                            ui.editor.card_bg,
                        );
                    }
                    BlockVisual::FrontMatter => {
                        fill_card(
                            renderer,
                            Rectangle::new(Point::new(card_x, y), Size::new(card_width, height)),
                            ui.editor.card_bg,
                        );
                        // Metadata is not code: a short accent stripe on the
                        // left marks the card, while code cards stay unbranded.
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(
                                    Point::new(card_x + 1.0, y + 6.0),
                                    Size::new(2.5, (height - 12.0).max(1.0)),
                                ),
                                border: Border {
                                    radius: Radius::from(1.5),
                                    ..Border::default()
                                },
                                ..renderer::Quad::default()
                            },
                            ui.shell.accent,
                        );
                    }
                    BlockVisual::Table => {
                        let card =
                            Rectangle::new(Point::new(card_x, y), Size::new(card_width, height));
                        fill_card(renderer, card, ui.editor.card_bg);
                        // A slightly lighter band behind the header row. It also
                        // covers the delimiter row below it: that row has to keep
                        // a display line of its own (one line per source line), so
                        // without it the table shows a blank strip between the
                        // header and the first row.
                        let header = Rectangle::new(
                            Point::new(card.x + 1.0, card.y + 1.0),
                            Size::new(
                                (card.width - 2.0).max(0.0),
                                (height - 2.0).min(line_height * 2.0),
                            ),
                        );
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: header,
                                border: Border {
                                    radius: Radius {
                                        top_left: 7.0,
                                        top_right: 7.0,
                                        ..Radius::default()
                                    },
                                    ..Border::default()
                                },
                                ..renderer::Quad::default()
                            },
                            ui.editor.table_header_bg,
                        );

                        // Flat table style: no vertical grid. Data rows are
                        // parted by hairlines, starting below the header band's
                        // underline (`start + 3` is the second data row).
                        for &(table, rule_top) in &state.table_rules {
                            if table != index {
                                continue;
                            }
                            let left = card.x + 1.0;
                            let right = card.x + card.width - 1.0;
                            if right <= left {
                                continue;
                            }
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle::new(
                                        Point::new(
                                            left,
                                            bounds.y + metrics.content_padding_top + rule_top
                                                - scroll,
                                        ),
                                        Size::new(right - left, 1.0),
                                    ),
                                    ..renderer::Quad::default()
                                },
                                ui.editor.table_rule,
                            );
                        }
                    }
                    BlockVisual::TableRule => {
                        // The underline closes the header band, which covers the
                        // delimiter row: the rule sits on the band's bottom edge
                        // so the header reads as one block.
                        let left = card_x + 1.0;
                        let right = card_x + card_width - 1.0;
                        let rule = Rectangle::new(
                            Point::new(left, y + (height - 1.0).max(0.0)),
                            Size::new((right - left).max(0.0), 1.0),
                        );
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: rule,
                                ..renderer::Quad::default()
                            },
                            ui.editor.table_rule,
                        );
                    }
                    BlockVisual::Quote(depth) => {
                        let band =
                            Rectangle::new(Point::new(card_x, y), Size::new(card_width, height));
                        let radius = (metrics.card_radius * 0.5).max(2.0);
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: band,
                                border: Border {
                                    radius: Radius::from(radius),
                                    ..Border::default()
                                },
                                ..renderer::Quad::default()
                            },
                            ui.editor.quote_bg,
                        );
                        // One thin rule per nesting level, spaced well apart so
                        // two levels read as two rules instead of one thick bar.
                        // Deeper rules fade a little, which keeps a nested quote
                        // readable. The text never paints a bar glyph, so wrapped
                        // rows stay aligned with the first row instead of
                        // hanging back to the page margin.
                        let width = 2.0;
                        let pitch = 6.5;
                        for level in 0..depth.max(1) {
                            let x = card_x + 2.0 + level as f32 * pitch;
                            let mut color = ui.editor.quote_bar;
                            color.a *= 0.82_f32.powi(level as i32);
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle::new(
                                        Point::new(x, y + radius * 0.5),
                                        Size::new(width, (height - radius).max(1.0)),
                                    ),
                                    border: Border {
                                        radius: Radius::from(width * 0.5),
                                        ..Border::default()
                                    },
                                    ..renderer::Quad::default()
                                },
                                color,
                            );
                        }
                    }
                    BlockVisual::Heading(level) => {
                        // The level is carried by the glyph size (painted as an
                        // overlay) and reinforced by a left accent bar whose
                        // width and colour both step down from H1 to H6. The
                        // bar is the one decoration allowed outside the column.
                        let index = (level.saturating_sub(1) as usize).min(ui.heading.len() - 1);
                        let width = (5.0 - index as f32 * 0.6).max(2.0);
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(
                                    Point::new(base_x - 12.0 + inset, y + 3.0),
                                    Size::new(width, (height - 6.0).max(1.0)),
                                ),
                                border: Border {
                                    radius: Radius::from(width * 0.5),
                                    ..Border::default()
                                },
                                ..renderer::Quad::default()
                            },
                            ui.heading[index],
                        );
                    }
                    BlockVisual::HeadingUnderline(level) => {
                        // Idle only: the marks are hidden, so the underline
                        // reads as a thin rule under the heading text.
                        let index = (level.saturating_sub(1) as usize).min(ui.heading.len() - 1);
                        let mut color = ui.heading[index];
                        color.a *= 0.55;
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(
                                    Point::new(card_x + 4.0, y + 1.0),
                                    Size::new((card_width - 8.0).max(1.0), 1.5),
                                ),
                                ..renderer::Quad::default()
                            },
                            color,
                        );
                    }
                    BlockVisual::Math => {
                        fill_card(
                            renderer,
                            Rectangle::new(Point::new(card_x, y), Size::new(card_width, height)),
                            ui.editor.code_bg,
                        );
                    }
                    BlockVisual::Image(index) => {
                        let Some(spec) = self.projected.images.get(index) else {
                            continue;
                        };
                        let card =
                            Rectangle::new(Point::new(card_x, y), Size::new(card_width, height));
                        fill_card(renderer, card, ui.editor.card_bg);

                        let (width, pixels) = spec.size;
                        if width == 0 || pixels == 0 {
                            continue;
                        }
                        // The caption line at the bottom belongs to the text
                        // engine; the bitmap gets the rows above it.
                        let area = Rectangle::new(
                            Point::new(card.x + 10.0, card.y + 10.0),
                            Size::new(
                                (card.width - 20.0).max(1.0),
                                (card.height - line_height - 20.0).max(1.0),
                            ),
                        );
                        if area.height <= 1.0 {
                            continue;
                        }
                        let scale = (area.width / width as f32).min(area.height / pixels as f32);
                        let draw_size = Size::new(width as f32 * scale, pixels as f32 * scale);
                        let destination = Rectangle::new(
                            Point::new(
                                area.x + (area.width - draw_size.width) * 0.5,
                                area.y + (area.height - draw_size.height) * 0.5,
                            ),
                            draw_size,
                        );
                        renderer.draw_image(
                            IcedImage::new(ImageHandle::from_path(spec.path.clone())),
                            destination,
                            bounds.intersection(viewport).unwrap_or(bounds),
                        );
                    }
                    BlockVisual::Rule => {
                        let rule = Rectangle::new(
                            Point::new(card_x, y + height * 0.5 - 0.5),
                            Size::new(card_width, 1.0),
                        );
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: rule,
                                ..renderer::Quad::default()
                            },
                            ui.editor.rule,
                        );
                    }
                }
            }

            // Current-line band: a tint behind the caret's own line. Unlike the
            // block cards it spans the whole editor row, since it marks the
            // active line rather than an object. It sits over the cards but
            // under the text, and belongs to the focused editor, like the
            // caret.
            if state.focused
                && let editor::Selection::Caret(position) = state.engine.selection()
            {
                let mut band_color = ui.editor.selection;
                band_color.a *= 0.3;
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            Point::new(bounds.x, position.y + translation.y),
                            Size::new(bounds.width, line_height),
                        ),
                        ..renderer::Quad::default()
                    },
                    band_color,
                );
            }

            // Highlighted `==text==` runs sit under the text like code chips.
            for highlight in &state.highlights {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: *highlight + translation,
                        border: Border {
                            radius: Radius::from(2.0),
                            ..Border::default()
                        },
                        ..renderer::Quad::default()
                    },
                    ui.editor.highlight,
                );
            }

            // Inline-code chips sit under the text.
            for chip in &state.code_chips {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: *chip + translation,
                        border: Border {
                            radius: Radius::from(3.0),
                            ..Border::default()
                        },
                        ..renderer::Quad::default()
                    },
                    ui.editor.code_bg,
                );
            }

            // Find matches sit under the text like code chips; the current one
            // gets a caret-coloured outline so it stands out beyond opacity.
            for (hit, is_current) in &state.find_hits {
                let mut color = ui.editor.selection;
                color.a *= if *is_current { 0.85 } else { 0.4 };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: *hit + translation,
                        border: Border {
                            radius: Radius::from(2.0),
                            ..Border::default()
                        },
                        ..renderer::Quad::default()
                    },
                    color,
                );
                if *is_current {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: *hit + translation,
                            border: Border {
                                color: ui.editor.caret,
                                width: 1.0,
                                radius: Radius::from(2.0),
                            },
                            ..renderer::Quad::default()
                        },
                        Color::TRANSPARENT,
                    );
                }
            }

            // Link underlines sit under the text; hovering the link strengthens
            // them to a full-height line.
            for underline in &state.underlines {
                let rect = *underline + translation;
                let hovered = cursor.is_over(rect);
                let mut color = ui.editor.link;
                if !hovered {
                    color.a *= 0.7;
                }
                let height = if hovered { 2.0 } else { rect.height };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(rect.position(), Size::new(rect.width, height)),
                        ..renderer::Quad::default()
                    },
                    color,
                );
            }

            // Selection bands sit over block cards and inline chips but under
            // the text, so selected glyphs keep their own colour.
            if let editor::Selection::Range(rectangles) = state.engine.selection() {
                for rectangle in rectangles {
                    // Heading lines are painted wider than the engine's
                    // base-size layout; stretch their highlight to match.
                    let scale = heading_scale_at_y(&state.headings, rectangle.y);
                    let highlight = Rectangle::new(
                        Point::new(
                            rectangle.x * scale + translation.x,
                            rectangle.y + translation.y,
                        ),
                        Size::new(rectangle.width * scale, rectangle.height),
                    );
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: highlight,
                            border: Border {
                                radius: Radius::from(2.0),
                                ..Border::default()
                            },
                            ..renderer::Quad::default()
                        },
                        ui.editor.selection,
                    );
                }
            }

            renderer.fill_editor(&state.engine, text_origin, ui.editor.text, *viewport);

            // Heading lines are painted here instead of by the engine: the text
            // engine has one global font size, so each level gets its own
            // `fill_text` at a scaled size. The engine's copy is transparent
            // (see `Tone::HeadingScaled`), which keeps wrapping, caret geometry
            // and hit-testing exact.
            let column_width = (bounds.width - padding * 2.0 - metrics.scrollbar_gutter).max(1.0);
            // A deferred restyle leaves the engine's text un-highlighted for one
            // frame; painting the overlay then would double every heading.
            if !state.restyle_pending {
                for &(level, top, line, scale) in &state.headings {
                    let text = self.projected.line(line);
                    if text.trim().is_empty() {
                        continue;
                    }
                    let y = text_origin.y + top;
                    if y + line_height < bounds.y || y > bounds.y + bounds.height {
                        continue;
                    }
                    let size = ui.font_size * scale;
                    let index = (level.saturating_sub(1) as usize).min(ui.heading.len() - 1);
                    let mut font = ui.font;
                    font.weight = Weight::Bold;
                    renderer.fill_text(
                        text::Text {
                            content: text.to_owned(),
                            bounds: Size::new(column_width, line_height),
                            size: Pixels(size),
                            line_height: LineHeight::Relative(1.0),
                            font,
                            align_x: text::Alignment::Left,
                            align_y: iced::alignment::Vertical::Center,
                            shaping: text::Shaping::Auto,
                            wrapping: Wrapping::None,
                        },
                        Point::new(text_origin.x, y + line_height * 0.5),
                        ui.heading[index],
                        *viewport,
                    );
                }
            }

            // Drawn strikethrough for `~~text~~` (the text engine has no
            // line-through format).
            for strike in &state.strikes {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: *strike + translation,
                        ..renderer::Quad::default()
                    },
                    ui.editor.strike,
                );
            }

            // A fenced code block's language tag sits at the card's top-left as
            // a small badge, in the blank fence row. It is chrome, not text, so
            // it never consumes a line and never fights the quote band's rules;
            // it paints above the card so nothing underneath cuts through it.
            for hit in &state.lang_hits {
                let rect = hit.rect + translation;
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: rect,
                        border: Border {
                            color: ui.editor.card_border,
                            width: 1.0,
                            radius: Radius::from(4.0),
                        },
                        ..renderer::Quad::default()
                    },
                    ui.editor.code_bg,
                );
                let color = ui.editor.code;
                // `fill_text` treats the position as the alignment anchor, so
                // centering means passing the chip's centre rather than its
                // top-left; otherwise the glyphs spill above and left of it.
                renderer.fill_text(
                    text::Text {
                        content: hit.text.clone(),
                        bounds: Size::new(rect.width, rect.height),
                        size: Pixels((ui.font_size * 0.78).round()),
                        line_height: LineHeight::Relative(1.0),
                        font: ui.font,
                        align_x: text::Alignment::Center,
                        align_y: iced::alignment::Vertical::Center,
                        shaping: text::Shaping::Auto,
                        wrapping: Wrapping::None,
                    },
                    rect.center(),
                    color,
                    bounds,
                );
            }

            if state.focused
                && let editor::Selection::Caret(position) = state.engine.selection()
            {
                // The caret blinks on a 1.06 s cycle, half on half off,
                // matching the cadence of desktop text fields. The
                // subscription only needs to repaint, so the phase lives
                // entirely here.
                let blink_on = (std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.subsec_millis())
                    % 1_060)
                    < 530;
                if blink_on {
                    // The engine's x uses base-size advances; a heading line
                    // is painted larger, so scale the caret onto the glyphs.
                    let scale = heading_scale_at_y(&state.headings, position.y);
                    let caret_x = position.x * scale;
                    // A soft glow behind the caret makes it easier to find.
                    let glow = Rectangle::new(
                        Point::new(caret_x + translation.x - 1.0, position.y + translation.y),
                        Size::new(3.0, line_height),
                    );
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: glow,
                            border: Border {
                                radius: Radius::from(1.5),
                                ..Border::default()
                            },
                            ..renderer::Quad::default()
                        },
                        ui.editor.caret_alpha(0.25),
                    );
                    let caret = Rectangle::new(
                        Point::new(caret_x + translation.x, position.y + translation.y),
                        Size::new(2.0, line_height),
                    );
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: caret,
                            border: Border {
                                radius: Radius::from(1.0),
                                ..Border::default()
                            },
                            ..renderer::Quad::default()
                        },
                        ui.editor.caret,
                    );
                }
            }

            // Scrollbar: a slim track with a rounded thumb.
            if let Some(bar) = scrollbar(bounds, scroll, state.content_px) {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: bar.track,
                        border: Border {
                            radius: Radius::from(metrics.scrollbar_width * 0.5),
                            ..Border::default()
                        },
                        ..renderer::Quad::default()
                    },
                    ui.editor.scroll_track,
                );
                let thumb_color = if state.scrollbar.is_some() || cursor.is_over(bar.thumb) {
                    ui.editor.scroll_thumb_active
                } else {
                    ui.editor.scroll_thumb
                };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: bar.thumb,
                        border: Border {
                            radius: Radius::from(metrics.scrollbar_width * 0.5),
                            ..Border::default()
                        },
                        ..renderer::Quad::default()
                    },
                    thumb_color,
                );
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, AppMessage>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();

        // One-shot requests from the app: a document opening drops the caret,
        // closing the find bar hands the keyboard back.
        if let Some(request) = self.focus_request.take() {
            match request {
                FocusRequest::Focus => state.focused = true,
                FocusRequest::Blur => {
                    state.focused = false;
                    state.preedit = None;
                    state.dragging = false;
                    state.scrollbar = None;
                }
            }
            shell.request_redraw();
        }

        // The runtime only honours an input method request during a redraw, so
        // the request has to be made here; one made while handling a click or a
        // key press is silently dropped. Sent every frame while focused so the
        // candidate window follows the caret, together with any composition
        // preview the runtime should draw over it.
        if matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            if self.find_keys.get() {
                // The find bar owns the keyboard and drives the IME itself.
            } else if state.focused {
                shell.request_input_method(&InputMethod::<String>::Enabled {
                    cursor: caret_rect(bounds, state, self.measure.width()),
                    purpose: Purpose::Normal,
                    preedit: state.preedit.as_ref().map(|(content, selection)| {
                        input_method::Preedit {
                            content: content.clone(),
                            selection: selection.clone(),
                            text_size: Some(Pixels(ui().font_size)),
                        }
                    }),
                });
            } else {
                shell.request_input_method(&InputMethod::<String>::Disabled);
            }
        }

        // Ctrl+wheel zooms the type, so the wheel needs the modifier state,
        // which arrives in its own event.
        if let Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) = &event {
            state.ctrl = modifiers.command();
        }

        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if cursor.is_over(bounds) {
                    if state.ctrl {
                        let amount = match delta {
                            mouse::ScrollDelta::Lines { y, .. } => y,
                            mouse::ScrollDelta::Pixels { y, .. } => y,
                        };
                        if *amount != 0.0 {
                            self.publish(shell, Message::AdjustFontSize(amount.signum()));
                            shell.capture_event();
                        }
                        return;
                    }
                    let lh = line_height_px();
                    let step = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => -y * lh * 3.0,
                        mouse::ScrollDelta::Pixels { y, .. } => -y,
                    };
                    let limit = scroll_limit(bounds.height, state.content_px);
                    state.scroll = (state.scroll + step).clamp(0.0, limit);
                    state.follow_caret = false;
                    shell.request_redraw();
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(point) = cursor.position_in(bounds) {
                    // Any press on the editor hands the keyboard back: the
                    // find input blurs itself on a click outside its bounds.
                    self.find_keys.set(false);
                    // The scrollbar takes precedence over text interaction.
                    if let Some(global) = cursor.position()
                        && let Some(bar) = scrollbar(bounds, state.scroll, state.content_px)
                    {
                        if bar.thumb.contains(global) {
                            state.scrollbar = Some(ScrollbarDrag {
                                grab: global.y - bar.thumb.y,
                                track_y: bar.track.y,
                                travel: (bar.track.height - bar.thumb.height).max(0.0),
                                max_scroll: bar.max_scroll,
                            });
                            shell.capture_event();
                            return;
                        }
                        if bar.track.contains(global) {
                            let drag = ScrollbarDrag {
                                grab: bar.thumb.height * 0.5,
                                track_y: bar.track.y,
                                travel: (bar.track.height - bar.thumb.height).max(0.0),
                                max_scroll: bar.max_scroll,
                            };
                            state.scrollbar = Some(drag);
                            state.follow_caret = false;
                            state.scroll = ((global.y - drag.track_y - drag.grab)
                                / drag.travel.max(1.0))
                            .clamp(0.0, 1.0)
                                * drag.max_scroll;
                            shell.request_redraw();
                            shell.capture_event();
                            return;
                        }
                    }

                    // A click on a code card's language tag edits the fence info
                    // in place, exactly like clicking the label used to.
                    let padding = content_padding(bounds.width, self.measure.width());
                    let content_point = Point::new(
                        point.x - padding,
                        point.y - ui().metrics.content_padding_top + state.scroll,
                    );
                    if let Some(hit) = state
                        .lang_hits
                        .iter()
                        .find(|hit| hit.rect.contains(content_point))
                        .cloned()
                    {
                        state.focused = true;
                        state.follow_caret = false;
                        let selection = if hit.source.is_empty() {
                            Selection::caret(hit.source.start)
                        } else {
                            Selection::new(hit.source.start, hit.source.end)
                        };
                        self.publish(shell, Message::Select(selection));
                        shell.capture_event();
                        return;
                    }

                    state.focused = true;
                    state.follow_caret = false;
                    let byte = self.hit_byte(state, point, bounds.width);
                    // Clicking a task box toggles it instead of moving the caret.
                    if let Some(at) = self
                        .projected
                        .task_at(self.projected.display_byte(state.engine.cursor().position))
                    {
                        self.publish(shell, Message::ToggleTask(at));
                        shell.capture_event();
                        return;
                    }

                    // Repeated presses on the same spot select a word, then a
                    // line. The source text is the selection's only source, so
                    // word boundaries come from the characters themselves.
                    let now = Instant::now();
                    let streak = match state.last_press {
                        Some((at, previous, count))
                            if previous == byte
                                && now.duration_since(at) < MULTI_CLICK_INTERVAL =>
                        {
                            count.saturating_add(1).min(3)
                        }
                        _ => 1,
                    };
                    state.last_press = Some((now, byte, streak));
                    if streak > 1 {
                        let text = self.doc.text();
                        let range = if streak == 2 {
                            word_range(text, byte)
                        } else {
                            line_range(text, byte)
                        };
                        state.dragging = true;
                        state.drag_anchor = range.start;
                        self.publish(
                            shell,
                            Message::Select(Selection::new(range.start, range.end)),
                        );
                        shell.capture_event();
                        return;
                    }

                    state.dragging = true;
                    state.drag_anchor = byte;
                    self.publish(shell, Message::Select(Selection::caret(byte)));
                    shell.capture_event();
                } else if state.focused {
                    // A press anywhere else takes the keyboard away, so the
                    // caret stops blinking until the document is clicked again.
                    state.focused = false;
                    state.preedit = None;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some(drag) = state.scrollbar {
                    let t = ((position.y - drag.track_y - drag.grab) / drag.travel.max(1.0))
                        .clamp(0.0, 1.0);
                    state.scroll = t * drag.max_scroll;
                    shell.request_redraw();
                    shell.capture_event();
                } else if state.dragging {
                    let local = Point::new(position.x - bounds.x, position.y - bounds.y);

                    // Auto-scroll when the pointer is dragged past an edge.
                    let over = if local.y < 0.0 {
                        local.y
                    } else if local.y > bounds.height {
                        local.y - bounds.height
                    } else {
                        0.0
                    };
                    if over != 0.0 {
                        let limit = scroll_limit(bounds.height, state.content_px);
                        state.scroll = (state.scroll + over).clamp(0.0, limit);
                        shell.request_redraw();
                    }

                    let byte = self.hit_byte(state, local, bounds.width);
                    self.publish(
                        shell,
                        Message::Select(Selection::new(state.drag_anchor, byte)),
                    );
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                // A drag (or scrollbar drag) that ends over the find bar:
                // the bar's release handler re-arms the keyboard, so hand it
                // back with a message, which the runtime processes after the
                // bar's. Re-stating the selection is a no-op for the
                // document; it exists to trip update's keyboard rule.
                if (state.dragging || state.scrollbar.is_some()) && !cursor.is_over(bounds) {
                    self.publish(shell, Message::Select(self.doc.selection()));
                }
                state.dragging = false;
                state.scrollbar = None;
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                text,
                modifiers,
                ..
            }) => {
                if !state.focused || self.find_keys.get() {
                    return;
                }

                state.follow_caret = true;

                match modified_key.as_ref() {
                    Key::Named(key::Named::Enter) => {
                        // Ctrl+Enter adds, Ctrl+Shift+Enter removes a structural
                        // line (table row or list item), because rendered blocks
                        // cannot expose their raw source for editing.
                        if modifiers.command() {
                            if modifiers.shift() {
                                self.publish(shell, Message::DeleteStructuralLine);
                            } else {
                                self.publish(shell, Message::InsertStructuralLine);
                            }
                            shell.capture_event();
                            return;
                        }
                        // A fence line still being typed becomes a real, empty
                        // card on Enter instead of a newline that would swallow
                        // the next block's fence.
                        if self.close_fence_line(shell) {
                            shell.capture_event();
                            return;
                        }
                        self.publish(shell, Message::Enter);
                        shell.capture_event();
                        return;
                    }
                    // Tab indents the selected lines (Shift+Tab outdents them)
                    // instead of moving focus: the source is the document, so
                    // nesting is plain leading whitespace.
                    Key::Named(key::Named::Tab) => {
                        self.indent_lines(shell, modifiers.shift());
                        shell.capture_event();
                        return;
                    }
                    Key::Named(key::Named::Backspace) => {
                        self.edit_backspace(shell);
                        shell.capture_event();
                        return;
                    }
                    Key::Named(key::Named::Delete) => {
                        self.edit_delete(shell);
                        shell.capture_event();
                        return;
                    }
                    _ => {}
                }

                if let Key::Named(named) = key.as_ref()
                    && let Some(motion) = motion_of(named, modifiers.command())
                {
                    self.move_cursor(state, shell, motion, modifiers.shift());
                    shell.capture_event();
                    return;
                }

                // Command shortcuts: toggle mode, save, save-as, open.
                if modifiers.command() {
                    match key.as_ref() {
                        Key::Character(c) if c.eq_ignore_ascii_case("m") => {
                            self.publish(shell, Message::ToggleMode);
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("z") => {
                            self.publish(
                                shell,
                                if modifiers.shift() {
                                    Message::Redo
                                } else {
                                    Message::Undo
                                },
                            );
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("y") => {
                            self.publish(shell, Message::Redo);
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("s") => {
                            self.publish(
                                shell,
                                if modifiers.shift() {
                                    Message::SaveAs
                                } else {
                                    Message::Save
                                },
                            );
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("o") => {
                            self.publish(shell, Message::Open);
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("n") => {
                            self.publish(shell, Message::NewDocument);
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("c") => {
                            let text = self.doc.selection_text();
                            if !text.is_empty() {
                                clipboard.write(ClipboardKind::Standard, text);
                            }
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("x") => {
                            if !self.doc.selection().is_caret() {
                                clipboard.write(ClipboardKind::Standard, self.doc.selection_text());
                                self.edit_backspace(shell);
                            }
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("v") => {
                            // An image on the clipboard wins over whatever text
                            // accompanies it, so a copied picture pastes as a
                            // file instead of its URL or alt text.
                            if crate::clipboard_image::has_image() {
                                self.publish(shell, Message::PasteImage);
                            } else if let Some(text) = clipboard.read(ClipboardKind::Standard)
                                && !text.is_empty()
                            {
                                state.follow_caret = true;
                                self.edit_insert(shell, &text);
                            }
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("a") => {
                            let end = self.doc.len_bytes();
                            self.publish(shell, Message::Select(Selection::new(0, end)));
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("b") => {
                            self.wrap_inline(shell, Inline::Bold);
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("i") => {
                            self.wrap_inline(shell, Inline::Italic);
                            shell.capture_event();
                            return;
                        }
                        Key::Character(c) if c.eq_ignore_ascii_case("k") => {
                            self.wrap_inline(shell, Inline::Link);
                            shell.capture_event();
                            return;
                        }
                        _ => {}
                    }
                }

                if let Some(text) = text
                    && let Some(ch) = text.chars().find(|c| !c.is_control())
                    && !modifiers.command()
                {
                    let mut buffer = [0u8; 4];
                    self.edit_insert(shell, ch.encode_utf8(&mut buffer));
                    shell.capture_event();
                }
            }
            Event::Window(window::Event::Unfocused) => {
                state.restore_focus = state.focused;
                state.focused = false;
                state.preedit = None;
            }
            Event::Window(window::Event::Focused) => {
                // Switching to another application clears the keyboard focus;
                // take it back when the window returns so typing works without
                // an extra click, but only if the caret had it before. A
                // document opened without focus stays unfocused.
                state.focused = state.restore_focus;
                shell.request_redraw();
            }
            Event::InputMethod(input_method::Event::Preedit(content, selection)) => {
                if state.focused && !self.find_keys.get() {
                    state.preedit =
                        (!content.is_empty()).then(|| (content.clone(), selection.clone()));
                    shell.request_redraw();
                }
            }
            Event::InputMethod(input_method::Event::Commit(text))
                if state.focused && !self.find_keys.get() && !text.is_empty() =>
            {
                state.preedit = None;
                state.follow_caret = true;
                self.edit_insert(shell, text);
                shell.capture_event();
            }
            Event::InputMethod(input_method::Event::Closed) => {
                state.preedit = None;
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }

        let state = tree.state.downcast_ref::<State>();
        if let Some(position) = cursor.position()
            && let Some(bar) = scrollbar(layout.bounds(), state.scroll, state.content_px)
            && bar.thumb.contains(position)
        {
            return mouse::Interaction::ResizingVertically;
        }
        mouse::Interaction::Text
    }
}

impl<AppMessage> Editor<'_, AppMessage> {
    /// The byte length of a display line, excluding its newline.
    fn display_line_len(&self, line: usize) -> usize {
        let starts = &self.projected.line_starts;
        let start = starts[line];
        let end = starts
            .get(line + 1)
            .map_or(self.projected.text.len(), |next| next - 1);
        end - start
    }

    /// Hit-test a point (relative to the widget bounds) and return the source
    /// byte offset under it.
    fn hit_byte(&self, state: &mut State, point: Point, width: f32) -> usize {
        let projected = self.projected;
        // Map from widget space into the engine's text space: undo the padding
        // and the scroll offset.
        let metrics = ui().metrics;
        let mut inner = Point::new(
            point.x - content_padding(width, self.measure.width()),
            point.y - metrics.content_padding_top + state.scroll,
        );
        // A heading is painted wider than its engine layout, so undo the same
        // scale before asking the engine which byte the pointer is over.
        let scale = heading_scale_at_y(&state.headings, inner.y);
        if scale != 1.0 {
            inner.x /= scale;
        }
        state.engine.perform(editor::Action::Click(inner));
        let position = state.engine.cursor().position;
        let source = projected.display_to_source(projected.display_byte(position));
        self.doc.buffer().snap_byte(source)
    }
}

/// How long a second press on the same spot still counts as a double click.
const MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(400);

/// Map a named key to an editor motion. A held Ctrl widens the horizontal and
/// line motions, giving Ctrl+Left/Right word jumps and Ctrl+Home/End document
/// jumps without a second table.
fn motion_of(named: key::Named, command: bool) -> Option<editor::Motion> {
    let motion = match named {
        key::Named::ArrowLeft => editor::Motion::Left,
        key::Named::ArrowRight => editor::Motion::Right,
        key::Named::ArrowUp => editor::Motion::Up,
        key::Named::ArrowDown => editor::Motion::Down,
        key::Named::Home => editor::Motion::Home,
        key::Named::End => editor::Motion::End,
        key::Named::PageUp => editor::Motion::PageUp,
        key::Named::PageDown => editor::Motion::PageDown,
        _ => return None,
    };
    Some(if command { motion.widen() } else { motion })
}

/// Build the editor element.
#[allow(clippy::too_many_arguments)]
pub fn editor<'a, AppMessage>(
    doc: &'a Document,
    projected: &'a Projected,
    find: Vec<std::ops::Range<usize>>,
    reveal: &'a Cell<bool>,
    focus_request: &'a Cell<Option<FocusRequest>>,
    find_keys: &'a Cell<bool>,
    measure: Measure,
    on_message: impl Fn(Message) -> AppMessage + 'a,
) -> Editor<'a, AppMessage> {
    Editor::new(
        doc,
        projected,
        find,
        reveal,
        focus_request,
        find_keys,
        measure,
        on_message,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::markdown::parse;

    fn projected(source: &str) -> (Projected, String) {
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let text = projection.text().to_owned();
        (projection, text)
    }

    /// Apply a transaction's edits in *before* coordinates to the source.
    fn applied(text: &str, transaction: &Transaction) -> String {
        let mut out = String::new();
        let mut cursor = 0;
        for edit in &transaction.edits {
            out.push_str(&text[cursor..edit.range.start]);
            out.push_str(&edit.replacement);
            cursor = edit.range.end;
        }
        out.push_str(&text[cursor..]);
        out
    }

    #[test]
    fn a_double_click_selects_the_word_and_a_triple_click_the_line() {
        let text = "hello world_2 中文";
        assert_eq!(word_range(text, 1), 0..5);
        assert_eq!(word_range(text, 8), 6..13);
        assert_eq!(word_range(text, 14), 14..20);
        assert_eq!(line_range("one\ntwo\n", 5), 4..7);
    }

    #[test]
    fn tab_indents_every_selected_line() {
        let text = "one\ntwo\nthree\n";
        // The range ends inside the second line: the third one is untouched.
        let transaction = indent_transaction(text, Selection::new(0, 8), false).expect("indent");

        assert_eq!(applied(text, &transaction), "  one\n  two\nthree\n");
        assert_eq!(
            (
                transaction.selection_after.anchor,
                transaction.selection_after.head
            ),
            (2, 12)
        );
    }

    #[test]
    fn shift_tab_outdents_by_two_spaces() {
        let text = "    one\n  two\n";
        let transaction = indent_transaction(text, Selection::new(0, 5), true).expect("outdent");

        assert_eq!(applied(text, &transaction), "  one\n  two\n");
        assert_eq!(
            (
                transaction.selection_after.anchor,
                transaction.selection_after.head
            ),
            (0, 3)
        );
    }

    #[test]
    fn tab_on_an_empty_document_does_nothing() {
        assert!(indent_transaction("", Selection::caret(0), false).is_none());
    }

    #[test]
    fn ctrl_b_wraps_and_unwraps_the_selection() {
        let text = "hello world";
        let transaction =
            inline_transaction(text, Selection::new(6, 11), Inline::Bold).expect("bold");

        assert_eq!(applied(text, &transaction), "hello **world**");
        assert_eq!(
            (
                transaction.selection_after.anchor,
                transaction.selection_after.head
            ),
            (8, 13),
            "the words stay selected inside the markers"
        );

        let wrapped = "hello **world**";
        let unwrap =
            inline_transaction(wrapped, Selection::new(8, 13), Inline::Bold).expect("unwrap");
        assert_eq!(applied(wrapped, &unwrap), "hello world");
    }

    #[test]
    fn italic_does_not_eat_a_bold_marker() {
        let text = "**word**";
        let transaction =
            inline_transaction(text, Selection::new(2, 6), Inline::Italic).expect("italic");

        assert_eq!(applied(text, &transaction), "***word***");
    }

    #[test]
    fn ctrl_k_links_the_selection_and_the_caret_waits_inside_empty_brackets() {
        let transaction =
            inline_transaction("docs", Selection::caret(4), Inline::Link).expect("link");

        assert_eq!(applied("docs", &transaction), "docs[]()");
        assert_eq!(transaction.selection_after.head, 5);
    }

    #[test]
    fn plain_text_does_not_echo_unrelated_markup() {
        // A paragraph is a `Content` node: with the caret on plain text the
        // line stays rendered, even though it contains markup elsewhere.
        let source = "hello **bold** world\n";
        let (_, text) = projected(source);
        assert_eq!(text, "hello bold world\n");

        // Only the inline node under the caret reveals its own markers.
        let parsed = parse(source);
        let inside = Projected::new(source, &parsed, Selection::caret(9));
        assert_eq!(inside.text(), source);

        // The rule is per inline node, not per line: a second bold run on the
        // same paragraph stays rendered.
        let source = "one **a**\ntwo **b**\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(6));
        assert_eq!(projection.text(), "one **a**\ntwo b\n");
    }

    #[test]
    fn keeps_blank_lines() {
        let source = "# Title\n\nparagraph\n";
        let (_, text) = projected(source);
        // The heading renders (its `#` is hidden at the line start); the blank
        // separator line still keeps its row.
        assert_eq!(text, "Title\n\nparagraph\n");
    }

    #[test]
    fn active_list_keeps_bullet() {
        // List items are `Content` nodes: the bullet stays rendered.
        let source = "- one\n";
        let (_, text) = projected(source);
        assert_eq!(text, "• one\n");
    }

    #[test]
    fn active_list_reveals_inline_markers() {
        // Inline markup inside the active list item is echoed for editing.
        let source = "- **b**\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(4));
        assert_eq!(projection.text(), "• **b**\n");
    }

    #[test]
    fn non_active_markers_hidden() {
        // Blocks away from the caret render with their markers hidden.
        let source = "- one\n\ntwo **b**\n";
        let (_, text) = projected(source);
        assert_eq!(text, "• one\n\ntwo b\n");
    }

    #[test]
    fn non_active_list_renders_bullet() {
        // Non-active list items get a rendered bullet instead of the raw "- ".
        let source = "- one\n- two\n";
        let (_, text) = projected(source);
        assert!(text.contains("• two"), "got {text:?}");
    }

    #[test]
    fn plain_text_maps_identity() {
        let source = "abc\n";
        let (projection, text) = projected(source);
        assert_eq!(text, source);
        for byte in 0..=source.len() {
            assert_eq!(
                projection.display_to_source(byte),
                byte,
                "byte {byte} should round-trip"
            );
        }
    }

    #[test]
    fn active_heading_shows_hashes_without_losing_its_face() {
        // A heading is a `Content` node: editing it reveals the `#` run next
        // to the caret but keeps the heading face, colour and accent bar, so
        // the line never collapses into plain text.
        let source = "### 标题\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(5));
        assert_eq!(projection.text(), source);
        assert!(
            projection
                .runs
                .iter()
                .any(|(_, run)| run.tone == Tone::Heading(3)),
            "heading face was lost: {:?}",
            projection.runs
        );
        assert!(
            projection
                .blocks
                .iter()
                .any(|&(_, _, visual)| visual == BlockVisual::Heading(3)),
            "heading accent bar was lost"
        );

        // At the line start the marker is outside the heading's content, so it
        // stays hidden like any other construct the caret is not inside.
        let rendered = Projected::new(source, &parsed, Selection::caret(0));
        assert_eq!(rendered.text(), "标题\n");
    }

    #[test]
    fn setext_heading_hides_the_marks_until_edited() {
        let source = "Setext H1\n=========\n\nbody\n";
        let parsed = parse(source);

        // Idle: the heading keeps its rendered face; the underline's marks are
        // hidden and only its hairline visual remains.
        let idle = Projected::new(source, &parsed, Selection::caret(source.len()));
        assert!(!idle.text().contains("========="), "{:?}", idle.text());
        assert!(
            idle.blocks
                .iter()
                .any(|(_, _, visual)| *visual == BlockVisual::Heading(1)),
            "heading face missing"
        );
        assert!(
            idle.blocks
                .iter()
                .any(|(_, _, visual)| *visual == BlockVisual::HeadingUnderline(1)),
            "setext underline missing: {:?}",
            idle.blocks
        );

        // Active: the heading face stays and the marks row becomes editable
        // source, so the caret never turns the heading back into plain text.
        let active = Projected::new(source, &parsed, Selection::caret(3));
        let marks = active.text().find("=========").expect("marks row");
        assert!(
            active
                .blocks
                .iter()
                .any(|(_, _, visual)| *visual == BlockVisual::Heading(1)),
            "heading face dropped while editing"
        );
        assert!(
            active
                .runs
                .iter()
                .any(|(range, run)| range.start <= marks && marks < range.end && run.style.syntax),
            "marks not syntax-toned: {:?}",
            active.runs
        );
    }

    #[test]
    fn display_math_gets_a_card_and_hides_its_delimiters() {
        let source = "para\n\n$$\n\\int_0^1 x^2\\,dx\n$$\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        assert!(!projection.text().contains("$$"), "{:?}", projection.text());
        assert!(
            projection.text().contains("\\int_0^1"),
            "{:?}",
            projection.text()
        );
        assert!(
            projection
                .blocks
                .iter()
                .any(|(_, _, visual)| *visual == BlockVisual::Math),
            "display math must be framed as a card: {:?}",
            projection.blocks
        );
    }

    #[test]
    fn math_and_footnote_have_distinct_inline_styles() {
        let math = format_style(&Run {
            style: InlineStyle {
                math: true,
                ..InlineStyle::default()
            },
            tone: Tone::Plain,
        });
        assert_eq!(math.color, Some(ui().editor.code));
        assert!(
            math.font
                .is_some_and(|font| font.style == iced::font::Style::Italic),
            "math should use an italic face: {:?}",
            math.font
        );

        let footnote = format_style(&Run {
            style: InlineStyle {
                footnote: true,
                ..InlineStyle::default()
            },
            tone: Tone::Plain,
        });
        assert_eq!(footnote.color, Some(ui().editor.link));
        assert_eq!(footnote.font, None);
    }

    #[test]
    fn inline_math_maps_into_its_body_for_editing() {
        let source = "a $x^2$ b\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        assert_eq!(projection.text(), "a x^2 b\n");
        // `x`/`2` in the display map to the same bytes inside the \$…\$ run,
        // so clicking the formula puts the caret in it instead of after it.
        assert_eq!(projection.display_to_source(2), 3);
        assert_eq!(projection.display_to_source(4), 5);
    }

    #[test]
    fn style_runs_track_source() {
        let source = "a **bold** b\n";
        let parsed = parse(source);
        // The caret sits inside the bold node, so its markers are revealed.
        let projection = Projected::new(source, &parsed, Selection::caret(5));
        assert!(
            projection.runs.iter().any(|(_, run)| run.style.syntax),
            "no syntax run"
        );
        // With the `**` delimiters on screen the line reads as literal source,
        // so the bold face must not be painted a second time.
        assert!(
            projection.runs.iter().all(|(_, run)| !run.style.bold),
            "bold leaked into echoed source: {:?}",
            projection.runs
        );

        // Away from the construct the markers stay hidden and the text is bold.
        let rendered = Projected::new(source, &parsed, Selection::caret(0));
        assert_eq!(rendered.text(), "a bold b\n");
        assert!(
            rendered.runs.iter().any(|(_, run)| run.style.bold),
            "rendered bold is missing"
        );
    }

    #[test]
    fn code_blocks_get_syntax_runs() {
        let source = "para\n\n```rust\nfn main() { let x = 1; } // hi\n```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let tones: Vec<Tone> = projection.runs.iter().map(|(_, run)| run.tone).collect();
        assert!(tones.contains(&Tone::CodeKeyword), "{tones:?}");
        assert!(tones.contains(&Tone::CodeNumber), "{tones:?}");
        assert!(tones.contains(&Tone::CodeComment), "{tones:?}");
        assert_eq!(projection.code_labels.len(), 1);
        assert_eq!(projection.code_labels[0].text, "rust");
        assert!(!projection.code_labels[0].hint);
        assert_eq!(&source[projection.code_labels[0].source.clone()], "rust");

        // A language without rules keeps the card but paints no tokens.
        let source = "para\n\n```unknown\nfn main() {}\n```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        assert!(
            projection.runs.iter().all(|(_, run)| !matches!(
                run.tone,
                Tone::CodeComment | Tone::CodeKeyword | Tone::CodeString | Tone::CodeNumber
            )),
            "unknown language painted tokens: {:?}",
            projection.runs
        );
    }

    #[test]
    fn a_closed_fence_is_marked_so_the_card_drops_its_blank_footer() {
        let source = "para\n\n```rust\nfn main() {}\n```\n\nafter\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let card = projection
            .blocks
            .iter()
            .find(|&&(_, _, visual)| visual == BlockVisual::Code)
            .expect("code card");
        assert_eq!(card.0 + 2, card.1, "opener, body, closer");
        assert_eq!(projection.card_fences, vec![card.1]);

        // An indented code block has no fence row to crop.
        let indented = "para\n\n    indented\n    code\n\nafter\n";
        let parsed = parse(indented);
        let projection = Projected::new(indented, &parsed, Selection::caret(0));
        assert!(
            projection.card_fences.is_empty(),
            "{:?}",
            projection.card_fences
        );
    }

    #[test]
    fn an_unlabelled_code_card_has_no_header_row_to_pad() {
        // No language: the opener row is blank, so the renderer trims its top
        // padding down to the footer height and the block is spaced evenly.
        let span = |projection: &Projected| {
            projection
                .blocks
                .iter()
                .find(|(_, _, visual)| *visual == BlockVisual::Code)
                .map(|&(start, end, _)| (start, end))
                .expect("code card")
        };
        let source = "para\n\n```\nplain\n```\n";
        let parsed = parse(source);
        let idle = Projected::new(source, &parsed, Selection::caret(0));
        let card = span(&idle);
        assert!(idle.code_card_is_headerless(card.0, card.1));

        // With no placeholder badge, being active keeps the blank opener row;
        // only the editable fence row itself needs the full line.
        let active = Projected::new(source, &parsed, Selection::caret(10));
        assert!(active.code_card_is_headerless(card.0, card.1));
        let editing = Projected::new(source, &parsed, Selection::caret(9));
        assert!(!editing.code_card_is_headerless(card.0, card.1));

        // A language badge fills the opener row and keeps the full top padding.
        let named = "para\n\n```rust\nplain\n```\n";
        let parsed = parse(named);
        let projection = Projected::new(named, &parsed, Selection::caret(0));
        let card = span(&projection);
        assert!(!projection.code_card_is_headerless(card.0, card.1));
    }

    #[test]
    fn code_block_without_language_shows_no_tag() {
        let source = "para\n\n```\nplain text\n```\n";
        let parsed = parse(source);

        // No "语言" text, no placeholder row, no visible tag.
        let idle = Projected::new(source, &parsed, Selection::caret(0));
        assert!(!idle.text().contains("语言"), "{:?}", idle.text());
        assert_eq!(idle.code_labels.len(), 1);
        assert!(idle.code_labels[0].hint);
        assert!(idle.code_labels[0].source.is_empty());
        assert_eq!(
            idle.code_labels[0].source.start,
            source.find("```").expect("fence") + 3
        );

        // A named language is never injected into the display text either.
        let named = "para\n\n```rust\nfn main() {}\n```\n";
        let parsed = parse(named);
        let projection = Projected::new(named, &parsed, Selection::caret(0));
        assert!(
            !projection.text().contains("rust"),
            "{:?}",
            projection.text()
        );
        assert_eq!(projection.code_labels[0].text, "rust");
    }

    #[test]
    fn quoted_code_blocks_keep_their_language_tag() {
        let source = "> ```js\n> code\n> ```\n";
        let parsed = parse(source);
        let body = source.find("code").expect("code");
        let projection = Projected::new(source, &parsed, Selection::caret(body));
        assert_eq!(projection.code_labels.len(), 1);
        assert_eq!(projection.code_labels[0].text, "js");
        assert!(!projection.code_labels[0].hint);
        assert_eq!(&source[projection.code_labels[0].source.clone()], "js");

        // An untagged quoted fence still inserts the language right after the
        // backticks, not after the quote marker.
        let blank = "> ```\n> code\n> ```\n";
        let parsed = parse(blank);
        let body = blank.find("code").expect("code");
        let projection = Projected::new(blank, &parsed, Selection::caret(body));
        assert!(projection.code_labels[0].hint);
        assert_eq!(
            projection.code_labels[0].source.start,
            blank.find("```").expect("fence") + 3
        );
    }

    #[test]
    fn task_boxes_report_their_item() {
        let source = "- [ ] buy milk\n- [x] done\n- plain\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let text = projection.text();
        let open = text.find('☐').expect("open box");
        assert_eq!(projection.task_at(open), Some(0));
        let checked = text.find('☑').expect("checked box");
        assert_eq!(
            projection.task_at(checked),
            Some(source.find("- [x]").unwrap())
        );
        let bullet = text.find('•').expect("plain bullet");
        assert_eq!(projection.task_at(bullet), None);
    }

    #[test]
    fn code_tones_use_theme_colours() {
        let cases = [
            (Tone::CodeComment, ui().editor.code_comment),
            (Tone::CodeKeyword, ui().editor.code_keyword),
            (Tone::CodeString, ui().editor.code_string),
            (Tone::CodeNumber, ui().editor.code_number),
        ];
        for (tone, color) in cases {
            let format = format_style(&Run {
                style: InlineStyle::default(),
                tone,
            });
            assert_eq!(format.color, Some(color), "{tone:?}");
            assert_eq!(format.font, None, "{tone:?}");
        }
    }

    #[test]
    fn echoed_source_never_paints_bold() {
        // A bold span that contains a space. While its `**` delimiters are on
        // screen the line reads as literal Markdown, so the glyphs must stay at
        // regular weight: the markers already say it is bold.
        let source = "joejgajoewa **jgorjo jhoreajfoewaghoah**\n";
        let parsed = parse(source);
        for caret in 14..=38 {
            let projection = Projected::new(source, &parsed, Selection::caret(caret));
            assert_eq!(projection.text(), source, "markers should be visible");
            assert!(
                projection.runs.iter().all(|(_, run)| !run.style.bold),
                "caret {caret}: bold leaked into echoed source; runs={:?}",
                projection.runs
            );
        }

        // With the markers hidden the rendered text is bold again.
        let rendered = Projected::new(source, &parsed, Selection::caret(0));
        assert_eq!(rendered.text(), "joejgajoewa jgorjo jhoreajfoewaghoah\n");
        assert!(
            rendered.runs.iter().any(|(_, run)| run.style.bold),
            "rendered bold is missing"
        );
    }

    #[test]
    fn every_echo_style_drops_bold() {
        // `Content` nodes (paragraphs, list items, quotes) reveal only the
        // construct under the caret. None may paint bold over a visible `**`,
        // because the line then reads as literal Markdown.
        let cases = [
            "- **one two**\n",
            "> **one two**\n",
            "  **one two**\n",
            "> > **one two**\n",
        ];
        for source in cases {
            let parsed = parse(source);
            let caret = source.find("one").expect("bold text") + 1;
            // A caret inside the construct reveals the markers, and the bold
            // face must not be painted over them.
            let projection = Projected::new(source, &parsed, Selection::caret(caret));
            assert!(
                projection.text().contains("**"),
                "markers should be visible for {source:?}"
            );
            assert!(
                projection.runs.iter().all(|(_, run)| !run.style.bold),
                "source {source:?}: bold leaked into echoed source; runs={:?}",
                projection.runs
            );
            // A range selection keeps the rendered view; revealing every
            // overlapped construct would flip the line back to source mid-drag.
            let projection = Projected::new(
                source,
                &parsed,
                Selection {
                    anchor: caret,
                    head: caret + 4,
                },
            );
            assert!(
                !projection.text().contains("**"),
                "a range selection should keep {source:?} rendered"
            );
        }

        // A heading is different on purpose: its whole line is bold *because it
        // is a heading*, so revealing `**` must not drop the heading face.
        let heading = "## **one two**\n";
        let parsed = parse(heading);
        let caret = heading.find("one").expect("bold text") + 1;
        let projection = Projected::new(heading, &parsed, Selection::caret(caret));
        assert!(projection.text().contains("##"));
        assert!(projection.text().contains("**one two**"));
        assert!(
            projection.runs.iter().any(|(_, run)| run.style.bold),
            "the heading face must survive editing; runs={:?}",
            projection.runs
        );
        assert!(
            projection
                .runs
                .iter()
                .any(|(_, run)| run.tone == Tone::Heading(2)),
            "the heading tone must survive editing"
        );
    }

    #[test]
    fn source_mode_keeps_raw_text() {
        let source = "**a**\nb\n";
        let projection = Projected::from_source(source);
        assert_eq!(projection.text(), source);
        assert_eq!(projection.display_to_source(2), 2);
        assert_eq!(projection.source_to_display(2), 2);
    }

    #[test]
    fn code_fences_hidden_and_lines_preserved() {
        let source = "intro\n\n```rust\nfn main() {}\n```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let text = projection.text();
        assert!(!text.contains("```"), "fences hidden: {text:?}");
        assert!(text.contains("fn main()"), "code kept: {text:?}");
        assert_eq!(
            text.matches('\n').count(),
            source.matches('\n').count(),
            "line count: {text:?}"
        );
    }

    #[test]
    fn setext_underline_and_rule_are_hidden() {
        let source = "Title\n=====\n\nbody\n\n---\n\nafter\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let text = projection.text();
        assert!(!text.contains("====="), "setext underline hidden: {text:?}");
        assert!(!text.contains("---"), "rule hidden: {text:?}");
        assert_eq!(text.matches('\n').count(), source.matches('\n').count());
    }

    #[test]
    fn quote_prefix_is_hidden_in_favour_of_the_band() {
        let source = "> one\n> two\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let text = projection.text();
        assert_eq!(text, "  one\n  two\n", "{text:?}");
        assert!(!text.contains('>'), "{text:?}");
        assert!(
            projection
                .blocks
                .iter()
                .any(|&(_, _, visual)| visual == BlockVisual::Quote(1)),
            "quote band missing: {:?}",
            projection.blocks
        );
    }

    #[test]
    fn html_and_image_are_not_dropped() {
        let source = "<div>hi</div>\n\n![alt](a.png)\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let text = projection.text();
        assert!(text.contains("<div>hi</div>"), "{text:?}");
        assert!(text.lines().any(|line| line == "alt"), "{text:?}");
    }

    #[test]
    fn structured_nodes_never_echo_raw_syntax() {
        let source = "```rust\nfn main() {}\n```\n\n---\n";
        let parsed = parse(source);

        // Code is `Rendered`: fences are hidden even with the caret inside.
        let code = Projected::new(source, &parsed, Selection::caret(12));
        assert!(!code.text().contains("```"), "{:?}", code.text());
        assert!(code.text().contains("fn main"), "{:?}", code.text());

        // A rule echoes `---` while edited, and is not drawn at the same time.
        let rule = Projected::new(
            source,
            &parsed,
            Selection::caret(source.find("---").expect("rule") + 1),
        );
        assert!(rule.text().contains("---"), "{:?}", rule.text());
        assert!(
            !rule
                .blocks
                .iter()
                .any(|&(_, _, visual)| visual == BlockVisual::Rule),
            "an edited rule must not also be drawn"
        );

        // Once the caret leaves, the rule is drawn and `---` is hidden.
        let idle = Projected::new(source, &parsed, Selection::caret(12));
        assert!(!idle.text().contains("---"), "{:?}", idle.text());
        assert!(
            idle.blocks
                .iter()
                .any(|&(_, _, visual)| visual == BlockVisual::Rule),
            "an idle rule must be drawn"
        );
    }

    #[test]
    fn code_card_stores_the_closing_fence_row() {
        // The stored span keeps both fence rows so every source line maps to a
        // display row. The renderer crops the blank closer row, keeping the
        // opener row as header padding instead of ending the card on a blank
        // line.
        let source = "para\n\n```rust\nfn main() {}\n```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let (start, end, visual) = projection
            .blocks
            .iter()
            .find(|(_, _, visual)| *visual == BlockVisual::Code)
            .copied()
            .expect("code card");
        assert_eq!((start, end), (2, 4), "opener + body + closing row");
        assert_eq!(visual, BlockVisual::Code);
        assert_eq!(projection.card_fences, vec![4]);
    }

    #[test]
    fn fence_language_is_editable_in_place() {
        let source = "```rust\nfn main() {}\n```\n";
        let parsed = parse(source);
        // The opener row shows just the language while the caret sits on it, so
        // it edits like ordinary text; the card itself stays.
        let opener = Projected::new(source, &parsed, Selection::caret(3));
        assert!(
            opener.text().starts_with(" rust\n fn main() {}"),
            "{:?}",
            opener.text()
        );
        assert!(!opener.text().contains("```"), "{:?}", opener.text());
        assert!(
            opener
                .blocks
                .iter()
                .any(|(_, _, visual)| *visual == BlockVisual::Code),
            "the card must stay while its language is edited"
        );
        assert_eq!(opener.code_labels.len(), 1);
        assert_eq!(opener.code_labels[0].text, "rust");
        assert!(opener.code_labels[0].editing);

        // A caret in the body hides the language again and paints the badge.
        let body = Projected::new(source, &parsed, Selection::caret(10));
        assert!(!body.text().contains("```"), "{:?}", body.text());
        assert_eq!(body.code_labels.len(), 1);
        assert_eq!(body.code_labels[0].text, "rust");
        assert!(!body.code_labels[0].editing);
        assert!(!body.code_labels[0].hint);
    }

    #[test]
    fn empty_code_card_covers_both_fence_rows_in_storage() {
        // An empty card has no body line; its stored span still covers both
        // fence rows, and the closer is cropped when drawn.
        let source = "para\n\n```java\n```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let (start, end, _) = projection
            .blocks
            .iter()
            .find(|(_, _, visual)| *visual == BlockVisual::Code)
            .copied()
            .expect("code card");
        assert_eq!((start, end), (2, 3));
        assert_eq!(projection.card_fences, vec![3]);
    }

    #[test]
    fn empty_code_block_maps_content_start_to_the_blank_line() {
        // The caret sitting on the blank content line of an empty card must map
        // there, not to the opener row that carries the hidden fence.
        let source = "```rust\n\n```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(8));
        let position = projection.position(projection.source_to_display(8));
        assert_eq!(position.line, 1);
        assert_eq!(position.column, 0);
    }

    #[test]
    fn a_typed_empty_quote_line_keeps_its_bar() {
        let source = "> quoted\n> \n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        assert!(
            !projection.text().contains("> "),
            "raw quote marker leaked: {:?}",
            projection.text()
        );
    }

    #[test]
    fn a_typed_empty_list_item_keeps_its_bullet() {
        let source = "- one\n- \n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        assert!(
            projection.text().contains('•'),
            "bullet missing: {:?}",
            projection.text()
        );
        assert!(
            !projection.text().contains("- "),
            "raw list marker leaked: {:?}",
            projection.text()
        );
    }

    #[test]
    fn no_invariant_failures_on_representative_documents() {
        let sources = vec![
            "```rust\n\n```\n".to_owned(),
            "> quoted\n> \n".to_owned(),
            "> ```js\n> one()\n> ```\n> \n> tail **b**\n".to_owned(),
            "- one\n- \n".to_owned(),
            "| a | b |\n| - | - |\n| 1 | 2 |\n".to_owned(),
            "# Title **bold**\n\npara\n".to_owned(),
            "Title\n=====\n\nbody\n".to_owned(),
            "$$\nx^2\n$$\n".to_owned(),
            core::document::welcome_document(),
        ];
        for source in sources {
            let parsed = parse(&source);
            let mut heads = vec![0, source.len() / 2, source.len()];
            heads.extend(
                [
                    source.find("rust"),
                    source.find("quoted"),
                    source.find("one("),
                ]
                .into_iter()
                .flatten(),
            );
            for head in heads {
                let selection = Selection::caret(head).clamped(&source);
                let projection = Projected::new(&source, &parsed, selection);
                let failures = projection.invariant_failures(&source, selection);
                assert!(
                    failures.is_empty(),
                    "{failures:?} for head {head} in {source:?}"
                );
            }
        }
    }

    #[test]
    fn replay_trace_file() {
        let Some(path) = std::env::var_os("RUSK_REPLAY") else {
            return;
        };
        let log = std::fs::read_to_string(&path).expect("read trace log");
        let checked = self::replay_trace(&log);
        assert!(checked > 0, "no RUSK-OP records in {path:?}");
    }

    /// Parse and verify every record in a trace log, returning how many were
    /// replayed. Shared by the env-driven replay and the format self-test.
    fn replay_trace(log: &str) -> usize {
        let header = "=== RUSK-OP ";
        let mut cursor = 0;
        let mut checked = 0;

        while let Some(offset) = log[cursor..].find(header) {
            let start = cursor + offset + header.len();
            let header_end = start + log[start..].find(" ===\n").expect("header end");
            let fields = &log[start..header_end];
            let mut anchor = 0;
            let mut head = 0;
            let mut len = 0;
            let mut slen = 0;
            let mut mode_source = false;
            let mut typing = None;
            let mut op = String::new();
            for token in fields.split(' ') {
                if let Some(value) = token.strip_prefix("sel=") {
                    let (a, h) = value.split_once(':').expect("sel");
                    anchor = a.parse().unwrap();
                    head = h.parse().unwrap();
                } else if let Some(value) = token.strip_prefix("len=") {
                    len = value.parse().unwrap();
                } else if let Some(value) = token.strip_prefix("slen=") {
                    slen = value.parse().unwrap();
                } else if let Some(value) = token.strip_prefix("mode=") {
                    mode_source = value == "Source";
                } else if let Some(value) = token.strip_prefix("typing=") {
                    typing = value.parse::<usize>().ok();
                }
            }
            // `op` is last and may contain spaces (edit replacements), so take
            // the remainder of the header rather than a single token.
            if let Some(index) = fields.find(" op=") {
                op = fields[index + " op=".len()..].to_owned();
            }

            let body = header_end + " ===\n".len();
            let source = &log[body..body + len];
            let recorded = &log[body + len..body + len + slen];
            let selection = Selection::new(anchor.min(len), head.min(len)).clamped(source);
            let projection = if mode_source {
                Projected::from_source(source)
            } else {
                // Rebuild the provisional parse state too: a fence line being
                // typed is masked, and without it the replay would show the
                // merge the mask exists to prevent.
                let mut doc = Document::from_text(source);
                doc.set_selection(selection);
                doc.set_typing_line(typing);
                Projected::new(source, doc.parsed(), selection)
            };
            let fresh = projection.render_snapshot(source, selection, &op);
            assert_eq!(
                fresh, recorded,
                "render snapshot changed for op={op}\n--- recorded ---\n{recorded}\n--- fresh ---\n{fresh}"
            );
            let failures = projection.invariant_failures(source, selection);
            assert!(failures.is_empty(), "op={op}: {failures:?}");

            checked += 1;
            cursor = body + len + slen;
        }

        checked
    }

    #[test]
    fn trace_records_round_trip_through_the_replayer() {
        let cases: [(&str, Selection, Option<usize>); 4] = [
            ("```rust\n\n```\n", Selection::caret(8), None),
            ("> quoted\n> \n", Selection::caret(10), None),
            ("- one\n- \n", Selection::caret(8), None),
            // A fence line still being typed is masked; the replay must restore
            // that provisional state, not just re-parse naively.
            (
                "```\n```rust\nfn x() {}\n```\n",
                Selection::caret(0),
                Some(0),
            ),
        ];
        let mut log = String::new();
        for (seq, (source, selection, typing)) in cases.iter().enumerate() {
            let mut doc = Document::from_text(source);
            doc.set_selection(*selection);
            doc.set_typing_line(*typing);
            let projection = Projected::new(source, doc.parsed(), *selection);
            let op = format!("Op{seq}");
            let snapshot = projection.render_snapshot(source, *selection, &op);
            let typing_field = typing.map_or_else(|| "-".to_owned(), |line| line.to_string());
            log.push_str(&format!(
                "=== RUSK-OP seq={seq} sel={}:{} len={} slen={} mode=Projection typing={typing_field} op={op} ===\n{source}{snapshot}",
                selection.anchor,
                selection.head,
                source.len(),
                snapshot.len()
            ));
            // Noise between records must be skipped by the replayer.
            log.push_str("LAYOUT sel=0:0 collapsed=false visuals=[]\n");
        }
        assert_eq!(self::replay_trace(&log), cases.len());
    }

    #[test]
    fn fence_lines_are_recognised() {
        assert_eq!(fence_line("```java"), Some(('`', 3)));
        assert_eq!(fence_line("  ~~~~"), Some(('~', 4)));
        assert_eq!(fence_line("``"), None, "fewer than three is not a fence");
        assert_eq!(
            fence_line("```a`b"),
            None,
            "fence char inside the info string"
        );
        assert_eq!(fence_line("text"), None);
    }

    #[test]
    fn front_matter_renders_as_a_metadata_card() {
        let source = "---\ntitle: x\ntags: [a, b]\n---\n\n# Hi\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let text = projection.text();
        assert!(text.contains("---"), "{text:?}");
        assert!(text.contains("title: x"), "{text:?}");
        assert_eq!(
            text.matches('\n').count(),
            source.matches('\n').count(),
            "{text:?}"
        );
        assert!(
            projection
                .blocks
                .iter()
                .any(|&(_, _, visual)| visual == BlockVisual::FrontMatter),
            "front matter draws its own card: {:?}",
            projection.blocks
        );
        assert!(
            !projection
                .blocks
                .iter()
                .any(|&(_, _, visual)| visual == BlockVisual::Code),
            "front matter must not reuse the code card: {:?}",
            projection.blocks
        );
        // Keys read like keywords, delimiters like comments.
        assert!(
            projection
                .runs
                .iter()
                .any(|(_, run)| run.tone == Tone::CodeKeyword),
            "front-matter keys are toned"
        );
        assert!(
            projection
                .runs
                .iter()
                .any(|(_, run)| run.tone == Tone::CodeComment),
            "front-matter delimiters are toned"
        );
    }

    #[test]
    fn image_echoes_source_while_edited() {
        let source = "![alt](a.png)\n";
        let parsed = parse(source);

        let active = Projected::new(source, &parsed, Selection::caret(1));
        assert_eq!(active.text(), source, "edited image shows its source");

        let idle = Projected::new(source, &parsed, Selection::caret(source.len()));
        assert!(
            idle.text().lines().any(|line| line == "alt"),
            "{:?}",
            idle.text()
        );
        assert!(!idle.text().contains("a.png"), "{:?}", idle.text());
    }

    #[test]
    fn local_image_reserves_rows_and_keeps_source_line_mapping() {
        let name = format!("rusk-cover-{}.png", std::process::id());
        let path = std::env::temp_dir().join(&name);
        image::RgbaImage::new(80, 40)
            .save(&path)
            .expect("write test image");
        let source = format!("intro\n\n![Rusk cover]({name})\n");
        let parsed = parse(&source);
        let base_dir = std::env::temp_dir();

        let idle = Projected::new_with_base_dir(
            &source,
            &parsed,
            Selection::caret(source.len()),
            Some(&base_dir),
        );
        assert_eq!(idle.images.len(), 1, "{:?}", idle.images);
        let rows = image_line_count((80, 40));
        assert!(rows >= 2, "a bitmap always gets rows");
        assert_eq!(
            idle.text().matches('\n').count(),
            source.matches('\n').count() + rows
        );
        assert!(
            idle.text().lines().any(|line| line == "Rusk cover"),
            "{:?}",
            idle.text()
        );

        // The caption is the last display line of the block; the bitmap rows
        // precede it, so the image's source line shifts down by `rows`.
        assert_eq!(idle.line_map[2], 2 + rows);

        // A caret at the start of the image line lands on the caption, never on
        // one of the blank bitmap rows.
        let image_start = source.find("![").expect("image markup");
        let caret = Selection::caret(image_start);
        let position = idle.position(idle.source_to_display(image_start));
        assert_eq!(position.line, idle.line_map[2]);
        assert!(
            idle.invariant_failures(&source, caret).is_empty(),
            "{:?}",
            idle.invariant_failures(&source, caret)
        );

        // Editing the block still reveals its raw source and drops the bitmap.
        let edited = Projected::new_with_base_dir(
            &source,
            &parsed,
            Selection::caret(image_start + 1),
            Some(&base_dir),
        );
        assert_eq!(edited.text(), source, "edited image shows its source");
        assert!(edited.images.is_empty(), "{:?}", edited.images);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_image_keeps_placeholder_without_reserving_rows() {
        let source = "![alt](definitely-missing-rusk-image.png)\n";
        let parsed = parse(source);
        let base_dir = std::env::temp_dir();
        let projection = Projected::new_with_base_dir(
            source,
            &parsed,
            Selection::caret(source.len()),
            Some(&base_dir),
        );
        assert!(projection.images.is_empty(), "{:?}", projection.images);
        assert_eq!(projection.text(), "alt\n");
    }

    #[test]
    fn link_definition_echoes_source_only_under_the_caret() {
        let source = "[id]: https://example.com\n";
        let parsed = parse(source);

        let active = Projected::new(source, &parsed, Selection::caret(0));
        assert_eq!(active.text(), source, "edited definition shows its source");

        let idle = Projected::new(source, &parsed, Selection::caret(source.len()));
        assert_eq!(idle.text().trim(), "", "idle definition is hidden");
    }

    #[test]
    fn quoted_list_keeps_its_bullet() {
        let source = "> - item\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        assert_eq!(projection.text(), "  • item\n", "{:?}", projection.text());
        assert!(
            projection
                .blocks
                .iter()
                .any(|&(_, _, visual)| visual == BlockVisual::Quote(1))
        );
    }

    #[test]
    fn quoted_heading_keeps_the_quote_band() {
        let source = "> # Title\n";
        let parsed = parse(source);
        let idle = Projected::new(source, &parsed, Selection::caret(source.len()));
        assert!(idle.text().contains("Title"), "{:?}", idle.text());
        assert!(
            idle.blocks
                .iter()
                .any(|&(_, _, visual)| visual == BlockVisual::Quote(1)),
            "quote band missing: {:?}",
            idle.blocks
        );
    }

    #[test]
    fn table_columns_align_with_wide_characters() {
        let source = "| a | b |\n| - | - |\n| 中文 | x |\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let lines: Vec<&str> = projection.text().lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            text_width(lines[0]),
            text_width(lines[2]),
            "rows must align: {:?}",
            projection.text()
        );
    }

    #[test]
    fn blockquote_shows_a_band_without_bar_glyphs() {
        let source = "intro\n\n> quoted line\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let text = projection.text();
        assert_eq!(text, "intro\n\n  quoted line\n", "{text:?}");
        assert!(!text.contains('│'), "bar glyph leaked: {text:?}");
        assert!(
            projection
                .blocks
                .iter()
                .any(|&(_, _, visual)| visual == BlockVisual::Quote(1)),
            "quote band missing: {:?}",
            projection.blocks
        );
        assert_eq!(
            text.matches('\n').count(),
            source.matches('\n').count(),
            "line count: {text:?}"
        );
    }

    #[test]
    fn table_cells_keep_inline_styles_and_mapping() {
        let source = "| **a** | ~~b~~ |\n| - | - |\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));

        let styled = |text: &str, check: fn(&Run) -> bool| {
            projection
                .runs
                .iter()
                .any(|(range, run)| &projection.text[range.clone()] == text && check(run))
        };
        assert!(
            styled("a", |run| run.style.bold),
            "bold cell run missing: {:?}",
            projection.text
        );
        assert!(
            styled("b", |run| run.style.strikethrough),
            "strike cell run missing: {:?}",
            projection.text
        );

        // The caret inside `**a**`'s content must map to the same source bytes.
        let a = source.find('a').expect("a");
        let display = projection.source_to_display(a);
        assert_eq!(&projection.text[display..display + 1], "a");
    }

    #[test]
    fn ordered_list_continuation_aligns_with_its_marker() {
        let source = "10. item\n    continued\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let text = projection.text();
        let second = text.lines().nth(1).unwrap_or_default();
        assert!(
            second.starts_with("    continued"),
            "continuation should clear the `10. ` marker: {text:?}"
        );
    }

    #[test]
    fn table_alignment_pads_cells() {
        let source = "| left | right | center |\n| :--- | ---: | :---: |\n| a | b | c |\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let text = projection.text();
        let row = text.lines().nth(2).unwrap_or_default();
        assert_eq!(row, "  a    │     b │   c     ", "alignment: {text:?}");
    }

    #[test]
    fn table_cell_escaped_pipe_stays_in_one_cell() {
        let source = "| a \\| b | c |\n| - | - |\n";
        let parsed = parse(source);
        let table = parsed
            .blocks
            .iter()
            .find_map(|block| block.table.as_ref())
            .expect("table");
        assert_eq!(table.rows[0].cells.len(), 2, "escaped pipe does not split");
        assert_eq!(table.rows[0].cells[0].text, "a | b");
    }

    #[test]
    fn empty_quote_line_merges_into_one_band() {
        let source = "> quoted\n> \n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let quotes: Vec<(usize, usize, BlockVisual)> = projection
            .blocks
            .iter()
            .filter(|&&(_, _, visual)| matches!(visual, BlockVisual::Quote(_)))
            .copied()
            .collect();
        assert_eq!(
            quotes,
            [(0, 1, BlockVisual::Quote(1))],
            "adjacent quote rows must share one band: {:?}",
            projection.blocks
        );
    }

    #[test]
    fn table_padding_lets_the_caret_reach_the_next_cell() {
        let source = "| a | b |\n| - | - |\n| 1 | 2 |\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let display = projection.text();
        let one = source.rfind('1').expect("first cell");
        let two = source.rfind('2').expect("second cell");
        // Park the caret on the source byte right after `1`, i.e. in the
        // display-only padding. Stepping right must eventually reach `2`.
        let mut display_byte = projection.source_to_display(one + 1);
        let mut reached = None;
        while let Some(next) = step_display(display, display_byte, true) {
            display_byte = next;
            let source_byte = projection.display_to_source(next);
            if source_byte > one + 1 {
                reached = Some(source_byte);
                break;
            }
            if display_byte >= display.len() {
                break;
            }
        }
        assert_eq!(reached, Some(two), "{display:?}");
    }

    #[test]
    fn quote_content_starts_at_the_left_edge_of_the_band() {
        let source = "> hi\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let display = projection.text();
        assert_eq!(display, "  hi\n");
        // The hidden `> ` bytes snap to the content start in both directions,
        // so typing or clicking never lands before the quote marker.
        assert_eq!(projection.display_to_source(0), 2, "{display:?}");
        assert_eq!(projection.source_to_display(2), 2, "{display:?}");
    }

    #[test]
    fn quote_caret_never_sits_before_the_marker() {
        let source = "> A quiet page.\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let display = projection.text();
        assert_eq!(display, "  A quiet page.\n", "{display:?}");
        assert_eq!(projection.display_to_source(0), 2, "{display:?}");
        assert_eq!(projection.source_to_display(2), 2, "{display:?}");
    }

    #[test]
    fn rendered_prefixes_leave_the_caret_on_the_content() {
        // Quote bars, bullets, ordered numbers and task boxes are all rendered
        // structure. A caret anywhere in their source markers, and a click
        // anywhere on their glyphs, must resolve to the content after them.
        let cases: &[(&str, usize, usize)] = &[
            ("> quote\n", 2, 2),
            ("- item\n", 2, "• ".len()),
            ("1. item\n", 3, "1. ".len()),
            ("- [ ] todo\n", 6, "☐ ".len()),
            ("- [x] done\n", 6, "☑ ".len()),
            ("> - item\n", 4, 2 + "• ".len()),
        ];
        for &(source, content, display) in cases {
            let parsed = parse(source);
            let projection = Projected::new(source, &parsed, Selection::caret(0));
            assert_eq!(
                projection.source_to_display(0),
                display,
                "a caret at the line start must render after the prefix: {source:?}"
            );
            assert_eq!(
                projection.display_to_source(0),
                content,
                "clicking the prefix must land on the content: {source:?}"
            );
            assert_eq!(
                projection.display_to_source(display),
                content,
                "clicking the content start must keep it: {source:?}"
            );
        }
    }

    #[test]
    fn empty_quote_line_caret_maps_after_the_marker() {
        let source = "> \n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        assert_eq!(projection.display_to_source(0), 2);
    }

    #[test]
    fn display_to_source_never_runs_backwards() {
        // Every rendered decoration must map onto its own source line. A shared
        // anchor (all quote bars pointing at the block start, every table
        // separator pointing at the table start) makes the mapping run
        // backwards, which is what made the caret snap back and appear stuck.
        let cases = [
            core::document::welcome_document(),
            "> first line\n> second line\n> third line\n".to_owned(),
            "> > nested one\n> > nested two\n".to_owned(),
            "> ```js\n> one()\n> ```\n> \n> after\n".to_owned(),
            "- item one\n  continuation line\n- item two\n  another\n".to_owned(),
            "| a | b |\n| :-: | --: |\n| 1 | 2 |\n".to_owned(),
        ];
        for source in cases {
            let parsed = parse(&source);
            let projection = Projected::new(&source, &parsed, Selection::caret(usize::MAX));
            let display = projection.text().to_owned();
            let mut previous = 0;
            for byte in 0..=display.len() {
                let current = projection.display_to_source(byte);
                assert!(
                    current >= previous,
                    "display_to_source ran backwards at display {byte}: \
                     {previous} -> {current}\n{display:?}\n{source:?}"
                );
                previous = current;
            }
        }
    }

    #[test]
    fn nested_quote_text_steps_in_per_level() {
        let source = "> outer\n> > inner\n> > > deepest\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let lines: Vec<&str> = projection.text().lines().collect();
        // Two spaces per level, clearing each nesting rule and its pitch.
        assert_eq!(lines, ["  outer", "    inner", "      deepest"]);
    }

    #[test]
    fn wide_table_headers_keep_the_regular_face() {
        // A bold CJK header resolves to a fallback face with a wider advance,
        // which drifts the `│` grid away from the rows below it.
        let wide = format_style(&Run {
            style: InlineStyle::default(),
            tone: Tone::TableHeader { wide: true },
        });
        assert_eq!(wide.font, None, "double-width header must not be bold");
        let ascii = format_style(&Run {
            style: InlineStyle::default(),
            tone: Tone::TableHeader { wide: false },
        });
        assert_eq!(
            ascii.font.map(|font| font.weight),
            Some(Weight::Bold),
            "ASCII headers keep the bold face"
        );
    }

    #[test]
    fn heading_sizes_step_down_with_level() {
        let sizes: Vec<f32> = (1..=6)
            .map(|level| heading_draw_size("Heading", level, 780.0).expect("fits"))
            .collect();
        for pair in sizes.windows(2) {
            assert!(pair[0] > pair[1], "heading sizes must descend: {sizes:?}");
        }
        assert!(
            sizes[0] > ui().font_size * 1.2,
            "H1 must be visibly larger than body text"
        );
    }

    #[test]
    fn only_heading_lines_are_painted_by_the_renderer() {
        let source = "# One\n\nbody text\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let hidden = scaled_heading_lines(&projection, 780.0);
        assert!(hidden[0], "the heading line is drawn by the renderer");
        assert!(!hidden[2], "body text stays with the engine");
    }

    #[test]
    fn a_heading_too_long_for_the_column_stays_with_the_engine() {
        let source = format!("# {}\n", "word ".repeat(80));
        let parsed = parse(&source);
        let projection = Projected::new(&source, &parsed, Selection::caret(0));
        let hidden = scaled_heading_lines(&projection, 300.0);
        assert!(
            hidden.iter().all(|&hidden| !hidden),
            "a heading that cannot fit a readable size must keep the engine's text"
        );
    }

    #[test]
    fn table_renders_grid() {
        let source = "intro\n\n| a | b |\n| - | - |\n| 1 | 2 |\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let text = projection.text();
        assert!(text.contains("a │ b"), "header: {text:?}");
        assert!(
            projection
                .blocks
                .iter()
                .any(|&(_, _, visual)| visual == BlockVisual::TableRule),
            "header rule is drawn, not typed: {text:?}"
        );
        assert_eq!(
            text.matches('\n').count(),
            source.matches('\n').count(),
            "line count: {text:?}"
        );
    }

    #[test]
    fn audit_all_syntax() {
        let source = concat!(
            "---\n",
            "title: Meta\n",
            "tags: [a, b]\n",
            "---\n",
            "\n",
            "intro\n",
            "\n",
            "# Heading 1\n",
            "## Heading 2\n",
            "### Heading 3\n",
            "#### Heading 4\n",
            "##### Heading 5\n",
            "###### Heading 6\n",
            "\n",
            "Setext One\n",
            "==========\n",
            "\n",
            "Setext Two\n",
            "----------\n",
            "\n",
            "para **bold** *italic* ~~strike~~ ==hi== `code` [link](https://x.y) ![img](a.png) <https://auto.z>\n",
            "\n",
            "> quote one\n",
            "> quote two\n",
            "\n",
            "- bullet\n",
            "- second\n",
            "  - nested\n",
            "\n",
            "1. first\n",
            "2. second\n",
            "\n",
            "3. starts at three\n",
            "4. next\n",
            "\n",
            "- [ ] open task\n",
            "- [x] done task\n",
            "\n",
            "```rust\n",
            "fn main() {}\n",
            "```\n",
            "\n",
            "| a | b |\n",
            "| - | - |\n",
            "| 1 | 2 |\n",
            "\n",
            "| l | c | r |\n",
            "| :- | :-: | -: |\n",
            "| a \\| b | `c` | **d** |\n",
            "\n",
            "---\n",
            "\n",
            "***\n",
            "\n",
            "___\n",
            "\n",
            "hard break line  \n",
            "next line\n",
            "\n",
            "escape \\*not italic\\* and entity &amp;\n",
            "\n",
            "<div>html block</div>\n",
            "\n",
            "soft wrapped\n",
            "paragraph line two\n",
            "\n",
            "### Closing hashes ###\n",
            "\n",
            "***both*** and `a ``tick`` b` and [with title](https://t.y \"T\")\n",
            "\n",
            "> outer\n",
            "> > inner **bold**\n",
            "\n",
            "- outer item\n",
            "  continued line\n",
            "\n",
            "[ref link][id] and <span>inline html</span>\n",
            "\n",
            "[id]: https://ref.example\n",
            "\n",
            "footnote ref[^1] and math $x^2$\n",
            "\n",
            "display math\n",
            "\n",
            "$$\n",
            "x + y\n",
            "$$\n",
            "\n",
            "[^1]: the note\n",
            "\n",
            "    indented code line\n",
        );
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        assert_eq!(
            projection.text().matches('\n').count(),
            source.matches('\n').count(),
            "display must keep one line per source line"
        );

        // A caret inside every construct must still make both shells show the
        // same text: echo strategies reveal markers, and a drift here means a
        // click or an arrow key lands on different glyphs.
        let theme = theme::LoadedTheme::builtin().theme;
        let find = |needle: &str, delta: usize| {
            source.find(needle).map(|at| at + delta).unwrap_or_default()
        };
        let probes = [
            0,
            source.len(),
            find("title:", 2),
            find("# Heading 1", 3),
            find("###### Heading 6", 9),
            find("Setext One", 4),
            find("**bold**", 3),
            find("~~strike~~", 3),
            find("==hi==", 3),
            find("`code`", 2),
            find("> quote one", 3),
            find("- bullet", 3),
            find("1. first", 4),
            find("3. starts", 3),
            find("[ ]", 1),
            find("```rust", 4),
            find("fn main", 3),
            find("| a |", 2),
            find("a \\| b", 3),
            find("hard break", 6),
            find("\\*not italic\\*", 4),
            find("<div>", 1),
            find("$x^2$", 2),
            find("x + y", 2),
            find("[id]:", 2),
            find("[^1]:", 2),
            find("    indented", 6),
        ];

        let mut mismatches = Vec::new();
        for caret in probes {
            let parsed = parse(source);
            let iced = Projected::new(source, &parsed, Selection::caret(caret));

            let mut native_doc = Document::from_text(source);
            native_doc.set_selection(Selection::caret(caret));
            let native = view::render::build(&mut native_doc, &theme, &view::render::NoImages);

            let iced_count = iced.text().split('\n').count();
            if iced_count != native.lines.len() {
                mismatches.push(format!(
                    "caret {caret}: iced has {iced_count} display lines, native {}",
                    native.lines.len()
                ));
                continue;
            }
            for (line, target) in native.lines.iter().enumerate() {
                let start = iced.line_starts[line];
                let next = iced
                    .line_starts
                    .get(line + 1)
                    .copied()
                    .unwrap_or(iced.text.len());
                let end = if next > start && iced.text.as_bytes().get(next - 1) == Some(&b'\n') {
                    next - 1
                } else {
                    next
                };
                let theirs = iced.line(line);
                if theirs != target.text {
                    mismatches.push(format!(
                        "caret {caret} line {line}: iced={theirs:?} native={:?}",
                        target.text
                    ));
                    continue;
                }

                // A zero-width source segment is invisible filler: whether it is
                // atomic only affects line breaking, not where a caret lands, and
                // the native table deliberately keeps its filler breakable.
                let their_segs: Vec<(Range<usize>, Range<usize>, bool, bool)> = iced
                    .map
                    .iter()
                    .filter(|seg| start <= seg.display.start && seg.display.start < end)
                    .map(|seg| {
                        (
                            seg.display.start - start..seg.display.end - start,
                            seg.source.clone(),
                            seg.atomic && !seg.source.is_empty(),
                            seg.prefix,
                        )
                    })
                    .collect();
                let our_segs: Vec<(Range<usize>, Range<usize>, bool, bool)> = target
                    .segs
                    .iter()
                    .map(|seg| {
                        (
                            seg.display.clone(),
                            seg.source.clone(),
                            seg.atomic && !seg.source.is_empty(),
                            seg.prefix,
                        )
                    })
                    .collect();
                if their_segs != our_segs {
                    mismatches.push(format!(
                        "caret {caret} line {line} mapping: iced={their_segs:?} native={our_segs:?}"
                    ));
                }

                // Styled runs must cover the same bytes with the same face and
                // tone, or emphasis, links and code tint drift apart.
                let mut their_runs: Vec<(usize, usize, String, String, Option<&'static str>)> =
                    iced.runs
                        .iter()
                        .filter_map(|(range, run)| {
                            let from = range.start.max(start);
                            let to = range.end.min(end);
                            (from < to).then(|| {
                                let (tone, code) = iced_tone_key(run.tone);
                                (from - start, to - start, style_key(run.style), tone, code)
                            })
                        })
                        .collect();
                their_runs.sort_unstable();
                let mut our_runs: Vec<(usize, usize, String, String, Option<&'static str>)> =
                    target
                        .runs
                        .iter()
                        .map(|run| {
                            let (tone, code) = view_tone_key(run.tone, run.code);
                            (run.start, run.end, style_key(run.style), tone, code)
                        })
                        .collect();
                our_runs.sort_unstable();
                if their_runs != our_runs {
                    mismatches.push(format!(
                        "caret {caret} line {line} runs: iced={their_runs:?} native={our_runs:?}"
                    ));
                }
            }

            // Block decorations must cover the same rows. A setext underline is
            // stored as a visual on the iced side and as a line flag natively.
            let mut their_visuals: Vec<(usize, usize, String)> = Vec::new();
            for &(from, to, visual) in &iced.blocks {
                if let BlockVisual::HeadingUnderline(level) = visual {
                    if native.lines.get(from).and_then(|line| line.underline) != Some(level) {
                        mismatches.push(format!(
                            "caret {caret} setext underline missing on line {from}"
                        ));
                    }
                    continue;
                }
                their_visuals.push((from, to, iced_visual_key(visual)));
            }
            their_visuals.sort_unstable();
            let mut our_visuals: Vec<(usize, usize, String)> = native
                .visuals
                .iter()
                .map(|visual| (visual.from, visual.to, view_visual_key(visual.kind)))
                .collect();
            our_visuals.sort_unstable();
            if their_visuals != our_visuals {
                mismatches.push(format!(
                    "caret {caret} visuals: iced={their_visuals:?} native={our_visuals:?}"
                ));
            }
            let mut their_fences = iced.card_fences.clone();
            their_fences.sort_unstable();
            let mut our_fences = native.card_fences.clone();
            our_fences.sort_unstable();
            if their_fences != our_fences {
                mismatches.push(format!(
                    "caret {caret} card fences: iced={their_fences:?} native={our_fences:?}"
                ));
            }

            // Task boxes toggle from the same glyphs, and the fence badge must
            // show the same name (or stay hidden while the fence is edited).
            for (line, target) in native.lines.iter().enumerate() {
                let start = iced.line_starts[line];
                let next = iced
                    .line_starts
                    .get(line + 1)
                    .copied()
                    .unwrap_or(iced.text.len());
                let end = if next > start && iced.text.as_bytes().get(next - 1) == Some(&b'\n') {
                    next - 1
                } else {
                    next
                };
                let their_tasks: Vec<(Range<usize>, Range<usize>)> = iced
                    .map
                    .iter()
                    .filter(|seg| seg.task && start <= seg.display.start && seg.display.start < end)
                    .map(|seg| {
                        (
                            seg.display.start - start..seg.display.end - start,
                            seg.source.clone(),
                        )
                    })
                    .collect();
                let our_tasks: Vec<(Range<usize>, Range<usize>)> = target
                    .task_range
                    .clone()
                    .zip(target.task_source.clone())
                    .into_iter()
                    .collect();
                if their_tasks != our_tasks {
                    mismatches.push(format!(
                        "caret {caret} line {line} tasks: iced={their_tasks:?} native={our_tasks:?}"
                    ));
                }
            }
            for label in &iced.code_labels {
                let Some(target) = native.lines.get(label.from) else {
                    mismatches.push(format!("caret {caret} fence label on a missing line"));
                    continue;
                };
                if label.editing {
                    if target.fence_lang.is_some()
                        || target.fence_range.is_some()
                        || target.fence_headerless
                    {
                        mismatches.push(format!(
                            "caret {caret} line {} badge kept while editing the fence",
                            label.from
                        ));
                    }
                } else if label.hint {
                    if !target.fence_headerless || target.fence_lang.is_some() {
                        mismatches.push(format!(
                            "caret {caret} line {}: headerless fence not trimmed",
                            label.from
                        ));
                    }
                } else if target.fence_lang.as_deref() != Some(label.text.as_str())
                    || target.fence_range.clone() != Some(label.source.clone())
                {
                    mismatches.push(format!(
                        "caret {caret} line {} fence: iced={:?}/{:?} native={:?}/{:?}",
                        label.from, label.text, label.source, target.fence_lang, target.fence_range
                    ));
                }
            }
        }
        assert!(
            mismatches.is_empty(),
            "{} line(s) differ:\n{}",
            mismatches.len(),
            mismatches.join("\n")
        );
    }

    #[test]
    fn quoted_code_keeps_its_own_angle_bracket() {
        let source = "> ```\n> > shell prompt\n> ```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        assert!(
            projection.text().contains("> shell prompt"),
            "only the quote marker is hidden: {:?}",
            projection.text()
        );
    }

    #[test]
    fn quoted_code_hides_markers_and_uses_one_quote_band() {
        let source = concat!(
            "> text\n",
            ">\n",
            "> ```js\n",
            "> one()\n",
            "> two()\n",
            "> ```\n",
            ">\n",
            "> after\n",
        );
        let parsed = parse(source);
        // The closing fence must be recognized even though every line starts
        // with `> `; otherwise the block degrades into literal paragraph text.
        let code = parsed
            .blocks
            .iter()
            .find(|block| block.is_code())
            .expect("quoted fence must parse as code");
        assert_eq!(code.quote_depth, 1);
        assert_eq!(
            code.prefix
                .iter()
                .filter(|prefix| prefix.kind == PrefixKind::Fence)
                .count(),
            2,
            "opening and closing fence both hidden"
        );

        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let text = projection.text();
        assert!(!text.contains("```"), "{text:?}");
        assert!(
            !text.contains("> one"),
            "quote markers leak into code: {text:?}"
        );
        assert!(text.contains("one()"), "{text:?}");
        assert!(text.contains("after"), "{text:?}");
        // Code maps in place: a click on `one()` lands on the code byte, not
        // after the whole block.
        let display = text.find("one()").expect("code text");
        assert_eq!(
            projection.display_to_source(display),
            source.find("one()").expect("code source")
        );

        let quotes: Vec<(usize, usize, BlockVisual)> = projection
            .blocks
            .iter()
            .filter(|&&(_, _, visual)| matches!(visual, BlockVisual::Quote(_)))
            .copied()
            .collect();
        assert_eq!(
            quotes,
            [(0, 7, BlockVisual::Quote(1))],
            "paragraphs, blank quote lines and the code card must share one band"
        );
        assert!(
            projection
                .blocks
                .iter()
                .any(|&(_, _, visual)| visual == BlockVisual::Code),
            "the code card must survive inside the quote"
        );
    }

    /// Compare inline styles by their flags so the two shells' `InlineStyle`
    /// types never need to be united.
    fn style_key(style: InlineStyle) -> String {
        [
            style.bold,
            style.italic,
            style.strikethrough,
            style.highlight,
            style.code,
            style.link,
            style.image,
            style.math,
            style.footnote,
            style.syntax,
        ]
        .iter()
        .map(|flag| if *flag { '1' } else { '0' })
        .collect()
    }

    fn iced_tone_key(tone: Tone) -> (String, Option<&'static str>) {
        match tone {
            Tone::Plain => ("plain".to_owned(), None),
            Tone::Heading(level) => (format!("heading-{level}"), None),
            Tone::HeadingScaled(level) => (format!("heading-scaled-{level}"), None),
            Tone::Bullet | Tone::Task => ("bullet".to_owned(), None),
            Tone::QuoteMark => ("quote-mark".to_owned(), None),
            Tone::TableHeader { wide } => (format!("table-header-{wide}"), None),
            Tone::TableSeparator => ("table-separator".to_owned(), None),
            Tone::TablePad => ("table-pad".to_owned(), None),
            Tone::CodeComment => ("plain".to_owned(), Some("comment")),
            Tone::CodeKeyword => ("plain".to_owned(), Some("keyword")),
            Tone::CodeString => ("plain".to_owned(), Some("string")),
            Tone::CodeNumber => ("plain".to_owned(), Some("number")),
        }
    }

    fn view_tone_key(
        tone: view::render::Tone,
        code: Option<view::render::CodeTone>,
    ) -> (String, Option<&'static str>) {
        let code = code.map(|tone| match tone {
            view::render::CodeTone::Comment => "comment",
            view::render::CodeTone::Keyword => "keyword",
            view::render::CodeTone::String => "string",
            view::render::CodeTone::Number => "number",
        });
        let tone = match tone {
            view::render::Tone::Plain => "plain".to_owned(),
            view::render::Tone::Heading(level) => format!("heading-{level}"),
            view::render::Tone::Bullet => "bullet".to_owned(),
            view::render::Tone::QuoteMark => "quote-mark".to_owned(),
            view::render::Tone::TableHeader { wide } => format!("table-header-{wide}"),
            view::render::Tone::TableSeparator => "table-separator".to_owned(),
            view::render::Tone::TablePad => "table-pad".to_owned(),
        };
        (tone, code)
    }

    fn iced_visual_key(visual: BlockVisual) -> String {
        match visual {
            BlockVisual::Code => "code".to_owned(),
            BlockVisual::FrontMatter => "front-matter".to_owned(),
            BlockVisual::Table => "table".to_owned(),
            BlockVisual::TableRule => "table-rule".to_owned(),
            BlockVisual::Rule => "rule".to_owned(),
            BlockVisual::Quote(depth) => format!("quote-{depth}"),
            BlockVisual::Heading(level) => format!("heading-{level}"),
            BlockVisual::HeadingUnderline(level) => format!("heading-underline-{level}"),
            BlockVisual::Math => "math".to_owned(),
            BlockVisual::Image(_) => "image".to_owned(),
        }
    }

    fn view_visual_key(kind: view::render::VisualKind) -> String {
        match kind {
            view::render::VisualKind::Code => "code".to_owned(),
            view::render::VisualKind::FrontMatter => "front-matter".to_owned(),
            view::render::VisualKind::Table => "table".to_owned(),
            view::render::VisualKind::TableRule => "table-rule".to_owned(),
            view::render::VisualKind::Quote(depth) => format!("quote-{depth}"),
            view::render::VisualKind::Heading(level) => format!("heading-{level}"),
            view::render::VisualKind::Math => "math".to_owned(),
            view::render::VisualKind::Image => "image".to_owned(),
            view::render::VisualKind::Rule => "rule".to_owned(),
        }
    }
}
