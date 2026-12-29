//! Turns the canonical Markdown source into display lines.
//!
//! This is the native port of the original live preview. The document is never
//! rewritten: `core::nodes::segment` partitions it into nodes, each node echoes
//! itself according to its [`EchoStrategy`], and `core::projection::project`
//! turns the node under the caret into display pieces. Every display byte keeps
//! a source range, so caret placement, hit testing and selection map straight
//! back to the canonical text.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};

use core::markdown::{
    Alignment, Block, BlockKind, ImageInfo, InlineStyle, ListKind, ListMarker, MarkerKind,
    ParsedDocument, PrefixKind, TokenKind,
};
use core::nodes::{EchoStrategy, NodeMap, line_of, line_starts, segment};
use core::projection::{Projection, project};
use core::{Document, Selection, ViewMode};

use crate::highlight;

/// Intrinsic image sizes, supplied by the shell so this crate stays free of
/// platform decoders.
pub trait ImageSizing {
    /// The pixel size of the image file at `path`, if it can be decoded.
    fn size(&self, path: &Path) -> Option<(u32, u32)>;
}

/// A view that never measures images; previews simply keep their caption.
pub struct NoImages;

impl ImageSizing for NoImages {
    fn size(&self, _path: &Path) -> Option<(u32, u32)> {
        None
    }
}

/// Colour classes for fenced code, mapped onto the palette's code colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeTone {
    Comment,
    Keyword,
    String,
    Number,
}

/// A semantic tint painted on top of the inline style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Plain,
    Heading(u8),
    /// A rendered list prefix (`•`, `1.`, …) or task checkbox.
    Bullet,
    /// A table header cell; the payload marks a double-width header whose bold
    /// fallback face would drift the mono grid.
    TableHeader {
        wide: bool,
    },
    /// The `" │ "` run between two table cells. It stays in the display text so
    /// the caret maps back to the source, but paints nothing: the flat table
    /// style has no vertical rules.
    TableSeparator,
    /// Inner padding at a table line's left edge. The caret snaps past it, so
    /// it behaves like any other structural prefix.
    TablePad,
    /// The structural placeholder for a quote-only line.
    QuoteMark,
}

/// A styled byte range inside one line, relative to `Line::text` and never
/// overlapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub start: usize,
    pub end: usize,
    pub style: InlineStyle,
    /// Syntax-highlighting class for fenced code content.
    pub code: Option<CodeTone>,
    pub tone: Tone,
}

impl Run {
    /// Whether the run is drawn on the italic face.
    ///
    /// Emphasis and math both slant now that the native shell measures and
    /// paints through DirectWrite; the earlier colour-only treatment is gone.
    /// Measuring and painting must agree on this, or the caret drifts away
    /// from the glyphs it belongs to.
    #[must_use]
    pub fn italic_face(&self) -> bool {
        self.style.italic || self.style.math
    }
}

/// One display byte interval and the source bytes it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seg {
    pub display: Range<usize>,
    pub source: Range<usize>,
    pub atomic: bool,
    /// A structural prefix: a caret anywhere in it belongs after the run.
    pub prefix: bool,
    /// A display position at this segment's edge belongs to the construct's
    /// inner tail: a hidden closing delimiter follows in the source, so the
    /// boundary maps to `source.end` instead of the next visible byte.
    pub echo_tail: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Body,
    Heading(u8),
    Code,
    Quote,
    List,
    Rule,
    Table,
    Meta,
    Image,
    /// A standalone HTML `<img>` tag; rendered as a picture when its source
    /// resolves, otherwise shown verbatim.
    ImageTag,
}

impl Kind {
    #[must_use]
    pub fn is_bold(self) -> bool {
        matches!(self, Self::Heading(_))
    }

    #[must_use]
    pub fn level(self) -> Option<u8> {
        match self {
            Self::Heading(level) => Some(level),
            _ => None,
        }
    }
}

/// A bitmap preview attached to the line that carries a standalone image.
#[derive(Clone, Debug, PartialEq)]
pub struct ImagePreview {
    pub path: PathBuf,
    /// Display size in DIPs, already scaled to the nominal reading measure.
    pub width: f32,
    pub height: f32,
}

/// The card padding above and below an image, in DIPs.
pub const IMAGE_PAD: f32 = 10.0;

/// A painted decoration that spans whole display lines.
///
/// Mirrors the reference `BlockVisual`: cards, quote bands, table grids and rules
/// are drawn behind the text from these spans instead of being painted per
/// line, so a rounded card never shows seams between rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisualKind {
    Code,
    FrontMatter,
    Table,
    TableRule,
    Quote(usize),
    Heading(u8),
    Math,
    Image,
    Rule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visual {
    /// First display line covered by the visual.
    pub from: usize,
    /// Last display line covered by the visual.
    pub to: usize,
    pub kind: VisualKind,
}

/// The result of laying out a document for one revision and selection.
#[derive(Clone, Debug, Default)]
pub struct Rendered {
    pub lines: Vec<Line>,
    pub visuals: Vec<Visual>,
    /// Display line of every fenced block's closing fence, when closed.
    pub card_fences: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Source byte offset of the first character of the line.
    pub start: usize,
    /// Source byte offset just past the last character (newline excluded).
    pub end: usize,
    /// The projected display text.
    pub text: String,
    pub kind: Kind,
    /// Font size in DIPs.
    pub size: f32,
    /// Space reserved above the text row: an image's preview, when present.
    pub text_offset: f32,
    /// Height of the text row itself; decorations stop at this boundary.
    pub text_h: f32,
    /// Inline styling, in display order.
    pub runs: Vec<Run>,
    /// Display byte ranges and the source bytes behind them.
    pub segs: Vec<Seg>,
    /// The decoded preview drawn under this line, when the line is an image.
    pub image: Option<ImagePreview>,
    /// For a task-list item, whether its box is checked.
    pub task: Option<bool>,
    /// Display byte range of the rendered checkbox.
    pub task_range: Option<Range<usize>>,
    /// Source bytes of the `[ ]` / `[x]` marker behind a checkbox.
    pub task_source: Option<Range<usize>>,
    /// The language of a fenced code block on its opening fence line.
    pub fence_lang: Option<String>,
    /// Source bytes of the fence's language, so its badge can be clicked.
    pub fence_range: Option<Range<usize>>,
    /// A fenced block with no language whose opener row is blank padding, so
    /// the card trims that row instead of drawing a dead header line.
    pub fence_headerless: bool,
    /// A setext heading underline row. Idle, the renderer draws a thin rule
    /// under the heading text; while the block is edited the row shows the
    /// marks themselves (`====`, `----`).
    pub underline: Option<u8>,
    /// Blockquote nesting depth; the band and rules are drawn as visuals.
    pub quote_depth: usize,
}

impl Line {
    /// Convert a source byte offset to a byte offset in the display text.
    #[must_use]
    pub fn source_to_display(&self, source_byte: usize) -> usize {
        let mut boundary = 0usize;
        for (index, seg) in self.segs.iter().enumerate() {
            if source_byte < seg.source.start {
                return boundary;
            }
            if seg.source.start == seg.source.end {
                continue;
            }
            let last = index + 1 == self.segs.len();
            let within = seg.source.start <= source_byte
                && (source_byte < seg.source.end || (last && source_byte <= seg.source.end));
            if within {
                if seg.prefix {
                    return self.prefix_end(index).0;
                }
                if seg.atomic {
                    return if source_byte <= seg.source.start {
                        seg.display.start
                    } else {
                        seg.display.end
                    };
                }
                return (seg.display.start + (source_byte - seg.source.start)).min(seg.display.end);
            }
            boundary = seg.display.end;
        }
        boundary
    }

    /// Convert a display byte offset back to a source byte.
    #[must_use]
    pub fn display_to_source(&self, display_byte: usize) -> usize {
        // A display row with no pieces is only its terminating newline: a
        // hidden fence line or a hidden link definition. Every display byte on
        // that row belongs to the newline, which sits at the end of the source
        // line. The reference engine maps a click there (its projected row contains
        // just `\n`), and that is what lets a click on an empty-language
        // opener's blank row land *after* the backticks, where the fence
        // becomes editable, instead of before them.
        if self.segs.is_empty() {
            return self.end.max(self.start);
        }
        let mut boundary = self.start;
        let len = self.segs.len();
        for (index, seg) in self.segs.iter().enumerate() {
            if display_byte < seg.display.start {
                return boundary;
            }
            let contains = if index + 1 == len {
                seg.display.start <= display_byte && display_byte <= seg.display.end
            } else {
                seg.display.start <= display_byte && display_byte < seg.display.end
            };
            if contains {
                // A boundary glued to the end of an echo-tail run is the
                // construct's inner tail: the next segment starts past the
                // hidden closing delimiter, so pointing at its source start
                // would skip the construct entirely. Staying on the content
                // edge reveals the delimiters with the caret inside them:
                // `` `code|` ``.
                if index > 0 {
                    let prev = &self.segs[index - 1];
                    if prev.echo_tail
                        && display_byte == seg.display.start
                        && display_byte == prev.display.end
                    {
                        return prev.source.end;
                    }
                }
                if seg.prefix {
                    return self.prefix_end(index).1;
                }
                if seg.atomic {
                    return if display_byte <= seg.display.start {
                        seg.source.start
                    } else {
                        seg.source.end
                    };
                }
                let mapped =
                    (seg.source.start + (display_byte - seg.display.start)).min(seg.source.end);
                // A display edge at the end of the line gets no next segment to
                // point at, so it maps to the inner edge of the last visible
                // run. When that run is inside a construct (`code` at the end
                // of a line), the caret lands just before the hidden closing
                // marker, which reveals it and leaves the caret right after the
                // glyphs: `` `code|` ``. That is the boundary echo the reference
                // engine has; snapping to the line end instead would silently
                // step the caret past the construct.
                return mapped;
            }
            boundary = seg.source.end;
        }
        boundary.min(self.end.max(self.start))
    }

    /// Map a source range to a display range inside this line.
    #[must_use]
    pub fn source_range_to_display(&self, range: &Range<usize>) -> Range<usize> {
        let start = self.source_to_display(range.start);
        let end = self.source_to_display(range.end);
        start.min(end)..start.max(end)
    }

    /// The end of the structural prefix run starting at `index`.
    fn prefix_end(&self, index: usize) -> (usize, usize) {
        let mut end = index;
        let mut display_end = self.segs[index].display.end;
        let mut source_end = self.segs[index].source.end;
        while let Some(next) = self.segs.get(end + 1) {
            if !next.prefix || next.display.start != display_end || next.source.start > source_end {
                break;
            }
            display_end = next.display.end;
            source_end = next.source.end;
            end += 1;
        }
        (display_end, source_end)
    }
}

/// Whether the editing surface currently reveals syntax around its caret.
///
/// This is presentation policy, not shell state: every UI backend derives the
/// same reveal from the same two inputs (does the editor hold the keyboard,
/// and where is the selection), so a shell switch cannot change how markers
/// appear.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reveal {
    /// The editor does not hold the keyboard: no block is active, so every
    /// marker stays hidden.
    #[default]
    Hidden,
    /// The selection whose enclosing constructs reveal their markers.
    At(Selection),
}

impl Reveal {
    #[must_use]
    pub fn from_focus(focused: bool, selection: Selection) -> Self {
        if focused {
            Self::At(selection)
        } else {
            Self::Hidden
        }
    }

    #[must_use]
    pub fn selection(self) -> Option<Selection> {
        match self {
            Self::Hidden => None,
            Self::At(selection) => Some(selection),
        }
    }
}

/// Build the display lines for the current document revision and selection.
///
/// The result keeps **one display line per source line**; wrapping is a
/// painting concern and is derived later by [`rows`].
pub fn build(
    doc: &mut Document,
    theme: &crate::theme::Theme,
    images: &dyn ImageSizing,
) -> Rendered {
    let reveal = Reveal::At(doc.selection());
    build_with_reveal(doc, theme, images, reveal)
}

/// Build the rendered lines, revealing syntax only around `reveal`.
///
/// [`Reveal::Hidden`] is what an editor without the keyboard reports: it
/// matters when a document opens unfocused with its caret parked at the first
/// block's content start, where a heading would otherwise show its hashes
/// without any caret on screen.
pub fn build_with_reveal(
    doc: &mut Document,
    theme: &crate::theme::Theme,
    images: &dyn ImageSizing,
    reveal: Reveal,
) -> Rendered {
    let source = doc.text().to_owned();
    let mode = doc.mode();
    let base = theme.fonts.size;
    let line_height = theme.fonts.line_height;
    let base_dir = doc
        .path()
        .and_then(|path| path.parent())
        .map(Path::to_path_buf);
    let parsed = doc.parsed();

    match mode {
        ViewMode::Source => Rendered {
            lines: source_lines(
                &source,
                parsed,
                base,
                line_height,
                base_dir.as_deref(),
                theme,
                images,
            ),
            ..Rendered::default()
        },
        ViewMode::Projection => projection_lines(
            &source,
            parsed,
            reveal.selection(),
            base,
            line_height,
            base_dir.as_deref(),
            theme,
            images,
        ),
    }
}

/// A reusable projection cache.
///
/// The live preview is a pure function of the source, the caret selection and
/// the theme. Re-projecting a large document on every arrow key or keystroke is
/// wasteful, so this keeps the previous layout: selection moves re-project only
/// the affected blocks, and edits reuse every block they did not touch.
#[derive(Default)]
pub struct Cache {
    ready: bool,
    revision: u64,
    typing: Option<usize>,
    path: Option<PathBuf>,
    mode: ViewMode,
    /// The selection that drove the reveal, or `None` when the editor was
    /// unfocused. Focus changes re-project the formerly active block.
    reveal: Option<Selection>,
    active: Option<usize>,
    caret_line: Option<usize>,
    map: NodeMap,
    /// The source the cached layout was projected from.
    source: String,
    /// One semantic fingerprint per block, parallel to `map.nodes`.
    hashes: Vec<u64>,
}

/// Forget the cached layout so the next [`update`] rebuilds in full.
///
/// Call this after the theme, or any other input that is neither the document
/// text nor the selection, changes.
pub fn invalidate(cache: &mut Cache) {
    cache.ready = false;
}

/// A tag for an inline token kind.
fn token_kind_tag(kind: &TokenKind) -> u8 {
    match kind {
        TokenKind::Text => 0,
        TokenKind::Code => 1,
        TokenKind::Math => 2,
        TokenKind::Image => 3,
        TokenKind::Html => 4,
        TokenKind::Footnote => 5,
    }
}

/// A tag for the kind of a line prefix (heading hashes, quote bars, …).
fn prefix_tag(kind: PrefixKind) -> u8 {
    match kind {
        PrefixKind::Heading => 0,
        PrefixKind::HeadingUnderline => 1,
        PrefixKind::ListMarker => 2,
        PrefixKind::Task => 3,
        PrefixKind::Fence => 4,
        PrefixKind::Quote => 5,
    }
}

