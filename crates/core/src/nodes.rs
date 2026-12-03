//! Node segmentation: the core algorithm behind Rusk's live preview.
//!
//! The source is never rewritten. Instead it is partitioned into *nodes* — one
//! per leaf block — and every node knows:
//!
//! - the source range it covers,
//! - the source lines it occupies (display keeps one line per source line),
//! - how it should present itself while the caret is inside it.
//!
//! The editor builds its whole display on top of [`NodeMap`]: lines owned by a
//! node are rendered by that node's strategy, unowned lines (blank separators)
//! are shown verbatim. Everything else — projection, hit-testing, visual
//! decoration — is derived from this map.

use std::ops::Range;

use crate::markdown::{Block, BlockKind, ParsedDocument, PrefixKind};

/// How a node presents itself while the caret is inside it.
///
/// Different Markdown structures are not equal: echoing an inline paragraph is
/// useful for editing, while echoing an entire table or code block would be
/// noise. The strategy makes that decision per node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EchoStrategy {
    /// Echo the node's source verbatim, markers included.
    ///
    /// Used when the block *is* the markdown node: HTML blocks, thematic
    /// breaks and images. The whole line is the node, so it is shown as source
    /// while the caret is on it.
    Source,
    /// Keep the rendered view and reveal only the inline node under the caret.
    ///
    /// Used for paragraphs, headings, list items and blockquotes. The `•`
    /// number/checkbox and the `│` bar stay rendered, and inside the content
    /// only the construct that contains the caret (`**bold**`, `[text](url)`,
    /// …) reveals its markers — markup elsewhere on the line stays hidden.
    /// Headings keep their face, colour and accent bar while edited.
    Content,
    /// Always render the structured view; never echo raw syntax.
    ///
    /// Used for tables, fenced/indented code and front matter. These structures
    /// are only readable in their rendered form; dumping their raw source would
    /// make the document collapse into markup soup. The caret still edits the
    /// source through the rendered grid/card.
    Rendered,
}

/// One brick of the document. Nodes are disjoint and ordered.
#[derive(Clone, Debug)]
pub struct Node {
    /// Index into [`ParsedDocument::blocks`].
    pub block: usize,
    /// Source byte range of the block.
    pub source: Range<usize>,
    /// First source line covered by the node.
    pub start_line: usize,
    /// Last source line covered by the node.
    pub end_line: usize,
    /// How the node echoes itself while active.
    pub strategy: EchoStrategy,
}

/// The source partitioned into nodes, plus the line → node ownership map.
#[derive(Clone, Debug, Default)]
pub struct NodeMap {
    pub nodes: Vec<Node>,
    /// Byte offset of every source line start.
    pub line_starts: Vec<usize>,
    /// The node that owns each source line, if any.
    pub line_nodes: Vec<Option<usize>>,
}

impl NodeMap {
    /// Number of source lines.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// The source line that contains `byte`.
    #[must_use]
    pub fn line_of(&self, byte: usize) -> usize {
        line_of(&self.line_starts, byte)
    }

    /// The node that owns the line under `caret`, if any.
    #[must_use]
    pub fn active(&self, caret: usize) -> Option<usize> {
        if self.line_starts.is_empty() {
            return None;
        }
        let line = self
            .line_of(caret.min(self.line_starts.last().copied().unwrap_or(0)))
            .min(self.line_nodes.len().saturating_sub(1));
        self.line_nodes.get(line).copied().flatten()
    }
}

/// Byte offset of the start of every line in `source`.
#[must_use]
pub fn line_starts(source: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, byte) in source.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

/// The source line that contains `byte`, given precomputed line starts.
#[must_use]
pub fn line_of(starts: &[usize], byte: usize) -> usize {
    match starts.binary_search(&byte) {
        Ok(line) => line,
        Err(next) => next.saturating_sub(1),
    }
}

/// Segment a parsed document into nodes.
#[must_use]
pub fn segment(source: &str, parsed: &ParsedDocument) -> NodeMap {
    let starts = line_starts(source);
    let line_count = starts.len().max(1);
    let mut line_nodes = vec![None; line_count];
    let mut nodes = Vec::with_capacity(parsed.blocks.len());

    for (index, block) in parsed.blocks.iter().enumerate() {
        let start_line = line_of(&starts, block.range.start).min(line_count - 1);
        let last = block.range.end.saturating_sub(1).max(block.range.start);
        let end_line = line_of(&starts, last).min(line_count - 1);
        let (start_line, end_line) = if start_line <= end_line {
            (start_line, end_line)
        } else {
            (end_line, start_line)
        };

        line_nodes[start_line..=end_line].fill(Some(index));

        nodes.push(Node {
            block: index,
            source: block.range.clone(),
            start_line,
            end_line,
            strategy: strategy_for(block),
        });
    }

    NodeMap {
        nodes,
        line_starts: starts,
        line_nodes,
    }
}

