//! Block-level structure. A block is a *view* over a source range, plus the
//! inline runs inside it. Blocks never own or rewrite the text.

use std::ops::Range;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Parser, Tag, TagEnd};

use super::inline::{InlineCollector, handle_inline, next_delimiter};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    /// `==text==`: drawn over a highlight background.
    pub highlight: bool,
    pub code: bool,
    pub link: bool,
    pub image: bool,
    pub math: bool,
    pub footnote: bool,
    pub syntax: bool,
}

impl InlineStyle {
    #[must_use]
    pub fn is_plain(self) -> bool {
        self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Text,
    Code,
    Math,
    Image,
    Html,
    Footnote,
}

#[derive(Clone, Debug)]
pub struct InlineToken {
    /// The text as it should appear visually (may differ from source for
    /// entities or trimmed code spans).
    pub text: String,
    /// The exact source bytes this run represents.
    pub source: Range<usize>,
    pub style: InlineStyle,
    pub kind: TokenKind,
    pub url: Option<String>,
    /// True when `text` is not a byte-for-byte copy of `source` (entities,
    /// soft line breaks, trimmed code spans). Mapping then snaps to the run's
    /// boundaries instead of interpolating.
    pub atomic: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerKind {
    Strong,
    Emphasis,
    Strikethrough,
    Highlight,
    Code,
    Link,
    Image,
    Math,
}

#[derive(Clone, Debug)]
pub struct InlineMarker {
    /// The delimiter bytes that can be hidden.
    pub range: Range<usize>,
    /// The complete inline construct, used to decide when to reveal.
    pub outer: Range<usize>,
    pub kind: MarkerKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListKind {
    Bullet(char),
    Ordered(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListMarker {
    pub kind: ListKind,
    pub checked: Option<bool>,
    /// Marker + task box + following spaces.
    pub source: Range<usize>,
    /// Number of nested list levels (1 for a top-level list).
    pub depth: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefixKind {
    Heading,
    /// The underline row (`===` / `---`) of a setext heading. It lives on its
    /// own source line, so the renderer shows it as a compact row of muted
    /// marks under the heading instead of merging it into the text line.
    HeadingUnderline,
    ListMarker,
    Task,
    Fence,
    Quote,
}

#[derive(Clone, Debug)]
pub struct Prefix {
    pub range: Range<usize>,
    pub kind: PrefixKind,
}

#[derive(Clone, Debug)]
pub struct CodeBlockInfo {
    pub language: Option<String>,
    pub fenced: bool,
    pub info: String,
}

#[derive(Clone, Debug)]
pub struct ImageInfo {
    pub alt: String,
    pub url: String,
    pub source: Range<usize>,
    /// Written as a standalone HTML `<img>` tag rather than Markdown.
    pub html: bool,
}

#[derive(Clone, Debug)]
pub enum BlockKind {
    Paragraph,
    Heading(u8),
    CodeBlock(CodeBlockInfo),
    Rule,
    Table,
    Html,
    Image(ImageInfo),
    /// A YAML front-matter block at the start of the document.
    FrontMatter,
}

#[derive(Clone, Debug)]
pub struct TableCell {
    pub range: Range<usize>,
    pub text: String,
    /// Styled runs of `text`, mapped back to their source bytes. Tables hide
    /// their row syntax, so a cell's inline markup (`**a**`) would otherwise
    /// lose both its style and its caret mapping.
    pub spans: Vec<CellSpan>,
}

/// One styled run inside a table cell.
#[derive(Clone, Debug)]
pub struct CellSpan {
    pub source: Range<usize>,
    pub text: String,
    pub style: InlineStyle,
    pub atomic: bool,
}

#[derive(Clone, Debug)]
pub struct TableRowData {
    pub header: bool,
    pub cells: Vec<TableCell>,
}

#[derive(Clone, Debug)]
pub struct TableData {
    pub alignments: Vec<Alignment>,
    pub rows: Vec<TableRowData>,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub kind: BlockKind,
    /// The complete source range of this leaf block, including trailing
    /// newline and block syntax.
    pub range: Range<usize>,
    /// The editable content range. For block quotes this can contain `> `
    /// gaps on continuation lines; those bytes are simply not projected.
    pub content: Range<usize>,
    pub prefix: Vec<Prefix>,
    pub quote_depth: usize,
    pub list_depth: usize,
    pub list_marker: Option<ListMarker>,
    pub line: usize,
    pub tokens: Vec<InlineToken>,
    pub markers: Vec<InlineMarker>,
    pub table: Option<TableData>,
    pub image: Option<ImageInfo>,
}

impl Block {
    #[must_use]
    pub fn plain_text(&self) -> String {
        self.tokens.iter().map(|t| t.text.as_str()).collect()
    }

    #[must_use]
    pub fn is_empty_paragraph(&self) -> bool {
        matches!(self.kind, BlockKind::Paragraph) && self.tokens.is_empty()
    }

    #[must_use]
    pub fn heading_level(&self) -> Option<u8> {
        if let BlockKind::Heading(level) = self.kind {
            Some(level)
        } else {
            None
        }
    }

    #[must_use]
    pub fn is_code(&self) -> bool {
        matches!(self.kind, BlockKind::CodeBlock(_))
    }

    /// Byte offset just past this block's last source character, excluding
    /// trailing newlines but including a closing fence. A caret at this offset
    /// is still on the block's last line; one past its line newline is not.
    #[must_use]
    pub fn edit_end(&self) -> usize {
        self.prefix
            .iter()
            .filter(|p| p.kind == PrefixKind::Fence)
            .map(|p| p.range.end)
            .fold(self.content.end, usize::max)
    }
}

#[derive(Clone, Debug)]
pub struct OutlineItem {
    pub level: u8,
    pub text: String,
    pub byte: usize,
    pub line: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ParsedDocument {
    pub blocks: Vec<Block>,
    pub outline: Vec<OutlineItem>,
}

impl ParsedDocument {
    /// The block whose range contains `byte`, or the nearest block before it.
    #[must_use]
    pub fn block_at(&self, byte: usize) -> Option<usize> {
        if self.blocks.is_empty() {
            return None;
        }
        let mut result = 0;
        for (i, block) in self.blocks.iter().enumerate() {
            if block.range.start <= byte {
                result = i;
            } else {
                break;
            }
        }
        Some(result)
    }
}

struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    fn new(source: &str) -> Self {
        let mut starts = vec![0];
        for (i, b) in source.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i + 1);
            }
        }
        Self { starts }
    }

    fn line_of(&self, byte: usize) -> usize {
        self.starts
            .partition_point(|&start| start <= byte)
            .saturating_sub(1)
    }
}

#[derive(Clone, Debug)]
struct ItemContext {
    content_start: usize,
    line_range: Range<usize>,
    marker: ListMarker,
    marker_emitted: bool,
}

struct ListContext {
    ordered: bool,
}

struct CellBuilder {
    range: Range<usize>,
    text: String,
    spans: Vec<CellSpan>,
    style: InlineStyle,
    style_stack: Vec<InlineStyle>,
}

impl CellBuilder {
    fn push_style(&mut self, set: impl FnOnce(&mut InlineStyle)) {
        self.style_stack.push(self.style);
        set(&mut self.style);
    }

    fn pop_style(&mut self) {
        if let Some(previous) = self.style_stack.pop() {
            self.style = previous;
        }
    }