/// A tag for the kind of an inline marker (`**`, `_`, `~~`, `[`, …).
fn marker_tag(kind: &MarkerKind) -> u8 {
    match kind {
        MarkerKind::Strong => 0,
        MarkerKind::Emphasis => 1,
        MarkerKind::Strikethrough => 2,
        MarkerKind::Highlight => 3,
        MarkerKind::Code => 4,
        MarkerKind::Link => 5,
        MarkerKind::Image => 6,
        MarkerKind::Math => 7,
    }
}

/// A tag for a table column alignment.
fn alignment_tag(alignment: Alignment) -> u8 {
    match alignment {
        Alignment::None => 0,
        Alignment::Left => 1,
        Alignment::Center => 2,
        Alignment::Right => 3,
    }
}

/// Pack an inline style into a mask so it can join a block fingerprint.
fn style_bits(style: InlineStyle) -> u16 {
    let mut bits = 0u16;
    if style.bold {
        bits |= 1 << 0;
    }
    if style.italic {
        bits |= 1 << 1;
    }
    if style.strikethrough {
        bits |= 1 << 2;
    }
    if style.code {
        bits |= 1 << 3;
    }
    if style.link {
        bits |= 1 << 4;
    }
    if style.image {
        bits |= 1 << 5;
    }
    if style.math {
        bits |= 1 << 6;
    }
    if style.footnote {
        bits |= 1 << 7;
    }
    if style.highlight {
        bits |= 1 << 8;
    }
    bits
}

/// A semantic fingerprint of a block that ignores its absolute byte offset.
///
/// Two blocks with the same fingerprint *and* identical source bytes present
/// identically, so their projected lines can be reused when the block moves.
/// Line-span counts are compared separately by the caller.
fn block_fingerprint(block: &Block) -> u64 {
    let mut hasher = DefaultHasher::new();
    match &block.kind {
        BlockKind::Paragraph => 0u8.hash(&mut hasher),
        BlockKind::Heading(level) => {
            1u8.hash(&mut hasher);
            level.hash(&mut hasher);
        }
        BlockKind::CodeBlock(info) => {
            2u8.hash(&mut hasher);
            info.language.hash(&mut hasher);
            info.fenced.hash(&mut hasher);
            info.info.hash(&mut hasher);
        }
        BlockKind::Rule => 3u8.hash(&mut hasher),
        BlockKind::Table => 4u8.hash(&mut hasher),
        BlockKind::Html => 5u8.hash(&mut hasher),
        BlockKind::Image(info) => {
            6u8.hash(&mut hasher);
            info.alt.hash(&mut hasher);
            info.url.hash(&mut hasher);
            info.html.hash(&mut hasher);
        }
        BlockKind::FrontMatter => 7u8.hash(&mut hasher),
    }
    block.quote_depth.hash(&mut hasher);
    block.list_depth.hash(&mut hasher);
    if let Some(marker) = &block.list_marker {
        true.hash(&mut hasher);
        match &marker.kind {
            ListKind::Bullet(character) => {
                0u8.hash(&mut hasher);
                character.hash(&mut hasher);
            }
            ListKind::Ordered(number) => {
                1u8.hash(&mut hasher);
                number.hash(&mut hasher);
            }
        }
        marker.checked.hash(&mut hasher);
        marker.depth.hash(&mut hasher);
    } else {
        false.hash(&mut hasher);
    }
    block.prefix.len().hash(&mut hasher);
    for prefix in &block.prefix {
        prefix_tag(prefix.kind).hash(&mut hasher);
    }
    block.markers.len().hash(&mut hasher);
    for marker in &block.markers {
        marker_tag(&marker.kind).hash(&mut hasher);
    }
    block.tokens.len().hash(&mut hasher);
    for token in &block.tokens {
        token.text.hash(&mut hasher);
        style_bits(token.style).hash(&mut hasher);
        token.style.syntax.hash(&mut hasher);
        token_kind_tag(&token.kind).hash(&mut hasher);
        token.url.hash(&mut hasher);
        token.atomic.hash(&mut hasher);
    }
    if let Some(table) = &block.table {
        table.alignments.len().hash(&mut hasher);
        for alignment in &table.alignments {
            alignment_tag(*alignment).hash(&mut hasher);
        }
        table.rows.len().hash(&mut hasher);
        for row in &table.rows {
            row.header.hash(&mut hasher);
            row.cells.len().hash(&mut hasher);
            for cell in &row.cells {
                cell.text.hash(&mut hasher);
                cell.spans.len().hash(&mut hasher);
                for span in &cell.spans {
                    span.text.hash(&mut hasher);
                    style_bits(span.style).hash(&mut hasher);
                    span.atomic.hash(&mut hasher);
                }
            }
        }
    }
    hasher.finish()
}

/// Shift every source range a line carries by `delta` bytes.
///
/// Calling this on a line reused from the previous projection moves its
/// segments onto the new block position; display data is unchanged.
fn shift_line_source(line: &mut Line, delta: isize) {
    if delta == 0 {
        return;
    }
    let shift = |value: &mut usize| {
        *value = (*value as isize + delta).max(0) as usize;
    };
    shift(&mut line.start);
    shift(&mut line.end);
    for seg in &mut line.segs {
        shift(&mut seg.source.start);
        shift(&mut seg.source.end);
    }
    if let Some(range) = &mut line.task_source {
        shift(&mut range.start);
        shift(&mut range.end);
    }
    if let Some(range) = &mut line.fence_range {
        shift(&mut range.start);
        shift(&mut range.end);
    }
}

/// Whether the block at `new_index` equals the cached block at `old_index`
/// closely enough to reuse its lines.
fn pair_reusable(
    cache: &Cache,
    parsed: &ParsedDocument,
    new_map: &NodeMap,
    new_hashes: &[u64],
    new_source: &str,
    new_index: usize,
    old_index: usize,
) -> bool {
    let Some(&old_hash) = cache.hashes.get(old_index) else {
        return false;
    };
    if old_hash != new_hashes[new_index] {
        return false;
    }
    let Some(new_node) = new_map.nodes.get(new_index) else {
        return false;
    };
    let Some(old_node) = cache.map.nodes.get(old_index) else {
        return false;
    };
    if new_node.end_line - new_node.start_line != old_node.end_line - old_node.start_line {
        return false;
    }
    let new_range = &parsed.blocks[new_index].range;
    let old_range = &old_node.source;
    if new_range.end - new_range.start != old_range.end - old_range.start {
        return false;
    }
    cache.source.get(old_range.clone()) == new_source.get(new_range.clone())
}

/// Reuse the lines of every block an edit did not touch.
///
/// Falls back to a full rebuild (`None`) when the edit shuffled too much for
/// any block to line up, or when the caret sits on a block whose reveal state
/// makes its cached lines stale.
#[allow(clippy::too_many_arguments)]
fn diff_text(
    cache: &mut Cache,
    doc: &mut Document,
    theme: &crate::theme::Theme,
    images: &dyn ImageSizing,
    lines: &mut Vec<Line>,
    visuals: &mut Vec<Visual>,
    card_fences: &mut Vec<usize>,
    reveal: Option<Selection>,
    revision: u64,
    typing: Option<usize>,
    base: f32,
    line_height: f32,
    base_dir: Option<&Path>,
) -> Option<bool> {
    let path = doc.path().map(Path::to_path_buf);
    let (source, parsed) = doc.text_and_parsed();
    let map = segment(source, parsed);
    let new_hashes: Vec<u64> = parsed.blocks.iter().map(block_fingerprint).collect();
    let old_count = cache.map.nodes.len();
    let new_count = parsed.blocks.len();
    if new_count == 0 || old_count == 0 {
        return None;
    }
    let new_active = reveal.and_then(|reveal| map.active(reveal.head));
    let new_caret = reveal.map(|reveal| map.line_of(reveal.head.min(source.len())));

    // Line up the unchanged head and tail of the block list.
    let mut reuse: Vec<Option<usize>> = vec![None; new_count];
    let mut prefix = 0;
    while prefix < old_count.min(new_count) {
        if !pair_reusable(cache, parsed, &map, &new_hashes, source, prefix, prefix) {
            break;
        }
        reuse[prefix] = Some(prefix);
        prefix += 1;
    }
    let mut old_end = old_count;
    let mut new_end = new_count;
    while old_end > prefix && new_end > prefix {
        let old_index = old_end - 1;
        let new_index = new_end - 1;
        if !pair_reusable(
            cache,
            parsed,
            &map,
            &new_hashes,
            source,
            new_index,
            old_index,
        ) {
            break;
        }
        reuse[new_index] = Some(old_index);
        old_end -= 1;
        new_end -= 1;
    }

    // Never reuse the block under the caret or the one that used to hold it;
    // their reveal state is exactly what changed.
    for (index, slot) in reuse.iter_mut().enumerate() {
        if let Some(old_index) = *slot
            && (new_active == Some(index) || cache.active == Some(old_index))
        {
            *slot = None;
        }
    }
    if reuse.iter().all(Option::is_none) {
        return None;
    }

    // Project only the blocks we are not reusing.
    let mut block_lines: Vec<Option<Vec<DisplayLine>>> = vec![None; new_count];
    for (index, slot) in block_lines.iter_mut().enumerate() {
        if reuse[index].is_some() {
            continue;
        }
        let block = &parsed.blocks[index];
        let node = &map.nodes[index];
        let active = if new_active == Some(index) {
            reveal
        } else {
            None
        };
        *slot = Some(block_display_lines(
            block,
            source,
            &map.line_starts,
            node.start_line,
            node.end_line,
            active,
            node.strategy,
        ));
    }

    let assembler = Assembler {
        source,
        parsed,
        map: &map,
        reveal,
        active_node: new_active,
        caret_line: new_caret,
        base,
        line_height,
        base_dir,
        theme,
        images,
    };

    // Walk the new lines; a line owned by a reused block keeps its old
    // projection, moved onto the block's new position.
    let old_lines = std::mem::take(lines);
    let mut slots: Vec<Option<Line>> = old_lines.into_iter().map(Some).collect();
    let mut rebuilt: Vec<Line> = Vec::with_capacity(map.line_count());
    for line in 0..map.line_count() {
        let owner = map.line_nodes.get(line).copied().flatten();
        let reusable = owner.and_then(|index| {
            let old_index = reuse[index]?;
            let new_node = &map.nodes[index];
            let old_node = cache.map.nodes.get(old_index)?;
            let offset = line.saturating_sub(new_node.start_line);
            let mut moved = slots.get_mut(old_node.start_line + offset)?.take()?;
            let delta = parsed.blocks[index].range.start as isize - old_node.source.start as isize;
            shift_line_source(&mut moved, delta);
            Some(moved)
        });
        match reusable {
            Some(line) => rebuilt.push(line),
            None => rebuilt.push(assembler.line(line, &block_lines)),
        }
    }
    *lines = rebuilt;

    let (v, cf) = build_visuals(parsed, source, &map, new_active, lines);
    *visuals = v;
    *card_fences = cf;

    *cache = Cache {
        ready: true,
        revision,
        typing,
        path,
        mode: ViewMode::Projection,
        reveal,
        active: new_active,
        caret_line: new_caret,
        map,
        source: source.to_owned(),
        hashes: new_hashes,
    };
    Some(true)
}

/// Refresh `lines`, `visuals` and `card_fences` for `doc`.
///
/// Returns whether the display lines changed, so the caller only re-wraps and
/// repaints when something actually moved. When the text is unchanged and only
/// the selection moved, only the blocks under the old and new caret are
/// re-projected. When an edit changed the text, every block outside the edited
/// span (and outside the caret's block) is reused after a shift. A `Wrap`
/// change does not need this call: wrapping is derived later from the lines.
#[allow(clippy::too_many_arguments)]
pub fn update(
    cache: &mut Cache,
    doc: &mut Document,
    theme: &crate::theme::Theme,
    images: &dyn ImageSizing,
    lines: &mut Vec<Line>,
    visuals: &mut Vec<Visual>,
    card_fences: &mut Vec<usize>,
) -> bool {
    let reveal = doc.selection();
    update_with_reveal(
        cache,
        doc,
        theme,
        images,
        lines,
        visuals,
        card_fences,
        Reveal::At(reveal),
    )
}

