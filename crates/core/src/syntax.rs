//! Syntax tree: the source partitioned into typed, nested nodes.
//!
//! [`crate::nodes::NodeMap`] answers "which leaf block owns this line"; this
//! module answers the finer question the editor needs for node-level editing:
//! "which syntax node is under this byte, and what is it made of".
//!
//! The tree is a read-only view over [`ParsedDocument`]. It never owns text and
//! every node is addressed by a source byte span, so the tree can be rebuilt
//! after each transaction without any chance of drifting from the document.
//! Block-level nodes come from [`Block`]; table rows and cells come from
//! [`TableData`]; inline nodes come from [`InlineMarker`] spans, nested by
//! containment.

use std::ops::Range;

use crate::markdown::{
    Block, BlockKind, InlineMarker, ListMarker, MarkerKind, ParsedDocument, PrefixKind,
    TableRowData,
};
use crate::nodes::EchoStrategy;

/// What a node is, in Markdown terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyntaxKind {
    Paragraph,
    Heading(u8),
    CodeBlock {
        fenced: bool,
        language: Option<String>,
    },
    Rule,
    Table,
    TableRow {
        header: bool,
    },
    TableCell {
        header: bool,
    },
    Html,
    Image {
        url: String,
    },
    FrontMatter,
    Strong,
    Emphasis,
    Strikethrough,
    Highlight,
    Link {
        url: Option<String>,
    },
    InlineImage {
        url: Option<String>,
    },
    Code,
    Math {
        display: bool,
    },
}

impl SyntaxKind {
    /// A stable, human-readable name for diagnostics and future menus.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Paragraph => "paragraph",
            Self::Heading(_) => "heading",
            Self::CodeBlock { .. } => "code block",
            Self::Rule => "rule",
            Self::Table => "table",
            Self::TableRow { .. } => "table row",
            Self::TableCell { .. } => "table cell",
            Self::Html => "html",
            Self::Image { .. } => "image",
            Self::FrontMatter => "front matter",
            Self::Strong => "strong",
            Self::Emphasis => "emphasis",
            Self::Strikethrough => "strikethrough",
            Self::Highlight => "highlight",
            Self::Link { .. } => "link",
            Self::InlineImage { .. } => "image",
            Self::Code => "code",
            Self::Math { .. } => "math",
        }
    }

    /// True for nodes that live inside a leaf block.
    #[must_use]
    pub fn is_inline(&self) -> bool {
        matches!(
            self,
            Self::Strong
                | Self::Emphasis
                | Self::Strikethrough
                | Self::Highlight
                | Self::Link { .. }
                | Self::InlineImage { .. }
                | Self::Code
                | Self::Math { .. }
        )
    }
}

/// One node of the syntax tree.
#[derive(Clone, Debug)]
pub struct SyntaxNode {
    pub kind: SyntaxKind,
    /// Source bytes covered by the whole construct, markers included.
    pub span: Range<usize>,
    /// Source bytes of the editable content, markers excluded.
    pub content: Range<usize>,
    /// Delimiter runs that can be hidden or revealed (the `**` of strong, the
    /// `[`/`](url)` of a link, the backticks of code, …).
    pub markers: Vec<Range<usize>>,
    /// List metadata for blocks that sit in a list. Inline nodes inherit it.
    pub list: Option<ListMarker>,
    /// Block quote depth for blocks inside a quote.
    pub quote_depth: usize,
    /// A heading written as text plus an underline (`===` / `---`), rather
    /// than with `#` markers. Only block root nodes carry it.
    pub setext: bool,
    /// Index into [`ParsedDocument::blocks`] this node belongs to.
    pub block: usize,
    /// How the owning block presents itself while edited.
    pub strategy: EchoStrategy,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// Nesting depth: 0 for block roots, 1 for table rows and top-level
    /// inline constructs, and so on.
    pub depth: usize,
}

impl SyntaxNode {
    /// True when `byte` falls inside this node's half-open span.
    ///
    /// Spans partition the source: the byte on a construct's right edge
    /// belongs to whatever starts there (usually the parent), which matches
    /// the projection's rule that only a caret strictly inside a construct
    /// reveals it.
    #[must_use]
    pub fn contains(&self, byte: usize) -> bool {
        self.span.start <= byte && byte < self.span.end
    }