    fn span(&mut self, text: &str, source: Range<usize>, style: InlineStyle, atomic: bool) {
        self.text.push_str(text);
        self.spans.push(CellSpan {
            source,
            text: text.to_owned(),
            style,
            atomic,
        });
    }
}

/// Trim the whitespace the parser leaves at a cell's edges, keeping the styled
/// spans and their source ranges aligned with the trimmed text.
fn trim_cell_spans(spans: &mut Vec<CellSpan>) {
    while spans
        .first()
        .is_some_and(|span| span.text.trim_start().is_empty())
    {
        spans.remove(0);
    }
    if let Some(first) = spans.first_mut() {
        let trimmed = first.text.trim_start();
        let cut = first.text.len() - trimmed.len();
        if cut > 0 {
            if first.source.len() == first.text.len() {
                first.source.start += cut;
            }
            first.text = trimmed.to_owned();
            first.atomic = true;
        }
    }
    while spans
        .last()
        .is_some_and(|span| span.text.trim_end().is_empty())
    {
        spans.pop();
    }
    if let Some(last) = spans.last_mut() {
        let trimmed = last.text.trim_end();
        let cut = last.text.len() - trimmed.len();
        if cut > 0 {
            if last.source.len() == last.text.len() {
                last.source.end -= cut;
            }
            last.text = trimmed.to_owned();
            last.atomic = true;
        }
    }
}

/// Pair `==` delimiters inside a table cell. Cells only render their text, so
/// the delimiters are dropped instead of kept as revealable markers.
fn highlight_cell(spans: &mut Vec<CellSpan>, source: &str, range: &Range<usize>) {
    if range.is_empty()
        || !source
            .get(range.clone())
            .is_some_and(|text| text.contains("=="))
    {
        return;
    }
    let splittable = |span: &CellSpan| {
        !span.atomic
            && !span.style.code
            && !span.style.math
            && !span.style.footnote
            && !span.style.image
    };
    let mut blocked: Vec<Range<usize>> = spans
        .iter()
        .filter(|span| !splittable(span))
        .map(|span| span.source.clone())
        .collect();
    blocked.sort_by_key(|blocked| blocked.start);

    let mut pairs: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    let mut from = range.start;
    while let Some(open) = next_delimiter(source, from, range.end, &blocked) {
        let Some(close) = next_delimiter(source, open.end, range.end, &blocked) else {
            break;
        };
        let has_text = spans.iter().any(|span| {
            splittable(span) && span.source.start < close.start && open.end < span.source.end
        });
        if has_text {
            pairs.push((open.clone(), close.clone()));
        }
        from = close.end;
    }
    if pairs.is_empty() {
        return;
    }

    let mut delimiters: Vec<Range<usize>> = pairs
        .iter()
        .flat_map(|(open, close)| [open.clone(), close.clone()])
        .collect();
    delimiters.sort_by_key(|delimiter| delimiter.start);
    let mut boundaries: Vec<usize> = delimiters
        .iter()
        .flat_map(|delimiter| [delimiter.start, delimiter.end])
        .collect();
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut split = Vec::with_capacity(spans.len());
    for span in std::mem::take(spans) {
        if !splittable(&span) {
            split.push(span);
            continue;
        }
        let mut piece_start = span.source.start;
        let mut offset = 0;
        let mut pieces = Vec::new();
        for boundary in boundaries
            .iter()
            .copied()
            .filter(|boundary| span.source.start < *boundary && *boundary < span.source.end)
        {
            let relative = boundary - span.source.start;
            if !span.text.is_char_boundary(relative) {
                continue;
            }
            let mut piece = span.clone();
            piece.source = piece_start..boundary;
            piece.text = span.text[offset..relative].to_owned();
            pieces.push(piece);
            piece_start = boundary;
            offset = relative;
        }
        let mut tail = span;
        tail.source = piece_start..tail.source.end;
        tail.text = tail.text[offset..].to_owned();
        pieces.push(tail);
        split.extend(
            pieces
                .into_iter()
                .filter(|piece| !delimiters.contains(&piece.source)),
        );
    }

    for (open, close) in &pairs {
        for span in &mut split {
            if splittable(span) && open.end <= span.source.start && span.source.end <= close.start {
                span.style.highlight = true;
            }
        }
    }
    *spans = split;
}

struct Builder {
    kind: BlockKind,
    range: Range<usize>,
    content_start: usize,
    content_end: usize,
    prefix: Vec<Prefix>,
    quote_depth: usize,
    list_depth: usize,
    list_marker: Option<ListMarker>,
    #[allow(dead_code)]
    item_index: Option<usize>,
    inline: InlineCollector,
    code: String,
    table: Option<TableData>,
    current_row: Option<TableRowData>,
    current_cell: Option<CellBuilder>,
    in_head: bool,
}

impl Builder {
    #[allow(clippy::too_many_arguments)]
    fn new(
        kind: BlockKind,
        range: Range<usize>,
        content_start: usize,
        content_end: usize,
        quote_depth: usize,
        list_depth: usize,
        list_marker: Option<ListMarker>,
        item_index: Option<usize>,
    ) -> Self {
        Self {
            kind,
            range,
            content_start,
            content_end,
            prefix: Vec::new(),
            quote_depth,
            list_depth,
            list_marker,
            item_index,
            inline: InlineCollector::default(),
            code: String::new(),
            table: None,
            current_row: None,
            current_cell: None,
            in_head: false,
        }
    }