/// [`update`] with an explicit reveal state.
///
/// [`Reveal::Hidden`] is what an unfocused editor reports: the caret position
/// no longer echoes any syntax, so a freshly opened document renders fully even
/// though its selection sits at the first block's content start.
#[allow(clippy::too_many_arguments)]
pub fn update_with_reveal(
    cache: &mut Cache,
    doc: &mut Document,
    theme: &crate::theme::Theme,
    images: &dyn ImageSizing,
    lines: &mut Vec<Line>,
    visuals: &mut Vec<Visual>,
    card_fences: &mut Vec<usize>,
    reveal: Reveal,
) -> bool {
    let reveal = reveal.selection();
    let mode = doc.mode();
    let revision = doc.revision();
    let typing = doc.typing_line();
    let path = doc.path().map(Path::to_path_buf);
    let base = theme.fonts.size;
    let line_height = theme.fonts.line_height;
    let base_dir = path.as_deref().and_then(Path::parent);

    let structurally_same = cache.ready
        && cache.revision == revision
        && cache.typing == typing
        && cache.mode == mode
        && cache.path == path;

    if !structurally_same {
        // When only the text changed in an otherwise identical projection,
        // reuse the lines of every block the edit did not touch.
        let can_diff =
            cache.ready && cache.mode == mode && cache.path == path && mode == ViewMode::Projection;
        if can_diff
            && let Some(done) = diff_text(
                cache,
                doc,
                theme,
                images,
                lines,
                visuals,
                card_fences,
                reveal,
                revision,
                typing,
                base,
                line_height,
                base_dir,
            )
        {
            return done;
        }

        let (source, parsed) = doc.text_and_parsed();
        let map = segment(source, parsed);
        let active_node = reveal.and_then(|reveal| map.active(reveal.head));
        let caret_line = reveal.map(|reveal| map.line_of(reveal.head.min(source.len())));
        if mode == ViewMode::Source {
            *lines = source_lines(source, parsed, base, line_height, base_dir, theme, images);
            *visuals = Vec::new();
            *card_fences = Vec::new();
            *cache = Cache {
                ready: true,
                revision,
                typing,
                path,
                mode,
                reveal,
                active: active_node,
                caret_line,
                map,
                source: source.to_owned(),
                hashes: Vec::new(),
            };
            return true;
        }
        let block_lines: Vec<Option<Vec<DisplayLine>>> = parsed
            .blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                let node = &map.nodes[index];
                let active = if active_node == Some(index) {
                    reveal
                } else {
                    None
                };
                Some(block_display_lines(
                    block,
                    source,
                    &map.line_starts,
                    node.start_line,
                    node.end_line,
                    active,
                    node.strategy,
                ))
            })
            .collect();
        let assembler = Assembler {
            source,
            parsed,
            map: &map,
            reveal,
            active_node,
            caret_line,
            base,
            line_height,
            base_dir,
            theme,
            images,
        };
        *lines = (0..map.line_count())
            .map(|line| assembler.line(line, &block_lines))
            .collect();
        let (v, cf) = build_visuals(parsed, source, &map, active_node, lines);
        *visuals = v;
        *card_fences = cf;
        *cache = Cache {
            ready: true,
            revision,
            typing,
            path,
            mode,
            reveal,
            active: active_node,
            caret_line,
            map,
            source: source.to_owned(),
            hashes: parsed.blocks.iter().map(block_fingerprint).collect(),
        };
        return true;
    }

    // A focus change flips `reveal` between `None` and a selection without
    // touching the document, and it changes which block is active.
    if reveal == cache.reveal {
        return false;
    }
    if mode == ViewMode::Source {
        // The source view shows every byte, so moving the caret changes nothing.
        cache.reveal = reveal;
        return false;
    }

    let (source, parsed) = doc.text_and_parsed();
    let map = &cache.map;
    let new_active = reveal.and_then(|reveal| map.active(reveal.head));
    let new_caret = reveal.map(|reveal| map.line_of(reveal.head.min(source.len())));
    let old_active = cache.active;
    let old_caret = cache.caret_line;

    let mut blocks: Vec<usize> = Vec::with_capacity(2);
    for index in [old_active, new_active].into_iter().flatten() {
        if !blocks.contains(&index) {
            blocks.push(index);
        }
    }
    let mut extra: Vec<usize> = Vec::new();
    if old_caret != new_caret {
        for line in [old_caret, new_caret].into_iter().flatten() {
            if map.line_nodes.get(line).copied().flatten().is_none() {
                extra.push(line);
            }
        }
    }
    if blocks.is_empty() && extra.is_empty() {
        // The caret moved between unowned lines with no link definition in
        // play: nothing on screen changes.
        cache.reveal = reveal;
        cache.active = new_active;
        cache.caret_line = new_caret;
        return false;
    }

    let mut block_lines: Vec<Option<Vec<DisplayLine>>> = vec![None; parsed.blocks.len()];
    for &index in &blocks {
        let block = &parsed.blocks[index];
        let node = &map.nodes[index];
        let active = if new_active == Some(index) {
            reveal
        } else {
            None
        };
        block_lines[index] = Some(block_display_lines(
            block,
            source,
            &map.line_starts,
            node.start_line,
            node.end_line,
            active,
            node.strategy,
        ));
    }

    let assembler = Assembler {
        source,
        parsed,
        map,
        reveal,
        active_node: new_active,
        caret_line: new_caret,
        base,
        line_height,
        base_dir,
        theme,
        images,
    };
    let mut changed = false;
    for &index in &blocks {
        let node = &map.nodes[index];
        for line in node.start_line..=node.end_line {
            let next = assembler.line(line, &block_lines);
            if let Some(slot) = lines.get_mut(line)
                && *slot != next
            {
                *slot = next;
                changed = true;
            }
        }
    }
    for &line in &extra {
        let next = assembler.line(line, &block_lines);
        if let Some(slot) = lines.get_mut(line)
            && *slot != next
        {
            *slot = next;
            changed = true;
        }
    }
    if old_active != new_active {
        // Decorations only depend on which block is active (a source-echo block
        // drops its card) and on selection-independent line data, so a move
        // inside one block never changes them.
        let (v, cf) = build_visuals(parsed, source, map, new_active, lines);
        *visuals = v;
        *card_fences = cf;
    }

    cache.reveal = reveal;
    cache.active = new_active;
    cache.caret_line = new_caret;
    changed
}

/// The raw source, one display line per source line. Syntax keeps its styles
/// but no characters are hidden.
fn source_lines(
    source: &str,
    parsed: &core::markdown::ParsedDocument,
    base: f32,
    line_height: f32,
    base_dir: Option<&Path>,
    theme: &crate::theme::Theme,
    images: &dyn ImageSizing,
) -> Vec<Line> {
    let starts = line_starts(source);
    let mut out = Vec::with_capacity(starts.len().max(1));
    let mut block_index = 0usize;
    let mut code: Option<(usize, highlight::Highlighter)> = None;
    for line in 0..starts.len() {
        let (start, end, _newline) = line_bounds(source, &starts, line);
        while block_index < parsed.blocks.len() && parsed.blocks[block_index].range.end <= start {
            block_index += 1;
        }
        let block = parsed
            .blocks
            .get(block_index)
            .filter(|block| block.range.start <= start && start < block.range.end);
        let code_spans = code_spans(&mut code, block, source, start, end);
        let mut display = raw_line(source, start, end, InlineStyle::default(), false);
        if let Some(block) = block {
            add_raw_runs(&mut display, block, start, end, &code_spans);
        }
        out.push(finish_line(
            display,
            source,
            start,
            end,
            meta(
                block,
                source,
                &starts,
                line,
                base,
                line_height,
                base_dir,
                theme,
                true,
                None,
                images,
            ),
        ));
    }
    if starts.is_empty() {
        out.push(Line {
            start: 0,
            end: 0,
            text: String::new(),
            kind: Kind::Body,
            size: base,
            text_offset: 0.0,
            text_h: (base * line_height).round(),
            runs: Vec::new(),
            segs: Vec::new(),
            image: None,
            task: None,
            task_range: None,
            task_source: None,
            fence_lang: None,
            fence_range: None,
            fence_headerless: false,
            underline: None,
            quote_depth: 0,
        });
    }
    out
}

/// The projected live preview, driven by the node map and echo strategies.
#[allow(clippy::too_many_arguments)]
fn projection_lines(
    source: &str,
    parsed: &core::markdown::ParsedDocument,
    reveal: Option<Selection>,
    base: f32,
    line_height: f32,
    base_dir: Option<&Path>,
    theme: &crate::theme::Theme,
    images: &dyn ImageSizing,
) -> Rendered {
    let map = segment(source, parsed);
    let active_node = reveal.and_then(|reveal| map.active(reveal.head));
    let caret_line = reveal.map(|reveal| map.line_of(reveal.head.min(source.len())));

    let block_lines: Vec<Option<Vec<DisplayLine>>> = parsed
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| {
            let node = &map.nodes[index];
            let active = if active_node == Some(index) {
                reveal
            } else {
                None
            };
            Some(block_display_lines(
                block,
                source,
                &map.line_starts,
                node.start_line,
                node.end_line,
                active,
                node.strategy,
            ))
        })
        .collect();

    let assembler = Assembler {
        source,
        parsed,
        map: &map,
        reveal,
        active_node,
        caret_line,
        base,
        line_height,
        base_dir,
        theme,
        images,
    };
    let out: Vec<Line> = (0..map.line_count())
        .map(|line| assembler.line(line, &block_lines))
        .collect();
    let (visuals, card_fences) = build_visuals(parsed, source, &map, active_node, &out);
    Rendered {
        lines: out,
        visuals,
        card_fences,
    }
}

/// Turns one source line into a [`Line`], given the projection of the block
/// that owns it.
///
/// The assembler is stateless apart from its borrowed context, so the full
/// build and the incremental update share exactly the same per-line logic.
struct Assembler<'a> {
    source: &'a str,
    parsed: &'a core::markdown::ParsedDocument,
    map: &'a NodeMap,
    /// The selection driving the reveal, `None` while the editor is unfocused.
    reveal: Option<Selection>,
    active_node: Option<usize>,
    caret_line: Option<usize>,
    base: f32,
    line_height: f32,
    base_dir: Option<&'a Path>,
    theme: &'a crate::theme::Theme,
    images: &'a dyn ImageSizing,
}

impl Assembler<'_> {
    fn line(&self, line: usize, block_lines: &[Option<Vec<DisplayLine>>]) -> Line {
        let starts = &self.map.line_starts;
        let (start, end, _newline) = line_bounds(self.source, starts, line);
        let owner = self.map.line_nodes.get(line).copied().flatten();
        let (display, raw) = match owner {
            Some(index) => {
                let node = &self.map.nodes[index];
                let offset = line.saturating_sub(node.start_line);
                let mut raw =
                    self.active_node == Some(index) && node.strategy == EchoStrategy::Source;
                // A picture only turns back into markup while the caret is
                // editing that markup. Sitting at either edge of it — the end
                // of a line holding nothing but the image, as after typing it —
                // keeps the picture, so an image-only document still shows it.
                if raw
                    && let BlockKind::Image(info) = &self.parsed.blocks[node.block].kind
                    && let Some(reveal) = self.reveal
                {
                    raw = info.source.start < reveal.head && reveal.head < info.source.end;
                }
                let display = block_lines
                    .get(index)
                    .and_then(|lines| lines.as_ref())
                    .and_then(|lines| lines.get(offset))
                    .cloned()
                    .unwrap_or_default();
                (display, raw)
            }
            None => {
                let content = &self.source[start..end];
                if is_link_definition(content) && Some(line) != self.caret_line {
                    (DisplayLine::default(), false)
                } else if quote_only_depth(content).is_some() {
                    let mut line = DisplayLine::default();
                    line.pieces.push(Piece {
                        display: " ".to_owned(),
                        source: start..end,
                        style: InlineStyle::default(),
                        tone: Tone::QuoteMark,
                        atomic: true,
                        prefix: true,
                        echo_tail: false,
                        code: None,
                    });
                    (line, false)
                } else {
                    (
                        raw_line(self.source, start, end, InlineStyle::default(), false),
                        false,
                    )
                }
            }
        };
        let block = owner.and_then(|index| self.parsed.blocks.get(index));
        // Only the block under the caret may expose its fence as raw text.
        let active = owner
            .filter(|index| self.active_node == Some(*index))
            .and(self.reveal);
        let mut info = meta(
            block,
            self.source,
            starts,
            line,
            self.base,
            self.line_height,
            self.base_dir,
            self.theme,
            raw,
            active,
            self.images,
        );
        if let Some(depth) = quote_only_depth(&self.source[start..end]) {
            info.kind = Kind::Quote;
            info.quote_depth = depth;
        }
        finish_line(display, self.source, start, end, info)
    }
}

/// Collect the block-level decorations for the rendered lines.
///
/// Mirrors the reference builder: every structured block contributes one visual
/// span, quote bands are merged across touching lines, and a nested card is
/// still covered by its quote.
fn build_visuals(
    parsed: &core::markdown::ParsedDocument,
    source: &str,
    map: &NodeMap,
    active_node: Option<usize>,
    lines: &[Line],
) -> (Vec<Visual>, Vec<usize>) {
    let mut visuals = Vec::new();
    let mut card_fences = Vec::new();

    for (index, block) in parsed.blocks.iter().enumerate() {
        let node = &map.nodes[index];
        // A node echoed as raw source loses its decoration.
        if active_node == Some(index) && node.strategy == EchoStrategy::Source {
            continue;
        }
        let kind =
            visual_for(block).or_else(|| is_math_block(block, source).then_some(VisualKind::Math));
        // A card or rule inside a quote still keeps the quote band behind it.
        if block.quote_depth > 0 && kind != Some(VisualKind::Quote(block.quote_depth)) {
            visuals.push(Visual {
                from: node.start_line,
                to: node.end_line,
                kind: VisualKind::Quote(block.quote_depth),
            });
        }
        let Some(kind) = kind else {
            continue;
        };
        let (start, mut end) = (node.start_line, node.end_line);
        // A setext underline row is marks, not heading text: the accent bar
        // must stop above it instead of running alongside the marks.
        if matches!(kind, VisualKind::Heading(_))
            && setext_underline(block, &map.line_starts) == Some(end)
        {
            end = end.saturating_sub(1).max(start);
        }
        visuals.push(Visual {
            from: start,
            to: end,
            kind,
        });

        if kind == VisualKind::Code
            && let BlockKind::CodeBlock(info) = &block.kind
            && info.fenced
            && let Some(line) = closing_fence_line(block, &map.line_starts)
            && line > start
        {
            card_fences.push(line);
        }
        // The delimiter row becomes a crisp hairline instead of a blank strip.
        if kind == VisualKind::Table && start < end {
            visuals.push(Visual {
                from: start + 1,
                to: start + 1,
                kind: VisualKind::TableRule,
            });
        }
    }

    // A line holding only quote markers belongs to no block but is still part
    // of the quote: give it the same background band.
    for line in 0..map.line_count() {
        let (start, end, _) = line_bounds(source, &map.line_starts, line);
        let Some(depth) = quote_only_depth(&source[start..end]) else {
            continue;
        };
        let covered = visuals.iter().any(|visual| {
            visual.kind == VisualKind::Quote(depth) && visual.from <= line && line <= visual.to
        });
        if !covered {
            visuals.push(Visual {
                from: line,
                to: line,
                kind: VisualKind::Quote(depth),
            });
        }
    }

    // Merge touching runs of the same quote depth so the left edge is one
    // shape instead of a scalloped stack of rounded rectangles.
    let mut quotes: Vec<Visual> = visuals
        .iter()
        .filter(|visual| matches!(visual.kind, VisualKind::Quote(_)))
        .copied()
        .collect();
    quotes.sort_unstable_by_key(|visual| (visual.from, visual.to));
    let mut merged: Vec<Visual> = Vec::new();
    for visual in quotes {
        let VisualKind::Quote(depth) = visual.kind else {
            continue;
        };
        if let Some(last) = merged.last_mut()
            && last.kind == VisualKind::Quote(depth)
            && visual.from <= last.to + 1
        {
            last.to = last.to.max(visual.to);
        } else {
            merged.push(Visual {
                from: visual.from,
                to: visual.to,
                kind: VisualKind::Quote(depth),
            });
        }
    }
    visuals.retain(|visual| !matches!(visual.kind, VisualKind::Quote(_)));
    for visual in merged.into_iter().rev() {
        visuals.insert(0, visual);
    }

    // Bitmap previews are painterly visuals above the caption row.
    for (index, line) in lines.iter().enumerate() {
        if line.image.is_some() {
            visuals.push(Visual {
                from: index,
                to: index,
                kind: VisualKind::Image,
            });
        }
    }

    (visuals, card_fences)
}

