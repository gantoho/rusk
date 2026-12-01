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
    Alignment, Block, BlockKind, ImageInfo, InlineStyle, ListKind, ListMarker, ParsedDocument,
    PrefixKind,
};
use core::nodes::{EchoStrategy, line_of, line_starts, segment};
use core::projection::project;
use core::{Document, Edit, EditKind, Selection, Transaction};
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
fn line_height() -> LineHeight {
    LineHeight::Relative(ui().line_height)
}

/// The line height in logical pixels for the current font size.
fn line_height_px() -> f32 {
    line_height().to_absolute(Pixels(ui().font_size)).0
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

/// Cap on how many find matches are resolved into rectangles per layout.
pub const FIND_MAX: usize = 500;

/// Horizontal inset for the text column; `content_padding_x` is the minimum.
fn content_padding(width: f32) -> f32 {
    let metrics = ui().metrics;
    let base = metrics.content_padding_x;
    let available = (width - base * 2.0 - metrics.scrollbar_gutter).max(1.0);
    if available <= MEASURE {
        base
    } else {
        base + (available - MEASURE) * 0.5
    }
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
    engine.move_to(Cursor {
        position,
        selection: None,
    });
    match engine.selection() {
        editor::Selection::Caret(point) => point.y,
        editor::Selection::Range(rectangles) => rectangles.first().map_or(0.0, |rect| rect.y),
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
    Table,
    /// The thin horizontal separator under a table's header row.
    TableRule,
    Rule,
    Quote,
    /// A heading level marker: a left accent bar whose colour steps with H1-H6.
    Heading(u8),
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
                    } else if let Some(depth) = quote_only_depth(&source[line_start..content_end]) {
                        // A line that is only quote markers (`> `) belongs to no
                        // block, but it is still inside the quote: render its
                        // bar instead of leaking the raw marker.
                        let mut line = Line::default();
                        // The bar consumes the markers of this line, so a caret
                        // on any of them resolves past the bar instead of
                        // sitting before it.
                        line.pieces.push(Piece {
                            display: "│ ".repeat(depth),
                            source: line_start..content_end,
                            style: InlineStyle::default(),
                            tone: Tone::QuoteBar,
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
        for (index, block) in parsed.blocks.iter().enumerate() {
            let node = &node_map.nodes[index];
            if active_node == Some(index) && node.strategy == EchoStrategy::Source {
                continue;
            }
            if let Some(visual) = visual_for(block) {
                // A fenced code block's closing fence is structure, not content:
                // the card must stop at the last content line so it never shows a
                // blank row the source does not have. Indented code and front
                // matter have no closing fence and keep their full span.
                let end_line = if matches!(&block.kind, BlockKind::CodeBlock(_)) {
                    block
                        .prefix
                        .iter()
                        .filter(|prefix| {
                            prefix.kind == PrefixKind::Fence
                                && prefix.range.start > block.range.start
                        })
                        .map(|prefix| line_of(source_line_starts, prefix.range.start))
                        .min()
                        .map_or(node.end_line, |closing| closing.saturating_sub(1))
                        .max(node.start_line)
                } else {
                    node.end_line
                };
                let start = line_map[node.start_line];
                let end = line_map[end_line];
                blocks.push((start, end, visual));
                // The delimiter row is drawn as a crisp hairline instead of a
                // row of `─` glyphs, which never align across fonts.
                if visual == BlockVisual::Table && start < end {
                    blocks.push((start + 1, start + 1, BlockVisual::TableRule));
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
            let covered = blocks.iter().any(|&(from, to, visual)| {
                visual == BlockVisual::Quote && from <= display && display <= to
            });
            if !covered {
                blocks.push((display, display, BlockVisual::Quote));
            }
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
        }
    }

    /// The bytes currently shown.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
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
        BlockKind::CodeBlock(_) | BlockKind::FrontMatter => Some(BlockVisual::Code),
        BlockKind::Table => Some(BlockVisual::Table),
        BlockKind::Rule => Some(BlockVisual::Rule),
        _ if block.quote_depth > 0 => Some(BlockVisual::Quote),
        BlockKind::Heading(level) => Some(BlockVisual::Heading(*level)),
        _ => None,
    }
}

/// A semantic tint applied on top of the inline style, used purely for the
/// visual polish of rendered blocks (headings, list bullets, etc.).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tone {
    #[default]
    Plain,
    Heading(u8),
    Bullet,
    QuoteBar,
    TableHeader,
    CodeLang,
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
///   the block *is* the markdown node (heading, HTML block, rule, image). Its
///   decoration is suppressed, so `---` never appears together with a drawn
///   rule.
/// - `Content`: structure stays rendered (`•`, `│`) and only the inline node
///   under the caret reveals its markers. Paragraphs use this so a `**bold**`
///   elsewhere on the line stays hidden while the caret is on plain text.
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
        BlockKind::CodeBlock(_) => code_lines(block, source, starts, start, end),
        BlockKind::Table if block.table.is_some() => table_lines(block, count),
        // A heading inside a quote is built by the heading path, which does not
        // add the quote bar; do it here so the quote structure stays visible.
        BlockKind::Heading(_) if block.quote_depth > 0 => {
            let mut lines = heading_lines(block, source, count, text_reveal);
            push_quote_bar(&mut lines, block.quote_depth, source, starts, start);
            lines
        }
        BlockKind::Heading(_) => heading_lines(block, source, count, text_reveal),
        // HTML and front matter are shown verbatim in a code card.
        BlockKind::Html | BlockKind::FrontMatter => (start..=end)
            .map(|line| {
                let (line_start, content_end, _) = line_bounds(source, starts, line);
                raw_line(source, line_start, content_end, code_style(), false)
            })
            .collect(),
        BlockKind::Image(info) => image_lines(info, count),
        BlockKind::Rule => Vec::new(),
        _ if block.quote_depth > 0 => quote_lines(block, source, count, text_reveal, starts, start),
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
                if !matches!(piece.tone, Tone::QuoteBar | Tone::Bullet | Tone::Task) {
                    piece.style.strikethrough = true;
                }
            }
        }
    }

    if let Some(marker) = &block.list_marker {
        if let Some(first) = lines.first_mut() {
            // The bullet follows the quote bar (`│ • item`), never precedes it.
            let at = prefix_len(first);
            // The marker plus any indentation before it is structure: a caret
            // on any of those bytes belongs to the content after the prefix.
            let (line_start, line_end, _) = line_bounds(source, starts, start);
            let item_start = (line_start + quote_prefix_len(&source[line_start..line_end]))
                .min(marker.source.start);
            first.pieces.insert(
                at,
                Piece {
                    display: list_prefix(marker, block.list_depth),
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
            let at = prefix_len(line).min(line.pieces.len());
            // Each continuation indent maps to its own source line, so the
            // mapping stays monotonic and vertical movement can cross lines.
            let anchor = starts
                .get(start + offset)
                .copied()
                .unwrap_or(block.range.start);
            line.pieces.insert(
                at,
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
        // A continuation block inside a list keeps the list's indentation.
        let indent = "  ".repeat(block.list_depth.saturating_sub(1));
        if let Some(first) = lines.first_mut() {
            let at = prefix_len(first).min(first.pieces.len());
            first.pieces.insert(
                at,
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

    fit_lines(lines, count)
}

/// The number of leading pieces that belong to the rendered block prefix
/// (currently the quote bars).
fn prefix_len(line: &Line) -> usize {
    line.pieces
        .iter()
        .take_while(|piece| piece.tone == Tone::QuoteBar)
        .count()
}

/// Insert the rendered quote bar at the start of every line.
///
/// Each bar maps to *its own* source line, never to the block's first line:
/// a shared anchor would make `display_to_source` run backwards on continuation
/// lines, so moving the caret down into a later bar would map back to the first
/// line and the layout would snap it back (the caret appears stuck).
fn push_quote_bar(
    lines: &mut [Line],
    depth: usize,
    source: &str,
    starts: &[usize],
    first_line: usize,
) {
    let bar = "│ ".repeat(depth.max(1));
    for (offset, line) in lines.iter_mut().enumerate() {
        let start = starts
            .get(first_line + offset)
            .copied()
            .unwrap_or(source.len());
        let end = starts
            .get(first_line + offset + 1)
            .copied()
            .unwrap_or(source.len());
        let anchor = start + quote_prefix_len(&source[start..end]);
        line.pieces.insert(
            0,
            Piece {
                display: bar.clone(),
                // The bar consumes the `>` markers of its own line: a caret
                // anywhere in them resolves to the content after the bar.
                source: start..anchor,
                style: InlineStyle::default(),
                tone: Tone::QuoteBar,
                atomic: true,
            },
        );
    }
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
    // Headings render with their `#` run hidden unless the node is `Content`
    // (a heading inside a list item or quote) and currently edited, in which
    // case the caller passes the real selection so inline markers can be seen.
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

fn quote_lines(
    block: &Block,
    source: &str,
    count: usize,
    reveal: Selection,
    starts: &[usize],
    first_line: usize,
) -> Vec<Line> {
    let projection = project(block, source, reveal);
    let mut lines = fit_lines(projection_lines(&projection), count);
    push_quote_bar(&mut lines, block.quote_depth, source, starts, first_line);
    lines
}

fn image_lines(info: &ImageInfo, count: usize) -> Vec<Line> {
    let label = if info.alt.trim().is_empty() {
        info.url.clone()
    } else {
        info.alt.clone()
    };
    let mut line = Line::default();
    line.pieces.push(Piece {
        display: format!("[image] {label}"),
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
) -> Vec<Line> {
    // The scanner keeps state across lines, so it has to see the content lines
    // in order; fence lines are skipped and never feed it.
    let language = match &block.kind {
        BlockKind::CodeBlock(info) => info.language.as_deref(),
        _ => None,
    };
    let mut highlighter = crate::highlight::Highlighter::new(language);

    let mut lines: Vec<Line> = (start..=end)
        .map(|line| {
            let (line_start, content_end, _) = line_bounds(source, starts, line);
            let is_fence = block.prefix.iter().any(|prefix| {
                prefix.kind == PrefixKind::Fence
                    && prefix.range.start <= line_start
                    && line_start < prefix.range.end
            });
            if is_fence {
                return Line::default();
            }
            let content = &source[line_start..content_end];
            let mut line = raw_line(
                source,
                line_start,
                content_end,
                InlineStyle::default(),
                false,
            );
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

    // Show the language label on the opening fence row; without one, show a
    // clickable "语言" hint so a plain block can be given a language in place.
    let opening_fence = block
        .prefix
        .iter()
        .find(|prefix| prefix.kind == PrefixKind::Fence && prefix.range.start == block.range.start);
    let has_label = match &block.kind {
        BlockKind::CodeBlock(info) => info
            .language
            .as_ref()
            .is_some_and(|lang| !lang.trim().is_empty()),
        _ => false,
    };
    if let BlockKind::CodeBlock(info) = &block.kind
        && let Some(language) = info
            .language
            .as_ref()
            .filter(|lang| !lang.trim().is_empty())
        && let Some(prefix) = opening_fence
        && let Some(first) = lines.first_mut()
    {
        // Map only the language bytes, not the whole opener (which
        // ends in a newline). Otherwise the run swallows the content
        // position and the caret is drawn at the end of the label
        // instead of on the first content line. Not atomic: the caret
        // steps through the name so it can be edited in place.
        let opener_end = prefix.range.end.saturating_sub(1).max(prefix.range.start);
        let opener = &source[prefix.range.start..opener_end];
        let offset = opener.find(language.as_str()).unwrap_or(0);
        let language_start = prefix.range.start + offset;
        first.pieces.push(Piece {
            display: language.clone(),
            source: language_start..language_start + language.len(),
            style: InlineStyle::default(),
            tone: Tone::CodeLang,
            atomic: false,
        });
    } else if let Some(prefix) = opening_fence
        && !has_label
        && let Some(first) = lines.first_mut()
    {
        // An empty source range on purpose: clicking the hint puts the caret
        // right after the opening backticks, where the language name is typed
        // straight into the fence's info string. The card stays rendered; the
        // backticks are never shown.
        let at = (prefix.range.start + 3).min(prefix.range.end);
        first.pieces.push(Piece {
            display: "语言".to_owned(),
            source: at..at,
            style: InlineStyle::default(),
            tone: Tone::CodeLang,
            atomic: true,
        });
    }

    lines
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

/// Render a table as a monospace grid: padded cells joined by `│`, with a
/// `─┼─` rule under the header. One display line per source row.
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
                        push_atomic(&mut line, " │ ", prev_end..next_start);
                    }
                    match data.cells.get(index) {
                        Some(cell) => {
                            let tone = if row == 0 {
                                Tone::TableHeader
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
            prefix: matches!(piece.tone, Tone::QuoteBar | Tone::Bullet | Tone::Task),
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
        let start = self.line_starts.get(self.current).copied().unwrap_or(0);
        let end = start + line.len();
        self.current += 1;

        let mut out = Vec::new();
        for (run, highlight) in &self.runs {
            if run.end <= start || run.start >= end {
                continue;
            }
            let from = run.start.max(start) - start;
            let to = run.end.min(end) - start;
            if from < to {
                out.push((from..to, *highlight));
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
        Tone::QuoteBar => {
            return Format {
                color: Some(ui.editor.quote_bar),
                font: None,
            };
        }
        Tone::CodeLang => {
            return Format {
                color: Some(ui.editor.syntax),
                font: None,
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
        Tone::TableHeader | Tone::Plain => {}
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

    let header = run.tone == Tone::TableHeader;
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
    /// While the find input holds the keyboard, the editor must not act on
    /// key events: every widget sees every event, so this flag is the only
    /// thing keeping typing out of the document.
    find_keys: &'a Cell<bool>,
    on_message: Box<dyn Fn(Message) -> AppMessage + 'a>,
}

impl<'a, AppMessage> Editor<'a, AppMessage> {
    /// Create an editor that renders `doc` through `projected`.
    pub fn new(
        doc: &'a Document,
        projected: &'a Projected,
        find: Vec<std::ops::Range<usize>>,
        reveal: &'a Cell<bool>,
        find_keys: &'a Cell<bool>,
        on_message: impl Fn(Message) -> AppMessage + 'a,
    ) -> Self {
        Self {
            doc,
            projected,
            find,
            reveal,
            find_keys,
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
    ime_requested: bool,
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
    /// Pre-resolved lines to draw through struck-through text.
    strikes: Vec<Rectangle>,
    /// Pre-resolved backgrounds behind inline code.
    code_chips: Vec<Rectangle>,
    /// Pre-resolved underlines below link text.
    underlines: Vec<Rectangle>,
    /// Pre-resolved backgrounds behind a code block's language tag.
    lang_chips: Vec<Rectangle>,
    /// Pre-resolved find-match rectangles, `(rect, is_current)`.
    find_hits: Vec<(Rectangle, bool)>,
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
            focused: true,
            ime_requested: false,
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
            strikes: Vec::new(),
            code_chips: Vec::new(),
            underlines: Vec::new(),
            lang_chips: Vec::new(),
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
        let padding = content_padding(bounds.width);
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
        for &(start, end, visual) in &self.projected.blocks {
            let top = probe_line(
                &mut state.engine,
                Position {
                    line: start.min(line_count - 1),
                    column: 0,
                },
            );
            let bottom = if end + 1 < line_count {
                probe_line(
                    &mut state.engine,
                    Position {
                        line: end + 1,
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
            visuals.push((visual, top, (bottom - top).max(lh)));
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

        // Resolve inline-code chips, link underlines, language tags and
        // struck-through runs into drawable rectangles. The text engine
        // supports none of them, so all are painted by this widget: chips and
        // underlines under the text, strike lines over it.
        state.strikes.clear();
        state.code_chips.clear();
        state.underlines.clear();
        state.lang_chips.clear();
        let code_visuals: Vec<(usize, usize)> = self
            .projected
            .blocks
            .iter()
            .filter(|(_, _, visual)| *visual == BlockVisual::Code)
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
            if (run.style.code && !in_code_card()) || run.tone == Tone::CodeLang {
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
                            if run.tone == Tone::CodeLang {
                                state.lang_chips.push(chip);
                            } else {
                                state.code_chips.push(chip);
                            }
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
        let padding = content_padding(bounds.width);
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
            // the text even when lines wrap.
            let card_x = bounds.x + padding - 12.0;
            let card_width = (bounds.width - 2.0 * (padding - 12.0)).max(0.0);
            for &(visual, top, height) in &state.visuals {
                let y = bounds.y + metrics.content_padding_top + top - scroll;
                if height <= 0.0 || y + height < bounds.y || y > bounds.y + bounds.height {
                    continue;
                }

                match visual {
                    BlockVisual::Code => {
                        fill_card(
                            renderer,
                            Rectangle::new(Point::new(card_x, y), Size::new(card_width, height)),
                            ui.editor.card_bg,
                        );
                    }
                    BlockVisual::Table => {
                        let card =
                            Rectangle::new(Point::new(card_x, y), Size::new(card_width, height));
                        fill_card(renderer, card, ui.editor.card_bg);
                        // A slightly lighter band behind the header row.
                        let header = Rectangle::new(
                            Point::new(card.x + 1.0, card.y + 1.0),
                            Size::new((card.width - 2.0).max(0.0), (height - 2.0).min(line_height)),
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
                    }
                    BlockVisual::TableRule => {
                        let rule = Rectangle::new(
                            Point::new(card_x + 14.0, y + height * 0.5 - 0.5),
                            Size::new((card_width - 28.0).max(0.0), 1.0),
                        );
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: rule,
                                ..renderer::Quad::default()
                            },
                            ui.editor.table_rule,
                        );
                    }
                    BlockVisual::Quote => {
                        let band =
                            Rectangle::new(Point::new(card_x, y), Size::new(card_width, height));
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: band,
                                border: Border {
                                    radius: Radius::from(metrics.card_radius),
                                    ..Border::default()
                                },
                                ..renderer::Quad::default()
                            },
                            ui.editor.quote_bg,
                        );
                        // The quote rule is the `│` glyph in the text itself;
                        // drawing a second bar here would double it up.
                    }
                    BlockVisual::Heading(level) => {
                        // The text engine cannot vary font size per run, so the
                        // level is carried by a left accent bar instead. Its
                        // colour steps through the same H1-H6 palette the
                        // heading text uses.
                        let index = (level.saturating_sub(1) as usize).min(ui.heading.len() - 1);
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(
                                    Point::new(card_x, y + 3.0),
                                    Size::new(3.0, (height - 6.0).max(1.0)),
                                ),
                                border: Border {
                                    radius: Radius::from(1.5),
                                    ..Border::default()
                                },
                                ..renderer::Quad::default()
                            },
                            ui.heading[index],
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

            // Current-line band: a full-width tint behind the caret's own
            // line, drawn over the block cards but under the text.
            if let editor::Selection::Caret(position) = state.engine.selection() {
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

            // A code block's language tag gets a small chip so it reads as a
            // label rather than as part of the code.
            for chip in &state.lang_chips {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: *chip + translation,
                        border: Border {
                            color: ui.editor.syntax,
                            width: 1.0,
                            radius: Radius::from(3.0),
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

            renderer.fill_editor(&state.engine, text_origin, ui.editor.text, *viewport);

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

            match state.engine.selection() {
                editor::Selection::Caret(position) => {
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
                        // A soft glow behind the caret makes it easier to find.
                        let glow = Rectangle::new(
                            Point::new(
                                position.x + translation.x - 1.0,
                                position.y + translation.y,
                            ),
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
                            Point::new(position.x + translation.x, position.y + translation.y),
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
                editor::Selection::Range(rectangles) => {
                    for rectangle in rectangles {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: rectangle + translation,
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

        // Enable the input method once, so IME composition works before the
        // first click. Suppressed while the find input owns the keyboard.
        if state.focused && !state.ime_requested && !self.find_keys.get() {
            shell.request_input_method(&InputMethod::<String>::Enabled {
                cursor: Rectangle {
                    x: bounds.x,
                    y: bounds.y,
                    width: 1.0,
                    height: line_height_px(),
                },
                purpose: Purpose::Normal,
                preedit: None,
            });
            state.ime_requested = true;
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
                    shell.request_input_method(&InputMethod::<String>::Enabled {
                        cursor: Rectangle {
                            x: bounds.x + point.x,
                            y: bounds.y + point.y,
                            width: 1.0,
                            height: line_height_px(),
                        },
                        purpose: Purpose::Normal,
                        preedit: None,
                    });
                    shell.capture_event();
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
                            if let Some(text) = clipboard.read(ClipboardKind::Standard)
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
                state.focused = false;
            }
            Event::InputMethod(input_method::Event::Commit(text))
                if state.focused && !self.find_keys.get() && !text.is_empty() =>
            {
                state.follow_caret = true;
                self.edit_insert(shell, text);
                shell.capture_event();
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
        let inner = Point::new(
            point.x - content_padding(width),
            point.y - metrics.content_padding_top + state.scroll,
        );
        state.engine.perform(editor::Action::Click(inner));
        let position = state.engine.cursor().position;
        let source = projected.display_to_source(projected.display_byte(position));
        self.doc.buffer().snap_byte(source)
    }
}

/// How long a second press on the same spot still counts as a double click.
const MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(400);

/// The word around `at`, for a double click. Letters, digits, underscores and
/// non-ASCII word characters form a word; a press on a separator run selects
/// that run instead of leaving a collapsed caret.
fn word_range(text: &str, at: usize) -> Range<usize> {
    let at = at.min(text.len());
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';

    let mut start = at;
    for (index, ch) in text[..at].char_indices().rev() {
        if !is_word(ch) {
            break;
        }
        start = index;
    }
    let mut end = at;
    for (offset, ch) in text[at..].char_indices() {
        if !is_word(ch) {
            break;
        }
        end = at + offset + ch.len_utf8();
    }

    if start == end {
        for (offset, ch) in text[at..].char_indices() {
            if is_word(ch) || ch == '\n' {
                break;
            }
            end = at + offset + ch.len_utf8();
        }
        for (index, ch) in text[..at].char_indices().rev() {
            if is_word(ch) || ch == '\n' {
                break;
            }
            start = index;
        }
    }

    start..end
}

/// The whole line around `at`, for a triple click. The newline stays out, so
/// typing over the selection cannot merge two lines.
fn line_range(text: &str, at: usize) -> Range<usize> {
    let at = at.min(text.len());
    let start = text[..at].rfind('\n').map_or(0, |index| index + 1);
    let end = text[at..]
        .find('\n')
        .map_or(text.len(), |offset| at + offset);
    start..end
}

/// The two-space unit a Tab inserts. Nesting under a list marker needs no
/// more than this in CommonMark, and the source stays free of tab characters.
const INDENT: &str = "  ";

/// An inline wrapper a shortcut can toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Inline {
    Bold,
    Italic,
    Link,
}

/// The edit that indents or outdents every line the selection touches.
///
/// A caret indents the line it sits on. When a range ends exactly at the start
/// of the following line, that line is left alone: it is not part of what the
/// user selected.
fn indent_transaction(text: &str, selection: Selection, outdent: bool) -> Option<Transaction> {
    if text.is_empty() {
        return None;
    }

    let range = selection.range();
    let first = text[..range.start].rfind('\n').map_or(0, |index| index + 1);
    let last =
        if !selection.is_caret() && range.end > first && text.as_bytes()[range.end - 1] == b'\n' {
            range.end - 1
        } else {
            range.end
        };

    let mut edits = Vec::new();
    let mut line = first;
    loop {
        if outdent {
            let rest = &text[line..];
            let spaces = rest
                .bytes()
                .take_while(|byte| *byte == b' ')
                .count()
                .min(INDENT.len());
            let removed = if spaces > 0 {
                spaces
            } else if rest.starts_with('\t') {
                1
            } else {
                0
            };
            if removed > 0 {
                edits.push(Edit::delete(line..line + removed));
            }
        } else {
            edits.push(Edit::insert(line, INDENT));
        }

        match text[line..].find('\n') {
            Some(offset) => {
                let next = line + offset + 1;
                if next > last || next >= text.len() {
                    break;
                }
                line = next;
            }
            None => break,
        }
    }

    if edits.is_empty() {
        return None;
    }

    let selection_after = Selection::new(
        shifted_position(&edits, selection.anchor),
        shifted_position(&edits, selection.head),
    );
    Some(Transaction::new(edits, selection_after, EditKind::Format))
}

/// The edit that wraps the selection in an inline marker, or unwraps it when
/// the markers are already there.
pub(crate) fn inline_transaction(
    text: &str,
    selection: Selection,
    kind: Inline,
) -> Option<Transaction> {
    let range = selection.range();

    if matches!(kind, Inline::Link) {
        if selection.is_caret() {
            let at = selection.head;
            return Some(Transaction::new(
                vec![Edit::insert(at, "[]()")],
                Selection::caret(at + 1),
                EditKind::Format,
            ));
        }
        let edits = vec![
            Edit::insert(range.start, "["),
            Edit::insert(range.end, "]()"),
        ];
        let selection_after = if selection.anchor <= selection.head {
            Selection::new(range.start + 1, range.end + 1)
        } else {
            Selection::new(range.end + 1, range.start + 1)
        };
        return Some(Transaction::new(edits, selection_after, EditKind::Format));
    }

    let marker = if matches!(kind, Inline::Bold) {
        "**"
    } else {
        "*"
    };
    // `**bold**` ends and starts with a single `*` too, so italic must not
    // read a bold span as already wrapped.
    let doubled = text[..range.start].ends_with("**") || text[range.end..].starts_with("**");
    let wrapped = !selection.is_caret()
        && text[..range.start].ends_with(marker)
        && text[range.end..].starts_with(marker)
        && !(matches!(kind, Inline::Italic) && doubled);

    if wrapped {
        let selection_after = Selection::new(range.start - marker.len(), range.end - marker.len());
        return Some(Transaction::new(
            vec![
                Edit::delete(range.start - marker.len()..range.start),
                Edit::delete(range.end..range.end + marker.len()),
            ],
            selection_after,
            EditKind::Format,
        ));
    }

    if selection.is_caret() {
        let at = selection.head;
        return Some(Transaction::new(
            vec![Edit::insert(at, format!("{marker}{marker}"))],
            Selection::caret(at + marker.len()),
            EditKind::Format,
        ));
    }

    let edits = vec![
        Edit::insert(range.start, marker),
        Edit::insert(range.end, marker),
    ];
    let selection_after = if selection.anchor <= selection.head {
        Selection::new(range.start + marker.len(), range.end + marker.len())
    } else {
        Selection::new(range.end + marker.len(), range.start + marker.len())
    };
    Some(Transaction::new(edits, selection_after, EditKind::Format))
}

/// Map a position given in *before* coordinates through a set of inserts and
/// deletes, so the selection follows the text it covered.
fn shifted_position(edits: &[Edit], position: usize) -> usize {
    let mut offset = 0isize;
    for edit in edits {
        if position > edit.range.start && position < edit.range.end {
            return edit.range.start + edit.inserted_len();
        }
        if position >= edit.range.end {
            offset += edit.inserted_len() as isize - edit.removed_len() as isize;
        }
    }
    (position as isize + offset).max(0) as usize
}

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
pub fn editor<'a, AppMessage>(
    doc: &'a Document,
    projected: &'a Projected,
    find: Vec<std::ops::Range<usize>>,
    reveal: &'a Cell<bool>,
    find_keys: &'a Cell<bool>,
    on_message: impl Fn(Message) -> AppMessage + 'a,
) -> Editor<'a, AppMessage> {
    Editor::new(doc, projected, find, reveal, find_keys, on_message)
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
        assert_eq!(text, source);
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
    fn active_heading_shows_hashes() {
        // The heading node echoes its raw `#` while the caret is on it.
        let source = "### 标题\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        assert_eq!(projection.text(), source);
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
        assert!(tones.contains(&Tone::CodeLang), "language label lost");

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
    fn code_block_without_language_offers_a_hint() {
        // The opener row is never blank: it carries a clickable language hint.
        let source = "para\n\n```\nplain text\n```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let text = projection.text();
        assert!(text.starts_with("para\n\n语言\n"), "{text:?}");
        assert!(
            !text.contains("\n\nplain text"),
            "blank opener row: {text:?}"
        );

        // With a language the row carries the label instead.
        let source = "para\n\n```rust\nfn main() {}\n```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        assert!(
            projection.text().starts_with("para\n\nrust\nfn main()"),
            "{:?}",
            projection.text()
        );
    }

    #[test]
    fn clicking_the_language_hint_edits_the_language_in_place() {
        let source = "para\n\n```\nplain text\n```\n";
        let parsed = parse(source);
        let rendered = Projected::new(source, &parsed, Selection::caret(0));
        let hint = rendered.text().find("语言").expect("hint");
        // The hint maps to the spot right after the opening backticks.
        let fence = source.find("```").expect("fence");
        assert_eq!(rendered.display_to_source(hint), fence + 3);

        // A caret there keeps the card: the language is typed straight into
        // the info string, never behind a raw-source reveal.
        let editing = Projected::new(source, &parsed, Selection::caret(fence + 3));
        assert!(
            editing.text().starts_with("para\n\n语言\nplain text"),
            "{:?}",
            editing.text()
        );
        assert!(!editing.text().contains("```"), "{:?}", editing.text());
        assert!(
            editing
                .blocks
                .iter()
                .any(|(_, _, visual)| *visual == BlockVisual::Code),
            "the card must stay"
        );

        // Typing the name replaces the hint with the label, caret after it.
        let typed = "para\n\n```rust\nplain text\n```\n";
        let parsed = parse(typed);
        let label = Projected::new(typed, &parsed, Selection::caret(fence + 3 + 4));
        assert!(
            label.text().starts_with("para\n\nrust\nplain text"),
            "{:?}",
            label.text()
        );
        assert_eq!(label.source_to_display(fence + 3 + 4), 10);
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
        // Both echo paths must agree: `Source` nodes (headings) echo the whole
        // line, `Content` nodes (paragraphs, list items, quotes) reveal only the
        // construct under the caret. Neither may paint bold over a visible `**`.
        let cases = [
            "## **one two**\n",
            "- **one two**\n",
            "> **one two**\n",
            "  **one two**\n",
            "> > **one two**\n",
        ];
        for source in cases {
            let parsed = parse(source);
            let caret = source.find("one").expect("bold text") + 1;
            for selection in [
                Selection::caret(caret),
                Selection {
                    anchor: caret,
                    head: caret + 4,
                },
            ] {
                let projection = Projected::new(source, &parsed, selection);
                assert!(
                    projection.text().contains("**"),
                    "markers should be visible for {source:?}"
                );
                assert!(
                    projection.runs.iter().all(|(_, run)| !run.style.bold),
                    "source {source:?}: bold leaked into echoed source; runs={:?}",
                    projection.runs
                );
            }
        }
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
    fn quote_prefix_is_replaced_by_bar() {
        let source = "> one\n> two\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let text = projection.text();
        assert!(text.contains("│ one"), "{text:?}");
        assert!(!text.contains("> "), "{text:?}");
    }

    #[test]
    fn html_and_image_are_not_dropped() {
        let source = "<div>hi</div>\n\n![alt](a.png)\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        let text = projection.text();
        assert!(text.contains("<div>hi</div>"), "{text:?}");
        assert!(text.contains("[image] alt"), "{text:?}");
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
    fn code_card_excludes_the_closing_fence_line() {
        // The closing fence is structure, not content: the card must stop at the
        // last content line so it does not paint a blank row the source lacks.
        let source = "para\n\n```rust\nfn main() {}\n```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let (start, end, visual) = projection
            .blocks
            .iter()
            .find(|(_, _, visual)| *visual == BlockVisual::Code)
            .copied()
            .expect("code card");
        assert_eq!((start, end), (2, 3), "opener + one body line only");
        assert_eq!(visual, BlockVisual::Code);
    }

    #[test]
    fn fence_click_keeps_the_card() {
        let source = "```rust\nfn main() {}\n```\n";
        let parsed = parse(source);
        // A caret on the opener row stays rendered: the language label is
        // edited in place and the backticks are never shown.
        let projection = Projected::new(source, &parsed, Selection::caret(3));
        assert!(
            projection.text().starts_with("rust\nfn main() {}"),
            "{:?}",
            projection.text()
        );
        assert!(
            projection
                .blocks
                .iter()
                .any(|(_, _, visual)| *visual == BlockVisual::Code),
            "the card must stay while the caret sits on the opener"
        );
    }

    #[test]
    fn empty_code_card_covers_only_the_opener() {
        let source = "para\n\n```java\n```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let (start, end, _) = projection
            .blocks
            .iter()
            .find(|(_, _, visual)| *visual == BlockVisual::Code)
            .copied()
            .expect("code card");
        assert_eq!((start, end), (2, 2));
    }

    #[test]
    fn empty_code_block_maps_content_start_to_the_blank_line() {
        // The caret sitting on the blank content line of an empty card must map
        // there, not to the end of the language label on the opener row.
        let source = "```rust\n\n```\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(8));
        assert_eq!(projection.source_to_display(8), 5);
        let position = projection.position(5);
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
            "- one\n- \n".to_owned(),
            "| a | b |\n| - | - |\n| 1 | 2 |\n".to_owned(),
            core::document::welcome_document(),
        ];
        for source in sources {
            let parsed = parse(&source);
            let mut heads = vec![0, source.len() / 2, source.len()];
            heads.extend(
                [source.find("rust"), source.find("quoted")]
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
    fn front_matter_renders_as_a_code_card() {
        let source = "---\ntitle: x\n---\n\n# Hi\n";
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
                .any(|&(_, _, visual)| visual == BlockVisual::Code),
            "front matter draws a code card"
        );
    }

    #[test]
    fn image_echoes_source_while_edited() {
        let source = "![alt](a.png)\n";
        let parsed = parse(source);

        let active = Projected::new(source, &parsed, Selection::caret(1));
        assert_eq!(active.text(), source, "edited image shows its source");

        let idle = Projected::new(source, &parsed, Selection::caret(source.len()));
        assert!(idle.text().contains("[image] alt"), "{:?}", idle.text());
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
            idle.text().contains("[image] Rusk cover"),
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
        assert_eq!(projection.text(), "[image] alt\n");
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
    fn quoted_list_puts_the_bullet_after_the_bar() {
        let source = "> - item\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        assert_eq!(projection.text(), "│ • item\n", "{:?}", projection.text());
    }

    #[test]
    fn quoted_heading_keeps_the_quote_bar() {
        let source = "> # Title\n";
        let parsed = parse(source);
        let idle = Projected::new(source, &parsed, Selection::caret(source.len()));
        assert!(idle.text().contains("│ Title"), "{:?}", idle.text());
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
    fn blockquote_shows_bar() {
        let source = "intro\n\n> quoted line\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let text = projection.text();
        assert!(text.contains("│"), "bar: {text:?}");
        assert!(text.contains("quoted line"), "content: {text:?}");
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
        assert_eq!(row, "a    │     b │   c   ", "alignment: {text:?}");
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
    fn empty_quote_line_gets_the_quote_band() {
        let source = "> quoted\n> \n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(source.len()));
        assert!(
            projection.blocks.iter().any(|&(start, end, visual)| {
                visual == BlockVisual::Quote && start == 1 && end == 1
            }),
            "quote-only line needs a band: {:?}",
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
    fn quote_bar_lets_the_caret_reach_the_text() {
        let source = "> hi\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let display = projection.text();
        let mut display_byte = 0;
        let mut reached = None;
        while let Some(next) = step_display(display, display_byte, true) {
            display_byte = next;
            let source_byte = projection.display_to_source(next);
            if source_byte > 0 {
                reached = Some(source_byte);
                break;
            }
            if display_byte >= display.len() {
                break;
            }
        }
        assert_eq!(reached, Some(2), "{display:?}");
    }

    #[test]
    fn quote_caret_never_sits_before_the_marker() {
        let source = "> A quiet page.\n";
        let parsed = parse(source);
        let projection = Projected::new(source, &parsed, Selection::caret(0));
        let display = projection.text();
        assert!(display.starts_with("│ "), "{display:?}");
        // Clicking the bar maps to the content start (after `> `), never to the
        // line start, so typing there cannot produce `text> …`.
        assert_eq!(projection.display_to_source(0), 2, "{display:?}");
        // A caret at the content start renders after the bar, not inside it.
        assert_eq!(projection.source_to_display(2), "│ ".len(), "{display:?}");
    }

    #[test]
    fn rendered_prefixes_leave_the_caret_on_the_content() {
        // Quote bars, bullets, ordered numbers and task boxes are all rendered
        // structure. A caret anywhere in their source markers, and a click
        // anywhere on their glyphs, must resolve to the content after them.
        let cases: &[(&str, usize, usize)] = &[
            ("> quote\n", 2, "│ ".len()),
            ("- item\n", 2, "• ".len()),
            ("1. item\n", 3, "1. ".len()),
            ("- [ ] todo\n", 6, "☐ ".len()),
            ("- [x] done\n", 6, "☑ ".len()),
            ("> - item\n", 4, "│ • ".len()),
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
            "intro\n",
            "\n",
            "# Heading 1\n",
            "## Heading 2\n",
            "### Heading 3\n",
            "\n",
            "Setext One\n",
            "==========\n",
            "\n",
            "Setext Two\n",
            "----------\n",
            "\n",
            "para **bold** *italic* ~~strike~~ `code` [link](https://x.y) ![img](a.png) <https://auto.z>\n",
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
            "---\n",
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
        println!("=====DISPLAY=====\n{}=====END=====", projection.text());
    }
}