    /// The heading level, when the node is a heading.
    #[must_use]
    pub fn heading_level(&self) -> Option<u8> {
        match self.kind {
            SyntaxKind::Heading(level) => Some(level),
            _ => None,
        }
    }

    /// The task state of a task-list item, when the node is one.
    #[must_use]
    pub fn task(&self) -> Option<bool> {
        self.list.as_ref().and_then(|marker| marker.checked)
    }

    /// The nesting level of the list the node sits in, zero outside a list.
    #[must_use]
    pub fn list_depth(&self) -> usize {
        self.list.as_ref().map_or(0, |marker| marker.depth)
    }
}

/// The whole document as nested syntax nodes.
#[derive(Clone, Debug, Default)]
pub struct SyntaxTree {
    nodes: Vec<SyntaxNode>,
    roots: Vec<usize>,
}

impl SyntaxTree {
    /// Build the tree for an already parsed document.
    #[must_use]
    pub fn build(source: &str, parsed: &ParsedDocument) -> Self {
        let mut tree = Self::default();
        for (block_index, block) in parsed.blocks.iter().enumerate() {
            let root = tree.push(SyntaxNode {
                kind: block_kind(block),
                span: block.span(),
                content: block.content.clone(),
                markers: Vec::new(),
                list: block.list_marker.clone(),
                quote_depth: block.quote_depth,
                setext: block
                    .prefix
                    .iter()
                    .any(|prefix| prefix.kind == PrefixKind::HeadingUnderline),
                block: block_index,
                strategy: crate::nodes::strategy_for(block),
                parent: None,
                children: Vec::new(),
                depth: 0,
            });
            tree.roots.push(root);
            match &block.kind {
                BlockKind::Table => tree.push_table(block, block_index, root),
                BlockKind::CodeBlock(_)
                | BlockKind::Rule
                | BlockKind::Html
                | BlockKind::FrontMatter
                | BlockKind::Image(_) => {}
                BlockKind::Paragraph | BlockKind::Heading(_) => {
                    tree.push_inline(block, source, block_index, root);
                }
            }
        }
        tree
    }

    /// Parse `source` and build its tree.
    #[must_use]
    pub fn parse(source: &str) -> Self {
        Self::build(source, &crate::markdown::parse(source))
    }

    fn push(&mut self, node: SyntaxNode) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn push_node(&mut self, node: SyntaxNode, parent: usize) -> usize {
        let index = self.push(node);
        self.nodes[parent].children.push(index);
        index
    }

    fn push_table(&mut self, block: &Block, block_index: usize, root: usize) {
        let Some(table) = &block.table else {
            return;
        };
        for row in &table.rows {
            let Some(span) = row_span(row) else {
                continue;
            };
            let row_depth = 1;
            let row_node = self.push_node(
                SyntaxNode {
                    kind: SyntaxKind::TableRow { header: row.header },
                    span: span.clone(),
                    content: span,
                    markers: Vec::new(),
                    list: block.list_marker.clone(),
                    quote_depth: block.quote_depth,
                    setext: false,
                    block: block_index,
                    strategy: crate::nodes::strategy_for(block),
                    parent: Some(root),
                    children: Vec::new(),
                    depth: row_depth,
                },
                root,
            );
            for cell in &row.cells {
                self.push_node(
                    SyntaxNode {
                        kind: SyntaxKind::TableCell { header: row.header },
                        span: cell.range.clone(),
                        content: cell.range.clone(),
                        markers: Vec::new(),
                        list: block.list_marker.clone(),
                        quote_depth: block.quote_depth,
                        setext: false,
                        block: block_index,
                        strategy: crate::nodes::strategy_for(block),
                        parent: Some(row_node),
                        children: Vec::new(),
                        depth: row_depth + 1,
                    },
                    row_node,
                );
            }
        }
    }