/// One visual row of a display line.
#[derive(Clone, Debug)]
pub struct Row {
    /// Index into [`Rendered::lines`].
    pub line: usize,
    /// Byte range of the line's display text shown on this row.
    pub display: Range<usize>,
    /// Top offset from the first row, in DIPs.
    pub top: f32,
    /// Row box height, including an image's reserved space on its first row.
    pub height: f32,
    /// Offset from the row top to the text row.
    pub text_top: f32,
    /// Display byte offset of the table cell this row starts in.
    ///
    /// A wrapped table row restarts inside one cell; painting it at the left
    /// edge would drag its text across every column rule. The painter and the
    /// caret add the x offset of this byte so the row stays in its column.
    pub indent: usize,
}

/// The column budget one layout wraps to, in monospace cells.
///
/// The budget is measured in cells rather than characters because the editor's
/// face is not a true grid: a CJK glyph occupies two narrow cells. Keeping the
/// cell width here means the line breaker and the painter both derive their
/// break points from the same advance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wrap {
    /// Narrow cells that fit the text column. Zero or less means no wrapping.
    pub cols: f32,
    /// Advance of a wide glyph, in narrow cells.
    pub wide: f32,
    /// Narrow cells that fit the editor's full width for a table.
    ///
    /// A table card already runs past the reading measure into the editor's
    /// side margin, so its grid may use that space before it has to wrap.
    /// Zero or less falls back to [`Wrap::cols`].
    pub table_cols: f32,
}

impl Wrap {
    /// A layout that never wraps.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            cols: 0.0,
            wide: 2.0,
            table_cols: 0.0,
        }
    }
}

impl Default for Wrap {
    fn default() -> Self {
        Self::none()
    }
}

/// What one character costs against a [`Wrap`] budget.
fn cell_cost(ch: char, wrap: Wrap) -> f32 {
    if char_width(ch) > 1 { wrap.wide } else { 1.0 }
}

/// The visual rows derived from a set of display lines.
///
/// Wrapping is a painting concern: the projection keeps one line per source
/// line, and this layout only slices that text into rows that fit `cols`.
#[derive(Clone, Debug, Default)]
pub struct Rows {
    pub rows: Vec<Row>,
    /// Row range of every display line.
    pub spans: Vec<(usize, usize)>,
    /// Total height of all rows, in DIPs.
    pub height: f32,
}

impl Rows {
    /// Rows covering one display line.
    #[must_use]
    pub fn of(&self, line: usize) -> &[Row] {
        match self.spans.get(line) {
            Some(&(from, to)) => &self.rows[from..=to],
            None => &[],
        }
    }

    /// The row that holds a display byte of `line`.
    #[must_use]
    pub fn row_of(&self, line: usize, display: usize) -> usize {
        let Some(&(from, to)) = self.spans.get(line) else {
            return 0;
        };
        self.rows
            .iter()
            .enumerate()
            .take(to + 1)
            .skip(from)
            .find(|(_, row)| row.display.start <= display && display < row.display.end)
            .map_or(to, |(index, _)| index)
    }
}

/// Slice display lines into visual rows for a column budget.
pub fn rows(lines: &[Line], wrap: Wrap) -> Rows {
    let mut out = Rows {
        rows: Vec::with_capacity(lines.len()),
        spans: Vec::with_capacity(lines.len()),
        height: 0.0,
    };
    for (index, line) in lines.iter().enumerate() {
        let first = out.rows.len();
        let mut top = out.height;
        for (offset, display) in wrap_ranges(line, wrap).into_iter().enumerate() {
            let height = if offset == 0 {
                line.text_h + line.text_offset
            } else {
                line.text_h
            };
            let text_top = if offset == 0 { line.text_offset } else { 0.0 };
            let indent = cell_origin(line, display.start, wrap).0;
            out.rows.push(Row {
                line: index,
                display,
                top,
                height,
                text_top,
                indent,
            });
            top += height;
        }
        out.height = top;
        out.spans.push((first, out.rows.len().saturating_sub(1)));
    }
    out
}

/// Where a wrapped table row starts inside its cell.
///
/// Returns the cell's content byte offset and its x offset in cells. A row
/// that restarts inside a cell is painted at that x offset, otherwise its text
/// would run across every column rule to its left.
fn cell_origin(line: &Line, start: usize, wrap: Wrap) -> (usize, f32) {
    if line.kind != Kind::Table || start == 0 {
        return (0, 0.0);
    }
    let mut origin = 0usize;
    for run in &line.runs {
        if !(run.style.syntax && line.text[run.start..run.end].contains('│')) {
            continue;
        }
        if run.start <= start {
            // The separator run's text is `" │ "`, so `end` already sits on the
            // next cell's first byte; stepping one further would land inside a
            // multi-byte glyph.
            origin = run.end.min(line.text.len());
        } else {
            break;
        }
    }
    if origin == 0 {
        return (0, 0.0);
    }
    let cells = width_of(&line.text, 0, origin, wrap);
    if cells >= wrap_limit(line, wrap) - 1.0 {
        // The cell begins past the reading column; indenting it would push the
        // text off-screen, so leave it at the left edge.
        return (0, 0.0);
    }
    (origin, cells)
}

/// The column budget of one display line.
///
/// A table card runs past the prose column into the editor's side margin, so a
/// table wraps against the wider budget the shell reports rather than the
/// reading measure. That keeps a table that only slightly overflows on one
/// aligned grid instead of splitting a trailing cell onto its own row.
fn wrap_limit(line: &Line, wrap: Wrap) -> f32 {
    if line.kind == Kind::Table {
        wrap.table_cols.max(wrap.cols)
    } else {
        wrap.cols
    }
}

/// One break-analysis word: a run of non-whitespace, or a single whitespace
/// character. Mirrors the shaping `cosmic-text` feeds its line breaker so both
/// shells break lines at the same places.
struct Word {
    range: Range<usize>,
    width: f32,
    blank: bool,
}

/// Split `text` into words the way `cosmic-text` shapes a span: Unicode line
/// break opportunities (UAX #14) define the chunks, each chunk's trailing
/// whitespace is peeled off into one blank word per character, and the rest is
/// a single word. Splitting on spaces alone is not enough for Chinese text,
/// which offers break opportunities between ideographs and has no spaces.
fn line_words(text: &str, wrap: Wrap) -> Vec<Word> {
    let mut words = Vec::new();
    let mut start_word = 0usize;
    for (end_lb, _) in unicode_linebreak::linebreaks(text) {
        let mut start_lb = end_lb;
        for (i, ch) in text[start_word..end_lb].char_indices().rev() {
            if ch.is_whitespace() {
                start_lb = start_word + i;
            } else {
                break;
            }
        }
        if start_word < start_lb {
            let range = start_word..start_lb;
            let width = span_width(&text[range.clone()], wrap);
            words.push(Word {
                range,
                width,
                blank: false,
            });
        }
        for (i, ch) in text[start_lb..end_lb].char_indices() {
            let from = start_lb + i;
            words.push(Word {
                range: from..from + ch.len_utf8(),
                width: cell_cost(ch, wrap),
                blank: true,
            });
        }
        start_word = end_lb;
    }
    words
}

/// Total cell cost of `text`.
fn span_width(text: &str, wrap: Wrap) -> f32 {
    text.chars().map(|ch| cell_cost(ch, wrap)).sum()
}

/// Cell width of `text[start..end]`, clamped to an empty slice.
fn width_of(text: &str, start: usize, end: usize, wrap: Wrap) -> f32 {
    span_width(&text[start..end.max(start)], wrap)
}

/// Move a row boundary out of an atomic segment so the segment stays whole.
/// Returns the boundary unchanged when no atomic segment straddles it.
fn resolve_boundary(atomic: &[Range<usize>], boundary: usize, start: usize) -> usize {
    let mut boundary = boundary;
    loop {
        let mut moved = false;
        for range in atomic {
            if range.start < boundary && boundary < range.end {
                boundary = if range.start > start {
                    range.start
                } else {
                    range.end
                };
                moved = true;
                break;
            }
        }
        if !moved {
            return boundary;
        }
    }
}

/// Close the open row at `end` and return the next row's start. Atomic segments
/// are never cut, so the boundary may move before or past `end`.
fn push_row(
    rows: &mut Vec<Range<usize>>,
    text: &str,
    atomic: &[Range<usize>],
    start: usize,
    end: usize,
) -> usize {
    let end = resolve_boundary(atomic, end.min(text.len()), start);
    if end <= start {
        return start;
    }
    rows.push(start..end);
    end
}

/// Split one display line into visual rows at `cols` monospace cells. Atomic
/// segments (list markers, image captions, separators) are never cut in half;
/// breaks follow `cosmic-text`'s `WordOrGlyph` filling, so the native rows land
/// where the reference engine's rows land.
///
/// A blank that would trail a row is kept on that row: it paints nothing, so
/// the ink matches the reference engine (which drops it) while the row byte ranges
/// stay contiguous.
fn wrap_ranges(line: &Line, wrap: Wrap) -> Vec<Range<usize>> {
    let text = &line.text;
    let whole = 0..text.len();
    let limit = wrap_limit(line, wrap);
    if wrap.cols <= 0.0 || text.is_empty() {
        return vec![whole];
    }
    if span_width(text, wrap) <= limit {
        return vec![whole];
    }
    let atomic: Vec<Range<usize>> = line
        .segs
        .iter()
        .filter(|seg| seg.atomic)
        .map(|seg| seg.display.clone())
        .collect();
    let words = line_words(text, wrap);

    let mut rows: Vec<Range<usize>> = Vec::new();
    let mut row_start = 0usize;
    // Width of `text[row_start..cursor]`, where `cursor` is the next byte the
    // loop will account for.
    let mut pending = 0.0f32;
    let mut index = 0usize;
    while index < words.len() {
        let word = &words[index];
        // A row that restarts inside a table cell is indented to that cell, so
        // its remaining budget is the column minus the cell origin.
        let budget = (limit - cell_origin(line, row_start, wrap).1).max(1.0);
        // A blank may overshoot the budget by its own width: once it trails a
        // row it is not counted in that row's committed width.
        if pending + word.width <= budget || (word.blank && pending <= budget) {
            pending += word.width;
            index += 1;
            continue;
        }
        if word.width > budget {
            // The word cannot fit a row on its own: fill it glyph by glyph.
            for (offset, ch) in text[word.range.clone()].char_indices() {
                let at = word.range.start + offset;
                if at < row_start {
                    continue;
                }
                let glyph = cell_cost(ch, wrap);
                if pending + glyph <= budget {
                    pending += glyph;
                    continue;
                }
                let next = push_row(&mut rows, text, &atomic, row_start, at);
                row_start = next;
                pending = if next > at {
                    0.0
                } else {
                    width_of(text, next, at, wrap) + glyph
                };
            }
            pending = width_of(text, row_start, word.range.end, wrap);
            index += 1;
            continue;
        }
        // The word fits a row but not after `pending`: close the open row
        // before it, keeping any buffered blanks on that row.
        let boundary = if word.blank {
            word.range.end
        } else {
            word.range.start
        };
        let next = push_row(&mut rows, text, &atomic, row_start, boundary);
        row_start = next;
        let cursor = if word.blank || next > word.range.start {
            word.range.end
        } else {
            word.range.start
        };
        if cursor == word.range.end {
            index += 1;
        }
        pending = width_of(text, next, cursor, wrap);
    }
    if row_start < text.len() {
        rows.push(row_start..text.len());
    }
    if rows.is_empty() { vec![whole] } else { rows }
}

/// The decoration a block contributes, if any.
fn visual_for(block: &Block) -> Option<VisualKind> {
    match &block.kind {
        BlockKind::CodeBlock(_) => Some(VisualKind::Code),
        BlockKind::FrontMatter => Some(VisualKind::FrontMatter),
        // An HTML block is shown verbatim; frame it like a code card so it
        // reads as an object rather than as loose prose.
        BlockKind::Html => Some(VisualKind::Code),
        BlockKind::Table => Some(VisualKind::Table),
        BlockKind::Rule => Some(VisualKind::Rule),
        _ if block.quote_depth > 0 => Some(VisualKind::Quote(block.quote_depth)),
        BlockKind::Heading(level) => Some(VisualKind::Heading(*level)),
        _ => None,
    }
}

/// Whether the block's display text is painted inside a card.
fn card_contains_text(block: &Block, source: &str) -> bool {
    matches!(
        block.kind,
        BlockKind::CodeBlock(_) | BlockKind::Html | BlockKind::FrontMatter
    ) || is_math_block(block, source)
}

/// Whether a paragraph is really a display-math block (`$$` on its own lines).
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

/// The source line of a fenced code block's closing fence, if it is closed.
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

/// Everything about a display line that is not its text.
struct Meta {
    kind: Kind,
    size: f32,
    text_h: f32,
    text_offset: f32,
    image: Option<ImagePreview>,
    task: Option<bool>,
    task_source: Option<Range<usize>>,
    fence_lang: Option<String>,
    fence_range: Option<Range<usize>>,
    fence_headerless: bool,
    underline: Option<u8>,
    quote_depth: usize,
}