    fn expand_to(&mut self, range: &Range<usize>) {
        self.range.start = self.range.start.min(range.start);
        self.range.end = self.range.end.max(range.end);
        self.content_start = self.content_start.min(range.start);
        self.content_end = self.content_end.max(range.end);
    }
}

/// Parse the source into blocks. This is intentionally a full reparse: a
/// typical note parses in well under a millisecond, and a single code path is
/// much easier to keep correct than an incremental parser.
///
/// The result is the *reading* of the document, not raw CommonMark: block
/// markers that are still missing their declaration key are literal text, and a
/// fence without a closer never becomes code. See [`super::literal`] for the
/// rules and the reasoning.
#[must_use]
pub fn parse(source: &str) -> ParsedDocument {
    let blocks = parse_literal(source, &[]);
    document_of(with_front_matter(source, blocks))
}

/// Split a leading YAML front-matter block out of the document.
///
/// Pulldown has no notion of front matter: it reads the opening `---` as a
/// thematic break and the closing one as a setext underline, which would turn
/// the YAML into a stray heading. The lines are therefore carved out of the
/// parse result and become a single [`BlockKind::FrontMatter`] block, which
/// renders as a code card and stays editable like any other line.
fn with_front_matter(source: &str, mut blocks: Vec<Block>) -> Vec<Block> {
    let Some(range) = front_matter_range(source) else {
        return blocks;
    };
    blocks.retain(|block| block.range.end <= range.start || block.range.start >= range.end);
    blocks.insert(0, front_matter_block(range));
    blocks
}

/// The byte range of the front-matter block, including its closing delimiter
/// line and newline.
fn front_matter_range(source: &str) -> Option<Range<usize>> {
    let first_end = source.find('\n').map_or(source.len(), |offset| offset + 1);
    if source[..first_end].trim_end_matches(['\n', '\r']).trim() != "---" {
        return None;
    }

    let mut offset = first_end;
    while offset < source.len() {
        let end = source[offset..]
            .find('\n')
            .map_or(source.len(), |index| offset + index + 1);
        let text = source[offset..end].trim_end_matches(['\n', '\r']).trim();
        if text == "---" || text == "..." {
            return Some(0..end);
        }
        offset = end;
    }
    None
}

fn front_matter_block(range: Range<usize>) -> Block {
    Block {
        kind: BlockKind::FrontMatter,
        range: range.clone(),
        content: range,
        prefix: Vec::new(),
        quote_depth: 0,
        list_depth: 0,
        list_marker: None,
        line: 0,
        tokens: Vec::new(),
        markers: Vec::new(),
        table: None,
        image: None,
    }
}

/// Parse with one line read as literal text, as if it were not structure at all.
///
/// This is what keeps a block marker that is still being typed from reshaping
/// its neighbours: a ` ``` ` line being typed must not close the block above or
/// steal the closer of the block below, so while the caret sits on it the line
/// is masked out of the structure. The mask keeps every byte offset valid, and
/// the displayed text is read back from the real source, so the line looks like
/// plain text in exactly the place it has.
///
/// `line_start` must be a line start; anything else is ignored.
#[must_use]
pub fn parse_provisional(source: &str, line_start: usize) -> ParsedDocument {
    let Some(range) = provisional_line_range(source, line_start) else {
        return parse(source);
    };
    let blocks = parse_literal(source, &[range]);
    document_of(with_front_matter(source, blocks))
}

fn document_of(blocks: Vec<Block>) -> ParsedDocument {
    let outline = outline_of(&blocks);
    ParsedDocument { blocks, outline }
}

/// The byte range of the line that starts at `line_start`, without its newline.
fn provisional_line_range(source: &str, line_start: usize) -> Option<Range<usize>> {
    if line_start > source.len() || !source.is_char_boundary(line_start) {
        return None;
    }
    if line_start > 0 && !source[..line_start].ends_with('\n') {
        return None;
    }
    let line_end = source[line_start..]
        .find('\n')
        .map_or(source.len(), |offset| line_start + offset);
    let content_end = line_start + source[line_start..line_end].trim_end_matches('\r').len();
    (content_end > line_start).then_some(line_start..content_end)
}

/// Parse until every fenced block that pulldown reports as unclosed has been
/// turned into literal text.
///
/// Pulldown reads an unclosed fence as a code block that runs to the end of the
/// document. Rusk cannot use that reading: the lines below an opener that is
/// still being typed would stop being paragraphs. Masking the opener run (same
/// length, so every offset stays valid) and parsing again makes the rest of the
/// document readable exactly as it was written. Each pass masks one run for
/// good, so the loop is bounded by the number of fence runs in the document.
///
/// `extra` holds ranges that must be masked before the first pass (the
/// provisional line). A document whose fences all close and that has nothing to
/// mask is parsed exactly once and never copied.
fn parse_literal(source: &str, extra: &[Range<usize>]) -> Vec<Block> {
    if extra.is_empty() {
        let blocks = parse_committed(source);
        let Some(run) = first_unclosed_fence(&blocks, source) else {
            return finish_blocks(blocks, source, &[]);
        };
        let mut masked = source.as_bytes().to_vec();
        mask_range(&mut masked, &run);
        return chase_fences(masked, vec![run], source);
    }

    let mut masked = source.as_bytes().to_vec();
    for run in extra {
        mask_range(&mut masked, run);
    }
    chase_fences(masked, extra.to_vec(), source)
}

/// Mask and re-parse until no unclosed fence is left, then apply the reading
/// rules to the last parse.
fn chase_fences(mut masked: Vec<u8>, mut runs: Vec<Range<usize>>, source: &str) -> Vec<Block> {
    loop {
        let text = std::str::from_utf8(&masked).expect("masking preserves UTF-8");
        let blocks = parse_committed(text);
        match first_unclosed_fence(&blocks, text) {
            Some(run) => {
                mask_range(&mut masked, &run);
                runs.push(run);
            }
            None => return finish_blocks(blocks, source, &runs),
        }
    }
}

/// Replace a run's bytes with `x`, keeping newlines and the byte length.
///
/// `x` is chosen over a space on purpose: a blank line would disappear from the
/// parse and take its text with it, while a letter run survives as a paragraph
/// whose displayed text is restored from the real source afterwards.
fn mask_range(bytes: &mut [u8], range: &Range<usize>) {
    for byte in &mut bytes[range.clone()] {
        if !matches!(*byte, b'\n' | b'\r') {
            *byte = b'x';
        }
    }
}

fn first_unclosed_fence(blocks: &[Block], source: &str) -> Option<Range<usize>> {
    blocks
        .iter()
        .find_map(|block| super::literal::unclosed_fence_run(block, source))
}

/// Apply the reading rules that cannot be expressed while pulldown is running:
/// restore text that was hidden behind a mask, and demote markers that never got
/// their declaration key.
fn finish_blocks(mut blocks: Vec<Block>, source: &str, runs: &[Range<usize>]) -> Vec<Block> {
    super::literal::repair_literal_tokens(&mut blocks, source, runs);
    super::literal::demote_uncommitted(&mut blocks, source);
    blocks.sort_by_key(|block| (block.range.start, block.range.end));
    blocks
}

fn outline_of(blocks: &[Block]) -> Vec<OutlineItem> {
    blocks
        .iter()
        .filter_map(|block| {
            let level = block.heading_level()?;
            let text = block.plain_text();
            Some(OutlineItem {
                level,
                text,
                byte: block.content.start,
                line: block.line,
            })
        })
        .collect()
}

fn parse_committed(source: &str) -> Vec<Block> {
    let line_index = LineIndex::new(source);
    let mut blocks: Vec<Block> = Vec::new();
    let mut current: Option<Builder> = None;
    let mut quote_depth = 0usize;
    let mut lists: Vec<ListContext> = Vec::new();
    let mut items: Vec<ItemContext> = Vec::new();
    let mut item_blocks_start = 0usize;

    for (event, range) in Parser::new_ext(source, super::options()).into_offset_iter() {
        match &event {
            Event::Start(Tag::BlockQuote(_)) => {
                if let Some(builder) = current.take() {
                    finish_builder(builder, source, &line_index, &mut blocks);
                }
                quote_depth += 1;
                continue;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                quote_depth = quote_depth.saturating_sub(1);
                continue;
            }
            Event::Start(Tag::List(number)) => {
                if let Some(builder) = current.take() {
                    finish_builder(builder, source, &line_index, &mut blocks);
                }
                lists.push(ListContext {
                    ordered: number.is_some(),
                });
                continue;
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                continue;
            }
            Event::Start(Tag::Item) => {
                if let Some(builder) = current.take() {
                    finish_builder(builder, source, &line_index, &mut blocks);
                }
                let marker =
                    parse_item_marker(source, range.start, lists.last().is_some_and(|l| l.ordered));
                let line_end = source[range.start..]
                    .find('\n')
                    .map_or(source.len(), |offset| range.start + offset);
                let item = ItemContext {
                    content_start: marker.1,
                    line_range: range.start..line_end,
                    marker: marker.0,
                    marker_emitted: false,
                };
                items.push(item);
                item_blocks_start = blocks.len();
                continue;
            }
            Event::End(TagEnd::Item) => {
                if let Some(builder) = current.take() {
                    finish_builder(builder, source, &line_index, &mut blocks);
                }
                if blocks.len() == item_blocks_start
                    && let Some(item) = items.last()
                {
                    let mut marker = item.marker.clone();
                    if item.marker_emitted {
                        // Only an empty item can reach this branch without a
                        // marker having been consumed.
                    } else {
                        marker.checked = item.marker.checked;
                    }
                    let block = Block {
                        kind: BlockKind::Paragraph,
                        range: item.line_range.clone(),
                        content: item.content_start..item.content_start,
                        prefix: vec![Prefix {
                            range: item.marker.source.clone(),
                            kind: if item.marker.checked.is_some() {
                                PrefixKind::Task
                            } else {
                                PrefixKind::ListMarker
                            },
                        }],
                        quote_depth,
                        list_depth: lists.len(),
                        list_marker: Some(marker),
                        line: line_index.line_of(item.content_start),
                        tokens: Vec::new(),
                        markers: Vec::new(),
                        table: None,
                        image: None,
                    };
                    blocks.push(block);
                }
                items.pop();
                continue;
            }
            Event::Start(Tag::Paragraph) => {
                begin_paragraph(&mut current, source, range, quote_depth, &lists, &mut items);
                continue;
            }
            Event::End(TagEnd::Paragraph) => {
                if let Some(builder) = current.take()
                    && matches!(builder.kind, BlockKind::Paragraph)
                {
                    finish_builder(builder, source, &line_index, &mut blocks);
                }
                continue;
            }
            Event::Start(Tag::Heading { level, .. }) => {
                let level = heading_level(*level);
                let (content_start, content_end, prefixes) = heading_content(source, &range);
                let mut builder = Builder::new(
                    BlockKind::Heading(level),
                    range.clone(),
                    content_start,
                    content_end,
                    quote_depth,
                    lists.len(),
                    take_list_marker(&mut items),
                    items.len().checked_sub(1),
                );
                builder.prefix = prefixes;
                current = Some(builder);
                continue;
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(builder) = current.take() {
                    finish_builder(builder, source, &line_index, &mut blocks);
                }
                continue;
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let (language, info, fenced) = code_info(kind);
                let (content_start, content_end, prefixes) =
                    fenced_content(source, &range, fenced, quote_depth);
                let mut builder = Builder::new(
                    BlockKind::CodeBlock(CodeBlockInfo {
                        language,
                        fenced,
                        info,
                    }),
                    range.clone(),
                    content_start,
                    content_end,
                    quote_depth,
                    lists.len(),
                    take_list_marker(&mut items),
                    items.len().checked_sub(1),
                );
                builder.prefix = prefixes;
                current = Some(builder);
                continue;
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some(builder) = current.take() {
                    finish_builder(builder, source, &line_index, &mut blocks);
                }
                continue;
            }
            Event::Start(Tag::HtmlBlock) => {
                let (content_start, content_end) = trim_block_newline(source, &range);
                current = Some(Builder::new(
                    BlockKind::Html,
                    range.clone(),
                    content_start,
                    content_end,
                    quote_depth,
                    lists.len(),
                    take_list_marker(&mut items),
                    items.len().checked_sub(1),
                ));
                continue;
            }
            Event::End(TagEnd::HtmlBlock) => {
                if let Some(builder) = current.take() {
                    finish_builder(builder, source, &line_index, &mut blocks);
                }
                continue;
            }
            Event::Start(Tag::Table(alignments)) => {
                let (content_start, content_end) = trim_block_newline(source, &range);
                let mut builder = Builder::new(
                    BlockKind::Table,
                    range.clone(),
                    content_start,
                    content_end,
                    quote_depth,
                    lists.len(),
                    take_list_marker(&mut items),
                    items.len().checked_sub(1),
                );
                builder.table = Some(TableData {
                    alignments: alignments.clone(),
                    rows: Vec::new(),
                });
                current = Some(builder);
                continue;
            }
            Event::End(TagEnd::Table) => {
                if let Some(mut builder) = current.take() {
                    if let Some(row) = builder.current_row.take()
                        && let Some(table) = &mut builder.table
                    {
                        table.rows.push(row);
                    }
                    finish_builder(builder, source, &line_index, &mut blocks);
                }
                continue;
            }
            Event::Start(Tag::TableHead) => {
                if let Some(builder) = current.as_mut() {
                    builder.in_head = true;
                    builder.current_row = Some(TableRowData {
                        header: true,
                        cells: Vec::new(),
                    });
                }
                continue;
            }
            Event::End(TagEnd::TableHead) => {
                if let Some(builder) = current.as_mut() {
                    builder.in_head = false;
                    if let Some(row) = builder.current_row.take()
                        && let Some(table) = &mut builder.table
                    {
                        table.rows.push(row);
                    }
                }
                continue;
            }
            Event::Start(Tag::TableRow) => {
                if let Some(builder) = current.as_mut() {
                    if let Some(row) = builder.current_row.take()
                        && let Some(table) = &mut builder.table
                    {
                        table.rows.push(row);
                    }
                    builder.current_row = Some(TableRowData {
                        header: builder.in_head,
                        cells: Vec::new(),
                    });
                }
                continue;
            }
            Event::End(TagEnd::TableRow) => {
                if let Some(builder) = current.as_mut()
                    && let Some(row) = builder.current_row.take()
                    && let Some(table) = &mut builder.table
                {
                    table.rows.push(row);
                }
                continue;
            }
            Event::Start(Tag::TableCell) => {
                if let Some(builder) = current.as_mut() {
                    builder.current_cell = Some(CellBuilder {
                        range: range.clone(),
                        text: String::new(),
                        spans: Vec::new(),
                        style: InlineStyle::default(),
                        style_stack: Vec::new(),
                    });
                }
                continue;
            }
            Event::End(TagEnd::TableCell) => {
                if let Some(builder) = current.as_mut()
                    && let Some(cell) = builder.current_cell.take()
                    && let Some(row) = builder.current_row.as_mut()
                {
                    let trimmed = trim_range(source, &cell.range);
                    let mut spans = cell.spans;
                    trim_cell_spans(&mut spans);
                    highlight_cell(&mut spans, source, &trimmed);
                    let text = spans.iter().map(|span| span.text.as_str()).collect();
                    row.cells.push(TableCell {
                        range: trimmed,
                        text,
                        spans,
                    });
                }
                continue;
            }
            Event::Rule => {
                blocks.push(Block {
                    kind: BlockKind::Rule,
                    range: range.clone(),
                    content: range.start..range.start,
                    prefix: Vec::new(),
                    quote_depth,
                    list_depth: lists.len(),
                    list_marker: None,
                    line: line_index.line_of(range.start),
                    tokens: Vec::new(),
                    markers: Vec::new(),
                    table: None,
                    image: None,
                });
                continue;
            }
            Event::Start(Tag::FootnoteDefinition(_)) => {
                if let Some(builder) = current.take() {
                    finish_builder(builder, source, &line_index, &mut blocks);
                }
                continue;
            }
            Event::End(TagEnd::FootnoteDefinition) => {
                if let Some(builder) = current.take() {
                    finish_builder(builder, source, &line_index, &mut blocks);
                }
                continue;
            }
            _ => {}
        }

        // The code block and table consume their textual content directly.
        if let Some(builder) = current.as_mut() {
            match builder.kind {
                BlockKind::CodeBlock(_) => {
                    if let Event::Text(text) | Event::Html(text) = &event {
                        builder.code.push_str(text);
                        builder.expand_to(&range);
                    }
                    continue;
                }
                BlockKind::Table => {
                    if let Some(cell) = builder.current_cell.as_mut() {
                        match &event {
                            Event::Text(text) | Event::Html(text) => {
                                let atomic = source.get(range.clone()) != Some(text.as_ref());
                                cell.span(text, range.clone(), cell.style, atomic);
                            }
                            Event::Code(text) => {
                                let mut style = cell.style;
                                style.code = true;
                                cell.span(text, range.clone(), style, true);
                            }
                            Event::InlineMath(text) | Event::DisplayMath(text) => {
                                let mut style = cell.style;
                                style.math = true;
                                cell.span(text, range.clone(), style, true);
                            }
                            Event::SoftBreak | Event::HardBreak => {
                                cell.span(" ", range.clone(), cell.style, true);
                            }
                            Event::Start(tag) => match tag {
                                Tag::Strong => cell.push_style(|style| style.bold = true),
                                Tag::Emphasis => cell.push_style(|style| style.italic = true),
                                Tag::Strikethrough => {
                                    cell.push_style(|style| style.strikethrough = true)
                                }
                                Tag::Link { .. } => cell.push_style(|style| style.link = true),
                                Tag::Image { .. } => cell.push_style(|style| style.image = true),
                                _ => {}
                            },
                            Event::End(
                                TagEnd::Strong
                                | TagEnd::Emphasis
                                | TagEnd::Strikethrough
                                | TagEnd::Link
                                | TagEnd::Image,
                            ) => cell.pop_style(),
                            _ => {}
                        }
                        cell.range.start = cell.range.start.min(range.start);
                        cell.range.end = cell.range.end.max(range.end);
                    }
                    continue;
                }
                BlockKind::Html => {
                    if let Event::Html(text) = &event {
                        builder.code.push_str(text);
                        builder.expand_to(&range);
                    }
                    continue;
                }
                _ => {}
            }
        }

        // A tight list item has no Paragraph tag, so the first inline event
        // creates the implicit paragraph block.
        if current.is_none()
            && matches!(
                event,
                Event::Text(_)
                    | Event::Code(_)
                    | Event::SoftBreak
                    | Event::HardBreak
                    | Event::InlineHtml(_)
                    | Event::InlineMath(_)
                    | Event::DisplayMath(_)
                    | Event::FootnoteReference(_)
                    | Event::Start(_)
            )
        {
            let (content_start, content_end) = match &items.last() {
                Some(item) => (item.content_start, item.content_start),
                None => (range.start, range.end),
            };
            current = Some(Builder::new(
                BlockKind::Paragraph,
                range.clone(),
                content_start,
                content_end,
                quote_depth,
                lists.len(),
                take_list_marker(&mut items),
                items.len().checked_sub(1),
            ));
        }

        let Some(builder) = current.as_mut() else {
            continue;
        };

        if handle_inline(&mut builder.inline, &event, range.clone(), source) {
            builder.expand_to(&range);
        }
    }

    if let Some(builder) = current.take() {
        finish_builder(builder, source, &line_index, &mut blocks);
    }

    blocks.sort_by_key(|block| (block.range.start, block.range.end));
    blocks
}

fn begin_paragraph(
    current: &mut Option<Builder>,
    source: &str,
    range: Range<usize>,
    quote_depth: usize,
    lists: &[ListContext],
    items: &mut [ItemContext],
) {
    if current.is_some() {
        return;
    }
    let raw = &source[range.clone()];
    let trimmed = raw.trim_end_matches(['\n', '\r']).len();
    let content_start = range.start;
    let content_end = range.start + trimmed;
    let list_depth = lists.len();
    // A tight list item starts the paragraph at its first inline event, not at
    // the item marker. Include the marker in the block range without moving
    // the editable content start.
    let block_range = if items.last().is_some_and(|item| !item.marker_emitted) {
        items.last().map_or(range.clone(), |item| {
            item.marker.source.start.min(item.line_range.start)..range.end
        })
    } else {
        range
    };
    *current = Some(Builder::new(
        BlockKind::Paragraph,
        block_range,
        content_start,
        content_end,
        quote_depth,
        list_depth,
        take_list_marker(items),
        items.len().checked_sub(1),
    ));
}

fn take_list_marker(items: &mut [ItemContext]) -> Option<ListMarker> {
    let item = items.last_mut()?;
    if item.marker_emitted {
        return None;
    }
    item.marker_emitted = true;
    Some(item.marker.clone())
}

fn finish_builder(builder: Builder, source: &str, line_index: &LineIndex, blocks: &mut Vec<Block>) {
    let Builder {
        kind,
        range,
        content_start,
        content_end,
        mut prefix,
        quote_depth,
        list_depth,
        list_marker,
        inline,
        mut table,
        ..
    } = builder;

    // The highlight extension (`==text==`) is recovered from the source, so it
    // needs the block's own bytes. A setext heading's underline sits on its
    // second line and would otherwise pair across the heading text, so the
    // scan of a heading stops at the end of its first line.
    let scan = if matches!(kind, BlockKind::Paragraph | BlockKind::Heading(_)) {
        let start = content_start.min(source.len());
        let end = if matches!(kind, BlockKind::Heading(_)) {
            source
                .get(start..)
                .and_then(|rest| rest.find('\n'))
                .map_or(range.end, |offset| start + offset)
        } else {
            range.end
        };
        start..end.min(source.len())
    } else {
        content_start..content_start
    };
    let (tokens, markers, image) = inline.into_parts(source, scan);
    let mut content_end = content_end.max(content_start);
    for token in &tokens {
        content_end = content_end.max(token.source.end);
    }
    for marker in &markers {
        content_end = content_end.max(marker.range.end);
    }
    // pulldown's last text event stops before a line's trailing blanks, and a
    // tight list item starts its implicit paragraph at that event, so those
    // bytes never join the content. The caret can still sit past them, and the
    // projection paints content gaps as spaces; without this a space typed at
    // the end of a list item only shows once another character follows it.
    if matches!(kind, BlockKind::Paragraph) {
        let end = range.end.min(source.len());
        let line_start = source[..end].rfind('\n').map_or(0, |newline| newline + 1);
        let line_end = source[line_start..]
            .find('\n')
            .map_or(source.len(), |offset| line_start + offset);
        let line_end = if line_end > line_start && source.as_bytes()[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };
        if content_end < line_end
            && source[content_end..line_end]
                .bytes()
                .all(|byte| byte == b' ' || byte == b'\t')
        {
            content_end = line_end;
        }
    }
    let content = content_start.min(source.len())..content_end.min(source.len());

    let mut kind = kind;
    let mut image_info = None;

    if let (Some((image_range, alt, url)), BlockKind::Paragraph) = (&image, &kind) {
        let only_image = !tokens.is_empty()
            && tokens
                .iter()
                .all(|token| token.style.image || token.text.trim().is_empty());
        if only_image {
            image_info = Some(ImageInfo {
                alt: alt.clone(),
                url: url.clone(),
                source: image_range.clone(),
                html: false,
            });
            kind = BlockKind::Image(image_info.clone().unwrap());
        }
    }

    // A standalone HTML `<img>` tag is the tag form of the same picture, so it
    // joins the image pipeline and renders as a bitmap. When the source cannot
    // be loaded, its whole tag is shown as the fallback.
    if image_info.is_none()
        && let Some(info) = html_image_block(source, &content, &kind, &tokens)
    {
        image_info = Some(info.clone());
        kind = BlockKind::Image(info);
    }

    // Fenced code content is derived from the source because pulldown's text
    // event can normalize line endings.
    let content = if let BlockKind::CodeBlock(info) = &kind {
        if info.fenced {
            fenced_content_range(source, &range, quote_depth)
        } else {
            content.clone()
        }
    } else {
        content
    };

    if let BlockKind::CodeBlock(info) = &kind
        && info.fenced
    {
        for p in fenced_prefixes(source, &range, quote_depth) {
            prefix.push(p);
        }
    }

    // A paragraph with no tokens and no item marker is just structural noise.
    if matches!(kind, BlockKind::Paragraph)
        && tokens.is_empty()
        && list_marker.is_none()
        && content.is_empty()
    {
        return;
    }

    blocks.push(Block {
        kind,
        range,
        content,
        prefix,
        quote_depth,
        list_depth,
        list_marker,
        line: line_index.line_of(content_start),
        tokens,
        markers,
        table: table.take(),
        image: image_info,
    });
}

/// Image info when the block's whole content is a single HTML `<img>` tag.
fn html_image_block(
    source: &str,
    content: &Range<usize>,
    kind: &BlockKind,
    tokens: &[InlineToken],
) -> Option<ImageInfo> {
    let (range, tag) = match kind {
        BlockKind::Paragraph => {
            let mut tag = None;
            for token in tokens {
                if token.kind == TokenKind::Html {
                    if tag.is_some() {
                        return None;
                    }
                    tag = Some((token.source.clone(), token.text.clone()));
                } else if token.kind != TokenKind::Text || !token.text.trim().is_empty() {
                    return None;
                }
            }
            tag?
        }
        BlockKind::Html => {
            let raw = source.get(content.clone())?;
            let trimmed = raw.trim();
            let lead = raw.len() - raw.trim_start().len();
            (
                content.start + lead..content.start + lead + trimmed.len(),
                trimmed.to_owned(),
            )
        }
        _ => return None,
    };
    let (url, alt) = html_image_tag(&tag)?;
    (range.start < range.end).then_some(ImageInfo {
        alt,
        url,
        source: range,
        html: true,
    })
}

/// Read `src` and `alt` from a string that is exactly one `<img>` tag.
///
/// Attributes may be quoted either way or bare, and names are matched
/// case-insensitively. Anything after the tag's `>` must be whitespace, so a
/// run of several tags is not mistaken for a single image.
fn html_image_tag(tag: &str) -> Option<(String, String)> {
    let tag = tag.trim();
    let body = tag.strip_prefix('<')?;
    if !body.get(..3)?.eq_ignore_ascii_case("img") {
        return None;
    }
    let mut rest = &body[3..];
    let mut src = None;
    let mut alt = String::new();
    let mut closed = false;
    while !rest.is_empty() {
        rest = rest.trim_start();
        let Some(next) = rest.chars().next() else {
            break;
        };
        if next == '>' {
            closed = rest[1..].trim().is_empty();
            break;
        }
        if next == '/' {
            rest = &rest[1..];
            continue;
        }
        let name_end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':')))
            .unwrap_or(rest.len());
        if name_end == 0 {
            return None;
        }
        let name = &rest[..name_end];
        rest = rest[name_end..].trim_start();
        let Some(after_eq) = rest.strip_prefix('=') else {
            continue;
        };
        let (value, tail) = tag_attribute(after_eq)?;
        if name.eq_ignore_ascii_case("src") {
            src = Some(value);
        } else if name.eq_ignore_ascii_case("alt") {
            alt = value;
        }
        rest = tail;
    }
    let src = src.filter(|src| !src.is_empty())?;
    closed.then_some((src, alt))
}