    fn push_inline(&mut self, block: &Block, source: &str, block_index: usize, root: usize) {
        let constructs = inline_constructs(block);
        // Constructs are ordered start-ascending, end-descending, so a plain
        // stack recovers the nesting: a construct either opens a child of the
        // current top or closes it.
        let mut stack: Vec<usize> = vec![root];
        for construct in constructs {
            while let Some(&top) = stack.last() {
                if top == root || contains(&self.nodes[top].span, &construct.span) {
                    break;
                }
                stack.pop();
            }
            let parent = stack.last().copied().unwrap_or(root);
            let content = inner_content(&construct.span, &construct.markers);
            let kind = inline_kind(&construct, block, source);
            let node = self.push_node(
                SyntaxNode {
                    kind,
                    span: construct.span,
                    content,
                    markers: construct.markers,
                    list: None,
                    quote_depth: block.quote_depth,
                    setext: false,
                    block: block_index,
                    strategy: crate::nodes::strategy_for(block),
                    parent: Some(parent),
                    children: Vec::new(),
                    depth: self.nodes[parent].depth + 1,
                },
                parent,
            );
            stack.push(node);
        }
    }

    /// Every node, in pre-order (block roots followed by their descendants).
    #[must_use]
    pub fn nodes(&self) -> &[SyntaxNode] {
        &self.nodes
    }

    /// Indices of the block-level root nodes, in document order.
    #[must_use]
    pub fn roots(&self) -> &[usize] {
        &self.roots
    }

    #[must_use]
    pub fn node(&self, index: usize) -> Option<&SyntaxNode> {
        self.nodes.get(index)
    }

    /// The innermost node containing `byte`, using half-open spans.
    ///
    /// When nested nodes share a span (a link wrapping an image, say), the
    /// deeper node wins; otherwise the tighter span wins.
    #[must_use]
    pub fn node_at(&self, byte: usize) -> Option<usize> {
        let mut best: Option<(usize, std::cmp::Reverse<usize>, usize)> = None;
        for (index, node) in self.nodes.iter().enumerate() {
            if !node.contains(byte) {
                continue;
            }
            let rank = (
                node.span.end - node.span.start,
                std::cmp::Reverse(node.depth),
            );
            if best.is_none_or(|current| rank < (current.0, current.1)) {
                best = Some((rank.0, rank.1, index));
            }
        }
        best.map(|(_, _, index)| index)
    }

    /// The node under `byte` followed by its ancestors, innermost first.
    #[must_use]
    pub fn path_at(&self, byte: usize) -> Vec<usize> {
        let mut path = Vec::new();
        let mut next = self.node_at(byte);
        while let Some(index) = next {
            path.push(index);
            next = self.nodes[index].parent;
        }
        path
    }
}

/// A candidate inline construct: one outer span plus its delimiter runs.
struct Construct {
    kind: MarkerKind,
    span: Range<usize>,
    markers: Vec<Range<usize>>,
}

fn inline_constructs(block: &Block) -> Vec<Construct> {
    let mut markers: Vec<&InlineMarker> = block.markers.iter().collect();
    markers.sort_by_key(|marker| (marker.outer.start, marker.outer.end, rank(marker.kind)));
    let mut constructs: Vec<Construct> = Vec::new();
    for marker in markers {
        if let Some(last) = constructs.last_mut()
            && last.kind == marker.kind
            && last.span == marker.outer
        {
            last.markers.push(marker.range.clone());
            continue;
        }
        constructs.push(Construct {
            kind: marker.kind,
            span: marker.outer.clone(),
            markers: vec![marker.range.clone()],
        });
    }
    constructs.sort_by(|a, b| {
        a.span
            .start
            .cmp(&b.span.start)
            .then_with(|| b.span.end.cmp(&a.span.end))
    });
    constructs
}

fn inline_kind(construct: &Construct, block: &Block, source: &str) -> SyntaxKind {
    match construct.kind {
        MarkerKind::Strong => SyntaxKind::Strong,
        MarkerKind::Emphasis => SyntaxKind::Emphasis,
        MarkerKind::Strikethrough => SyntaxKind::Strikethrough,
        MarkerKind::Highlight => SyntaxKind::Highlight,
        MarkerKind::Code => SyntaxKind::Code,
        MarkerKind::Math => SyntaxKind::Math {
            display: source
                .get(construct.span.clone())
                .is_some_and(|text| text.starts_with("$$")),
        },
        MarkerKind::Link => SyntaxKind::Link {
            url: construct_url(block, &construct.span, true),
        },
        MarkerKind::Image => SyntaxKind::InlineImage {
            url: construct_url(block, &construct.span, false),
        },
    }
}