#[allow(clippy::too_many_arguments)]
fn meta(
    block: Option<&Block>,
    source: &str,
    starts: &[usize],
    line: usize,
    base: f32,
    line_height: f32,
    base_dir: Option<&Path>,
    _theme: &crate::theme::Theme,
    raw: bool,
    active: Option<Selection>,
    images: &dyn ImageSizing,
) -> Meta {
    let mut kind = Kind::Body;
    let mut size = base;
    let mut image = None;
    let mut underline = None;
    let mut task = None;
    let mut task_source = None;
    let mut fence_lang = None;
    let mut fence_range = None;
    let mut fence_headerless = false;
    let mut quote_depth = 0;
    // Rounded to whole DIPs, like the reference editor: a fractional row height
    // puts every other baseline on a half pixel and blurs the glyphs.
    let mut text_h = (base * line_height).round();

    if let Some(block) = block {
        quote_depth = if raw { 0 } else { block.quote_depth };
        match &block.kind {
            BlockKind::Heading(level) => {
                let factor = match level {
                    1 => 1.38,
                    2 => 1.28,
                    3 => 1.18,
                    4 => 1.10,
                    5 => 1.05,
                    _ => 1.0,
                };
                size = base * factor;
                kind = Kind::Heading(*level);
            }
            BlockKind::CodeBlock(_) => kind = Kind::Code,
            BlockKind::Table => kind = Kind::Table,
            BlockKind::Rule => kind = Kind::Rule,
            BlockKind::FrontMatter | BlockKind::Html => kind = Kind::Meta,
            BlockKind::Image(info) => {
                kind = if info.html {
                    Kind::ImageTag
                } else {
                    Kind::Image
                };
                if !raw && info.source.start >= starts[line] {
                    let (start, end, _) = line_bounds(source, starts, line);
                    if info.source.start < end.max(start + 1) {
                        image = preview(base_dir, info, images, text_h);
                    }
                }
            }
            BlockKind::Paragraph => {
                if block.quote_depth > 0 {
                    kind = Kind::Quote;
                } else if block.list_marker.is_some() {
                    kind = Kind::List;
                }
            }
        }

        if let Some(marker) = &block.list_marker
            && let Some(checked) = marker.checked
            && line == line_of(starts, marker.source.start)
        {
            task = Some(checked);
            task_source = Some(marker.source.clone());
        }

        if matches!(block.kind, BlockKind::CodeBlock(_)) && block.range.start >= starts[line] {
            let (start, end, _) = line_bounds(source, starts, line);
            if block.range.start < end.max(start + 1)
                && let BlockKind::CodeBlock(info) = &block.kind
                && info.fenced
            {
                let (language, hint, range) = code_label_info(block, source, info);
                // Only a caret inside the language bytes (or on the bare fence
                // of an untagged block) turns the opener row into editable
                // text; the badge has to yield to it, exactly like the reference
                // editor. A merely active block is not enough.
                let editing = active.is_some_and(|selection| {
                    let head = selection.head.min(source.len());
                    if hint {
                        head == range.start
                    } else {
                        range.start <= head && head <= range.end
                    }
                });
                fence_lang =
                    (!raw && !editing && !hint && !language.is_empty()).then_some(language);
                fence_range = (!raw && !editing && !hint).then_some(range);
                // A headerless card may trim its blank opener row only when the
                // fence is not being edited; then the raw fence is the row.
                fence_headerless = !raw && hint && !editing;
            }
        }

        if let BlockKind::Heading(level) = &block.kind
            && !raw
            && let Some(found) = setext_underline(block, starts)
            && found == line
        {
            // A setext underline is the author's mark that made the line a
            // heading. Idle, the row carries only the thin rule drawn under the
            // heading text, so it collapses to a narrow strip; while the block
            // is edited the marks themselves are shown, small and muted, and the
            // same bytes stay reachable by the caret.
            kind = Kind::Body;
            if active.is_some() {
                size = (base * 0.72).round();
                text_h = (size * 1.4).round();
            } else {
                size = base;
                text_h = (base * 0.55).round();
            }
            underline = Some(*level);
        }

        // The delimiter row is the table's own rule, not content: collapse it
        // so the header sits directly on the first data row. The row still
        // exists for the caret (one display line per source line).
        if matches!(block.kind, BlockKind::Table)
            && !raw
            && line == line_of(starts, block.range.start) + 1
        {
            text_h = 0.0;
        }
    }

    // A picture sits above its caption row, like the reference editor: the source
    // line keeps one display line and the bitmap gets the reserved rows above
    // it. The padding is part of the row so the painted area matches the
    // bitmap exactly.
    let text_offset = image
        .as_ref()
        .map_or(0.0, |preview| IMAGE_PAD * 2.0 + preview.height);

    Meta {
        kind,
        size,
        text_h,
        text_offset,
        image,
        task,
        task_source,
        fence_lang,
        fence_range,
        fence_headerless,
        underline,
        quote_depth,
    }
}

/// Assemble the final [`Line`] from display pieces and line metadata.
fn finish_line(display: DisplayLine, _source: &str, start: usize, end: usize, info: Meta) -> Line {
    let mut text = String::new();
    let mut runs = Vec::new();
    let mut segs = Vec::new();
    let mut task_range = None;
    for piece in &display.pieces {
        if piece.display.is_empty() {
            continue;
        }
        let from = text.len();
        text.push_str(&piece.display);
        let to = text.len();
        if !piece.style.is_plain() || piece.tone != Tone::Plain {
            runs.push(Run {
                start: from,
                end: to,
                style: piece.style,
                code: piece.code,
                tone: piece.tone,
            });
        }
        if piece.tone == Tone::Bullet
            && piece.source.start < piece.source.end
            && info.task.is_some()
        {
            // A checkbox and a bullet share the tone; only a checkbox is
            // clickable, and it is the piece the caret cannot sit inside.
            // A plain bullet must not claim the range: `face_for` would pin
            // it to the symbol face and the body's mono runs (and the row's
            // baseline) would drift from the reference layout.
            task_range = Some(from..to);
        }
        segs.push(Seg {
            display: from..to,
            source: piece.source.clone(),
            atomic: piece.atomic,
            prefix: piece.prefix,
            echo_tail: piece.echo_tail,
        });
    }
    for (range, run) in &display.runs {
        let from = range.start.min(text.len());
        let to = range.end.min(text.len());
        if from < to {
            runs.push(Run {
                start: from,
                end: to,
                style: run.style,
                code: run.code,
                tone: run.tone,
            });
        }
    }
    Line {
        start,
        end,
        text,
        kind: info.kind,
        size: info.size,
        text_offset: info.text_offset,
        text_h: info.text_h,
        runs,
        segs,
        image: info.image,
        task: info.task,
        task_range,
        task_source: info.task_source,
        fence_lang: info.fence_lang,
        fence_range: info.fence_range,
        fence_headerless: info.fence_headerless,
        underline: info.underline,
        quote_depth: info.quote_depth,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RunTone {
    style: InlineStyle,
    tone: Tone,
    code: Option<CodeTone>,
}

#[derive(Clone, Debug, Default)]
struct Piece {
    display: String,
    source: Range<usize>,
    style: InlineStyle,
    tone: Tone,
    atomic: bool,
    prefix: bool,
    /// The piece ends at a construct's inner tail (see [`Seg::echo_tail`]).
    echo_tail: bool,
    code: Option<CodeTone>,
}

#[derive(Clone, Debug, Default)]
struct DisplayLine {
    pieces: Vec<Piece>,
    runs: Vec<(Range<usize>, RunTone)>,
}

/// Move a line's raw run ranges right by a display-only prefix spliced in
/// front of the pieces.
fn shift_runs(line: &mut DisplayLine, by: usize) {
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

/// The byte bounds of a source line: `(start, content_end, newline)`.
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

/// A CommonMark link reference definition, which renders to nothing.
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

/// The quote depth of a line holding nothing but blockquote markers.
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

/// The byte offset just past exactly `depth` leading blockquote markers.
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

/// A line that shows the source verbatim, optionally in a single style.
fn raw_line(
    source: &str,
    start: usize,
    end: usize,
    style: InlineStyle,
    atomic: bool,
) -> DisplayLine {
    let mut line = DisplayLine::default();
    line.pieces.push(Piece {
        display: source[start..end].to_owned(),
        source: start..end,
        style,
        tone: Tone::Plain,
        atomic,
        prefix: false,
        echo_tail: false,
        code: None,
    });
    line
}

/// Style a raw source line from the block's inline spans, for Source mode.
fn add_raw_runs(
    line: &mut DisplayLine,
    block: &Block,
    start: usize,
    end: usize,
    code_spans: &[(Range<usize>, highlight::Kind)],
) {
    let mut push = |range: &Range<usize>, style: InlineStyle, code: Option<CodeTone>| {
        let from = range.start.max(start);
        let to = range.end.min(end);
        if from < to {
            line.runs.push((
                from - start..to - start,
                RunTone {
                    style,
                    tone: Tone::Plain,
                    code,
                },
            ));
        }
    };
    for prefix in &block.prefix {
        push(&prefix.range, syntax_style(), None);
    }
    if let Some(marker) = &block.list_marker {
        push(&marker.source, syntax_style(), None);
    }
    for token in &block.tokens {
        push(&token.source, token.style, None);
    }
    for marker in &block.markers {
        push(&marker.range, syntax_style(), None);
    }
    if matches!(block.kind, BlockKind::CodeBlock(_)) {
        for (range, tone) in code_spans {
            push(
                &(start + range.start..start + range.end),
                InlineStyle::default(),
                Some(code_tone(*tone)),
            );
        }
    }
}

/// Highlight one fenced-code content line. The scanner is stateful, so it is
/// kept per block and never fed the fence rows.
fn code_spans(
    state: &mut Option<(usize, highlight::Highlighter)>,
    block: Option<&Block>,
    text: &str,
    start: usize,
    end: usize,
) -> Vec<(Range<usize>, highlight::Kind)> {
    let Some(block) = block else {
        *state = None;
        return Vec::new();
    };
    let BlockKind::CodeBlock(info) = &block.kind else {
        *state = None;
        return Vec::new();
    };
    let fence = block.prefix.iter().any(|prefix| {
        prefix.kind == PrefixKind::Fence
            && prefix.range.start < end.max(start + 1)
            && prefix.range.end > start
    });
    if fence {
        return Vec::new();
    }
    let fresh = match state {
        Some((at, _)) => *at != block.range.start,
        None => true,
    };
    if fresh {
        *state = Some((
            block.range.start,
            highlight::Highlighter::new(info.language.as_deref()),
        ));
    }
    match state {
        Some((_, highlighter)) => highlighter.line(&text[start..end]),
        None => Vec::new(),
    }
}

fn code_tone(kind: highlight::Kind) -> CodeTone {
    match kind {
        highlight::Kind::Comment => CodeTone::Comment,
        highlight::Kind::Keyword => CodeTone::Keyword,
        highlight::Kind::String => CodeTone::String,
        highlight::Kind::Number => CodeTone::Number,
    }
}

/// Build the display lines for a block. The result always has exactly
/// `end - start + 1` entries, one per source line.
fn block_display_lines(
    block: &Block,
    source: &str,
    starts: &[usize],
    start: usize,
    end: usize,
    active: Option<Selection>,
    strategy: EchoStrategy,
) -> Vec<DisplayLine> {
    let count = end - start + 1;

    if active.is_some() && strategy == EchoStrategy::Source {
        return (start..=end)
            .map(|line| raw_block_line(block, source, starts, line))
            .collect();
    }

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
        BlockKind::Html => (start..=end)
            .map(|line| {
                let (line_start, content_end, _) = line_bounds(source, starts, line);
                let anchor =
                    block_line_anchor(block, source, line_start, content_end, line == start);
                raw_line(source, anchor, content_end, code_style(), false)
            })
            .collect(),
        BlockKind::FrontMatter => front_matter_lines(source, starts, start, end),
        BlockKind::Image(info) => image_lines(info, source, count),
        BlockKind::Rule => Vec::new(),
        _ if block.quote_depth > 0 => quote_lines(block, source, count, text_reveal),
        _ => paragraph_lines(block, source, count, text_reveal),
    };

    // A checked task item reads as completed.
    if block
        .list_marker
        .as_ref()
        .is_some_and(|marker| marker.checked == Some(true))
    {
        for line in &mut lines {
            for piece in &mut line.pieces {
                if piece.tone != Tone::Bullet {
                    piece.style.strikethrough = true;
                }
            }
        }
    }

    if let Some(marker) = &block.list_marker {
        if let Some(first) = lines.first_mut() {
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
                    tone: Tone::Bullet,
                    atomic: true,
                    prefix: true,
                    echo_tail: false,
                    code: None,
                },
            );
        }
        let indent = " ".repeat(list_prefix(marker, block.list_depth).chars().count());
        for (offset, line) in lines.iter_mut().enumerate().skip(1) {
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
                    prefix: false,
                    echo_tail: false,
                    code: None,
                },
            );
        }
    } else if block.list_depth > 0
        && (matches!(block.kind, BlockKind::Paragraph | BlockKind::Heading(_))
            || block.quote_depth > 0)
    {
        // A continuation block sits at its item's content column: one marker
        // per open list, two columns each, not one level less.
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
                    prefix: false,
                    echo_tail: false,
                    code: None,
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
                    prefix: true,
                    echo_tail: false,
                    code: None,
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
                    prefix: false,
                    echo_tail: false,
                    code: None,
                },
            );
        }
    }

    fit_lines(lines, count)
}

fn paragraph_lines(
    block: &Block,
    source: &str,
    count: usize,
    reveal: Selection,
) -> Vec<DisplayLine> {
    let projection = project(block, source, reveal);
    fit_lines(split_projection(&projection), count)
}