/// One attribute value, quoted or bare, plus the rest of the tag.
fn tag_attribute(rest: &str) -> Option<(String, &str)> {
    let text = rest.trim_start();
    if let Some(inner) = text.strip_prefix('"') {
        let end = inner.find('"')?;
        return Some((inner[..end].to_owned(), &inner[end + 1..]));
    }
    if let Some(inner) = text.strip_prefix('\'') {
        let end = inner.find('\'')?;
        return Some((inner[..end].to_owned(), &inner[end + 1..]));
    }
    let end = text
        .find(|c: char| c.is_whitespace() || c == '>')
        .unwrap_or(text.len());
    if end == 0 {
        return None;
    }
    Some((text[..end].to_owned(), &text[end..]))
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn code_info(kind: &CodeBlockKind<'_>) -> (Option<String>, String, bool) {
    match kind {
        CodeBlockKind::Fenced(info) => {
            let info = info.trim().to_owned();
            let language = info
                .split_whitespace()
                .next()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            (language, info, true)
        }
        CodeBlockKind::Indented => (None, String::new(), false),
    }
}

fn trim_block_newline(source: &str, range: &Range<usize>) -> (usize, usize) {
    let raw = &source[range.clone()];
    let trimmed = raw.trim_end_matches(['\n', '\r']).len();
    (range.start, range.start + trimmed)
}

/// ATX headings need their `# ` prefix stripped; setext headings need their
/// underline line stripped. Both return content bounds and hidden prefixes.
fn heading_content(source: &str, range: &Range<usize>) -> (usize, usize, Vec<Prefix>) {
    let raw = &source[range.clone()];
    let first_line_end = raw.find('\n').unwrap_or(raw.len());
    let first_line = &raw[..first_line_end];
    let no_newline = raw.trim_end_matches(['\n', '\r']);
    let mut prefixes = Vec::new();

    let indent = first_line.len() - first_line.trim_start_matches(' ').len();
    let after_indent = &first_line[indent..];
    if after_indent.starts_with('#') {
        let hashes = after_indent.chars().take_while(|c| *c == '#').count();
        let mut content_start = range.start + indent + hashes;
        let bytes = source.as_bytes();
        while content_start < range.start + first_line_end
            && matches!(bytes.get(content_start), Some(b' ' | b'\t'))
        {
            content_start += 1;
        }
        let mut content_end = range.start + no_newline.len();
        // Optional closing sequence: spaces followed by hashes.
        let line = &source[range.start + indent..content_end];
        if let Some(hash_pos) = line.rfind('#') {
            let before = &line[..hash_pos];
            if before.ends_with(' ') || before.ends_with('\t') {
                let trimmed = before.trim_end();
                content_end = range.start + indent + trimmed.len();
            }
        }
        if range.start < content_start {
            prefixes.push(Prefix {
                range: range.start..content_start,
                kind: PrefixKind::Heading,
            });
        }
        if content_end < range.start + no_newline.len() {
            prefixes.push(Prefix {
                range: content_end..range.start + no_newline.len(),
                kind: PrefixKind::Heading,
            });
        }
        return (content_start, content_end.max(content_start), prefixes);
    }

    // Setext heading: the last non-empty line is the underline.
    if let Some(last_line_start) = no_newline.rfind('\n').map(|i| range.start + i + 1) {
        let underline = source[last_line_start..range.start + no_newline.len()].trim();
        if !underline.is_empty()
            && (underline.chars().all(|c| c == '=') || underline.chars().all(|c| c == '-'))
        {
            let content_end = source[..last_line_start]
                .trim_end_matches(['\n', '\r'])
                .len();
            prefixes.push(Prefix {
                range: last_line_start..range.end,
                kind: PrefixKind::HeadingUnderline,
            });
            return (range.start, content_end, prefixes);
        }
    }

    (range.start, range.start + no_newline.len(), prefixes)
}

/// The content range and the closing-fence line (when the fence is closed)
/// for a fenced code block.
fn fenced_parts(
    source: &str,
    range: &Range<usize>,
    quote_depth: usize,
) -> (Range<usize>, Option<Range<usize>>) {
    let raw = &source[range.clone()];
    let Some(first_newline) = raw.find('\n') else {
        return (range.start..range.start, None);
    };
    let content_start = range.start + first_newline + 1;
    let block_end = range.start + raw.trim_end_matches(['\n', '\r']).len();
    if content_start >= block_end {
        return (content_start..content_start, None);
    }
    let last_line_start = source[content_start..block_end]
        .rfind('\n')
        .map_or(content_start, |i| content_start + i + 1);
    // Inside a blockquote pulldown's range excludes the `> ` markers on the
    // opener but every later line still carries them, so the closing fence is
    // `> ````, not ````. Strip exactly the block's own quote markers before
    // testing; code content that merely starts with `>` therefore stays
    // content (a closer at depth 1 would need a second marker to look like a
    // fence).
    let last_line = strip_quote_markers(&source[last_line_start..block_end], quote_depth);
    if is_fence_line(last_line) {
        // Drop exactly the newline that terminates the last body line. Blank
        // lines the author typed above the closer are content: they are what
        // makes Enter inside a code card visible.
        let mut content_end = last_line_start;
        if content_end > content_start {
            if source[..content_end].ends_with("\r\n") {
                content_end -= 2;
            } else if source[..content_end].ends_with('\n') {
                content_end -= 1;
            }
        }
        let content_end = content_end.max(content_start);
        return (content_start..content_end, Some(last_line_start..range.end));
    }
    (content_start..block_end, None)
}

/// Remove exactly `depth` blockquote markers (`>` plus one optional space)
/// from the start of `line`, leaving code indentation after them intact.
fn strip_quote_markers(line: &str, depth: usize) -> &str {
    let mut rest = line;
    for _ in 0..depth {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        let Some(after) = trimmed.strip_prefix('>') else {
            return trimmed;
        };
        rest = after.strip_prefix(' ').unwrap_or(after);
    }
    rest
}

/// A line that holds nothing but a run of at least three backticks or tildes.
fn is_fence_line(line: &str) -> bool {
    let line = line.trim();
    let mut chars = line.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first != '`' && first != '~' {
        return false;
    }
    let count = line.chars().take_while(|c| *c == first).count();
    count >= 3 && line[count..].trim().is_empty()
}

/// The content range (between fences) for a fenced code block.
fn fenced_content_range(source: &str, range: &Range<usize>, quote_depth: usize) -> Range<usize> {
    fenced_parts(source, range, quote_depth).0
}

fn fenced_prefixes(source: &str, range: &Range<usize>, quote_depth: usize) -> Vec<Prefix> {
    let mut prefixes = Vec::new();
    let raw = &source[range.clone()];
    if let Some(first_newline) = raw.find('\n') {
        // Start at the physical line start so the opener line's `> ` markers
        // are hidden together with the fence; a quoted opener otherwise leaves
        // its quote prefix as visible code.
        let line_start = source[..range.start]
            .rfind('\n')
            .map_or(0, |newline| newline + 1);
        prefixes.push(Prefix {
            range: line_start..range.start + first_newline + 1,
            kind: PrefixKind::Fence,
        });
    }
    if let (_, Some(closing)) = fenced_parts(source, range, quote_depth) {
        prefixes.push(Prefix {
            range: closing,
            kind: PrefixKind::Fence,
        });
    }
    prefixes
}

fn fenced_content(
    source: &str,
    range: &Range<usize>,
    fenced: bool,
    quote_depth: usize,
) -> (usize, usize, Vec<Prefix>) {
    if fenced {
        let content = fenced_content_range(source, range, quote_depth);
        (content.start, content.end, Vec::new())
    } else {
        let raw = &source[range.clone()];
        let trimmed = raw.trim_end_matches(['\n', '\r']).len();
        (range.start, range.start + trimmed, Vec::new())
    }
}

fn trim_range(source: &str, range: &Range<usize>) -> Range<usize> {
    let raw = &source[range.clone()];
    let start = raw.len() - raw.trim_start().len();
    let end = raw.trim_end().len();
    (range.start + start)..(range.start + end.max(start))
}

/// Parse the leading `-`, `*`, `1.` and optional `[ ]` from an item line.
/// Returns the marker and the byte where editable content begins.
fn parse_item_marker(source: &str, item_start: usize, ordered: bool) -> (ListMarker, usize) {
    let line_end = source[item_start..]
        .find('\n')
        .map_or(source.len(), |o| item_start + o);
    let line = &source[item_start..line_end];
    let mut index = 0usize;
    while index < line.len() && (line.as_bytes()[index] == b' ' || line.as_bytes()[index] == b'\t')
    {
        index += 1;
    }
    let marker_start = item_start + index;
    let mut marker_end = marker_start;
    let mut kind = ListKind::Bullet('-');
    if index < line.len() {
        let rest = &line[index..];
        let first = rest.chars().next().unwrap_or('-');
        if matches!(first, '-' | '+' | '*') {
            kind = ListKind::Bullet(first);
            marker_end = marker_start + first.len_utf8();
        } else {
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            if digits > 0 {
                let after = marker_start + digits;
                if after < line_end {
                    let delim = source.as_bytes()[after];
                    if delim == b'.' || delim == b')' {
                        marker_end = after + 1;
                        kind = ListKind::Ordered(source[marker_start..marker_end].to_owned());
                    }
                }
            }
        }
    }
    if marker_end == marker_start {
        marker_end = marker_start;
    }
    let mut content_start = marker_end;
    while content_start < line_end && matches!(source.as_bytes()[content_start], b' ' | b'\t') {
        content_start += 1;
    }

    let mut checked = None;
    if content_start + 2 < line_end
        && source.as_bytes()[content_start] == b'['
        && source.as_bytes()[content_start + 2] == b']'
    {
        let inner = source.as_bytes()[content_start + 1];
        if matches!(inner, b' ' | b'x' | b'X') {
            checked = Some(inner != b' ');
            let mut after = content_start + 3;
            while after < line_end && matches!(source.as_bytes()[after], b' ' | b'\t') {
                after += 1;
            }
            content_start = after;
        }
    }

    let _ = ordered;
    (
        ListMarker {
            kind,
            checked,
            source: marker_start..content_start,
            depth: 1,
        },
        content_start,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_blank_lines_inside_a_fence_are_content() {
        let md = "```\na\n\n```\n";
        let doc = parse(md);
        assert_eq!(&md[doc.blocks[0].content.clone()], "a\n");

        let md = "```\na\n\n\n```\n";
        let doc = parse(md);
        assert_eq!(&md[doc.blocks[0].content.clone()], "a\n\n");
    }

    #[test]
    fn a_provisional_line_does_not_steal_the_closer_below() {
        let md = "```rust\na\n```\n\n```\n\n```js\nb\n```\n";
        // The typed fence is a real opener to pulldown: it pairs with the last
        // ``` and swallows the js block.
        let plain = parse(md);
        assert_eq!(plain.blocks.len(), 2);
        assert_eq!(
            &md[plain.blocks[1].content.clone()],
            "\n```js\nb",
            "without the rule the block below is eaten"
        );

        // Read as text, the line keeps both original blocks intact.
        let line = md.find("\n\n```\n\n").expect("typed line") + 2;
        let provisional = parse_provisional(md, line);
        assert_eq!(provisional.blocks.len(), 3);
        assert_eq!(provisional.blocks[1].plain_text(), "```");
        assert_eq!(
            &md[provisional.blocks[1].content.clone()],
            "```",
            "the line still displays its own bytes"
        );
        let BlockKind::CodeBlock(info) = &provisional.blocks[2].kind else {
            panic!("the js block survives");
        };
        assert_eq!(info.language.as_deref(), Some("js"));
        assert_eq!(&md[provisional.blocks[2].content.clone()], "b");
    }

    #[test]
    fn a_provisional_line_joins_the_paragraph_it_sits_in() {
        let md = "hello\n```\nworld\n";
        let line = 6;
        let provisional = parse_provisional(md, line);
        assert_eq!(provisional.blocks.len(), 1, "it reads as text in place");
        assert_eq!(provisional.blocks[0].plain_text(), "hello\n```\nworld");
    }

    #[test]
    fn parses_headings_and_inline_ranges() {
        let md = "# Hello **world**\n\nA *small* paragraph with `code`.\n";
        let doc = parse(md);
        assert_eq!(doc.blocks.len(), 2);
        assert_eq!(doc.blocks[0].heading_level(), Some(1));
        assert_eq!(doc.blocks[0].plain_text(), "Hello world");
        assert_eq!(doc.blocks[0].content.start, 2);
        assert!(
            doc.blocks[0]
                .markers
                .iter()
                .any(|m| m.kind == MarkerKind::Strong)
        );
        assert_eq!(doc.blocks[1].plain_text(), "A small paragraph with code.");
        assert_eq!(doc.outline.len(), 1);
    }

    #[test]
    fn highlight_spans_keep_their_delimiters_as_markers() {
        let md = "a ==b== c\n";
        let doc = parse(md);
        let block = &doc.blocks[0];
        assert_eq!(block.plain_text(), "a b c");
        let marked: Vec<&InlineToken> = block.tokens.iter().filter(|t| t.style.highlight).collect();
        assert_eq!(marked.len(), 1);
        assert_eq!(marked[0].text, "b");
        assert_eq!(&md[marked[0].source.clone()], "b");
        let markers: Vec<&InlineMarker> = block
            .markers
            .iter()
            .filter(|m| m.kind == MarkerKind::Highlight)
            .collect();
        assert_eq!(markers.len(), 2);
        assert_eq!(&md[markers[0].range.clone()], "==");
        assert_eq!(&md[markers[1].range.clone()], "==");
        assert_eq!(markers[0].outer, markers[1].outer);
        assert_eq!(&md[markers[0].outer.clone()], "==b==");
    }

    #[test]
    fn highlight_spans_can_wrap_other_inline_markup() {
        let md = "==a **b** c==\n";
        let doc = parse(md);
        let block = &doc.blocks[0];
        assert_eq!(block.plain_text(), "a b c");
        assert!(block.tokens.iter().all(|t| t.style.highlight));
        assert!(block.tokens.iter().any(|t| t.style.bold && t.text == "b"));
    }

    #[test]
    fn highlight_delimiters_must_be_exact_unescaped_pairs() {
        for md in ["a === b === c\n", "\\==x==\n", "==  ==\n", "==open\n"] {
            let doc = parse(md);
            assert!(
                !doc.blocks[0]
                    .markers
                    .iter()
                    .any(|m| m.kind == MarkerKind::Highlight),
                "{md:?} must not highlight"
            );
        }
        let doc = parse("`==b==`\n");
        assert!(
            !doc.blocks[0]
                .markers
                .iter()
                .any(|m| m.kind == MarkerKind::Highlight),
            "code spans never highlight"
        );
    }

    #[test]
    fn list_items_and_tasks() {
        let md = "- one\n- [x] done\n\n1. first\n";
        let doc = parse(md);
        assert_eq!(doc.blocks.len(), 3);
        assert!(doc.blocks[0].list_marker.is_some());
        assert_eq!(
            doc.blocks[1].list_marker.as_ref().unwrap().checked,
            Some(true)
        );
        assert_eq!(
            doc.blocks[2].list_marker.as_ref().unwrap().kind,
            ListKind::Ordered("1.".to_owned())
        );
    }

    #[test]
    fn tight_list_range_covers_all_inline_content() {
        let md = "- **Bold**, *italic*, ~~strikethrough~~, and `inline code` render in place.";
        let doc = parse(md);
        let block = &doc.blocks[0];
        let italic = md.find("italic").expect("italic");
        assert!(
            block.range.start <= italic && italic < block.range.end,
            "block range {:?} must contain italic at {italic}",
            block.range
        );
        assert_eq!(block.range.end, md.len());
    }

    #[test]
    fn quote_continuation_prefixes_are_gaps() {
        let md = "> first **bold**\n> second\n";
        let doc = parse(md);
        assert_eq!(doc.blocks.len(), 1);
        assert_eq!(doc.blocks[0].plain_text(), "first bold\nsecond");
        assert!(
            doc.blocks[0]
                .markers
                .iter()
                .any(|m| m.kind == MarkerKind::Strong)
        );
    }

    #[test]
    fn tight_list_item_starting_with_inline_only_content_keeps_it() {
        let md = "- [ ] <img src=\"a.png\" />\n";
        let doc = parse(md);
        assert_eq!(doc.blocks.len(), 1);
        assert_eq!(doc.blocks[0].plain_text(), "<img src=\"a.png\" />");
        assert_eq!(doc.blocks[0].content, 6..25);

        let doc = parse("- [ ] $x$\n");
        assert_eq!(doc.blocks[0].plain_text(), "x");
    }

    #[test]
    fn standalone_html_img_tags_become_image_blocks() {
        let md = "<img src=\"images/a.png\" alt=\"A\">\n";
        let doc = parse(md);
        let BlockKind::Image(info) = &doc.blocks[0].kind else {
            panic!("expected an image block, got {:?}", doc.blocks[0].kind);
        };
        assert_eq!(info.url, "images/a.png");
        assert_eq!(info.alt, "A");
        assert_eq!(info.source, 0..md.trim_end().len());

        // Inside a tight list item the tag is inline HTML, but still the item's
        // whole content, so it becomes the picture and keeps its bullet.
        let md = "- <img src='b.png' />\n";
        let doc = parse(md);
        let block = &doc.blocks[0];
        assert!(block.list_marker.is_some());
        let BlockKind::Image(info) = &block.kind else {
            panic!("expected an image block, got {:?}", block.kind);
        };
        assert_eq!(info.url, "b.png");
        assert_eq!(info.alt, "");
        assert_eq!(info.source, 2..md.trim_end().len());

        let md = "- [ ] <img SRC=\"c.png\" ALT=\"C\">\n";
        let doc = parse(md);
        let BlockKind::Image(info) = &doc.blocks[0].kind else {
            panic!("expected an image block, got {:?}", doc.blocks[0].kind);
        };
        assert_eq!(info.url, "c.png");
        assert_eq!(info.alt, "C");

        let md = "> <img src=\"d.png\">\n";
        let doc = parse(md);
        let BlockKind::Image(info) = &doc.blocks[0].kind else {
            panic!("expected an image block, got {:?}", doc.blocks[0].kind);
        };
        assert_eq!(info.url, "d.png");
        assert_eq!(doc.blocks[0].quote_depth, 1);
    }

    #[test]
    fn broken_or_compound_html_img_tags_stay_html() {
        let doc = parse("<img src=\"a.png\" alt=\"image-test style=\"zoom:25%;\" />\n");
        assert!(
            !matches!(doc.blocks[0].kind, BlockKind::Image(_)),
            "a malformed tag must not be treated as a picture"
        );

        let doc = parse("<img src=\"a.png\"><img src=\"b.png\">\n");
        assert!(
            !matches!(doc.blocks[0].kind, BlockKind::Image(_)),
            "several tags are not one picture"
        );
    }

    #[test]
    fn tight_nested_lists_are_separate_blocks() {
        let md = "- one\n  - two\n";
        let doc = parse(md);
        assert_eq!(doc.blocks.len(), 2);
        assert_eq!(doc.blocks[0].plain_text(), "one");
        assert_eq!(doc.blocks[1].plain_text(), "two");
        assert_eq!(doc.blocks[0].list_depth, 1);
        assert_eq!(doc.blocks[1].list_depth, 2);
    }

    #[test]
    fn front_matter_is_one_block_and_stays_out_of_the_outline() {
        let md = "---\ntitle: x\n---\n\n# Hi\n";
        let doc = parse(md);
        assert!(matches!(doc.blocks[0].kind, BlockKind::FrontMatter));
        assert_eq!(doc.blocks[0].range, 0..17);
        assert_eq!(doc.blocks.len(), 2);
        assert_eq!(doc.outline.len(), 1);
        assert_eq!(doc.outline[0].text, "Hi");
    }

    #[test]
    fn unclosed_front_matter_is_not_a_front_matter_block() {
        let doc = parse("---\ntitle: x\n");
        assert!(matches!(doc.blocks[0].kind, BlockKind::Rule));
    }

    #[test]
    fn fenced_code_content_excludes_fence() {
        let md = "```rust\nfn main() {}\n```\n";
        let doc = parse(md);
        assert_eq!(doc.blocks.len(), 1);
        let BlockKind::CodeBlock(info) = &doc.blocks[0].kind else {
            panic!("expected code");
        };
        assert_eq!(info.language.as_deref(), Some("rust"));
        assert_eq!(&md[doc.blocks[0].content.clone()], "fn main() {}");
    }

    #[test]
    fn unclosed_fences_are_literal_and_closed_empty_fences_are_code() {
        for md in ["```", "```\n", "```rust", "```rust\n"] {
            let doc = parse(md);
            let block = &doc.blocks[0];
            assert!(
                matches!(block.kind, BlockKind::Paragraph),
                "{md:?} is literal until it closes"
            );
            assert_eq!(block.plain_text(), md.trim_end_matches('\n'), "{md:?}");
        }
        for md in ["```\n```\n", "```rust\n```"] {
            let doc = parse(md);
            assert!(
                matches!(doc.blocks[0].kind, BlockKind::CodeBlock(_)),
                "{md:?} is code once it closes"
            );
            assert!(doc.blocks[0].content.is_empty(), "{md:?} content");
        }
        let md = "```rust\n```";
        let doc = parse(md);
        assert_eq!(doc.blocks[0].content.start, 8);
        assert_eq!(
            doc.blocks[0]
                .prefix
                .iter()
                .filter(|p| p.kind == PrefixKind::Fence)
                .count(),
            2
        );
    }

    #[test]
    fn closing_fence_prefix_starts_on_its_own_line() {
        let md = "```\ncode\n```\n";
        let doc = parse(md);
        let closing = doc.blocks[0]
            .prefix
            .iter()
            .find(|p| p.kind == PrefixKind::Fence && p.range.start > 0)
            .expect("closing fence");
        assert_eq!(&md[closing.range.clone()], "```");
    }

    #[test]
    fn table_rows_are_structured() {
        let md = "| a | b |\n|---|:--:|\n| 1 | 2 |\n";
        let doc = parse(md);
        let table = doc.blocks[0].table.as_ref().unwrap();
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[0].cells[0].text, "a");
        assert_eq!(table.rows[1].cells[1].text, "2");
    }

    #[test]
    fn table_cells_highlight_without_showing_the_delimiters() {
        let md = "| a | b |\n|---|---|\n| ==hot== | `==cold==` |\n";
        let doc = parse(md);
        let table = doc.blocks[0].table.as_ref().unwrap();
        let cell = &table.rows[1].cells[0];
        assert_eq!(cell.text, "hot");
        assert!(cell.spans.iter().any(|span| span.style.highlight));
        let code = &table.rows[1].cells[1];
        assert_eq!(code.text, "==cold==");
        assert!(code.spans.iter().all(|span| !span.style.highlight));
    }

    #[test]
    fn edit_end_excludes_the_trailing_newline_but_keeps_closing_fences() {
        let md = "| a | b |\n|---|---|\n| 1 | 2 |\n\nbelow\n";
        let doc = parse(md);
        let table = &doc.blocks[1];
        assert_eq!(table.edit_end(), table.content.end);
        assert!(table.edit_end() < table.range.end);

        let md = "```\ncode\n```\n";
        let doc = parse(md);
        assert_eq!(doc.blocks[0].edit_end(), 12);
    }
}