/// Choose the echo strategy for a block.
///
/// The order matters: list items and blockquote content are "content" nodes
/// even when their leaf kind is a paragraph or a heading.
#[must_use]
pub fn strategy_for(block: &Block) -> EchoStrategy {
    // A setext heading is the one heading that must echo: its underline lives
    // on a separate source line, so revealing it alongside the text would merge
    // the lines, while hiding it would make the underline row unreachable.
    if block
        .prefix
        .iter()
        .any(|prefix| prefix.kind == PrefixKind::HeadingUnderline)
    {
        return EchoStrategy::Source;
    }
    if block.list_marker.is_some() || block.quote_depth > 0 {
        return EchoStrategy::Content;
    }

    match block.kind {
        // Tables and code keep their object form; they are edited through the
        // rendered grid/card, never by turning the whole block back into markup.
        BlockKind::CodeBlock(_) | BlockKind::Table | BlockKind::FrontMatter => {
            EchoStrategy::Rendered
        }
        // A paragraph is plain text plus inline nodes. Echoing the whole line
        // just because the caret sits anywhere on it would expose unrelated
        // markup (a `**bold**` three words away), so only the inline construct
        // under the caret reveals itself.
        //
        // Headings follow the same rule instead of echoing their line: keeping
        // the heading face, colour and accent bar while editing means the line
        // never collapses into plain text, and only the `#` run appears next to
        // the caret. HTML blocks, rules and images are themselves the markdown
        // node, so they echo their line.
        BlockKind::Paragraph | BlockKind::Heading(_) => EchoStrategy::Content,
        BlockKind::Html | BlockKind::Rule | BlockKind::Image(_) => EchoStrategy::Source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parse;

    fn map(source: &str) -> NodeMap {
        segment(source, &parse(source))
    }

    #[test]
    fn nodes_cover_every_block_and_line() {
        let source = "# Title\n\npara **x**\n\n- item\n\n---\n";
        let map = map(source);
        assert_eq!(map.nodes.len(), 4);
        // A paragraph only reveals the inline node under the caret.
        assert_eq!(map.nodes[1].strategy, EchoStrategy::Content);
        assert_eq!(map.line_starts.len(), source.matches('\n').count() + 1);
        // Every node's line span is inside the document.
        assert!(
            map.nodes
                .iter()
                .all(|node| node.end_line < map.line_count())
        );
        // Thematic break echoes its source while edited.
        assert_eq!(map.nodes[3].strategy, EchoStrategy::Source);
    }

    #[test]
    fn strategy_follows_structure() {
        let source = "para\n\n> quote\n\n- item\n\n```\ncode\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n---\n\n# head\n";
        let map = map(source);
        let strategies: Vec<_> = map.nodes.iter().map(|node| node.strategy).collect();
        assert_eq!(
            strategies,
            vec![
                EchoStrategy::Content,  // paragraph (inline-level reveal)
                EchoStrategy::Content,  // quote
                EchoStrategy::Content,  // list item
                EchoStrategy::Rendered, // code
                EchoStrategy::Rendered, // table
                EchoStrategy::Source,   // rule
                EchoStrategy::Content,  // heading (keeps its rendered face)
            ]
        );
    }

    #[test]
    fn setext_headings_keep_the_source_echo() {
        // The underline is its own source line, so the whole node echoes while
        // edited; otherwise the underline row would be unreachable.
        let setext = map("Title\n=====\n");
        assert_eq!(setext.nodes[0].strategy, EchoStrategy::Source);
        // ATX headings keep the rendered face instead.
        let atx = map("# Title\n");
        assert_eq!(atx.nodes[0].strategy, EchoStrategy::Content);
    }

    #[test]
    fn active_node_follows_the_caret_line() {
        let source = "para\n\n> quote\n\n- item\n";
        let map = map(source);
        assert_eq!(map.active(0), Some(0));
        assert_eq!(map.active(source.find('>').unwrap()), Some(1));
        assert_eq!(map.active(source.find('-').unwrap()), Some(2));
        // A blank separator line belongs to no node.
        assert_eq!(map.active(5), None);
    }
}