/// The destination carried by the tokens inside a link or image span.
fn construct_url(block: &Block, span: &Range<usize>, link: bool) -> Option<String> {
    block
        .tokens
        .iter()
        .find(|token| {
            token.url.is_some()
                && span.start <= token.source.start
                && token.source.end <= span.end
                && if link {
                    token.style.link
                } else {
                    token.style.image
                }
        })
        .and_then(|token| token.url.clone())
}

fn block_kind(block: &Block) -> SyntaxKind {
    match &block.kind {
        BlockKind::Paragraph => SyntaxKind::Paragraph,
        BlockKind::Heading(level) => SyntaxKind::Heading(*level),
        BlockKind::CodeBlock(info) => SyntaxKind::CodeBlock {
            fenced: info.fenced,
            language: info.language.clone(),
        },
        BlockKind::Rule => SyntaxKind::Rule,
        BlockKind::Table => SyntaxKind::Table,
        BlockKind::Html => SyntaxKind::Html,
        BlockKind::Image(info) => SyntaxKind::Image {
            url: info.url.clone(),
        },
        BlockKind::FrontMatter => SyntaxKind::FrontMatter,
    }
}

fn row_span(row: &TableRowData) -> Option<Range<usize>> {
    let first = row.cells.first()?;
    let last = row.cells.last()?;
    Some(first.range.start..last.range.end)
}

/// Trim the construct's leading and trailing delimiter runs off its span.
fn inner_content(span: &Range<usize>, markers: &[Range<usize>]) -> Range<usize> {
    let mut start = span.start;
    let mut end = span.end;
    if let Some(marker) = markers
        .iter()
        .find(|marker| marker.start == span.start)
        .filter(|marker| marker.end <= span.end)
    {
        start = marker.end;
    }
    if let Some(marker) = markers
        .iter()
        .find(|marker| marker.end == span.end)
        .filter(|marker| marker.start >= start)
    {
        end = marker.start;
    }
    if start <= end {
        start..end
    } else {
        span.clone()
    }
}