fn heading_lines(block: &Block, source: &str, count: usize, reveal: Selection) -> Vec<DisplayLine> {
    let level = block.heading_level().unwrap_or(1);
    let projection = project(block, source, reveal);
    let mut lines = split_projection(&projection);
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

/// Put a setext heading's underline back into its display row while edited.
///
/// The heading text keeps its rendered face, and the underline row shows the
/// `====` run the author typed: the caret can sit in it and rewrite the marks,
/// which is how a setext heading is edited. Idle rows stay blank and the
/// renderer draws a thin rule instead.
fn show_setext_underline(
    block: &Block,
    source: &str,
    starts: &[usize],
    start: usize,
    lines: &mut [DisplayLine],
) {
    let Some(prefix) = block
        .prefix
        .iter()
        .find(|prefix| prefix.kind == PrefixKind::HeadingUnderline)
    else {
        return;
    };
    let line = line_of(starts, prefix.range.start);
    let Some(slot) = line
        .checked_sub(start)
        .and_then(|offset| lines.get_mut(offset))
    else {
        return;
    };
    let (line_start, content_end, _) = line_bounds(source, starts, line);
    let mut display = DisplayLine::default();
    display.pieces.push(Piece {
        display: source[line_start..content_end].to_owned(),
        source: line_start..content_end,
        style: syntax_style(),
        tone: Tone::Plain,
        atomic: false,
        prefix: false,
        echo_tail: false,
        code: None,
    });
    *slot = display;
}

fn quote_lines(block: &Block, source: &str, count: usize, reveal: Selection) -> Vec<DisplayLine> {
    let projection = project(block, source, reveal);
    fit_lines(split_projection(&projection), count)
}

fn image_lines(info: &ImageInfo, source: &str, count: usize) -> Vec<DisplayLine> {
    // A rendered HTML tag hides this text; it only surfaces when the picture
    // cannot be loaded, and then the whole tag is the honest fallback.
    let (label, style) = if info.html {
        let tag = source.get(info.source.clone()).unwrap_or(&info.url);
        (tag.to_owned(), code_style())
    } else if info.alt.trim().is_empty() {
        (info.url.clone(), image_style())
    } else {
        (info.alt.clone(), image_style())
    };
    let mut line = DisplayLine::default();
    line.pieces.push(Piece {
        display: label,
        source: info.source.clone(),
        style,
        tone: Tone::Plain,
        atomic: true,
        prefix: false,
        echo_tail: false,
        code: None,
    });
    fit_lines(vec![line], count)
}

/// Build the rows of a YAML front-matter block.
fn front_matter_lines(
    source: &str,
    starts: &[usize],
    start: usize,
    end: usize,
) -> Vec<DisplayLine> {
    (start..=end)
        .map(|line| {
            let (line_start, content_end, _) = line_bounds(source, starts, line);
            let raw = &source[line_start..content_end];
            let body = raw.trim_start();
            let body_start = line_start + raw.len() - body.len();
            let mut out = DisplayLine::default();
            let mut push = |from: usize, to: usize, tone: Tone, code: Option<CodeTone>| {
                out.pieces.push(Piece {
                    display: source[from..to].to_owned(),
                    source: from..to,
                    style: code_style(),
                    tone,
                    atomic: false,
                    prefix: false,
                    echo_tail: false,
                    code,
                });
            };
            if body_start > line_start {
                push(line_start, body_start, Tone::Plain, None);
            }
            if body.is_empty() {
                return out;
            }
            // Both YAML delimiters and comments are structure, not data.
            if body == "---" || body == "..." || body.starts_with('#') {
                push(
                    body_start,
                    content_end,
                    Tone::Plain,
                    Some(CodeTone::Comment),
                );
                return out;
            }
            match yaml_key_end(body) {
                Some(length) => {
                    push(
                        body_start,
                        body_start + length,
                        Tone::Plain,
                        Some(CodeTone::Keyword),
                    );
                    push(body_start + length, content_end, Tone::Plain, None);
                }
                None => push(body_start, content_end, Tone::Plain, None),
            }
            out
        })
        .collect()
}

/// The byte length of a plain `key:` opener at the start of `line`.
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

/// Show one source line of a block verbatim, painting its inline styles.
fn raw_block_line(block: &Block, source: &str, starts: &[usize], line: usize) -> DisplayLine {
    let (line_start, content_end, _) = line_bounds(source, starts, line);
    let mut out = raw_line(
        source,
        line_start,
        content_end,
        InlineStyle::default(),
        false,
    );
    for token in &block.tokens {
        let style = InlineStyle {
            bold: false,
            ..token.style
        };
        if token.text.is_empty() || style.is_plain() {
            continue;
        }
        add_run(&mut out, &token.source, style, line_start, content_end);
    }
    for marker in &block.markers {
        add_run(
            &mut out,
            &marker.range,
            syntax_style(),
            line_start,
            content_end,
        );
    }
    for prefix in &block.prefix {
        add_run(
            &mut out,
            &prefix.range,
            syntax_style(),
            line_start,
            content_end,
        );
    }
    out
}

/// Where a block's line starts showing content: past this line's quote markers
/// and, on the block's first line, past the list marker that pulldown leaves
/// inside the line bounds.
///
/// Block events start after the marker (`- <div>` yields a range beginning at
/// `<div>`), but the line itself still carries `- `; without this skip the
/// projected bullet would be drawn in front of a literal `- `.
fn block_line_anchor(
    block: &Block,
    source: &str,
    line_start: usize,
    line_end: usize,
    first: bool,
) -> usize {
    let mut anchor = (line_start
        + quote_prefix_bytes(&source[line_start..line_end], block.quote_depth))
    .min(line_end);
    if first
        && let Some(marker) = &block.list_marker
        && marker.source.start >= anchor
        && marker.source.end <= line_end
    {
        anchor = marker.source.end;
    }
    anchor
}

fn add_run(
    line: &mut DisplayLine,
    range: &Range<usize>,
    style: InlineStyle,
    start: usize,
    end: usize,
) {
    let from = range.start.max(start);
    let to = range.end.min(end);
    if from < to {
        line.runs.push((
            from - start..to - start,
            RunTone {
                style,
                tone: Tone::Plain,
                code: None,
            },
        ));
    }
}

/// Turn a block projection into display lines. Segments may contain soft
/// newlines, so each one is split line by line.
fn split_projection(projection: &Projection) -> Vec<DisplayLine> {
    let mut lines = vec![DisplayLine::default()];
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
                    prefix: false,
                    echo_tail: false,
                    code: None,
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
                let tail = segment.echo_tail && offset + part.len() == text.len();
                lines.last_mut().expect("non-empty").pieces.push(Piece {
                    display: content.to_owned(),
                    source,
                    style: segment.style,
                    tone: Tone::Plain,
                    atomic: segment.atomic,
                    prefix: false,
                    echo_tail: tail,
                    code: None,
                });
            }
            offset += part.len();
            if has_newline {
                lines.push(DisplayLine::default());
            }
        }
    }
    lines
}

/// Pad (or, defensively, fold) rendered lines so a block keeps exactly one
/// display line per source line.
fn fit_lines(mut lines: Vec<DisplayLine>, count: usize) -> Vec<DisplayLine> {
    if lines.len() > count {
        let extra = lines.split_off(count);
        if let Some(last) = lines.last_mut() {
            for line in extra {
                last.pieces.extend(line.pieces);
            }
        }
    }
    while lines.len() < count {
        lines.push(DisplayLine::default());
    }
    lines
}

/// Build the rows of a fenced or indented code block.
fn code_lines(
    block: &Block,
    source: &str,
    starts: &[usize],
    start: usize,
    end: usize,
    active: Option<Selection>,
) -> Vec<DisplayLine> {
    let language = match &block.kind {
        BlockKind::CodeBlock(info) => info.language.as_deref(),
        _ => None,
    };
    let mut highlighter = highlight::Highlighter::new(language);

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

    (start..=end)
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
                        if let Some((text, false, range)) = &label
                            && !text.is_empty()
                        {
                            let mut rendered = DisplayLine::default();
                            rendered.pieces.push(Piece {
                                display: text.clone(),
                                source: range.clone(),
                                style: code_style(),
                                tone: Tone::Plain,
                                atomic: false,
                                prefix: false,
                                echo_tail: false,
                                code: None,
                            });
                            return rendered;
                        }
                        let anchor =
                            block_line_anchor(block, source, line_start, content_end, true);
                        return raw_line(source, anchor, content_end, code_style(), false);
                    }
                    return DisplayLine::default();
                }
                if caret_line == Some(line) {
                    let anchor = (line_start
                        + quote_prefix_bytes(&source[line_start..content_end], block.quote_depth))
                    .min(content_end);
                    return raw_line(source, anchor, content_end, code_style(), false);
                }
                return DisplayLine::default();
            }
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
                line.runs.push((
                    range,
                    RunTone {
                        style: InlineStyle::default(),
                        tone: Tone::Plain,
                        code: Some(code_tone(kind)),
                    },
                ));
            }
            line
        })
        .collect()
}

/// The language name of a fenced code block and the source bytes holding it.
fn code_label_info(
    block: &Block,
    source: &str,
    info: &core::markdown::CodeBlockInfo,
) -> (String, bool, Range<usize>) {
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

/// Approximate monospace width of a character in cells.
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

pub(crate) fn text_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// Byte offsets where the cells of a display table line start.
///
/// Every separator run is `" │ "`, so the byte just after it opens the next
/// cell. The painter and the geometry both anchor a cell's text here, which
/// keeps the column rules on one grid even when a CJK glyph advances a hair
/// narrower than the two cells its padding reserved.
pub(crate) fn table_cell_starts(line: &Line) -> Vec<usize> {
    let mut starts = vec![0usize];
    for run in &line.runs {
        if run.style.syntax
            && run.end < line.text.len()
            && line.text[run.start..run.end].contains('│')
        {
            starts.push(run.end);
        }
    }
    starts
}

/// Render a table as a flat, borderless cell grid: the `│` runs stay in the
/// display text for caret mapping but paint nothing. One display line per
/// source row.
fn table_lines(block: &Block, count: usize) -> Vec<DisplayLine> {
    let Some(table) = &block.table else {
        return vec![DisplayLine::default(); count];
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
    let header_wide = table.rows.first().is_some_and(|row| {
        row.cells
            .iter()
            .any(|cell| text_width(&cell.text) > cell.text.chars().count())
    });

    let mut lines = Vec::with_capacity(count);
    for row in 0..count {
        let mut line = DisplayLine::default();
        if row == 1 {
            // The source delimiter row becomes a drawn hairline.
        } else {
            let data = if row == 0 { 0 } else { row - 1 };
            if let Some(data) = table.rows.get(data) {
                for (index, &width) in widths.iter().enumerate() {
                    if index > 0 {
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
                            prefix: false,
                            echo_tail: false,
                            code: None,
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
                                    // Padding is invisible filler: a wrap inside
                                    // it must not force the whole run onto the
                                    // next visual row.
                                    atomic: false,
                                    prefix: false,
                                    echo_tail: false,
                                    code: None,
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
                                        prefix: false,
                                        echo_tail: false,
                                        code: None,
                                    });
                                }
                            } else {
                                for span in &cell.spans {
                                    line.pieces.push(Piece {
                                        display: span.text.clone(),
                                        source: span.source.clone(),
                                        style: span.style,
                                        tone,
                                        atomic: span.atomic,
                                        prefix: false,
                                        echo_tail: false,
                                        code: None,
                                    });
                                }
                            }
                            if right > 0 {
                                line.pieces.push(Piece {
                                    display: " ".repeat(right),
                                    source: cell.range.end..cell.range.end,
                                    style: InlineStyle::default(),
                                    tone: Tone::Plain,
                                    // See the left padding above: filler wraps.
                                    atomic: false,
                                    prefix: false,
                                    echo_tail: false,
                                    code: None,
                                });
                            }
                        }
                        None => {
                            let end = data
                                .cells
                                .last()
                                .map_or(block.range.start, |cell| cell.range.end);
                            push_padding(&mut line, &" ".repeat(width), end..end);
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
                            prefix: true,
                            echo_tail: false,
                            code: None,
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
                        prefix: false,
                        echo_tail: false,
                        code: None,
                    });
                }
            }
        }
        lines.push(line);
    }
    lines
}

/// Append a run of invisible table padding: breakable filler rather than an
/// atomic segment, so a wrapped table row never becomes a blank visual row.
fn push_padding(line: &mut DisplayLine, text: &str, source: Range<usize>) {
    if text.is_empty() {
        return;
    }
    line.pieces.push(Piece {
        display: text.to_owned(),
        source,
        style: InlineStyle::default(),
        tone: Tone::Plain,
        atomic: false,
        prefix: false,
        echo_tail: false,
        code: None,
    });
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

/// The source line holding a setext heading's underline, if any.
fn setext_underline(block: &Block, starts: &[usize]) -> Option<usize> {
    block
        .prefix
        .iter()
        .filter(|prefix| prefix.kind == PrefixKind::HeadingUnderline)
        .map(|prefix| line_of(starts, prefix.range.start))
        .find(|&line| line > line_of(starts, block.range.start))
}

/// Resolve and measure a standalone image so its line can reserve room.
fn preview(
    base_dir: Option<&Path>,
    info: &ImageInfo,
    images: &dyn ImageSizing,
    line_px: f32,
) -> Option<ImagePreview> {
    let path = resolve_image_url(base_dir, &info.url)?;
    let (width, height) = images.size(&path)?;
    let (display_w, display_h) = fit_image(width, height, line_px);
    (display_w > 0.0 && display_h > 0.0).then_some(ImagePreview {
        path,
        width: display_w,
        height: display_h,
    })
}

/// The path prefix that marks a remote image. The shell maps these pseudo
/// paths to downloaded files; this crate never touches the network.
pub const REMOTE_PREFIX: &str = "rusk-remote:";

/// Resolve a Markdown image URL against the document folder. Plain local paths
/// are canonicalised; `http(s)` URLs become [`REMOTE_PREFIX`] pseudo paths the
/// shell can fetch, and `data:` payloads have no preview.
#[must_use]
pub fn resolve_image_url(base_dir: Option<&Path>, url: &str) -> Option<PathBuf> {
    let url = url.trim();
    let url = url
        .strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'))
        .unwrap_or(url);
    if url.is_empty() {
        return None;
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(PathBuf::from(format!("{REMOTE_PREFIX}{url}")));
    }
    if lower.contains("://") || lower.starts_with("data:") {
        return None;
    }
    let path = Path::new(url);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir?.join(path)
    };
    let resolved = joined.canonicalize().ok()?;
    resolved.is_file().then_some(resolved)
}

/// The on-screen size of an image at the nominal reading measure.
///
/// The height is quantised to the same 2..24 display rows the reference editor
/// reserves, so a proportional scrollbar and caret motion see the same block
/// extent. The card's padding is subtracted here because the caption row and
/// the padding are added back by [`Line::text_offset`].
#[must_use]
pub fn fit_image(width: u32, height: u32, line_px: f32) -> (f32, f32) {
    const NOMINAL_WIDTH: f32 = 720.0;
    if width == 0 || height == 0 {
        return (0.0, 0.0);
    }
    let (width, height) = (width as f32, height as f32);
    let line_px = line_px.max(1.0);
    let target = NOMINAL_WIDTH * height / width;
    let rows = (target / line_px).round().clamp(2.0, 24.0);
    let display_h = (rows * line_px - IMAGE_PAD * 2.0).max(1.0);
    (display_h * width / height, display_h)
}