fn contains(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

fn rank(kind: MarkerKind) -> u8 {
    match kind {
        MarkerKind::Strong => 0,
        MarkerKind::Emphasis => 1,
        MarkerKind::Strikethrough => 2,
        MarkerKind::Highlight => 3,
        MarkerKind::Code => 4,
        MarkerKind::Math => 5,
        MarkerKind::Link => 6,
        MarkerKind::Image => 7,
    }
}

impl Block {
    /// Source range of the node: the block range, or the image syntax for a
    /// block that is only an image.
    fn span(&self) -> Range<usize> {
        match &self.kind {
            BlockKind::Image(info) => info.source.clone(),
            _ => self.range.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parse;

    fn tree(source: &str) -> SyntaxTree {
        SyntaxTree::build(source, &parse(source))
    }

    fn kinds(source: &str, byte: usize) -> Vec<&'static str> {
        let tree = tree(source);
        tree.path_at(byte)
            .iter()
            .map(|&index| tree.node(index).unwrap().kind.name())
            .collect()
    }

    #[test]
    fn block_roots_cover_the_document_in_order() {
        let source =
            "# Head\n\npara\n\n```rust\ncode\n```\n\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let tree = tree(source);
        let roots: Vec<_> = tree
            .roots()
            .iter()
            .map(|&index| tree.node(index).unwrap())
            .collect();
        let names: Vec<_> = roots.iter().map(|node| node.kind.name()).collect();
        assert_eq!(
            names,
            vec!["heading", "paragraph", "code block", "rule", "table"]
        );
        assert!(roots.iter().all(|node| node.depth == 0));
        assert!(roots.iter().all(|node| node.parent.is_none()));
        // Every root span is inside the source and ordered.
        let mut previous = 0;
        for root in &roots {
            assert!(root.span.start >= previous);
            assert!(root.span.end <= source.len());
            previous = root.span.start;
        }
    }

    #[test]
    fn inline_nodes_nest_by_containment() {
        let source = "x **a *b* c** y\n";
        let byte = source.find('b').unwrap();
        assert_eq!(kinds(source, byte), vec!["emphasis", "strong", "paragraph"]);
        let tree = tree(source);
        let path = tree.path_at(byte);
        let strong = &tree.node(path[1]).unwrap();
        assert_eq!(strong.kind, SyntaxKind::Strong);
        assert_eq!(&source[strong.content.clone()], "a *b* c");
        assert_eq!(strong.markers.len(), 2);
    }

    #[test]
    fn links_expose_their_destination() {
        let source = "see [the text](https://example.com/x) now\n";
        let byte = source.find("text").unwrap();
        let tree = tree(source);
        let path = tree.path_at(byte);
        let link = tree.node(path[0]).unwrap();
        assert_eq!(
            link.kind,
            SyntaxKind::Link {
                url: Some("https://example.com/x".to_owned())
            }
        );
        assert_eq!(&source[link.content.clone()], "the text");
    }

    #[test]
    fn code_and_math_content_skip_their_delimiters() {
        let source = "a `code` and $math$ here\n";
        let tree = tree(source);
        let code = tree.path_at(source.find("code").unwrap())[0];
        let code = tree.node(code).unwrap();
        assert_eq!(code.kind, SyntaxKind::Code);
        assert_eq!(&source[code.content.clone()], "code");

        let math = tree.path_at(source.find("math").unwrap())[0];
        let math = tree.node(math).unwrap();
        assert_eq!(math.kind, SyntaxKind::Math { display: false });
        assert_eq!(&source[math.content.clone()], "math");
    }

    #[test]
    fn highlight_nodes_keep_their_delimiters() {
        let source = "a ==marked== b\n";
        let tree = tree(source);
        let index = tree.path_at(source.find("marked").unwrap())[0];
        let node = tree.node(index).unwrap();
        assert_eq!(node.kind, SyntaxKind::Highlight);
        assert_eq!(&source[node.content.clone()], "marked");
        assert_eq!(node.markers.len(), 2);
        assert_eq!(&source[node.markers[0].clone()], "==");
    }

    #[test]
    fn tables_expose_rows_and_cells() {
        let source = "| a | b |\n|---|---|\n| 1 | 2 |\n";
        let tree = tree(source);
        let byte = source.find('2').unwrap();
        let path: Vec<_> = tree
            .path_at(byte)
            .iter()
            .map(|&index| tree.node(index).unwrap().clone())
            .collect();
        let names: Vec<_> = path.iter().map(|node| node.kind.name()).collect();
        assert_eq!(names, vec!["table cell", "table row", "table"]);
        assert_eq!(path[0].kind, SyntaxKind::TableCell { header: false });
        assert_eq!(path[1].kind, SyntaxKind::TableRow { header: false });
        assert_eq!(&source[path[0].span.clone()], "2");
        // The header row is marked.
        let head = tree.path_at(source.find('a').unwrap());
        assert_eq!(
            tree.node(head[1]).unwrap().kind,
            SyntaxKind::TableRow { header: true }
        );
    }

    #[test]
    fn list_items_carry_their_marker_and_task_state() {
        let source = "- [x] done\n";
        let tree = tree(source);
        let root = tree.node(tree.roots()[0]).unwrap();
        assert_eq!(root.kind, SyntaxKind::Paragraph);
        let marker = root.list.as_ref().unwrap();
        assert_eq!(marker.checked, Some(true));
        assert_eq!(marker.depth, 1);
        assert_eq!(&source[marker.source.clone()], "- [x] ");
        // Inline nodes inside the item inherit the block's list metadata is
        // intentionally not duplicated; the block root carries it.
    }

    #[test]
    fn a_caret_inside_the_construct_belongs_to_it() {
        let source = "a **b** c\n";
        let tree = tree(source);
        let inside = source.find('b').unwrap();
        let node = tree.node(tree.node_at(inside).unwrap()).unwrap();
        assert_eq!(node.kind, SyntaxKind::Strong);
        // On the right edge the caret is outside the construct, exactly like
        // the projection's reveal rule.
        let edge = source.find("** c").unwrap() + 2;
        let node = tree.node(tree.node_at(edge).unwrap()).unwrap();
        assert_eq!(node.kind, SyntaxKind::Paragraph);
    }

    #[test]
    fn blank_separator_lines_have_no_node() {
        let source = "a\n\n\nb\n";
        let tree = tree(source);
        let byte = source.find("\n\n").unwrap() + 1;
        assert!(tree.node_at(byte).is_none());
    }

    #[test]
    fn an_empty_document_has_no_nodes() {
        let tree = tree("");
        assert!(tree.nodes().is_empty());
        assert!(tree.roots().is_empty());
        assert!(tree.node_at(0).is_none());
    }
}