/// The index of the line containing `byte`.
#[must_use]
pub fn line_index(lines: &[Line], byte: usize) -> usize {
    lines
        .partition_point(|line| line.start <= byte)
        .saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::transaction::EditKind;

    fn lines_for(text: &str) -> Vec<Line> {
        lines_at(text, 0)
    }

    fn lines_at(text: &str, caret: usize) -> Vec<Line> {
        rendered_at(text, caret).lines
    }

    #[test]
    fn trailing_space_in_a_list_item_reaches_the_display() {
        let lines = lines_at("- abc ", 6);
        assert_eq!(lines[0].text, "• abc ");
        let line = &lines[0];
        assert_eq!(line.source_to_display(6), line.text.len());

        let lines = lines_at("- [ ] abc ", 10);
        assert_eq!(lines[0].text, "☐ abc ");
        let line = &lines[0];
        assert_eq!(line.source_to_display(10), line.text.len());
    }

    #[test]
    fn loose_list_continuation_paragraph_keeps_the_list_indent() {
        let source = "- first\n\n  continued\n\n- second\n";
        let lines = lines_for(source);
        assert_eq!(lines[0].text, "• first");
        assert_eq!(lines[1].text, "");
        assert_eq!(lines[2].text, "  continued");
        assert_eq!(lines[4].text, "• second");
    }

    fn rendered_at(text: &str, caret: usize) -> Rendered {
        let mut doc = Document::default();
        doc.insert_text(text, EditKind::Insert);
        doc.set_selection(Selection::caret(caret));
        let theme = crate::theme::Theme::default();
        build(&mut doc, &theme, &NoImages)
    }

    fn prime(
        doc: &mut Document,
        cache: &mut Cache,
        lines: &mut Vec<Line>,
        visuals: &mut Vec<Visual>,
        cards: &mut Vec<usize>,
    ) {
        let theme = crate::theme::Theme::default();
        update(cache, doc, &theme, &NoImages, lines, visuals, cards);
    }

    #[test]
    fn html_inside_a_quote_renders_without_the_quote_markers() {
        let source = "> intro\n>\n> <div>\n>   <span>x</span>\n> </div>\n";
        let lines = lines_for(source);
        let html: Vec<&str> = lines
            .iter()
            .map(|line| line.text.as_str())
            .filter(|text| text.contains("div") || text.contains("span"))
            .collect();
        assert_eq!(html, vec!["  <div>", "    <span>x</span>", "  </div>"]);
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts[0], "  intro");
        assert!(!texts.iter().any(|text| text.starts_with('>')));

        let nested = "> > <div>\n> > </div>\n";
        let lines = lines_for(nested);
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, vec!["   <div>", "   </div>", ""]);
    }

    #[test]
    fn html_in_a_list_item_renders_without_the_list_marker() {
        let lines = lines_for("- <div>\n  <span>x</span>\n  </div>\n");
        let texts: Vec<String> = lines.iter().map(|line| line.text.clone()).collect();
        assert_eq!(texts[0], " • <div>");
        assert_eq!(texts[1], "     <span>x</span>");
        assert_eq!(texts[2], "     </div>");
        assert!(!texts.iter().any(|text| text.contains("- <div>")));

        let lines = lines_for("1. <img src=\"a.png\" />\n");
        assert_eq!(lines[0].text, "1. <img src=\"a.png\" />");

        let source = "- <img src=\"./images/test.png\" alt=\"image-test style=\"zoom:25%;\" />\n";
        let lines = lines_for(source);
        assert!(lines[0].text.starts_with("• <img"));
        assert!(!lines[0].text.contains("- <img"));

        // 列表项内的 Html 节点按 Content 策略回显，源码行里的列表标记被
        // 剥掉，只保留投影前缀。
        let source = "- <div>\n  </div>\n";
        let lines = lines_at(source, source.find("div").unwrap());
        assert_eq!(lines[0].text, " • <div>");
    }

    #[test]
    fn html_inside_a_quoted_list_drops_both_container_markers() {
        let lines = lines_for("> - <div>\n>   </div>\n");
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts[0], "  • <div>");
        assert_eq!(texts[1], "      </div>");
    }

    #[test]
    fn italics_render_on_the_italic_face() {
        let source = "before *emphasis* after\n";
        let lines = lines_for(source);
        let line = &lines[0];
        assert_eq!(line.text, "before emphasis after");
        let italic = line
            .runs
            .iter()
            .find(|run| &line.text[run.start..run.end] == "emphasis")
            .expect("emphasis run");
        assert!(italic.style.italic && italic.italic_face());
    }

    #[test]
    fn html_img_tags_render_as_pictures_with_a_text_fallback() {
        // NoImages never resolves a path, so the picture falls back to the
        // whole tag — the honest form of what could not be shown.
        let source = "<img src=\"a.png\">\n";
        let lines = lines_at(source, source.len());
        assert_eq!(lines[0].text, "<img src=\"a.png\">");

        let source = "- <img src=\"a.png\" alt=\"A\" />\n";
        let lines = lines_for(source);
        assert_eq!(lines[0].text, "• <img src=\"a.png\" alt=\"A\" />");
    }

    #[test]
    fn remote_images_resolve_to_download_paths() {
        let path = resolve_image_url(None, "https://baidu.com/favicon.ico").expect("remote path");
        assert_eq!(
            path.to_str(),
            Some("rusk-remote:https://baidu.com/favicon.ico")
        );
        assert!(resolve_image_url(None, "data:image/png;base64,AAAA").is_none());
        assert!(resolve_image_url(None, "ftp://example.com/a.png").is_none());
    }

    struct RemoteSized;

    impl ImageSizing for RemoteSized {
        fn size(&self, _path: &Path) -> Option<(u32, u32)> {
            Some((64, 64))
        }
    }

    #[test]
    fn a_remote_html_img_tag_turns_into_a_picture_row() {
        let source = "<img src='https://baidu.com/favicon.ico' />\n\ntail\n";
        let mut doc = Document::default();
        doc.insert_text(source, EditKind::Insert);
        // The caret on another block, so the tag is not revealed as source.
        doc.set_selection(Selection::caret(source.len()));
        let theme = crate::theme::Theme::default();
        let rendered = build(&mut doc, &theme, &RemoteSized);

        let line = &rendered.lines[0];
        assert_eq!(line.kind, Kind::ImageTag);
        let preview = line.image.as_ref().expect("resolved picture");
        assert_eq!(
            preview.path.to_str(),
            Some("rusk-remote:https://baidu.com/favicon.ico")
        );
        assert!(
            line.text_offset > 0.0,
            "picture reserves rows above the tag"
        );
        assert!(
            rendered
                .visuals
                .iter()
                .any(|visual| visual.kind == VisualKind::Image),
            "the picture visual is what the shell paints"
        );
    }

    #[test]
    fn an_image_keeps_its_picture_until_the_caret_edits_its_markup() {
        let theme = crate::theme::Theme::default();

        // Typed and left alone, the caret sits at the tag's end: show the
        // picture rather than echo the markup.
        let source = "<img src='https://baidu.com/favicon.ico' />";
        let mut doc = Document::default();
        doc.insert_text(source, EditKind::Insert);
        doc.set_selection(Selection::caret(source.len()));
        let rendered = build(&mut doc, &theme, &RemoteSized);
        assert!(rendered.lines[0].image.is_some(), "picture at the edge");

        // A caret inside the tag means the markup is being edited.
        doc.set_selection(Selection::caret(source.find("https").unwrap()));
        let rendered = build(&mut doc, &theme, &RemoteSized);
        assert!(rendered.lines[0].image.is_none());
        assert_eq!(rendered.lines[0].text, source);

        // The Markdown form behaves the same way.
        let source = "![cover](https://baidu.com/favicon.ico)";
        let mut doc = Document::default();
        doc.insert_text(source, EditKind::Insert);
        doc.set_selection(Selection::caret(source.len()));
        let rendered = build(&mut doc, &theme, &RemoteSized);
        assert!(rendered.lines[0].image.is_some(), "picture at the edge");
        doc.set_selection(Selection::caret(source.find("https").unwrap()));
        let rendered = build(&mut doc, &theme, &RemoteSized);
        assert!(rendered.lines[0].image.is_none());
    }

    #[test]
    fn task_list_item_with_inline_html_keeps_its_content() {
        let lines = lines_for("- [ ] <img src=\"a.png\" />\n");
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts[0], "☐ <img src=\"a.png\" />");
    }

    #[test]
    fn fenced_code_in_a_list_reveals_its_fence_without_duplicating_the_marker() {
        let source = "- ```\n  code\n  ```\n";
        let caret = source.find("```").unwrap() + 3;
        let lines = lines_at(source, caret);
        assert_eq!(lines[0].text, " • ```");

        let source = "1. ```\n   code\n   ```\n";
        let caret = source.find("```").unwrap() + 3;
        let lines = lines_at(source, caret);
        assert_eq!(lines[0].text, " 1. ```");

        let source = "> - ```\n>   code\n>   ```\n";
        let caret = source.find("```").unwrap() + 3;
        let lines = lines_at(source, caret);
        assert_eq!(lines[0].text, "  • ```");
    }

    #[test]
    fn incremental_update_matches_a_full_build() {
        let text = "# Title\n\npara with **bold** and [link](https://a.b)\n\n- item one\n- item two\n\n> quote\n\n```\ncode\n```\n\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n[id]: https://example.com\n\ntail\n";
        let theme = crate::theme::Theme::default();
        let mut doc = Document::default();
        doc.insert_text(text, EditKind::Insert);
        let mut cache = Cache::default();
        let mut lines = Vec::new();
        let mut visuals = Vec::new();
        let mut cards = Vec::new();
        prime(&mut doc, &mut cache, &mut lines, &mut visuals, &mut cards);
        let total = doc.text().len();
        for step in 0..=total {
            let head = (step * 7) % (total + 1);
            doc.set_selection(Selection::caret(head));
            update(
                &mut cache,
                &mut doc,
                &theme,
                &NoImages,
                &mut lines,
                &mut visuals,
                &mut cards,
            );
            let full = build(&mut doc, &theme, &NoImages);
            assert_eq!(lines, full.lines, "lines differ at caret {head}");
            assert_eq!(visuals, full.visuals, "visuals differ at caret {head}");
            assert_eq!(
                cards, full.card_fences,
                "card fences differ at caret {head}"
            );
        }
    }

    #[test]
    fn incremental_update_follows_edits() {
        let theme = crate::theme::Theme::default();
        let mut doc = Document::default();
        doc.insert_text("alpha **bold** omega\n\n# head\n", EditKind::Insert);
        doc.set_selection(Selection::caret(7));
        let mut cache = Cache::default();
        let mut lines = Vec::new();
        let mut visuals = Vec::new();
        let mut cards = Vec::new();
        prime(&mut doc, &mut cache, &mut lines, &mut visuals, &mut cards);
        // Typing mutates the text: the update must follow the new revision.
        doc.insert_text("X", EditKind::Insert);
        assert!(update(
            &mut cache,
            &mut doc,
            &theme,
            &NoImages,
            &mut lines,
            &mut visuals,
            &mut cards
        ));
        let full = build(&mut doc, &theme, &NoImages);
        assert_eq!(lines, full.lines);
        assert_eq!(visuals, full.visuals);
        assert_eq!(cards, full.card_fences);
    }

    #[test]
    fn block_diff_matches_a_full_build_across_edits() {
        const RICH: &str = "# Title\n\nintro paragraph with **bold**, `code` and [a link](https://x.y).\n\n- one\n- two\n  - nested\n\n> quoted line\n>\n> second\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n---\n\n![pic](a.png)\n\ntail paragraph\n\n[id]: https://example.com\n";
        let theme = crate::theme::Theme::default();
        let mut doc = Document::default();
        doc.insert_text(RICH, EditKind::Insert);
        let mut cache = Cache::default();
        let mut lines = Vec::new();
        let mut visuals = Vec::new();
        let mut cards = Vec::new();
        prime(&mut doc, &mut cache, &mut lines, &mut visuals, &mut cards);

        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize
        };

        let snippets = [
            "a", " ", "\n", "\n\n", "*", "#", "-", ">", "`", "|", "[", "]", "(", ")", "x",
        ];
        for step in 0..500 {
            let length = doc.text().len();
            match next() % 4 {
                0 | 1 => {
                    let at = next() % (length + 1);
                    doc.set_selection(Selection::caret(at));
                    let snippet = snippets[next() % snippets.len()];
                    doc.insert_text(snippet, EditKind::Insert);
                }
                2 => {
                    if length > 2 {
                        let start = next() % (length - 1);
                        let take = 1 + next() % (length - start).min(6);
                        doc.replace_range(start..start + take, "", EditKind::Delete);
                    }
                }
                _ => {
                    let at = next() % (doc.text().len() + 1);
                    doc.set_selection(Selection::caret(at));
                }
            }
            update(
                &mut cache,
                &mut doc,
                &theme,
                &NoImages,
                &mut lines,
                &mut visuals,
                &mut cards,
            );
            let full = build(&mut doc, &theme, &NoImages);
            assert_eq!(lines, full.lines, "lines differ at step {step}");
            assert_eq!(visuals, full.visuals, "visuals differ at step {step}");
            assert_eq!(cards, full.card_fences, "card fences differ at step {step}");
        }
    }

    #[test]
    fn structured_blocks_contribute_visuals() {
        let source = "# Head\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n> quote\n>\n> more\n";
        let rendered = rendered_at(source, source.len());
        let kinds: Vec<VisualKind> = rendered.visuals.iter().map(|v| v.kind).collect();
        assert!(kinds.contains(&VisualKind::Heading(1)));
        assert!(kinds.contains(&VisualKind::Code));
        assert!(kinds.contains(&VisualKind::Table));
        assert!(kinds.contains(&VisualKind::TableRule));
        let quote = rendered
            .visuals
            .iter()
            .find(|v| matches!(v.kind, VisualKind::Quote(1)))
            .expect("quote band");
        // The blank `>` line joins the band above and below it.
        assert!(quote.to > quote.from);
        assert!(!rendered.card_fences.is_empty());
    }

    #[test]
    fn a_revealed_source_node_drops_its_visual() {
        let source = "---\n\nbody\n";
        let idle = rendered_at(source, source.len());
        assert!(idle.visuals.iter().any(|v| v.kind == VisualKind::Rule));
        // With the caret on the rule the node echoes its source, so no card.
        let active = rendered_at(source, 0);
        assert!(!active.visuals.iter().any(|v| v.kind == VisualKind::Rule));
    }

    #[test]
    fn source_mode_has_no_block_visuals() {
        let mut doc = Document::default();
        doc.insert_text("# Head\n\n```\ncode\n```\n", EditKind::Insert);
        doc.set_mode(ViewMode::Source);
        let theme = crate::theme::Theme::default();
        let rendered = build(&mut doc, &theme, &NoImages);
        assert!(rendered.visuals.is_empty());
    }

    #[test]
    fn setext_heading_keeps_its_face_and_hides_the_marks_while_idle() {
        let source = "Title\n=====\n\nbody\n";
        let lines = lines_at(source, source.len());
        // The heading text renders as a heading whether or not it is edited.
        assert_eq!(lines[0].text, "Title");
        assert_eq!(lines[0].kind, Kind::Heading(1));
        assert!(lines[0].underline.is_none());
        // Idle, the underline row is blank and collapses to a narrow strip:
        // the renderer draws a thin rule under the heading instead.
        assert_eq!(lines[1].text, "");
        assert_eq!(lines[1].kind, Kind::Body);
        assert_eq!(lines[1].underline, Some(1));
        assert!(lines[1].text_h < lines[0].text_h);
        assert!(lines[1].runs.is_empty());

        // Editing the heading does not collapse it back to source: the marks
        // appear as their own compact row so the underline stays editable.
        let active = lines_at(source, 2);
        assert_eq!(active[0].text, "Title");
        assert_eq!(active[0].kind, Kind::Heading(1));
        assert_eq!(active[1].text, "=====");
        assert_eq!(active[1].underline, Some(1));
        assert!(active[1].size < active[0].size);
        assert!(active[1].runs.iter().all(|run| run.style.syntax));
        // Those marks map onto the underline source bytes.
        assert_eq!(active[1].segs[0].source, 6..11);
        assert_eq!(active[1].display_to_source(2), 8);
    }

    #[test]
    fn tasks_get_a_clickable_checkbox_run() {
        let lines = lines_for("- [x] done");
        assert_eq!(lines[0].text, "☑ done");
        assert_eq!(lines[0].task, Some(true));
        let range = lines[0].task_range.clone().expect("task range");
        assert_eq!(&lines[0].text[range], "☑ ");
    }

    #[test]
    fn a_rule_renders_as_an_empty_line() {
        let source = "---\n\nbody\n";
        let lines = lines_at(source, source.len());
        assert_eq!(lines[0].text, "");
        assert_eq!(lines[0].kind, Kind::Rule);
        assert_eq!(lines[2].text, "body");
    }

    #[test]
    fn hidden_markers_are_omitted_in_projection() {
        let lines = lines_for("a **b** `c`");
        let line = &lines[0];
        assert_eq!(line.text, "a b c");
        let bold = line
            .runs
            .iter()
            .find(|run| run.style.bold)
            .expect("bold run");
        assert_eq!(&line.text[bold.start..bold.end], "b");
        let code = line
            .runs
            .iter()
            .find(|run| run.style.code)
            .expect("code run");
        assert_eq!(&line.text[code.start..code.end], "c");
        assert!(!line.text.contains('*'));
    }

    #[test]
    fn highlight_spans_render_with_their_marks_hidden_until_edited() {
        let source = "a ==b== c";
        let idle = lines_at(source, 0);
        assert_eq!(idle[0].text, "a b c");
        let run = idle[0]
            .runs
            .iter()
            .find(|run| run.style.highlight)
            .expect("highlight run");
        assert_eq!(&idle[0].text[run.start..run.end], "b");

        let editing = lines_at(source, 5);
        assert_eq!(editing[0].text, "a ==b== c");
        assert!(editing[0].runs.iter().any(|run| run.style.highlight));
        assert!(editing[0].runs.iter().any(|run| run.style.syntax));
    }

    #[test]
    fn a_caret_at_a_rendered_edge_echoes_with_the_caret_beside_the_text() {
        // The head and tail edges of a rendered span are still *outside* the
        // construct in source terms. Echoing them means landing just inside the
        // markers, so after the reveal the caret sits on the content's own
        // edge — `|code` / `code|` — instead of jumping past the syntax.
        let source = "`code`";
        let idle = lines_at(source, 0);
        assert_eq!(idle[0].text, "code");

        // The tail edge: after the last glyph, before the closing backtick.
        assert_eq!(idle[0].display_to_source(idle[0].text.len()), 5);
        let tail = lines_at(source, 5);
        assert_eq!(tail[0].text, "`code`");
        assert_eq!(tail[0].source_to_display(5), 5, "`code|`");

        // The head edge: before the first glyph, after the opening backtick.
        assert_eq!(idle[0].display_to_source(0), 1);
        let head = lines_at(source, 1);
        assert_eq!(head[0].text, "`code`");
        assert_eq!(head[0].source_to_display(1), 1, "`|code`");
    }

    #[test]
    fn trailing_bold_and_strikethrough_echo_at_the_line_end() {
        // Every inline construct ends the same way: the display edge maps to
        // its inner tail, so the closing marker can be revealed and edited.
        let bold = lines_at("a **b**", 0);
        assert_eq!(bold[0].text, "a b");
        assert_eq!(bold[0].display_to_source(3), 5);
        assert_eq!(lines_at("a **b**", 5)[0].text, "a **b**");

        let strike = lines_at("a ~~b~~", 0);
        assert_eq!(strike[0].text, "a b");
        assert_eq!(strike[0].display_to_source(3), 5);
        assert_eq!(lines_at("a ~~b~~", 5)[0].text, "a ~~b~~");
    }

    #[test]
    fn a_mid_line_head_edge_still_echoes_in_place() {
        // Inside a line the text after the construct anchors the outside
        // position; the head edge is unambiguous either way.
        let source = "a `code` b";
        let idle = lines_at(source, 0);
        assert_eq!(idle[0].text, "a code b");
        assert_eq!(idle[0].display_to_source(2), 3);
        let echo = lines_at(source, 3);
        assert_eq!(echo[0].text, source);
    }

    #[test]
    fn a_mid_line_tail_edge_echoes_before_the_hidden_closing_marker() {
        // With visible text after the construct the boundary display position
        // belongs to the next run, whose source starts *past* the hidden
        // closing marker. Mapping it there would skip the construct; the edge
        // must stay on the content's inner tail so the tail echoes too.
        let source = "a `code` b";
        let idle = lines_at(source, 0);
        assert_eq!(idle[0].text, "a code b");
        assert_eq!(idle[0].display_to_source(6), 7, "`code|`");
        let echo = lines_at(source, 7);
        assert_eq!(echo[0].text, source);
        assert_eq!(echo[0].source_to_display(7), 7, "a `code|` b");
        // One byte into the following run is plainly outside the construct.
        assert_eq!(idle[0].display_to_source(7), 9);

        // The same edge for bold and a link: the closing marker's own run is
        // hidden, so the content end maps inside the construct.
        let bold = lines_at("a **b** c", 0);
        assert_eq!(bold[0].display_to_source(3), 5);
        assert_eq!(lines_at("a **b** c", 5)[0].text, "a **b** c");

        let link = lines_at("a [Rusk](https://r) b", 0);
        assert_eq!(link[0].display_to_source(6), 7);
        assert_eq!(
            lines_at("a [Rusk](https://r) b", 7)[0].text,
            "a [Rusk](https://r) b"
        );
    }

    #[test]
    fn caret_inside_a_construct_reveals_its_markers() {
        let mut doc = Document::default();
        doc.insert_text("a **b** c", EditKind::Insert);
        doc.set_selection(Selection::caret(5));
        let theme = crate::theme::Theme::default();
        let lines = build(&mut doc, &theme, &NoImages).lines;
        assert_eq!(lines[0].text, "a **b** c");
        doc.set_selection(Selection::caret(0));
        let lines = build(&mut doc, &theme, &NoImages).lines;
        assert_eq!(lines[0].text, "a b c");
    }

    #[test]
    fn heading_hides_its_hashes() {
        let lines = lines_for("# Title");
        assert_eq!(lines[0].text, "Title");
        assert_eq!(lines[0].kind, Kind::Heading(1));
    }

    #[test]
    fn list_marker_becomes_a_rendered_bullet() {
        let lines = lines_for("- item");
        assert_eq!(lines[0].text, "• item");
        assert!(lines[0].segs[0].prefix);
    }

    #[test]
    fn source_and_display_map_back_and_forth() {
        let lines = lines_for("a **b** c");
        let line = &lines[0];
        assert_eq!(line.source_to_display(0), 0);
        assert_eq!(line.display_to_source(2), 4);
        assert_eq!(line.source_to_display(4), 2);
        let display = line.source_range_to_display(&(3..8));
        assert_eq!(display, 2..4);
    }

    #[test]
    fn fenced_code_hides_fences_but_keeps_content() {
        let lines = lines_for("```rust\nfn main() {}\n```");
        assert_eq!(lines[0].text, "");
        assert_eq!(lines[0].fence_lang.as_deref(), Some("rust"));
        assert_eq!(lines[1].text, " fn main() {}");
        let keyword = lines[1]
            .runs
            .iter()
            .find(|run| run.code == Some(CodeTone::Keyword))
            .expect("keyword run");
        assert_eq!(&lines[1].text[keyword.start..keyword.end], "fn");
        assert_eq!(lines[2].text, "");
    }

    #[test]
    fn a_fence_badge_yields_to_the_edited_language() {
        let source = "```rust\nfn main() {}\n```";
        let idle = lines_at(source, source.find("fn").expect("code"));
        assert_eq!(idle[0].fence_lang.as_deref(), Some("rust"));
        assert!(!idle[0].fence_headerless);
        // A caret inside the language bytes turns the opener into raw text: the
        // badge would double the language, so it has to yield.
        let editing = lines_at(source, 4);
        assert!(editing[0].fence_lang.is_none());
        assert!(editing[0].fence_range.is_none());
    }

    #[test]
    fn an_unlabelled_code_card_is_headerless() {
        let source = "```\ncode\n```";
        let lines = lines_at(source, 0);
        assert!(lines[0].fence_headerless);
        assert!(lines[0].fence_lang.is_none());
        // Once the caret edits the bare fence, the opener row shows its glyphs.
        let editing = lines_at(source, 3);
        assert!(!editing[0].fence_headerless);
    }

    #[test]
    fn a_blank_opener_row_maps_a_click_after_the_fence() {
        // An idle opener row has no display pieces, so its only display cell is
        // the terminating newline. A click there must land at the end of the
        // source line — after the fence run — like the reference engine's projected
        // row. Landing before the backticks would make an empty-language block
        // impossible to label by clicking, and would turn the fence into
        // literal text if the user then typed.
        let source = "```\ncode\n```";
        let idle = lines_at(source, 4);
        assert!(idle[0].text.is_empty());
        assert_eq!(idle[0].display_to_source(0), idle[0].end);
        assert_eq!(idle[0].display_to_source(0), 3);
        let clicked = lines_at(source, idle[0].display_to_source(0));
        assert_eq!(clicked[0].text, " ```");

        let tagged = lines_at("```rust\ncode\n```", 9);
        assert!(tagged[0].text.is_empty());
        assert_eq!(tagged[0].display_to_source(0), 7);
        // The tagged opener edits as its language alone, so its caret is valid
        // anywhere inside the name up to its end.
        let opened = lines_at("```rust\ncode\n```", tagged[0].display_to_source(0));
        assert_eq!(opened[0].text, " rust");
    }

    #[test]
    fn front_matter_is_tinted_like_yaml() {
        let source = "---\ntitle: x\n---\n";
        let rendered = rendered_at(source, source.len());
        let tinted = |tone: CodeTone| {
            rendered
                .lines
                .iter()
                .any(|line| line.runs.iter().any(|run| run.code == Some(tone)))
        };
        assert!(tinted(CodeTone::Comment), "delimiters stay comments");
        assert!(tinted(CodeTone::Keyword), "keys stay keywords");
    }

    #[test]
    fn source_mode_hides_fence_badges() {
        let mut doc = Document::default();
        doc.insert_text("```rust\nfn main() {}\n```\n", EditKind::Insert);
        doc.set_mode(ViewMode::Source);
        let theme = crate::theme::Theme::default();
        let rendered = build(&mut doc, &theme, &NoImages);
        assert!(rendered.lines.iter().all(|line| line.fence_lang.is_none()));
    }

    #[test]
    fn image_height_is_quantised_to_display_rows() {
        // A tall picture is capped at the reference editor's 24 reserved rows.
        let (width, height) = fit_image(720, 800, 24.0);
        assert!((height - 556.0).abs() < 0.01, "24 rows minus the padding");
        assert!(
            (width - 500.4).abs() < 0.01,
            "the aspect ratio is preserved"
        );
        // Aspect decides the row count, and the card padding never eats the
        // picture: the painted area is exactly the reported height.
        let (_, height) = fit_image(300, 100, 24.0);
        assert!((height - 220.0).abs() < 0.01, "10 rows minus the padding");
    }

    #[test]
    fn table_is_rendered_as_a_grid() {
        let source = "| a | b |\n| --- | --- |\n| 1 | 2 |";
        let rendered = rendered_at(source, source.len());
        let lines = &rendered.lines;
        // Two cells of inner padding sit on each side of every row, and the
        // delimiter row collapses to nothing so the header sits on the first
        // data row.
        assert_eq!(lines[0].text, "  a │ b  ");
        assert!(rendered.visuals.iter().any(|v| v.kind == VisualKind::Table));
        assert_eq!(lines[1].text, "");
        assert_eq!(lines[1].text_h, 0.0);
        assert_eq!(lines[2].text, "  1 │ 2  ");
        // The header face comes from the tone (paint and geometry treat a
        // non-wide TableHeader as bold); the style bits stay as parsed, which is
        // what keeps a bold span inside a wide header from drifting the grid.
        let header = lines[0]
            .runs
            .iter()
            .find(|run| &lines[0].text[run.start..run.end] == "a")
            .expect("header run");
        assert!(matches!(header.tone, Tone::TableHeader { wide: false }));
        assert!(!header.style.bold);
        assert_eq!(&lines[0].text[header.start..header.end], "a");
    }

    fn rendered_wrapped(text: &str, caret: usize, cols: f32) -> (Rendered, Rows) {
        let mut doc = Document::default();
        doc.insert_text(text, EditKind::Insert);
        doc.set_selection(Selection::caret(caret));
        let theme = crate::theme::Theme::default();
        let rendered = build(&mut doc, &theme, &NoImages);
        let layout = rows(
            &rendered.lines,
            Wrap {
                cols,
                wide: 2.0,
                table_cols: 0.0,
            },
        );
        (rendered, layout)
    }

    #[test]
    fn projection_keeps_one_line_per_source_line() {
        let source = "one two three four five six seven eight nine ten";
        let (rendered, lay) = rendered_wrapped(source, source.len(), 10.0);
        assert_eq!(rendered.lines.len(), 1);
        assert!(lay.rows.len() > 1);
        for row in &lay.rows {
            let text = &rendered.lines[row.line].text[row.display.clone()];
            // A row may end with the blank the engine leaves at a break: it
            // paints nothing, so the budget bounds the ink, not the bytes.
            assert!(
                text_width(text.trim_end()) <= 10,
                "row {text:?} is wider than the budget"
            );
        }
        for pair in lay.rows.windows(2) {
            assert_eq!(pair[0].display.end, pair[1].display.start);
        }
    }

    #[test]
    fn every_row_maps_back_to_its_source_line() {
        let source = "alpha beta gamma delta epsilon";
        let (rendered, lay) = rendered_wrapped(source, source.len(), 9.0);
        let line = &rendered.lines[0];
        for row in &lay.rows {
            for byte in line.text[row.display.clone()]
                .char_indices()
                .map(|(byte, _)| byte)
            {
                let display = row.display.start + byte;
                let source_byte = line.display_to_source(display);
                assert_eq!(line.source_to_display(source_byte), display);
            }
        }
    }

    #[test]
    fn a_code_card_keeps_its_projected_line_span() {
        let source = "```rust\nfn main() { let value = 1; }\n```\n";
        let (rendered, lay) = rendered_wrapped(source, source.len(), 10.0);
        let code = rendered
            .visuals
            .iter()
            .find(|v| v.kind == VisualKind::Code)
            .expect("code card");
        assert_eq!(code.from, 0);
        assert_eq!(code.to, 2, "the card covers the closing fence row");
        let wrapped = lay
            .rows
            .iter()
            .filter(|row| rendered.lines[row.line].kind == Kind::Code)
            .count();
        assert!(wrapped > 3, "the code block should occupy several rows");
    }

    #[test]
    fn an_atomic_list_marker_is_never_split() {
        let source = "- alpha beta gamma delta";
        let (rendered, lay) = rendered_wrapped(source, source.len(), 4.0);
        let bullet_rows = lay
            .rows
            .iter()
            .filter(|row| rendered.lines[row.line].text[row.display.clone()].contains('•'))
            .count();
        assert_eq!(bullet_rows, 1, "the bullet must stay on one row");
        assert!(rendered.lines[0].text.starts_with('•'));
    }
}
