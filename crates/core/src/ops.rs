//! Node commands: one uniform surface for operations on Markdown constructs.
//!
//! The shell never assembles Markdown text itself. It asks [`context`] what
//! block the caret is in, offers the matching commands, and calls [`apply`].
//! Every command builds a [`Transaction`], so node operations share the same
//! undo, save and dirty rules as typing.
//!
//! This is the "different kinds of nodes, one management" layer: the set of
//! available commands is derived from the parse, not hard-coded per UI.

use std::ops::Range;

use crate::edit::{self, Inline};
use crate::markdown::{Block, PrefixKind, parse};
use crate::structure;
use crate::syntax::{SyntaxKind, SyntaxTree};
use crate::transaction::{Edit, EditKind, Transaction};
use crate::{Document, Selection};

/// A structural operation on the node under the caret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeCommand {
    /// Turn the current block into an ATX heading of the given level, or back
    /// into a plain block when `None`.
    SetHeading(Option<u8>),
    /// H1 → plain, H2 → H1, …; a plain block becomes H1.
    PromoteHeading,
    /// H1 → H2, … up to H6; a plain block becomes H1.
    DemoteHeading,
    /// Remove the delimiter runs of the inline construct under the caret.
    Unwrap,
    /// Toggle the task box at or after `at` (click coordinates live in bytes).
    ToggleTask {
        at: usize,
    },
    /// Wrap or unwrap the selection in an inline marker.
    Wrap(Inline),
    Indent {
        outdent: bool,
    },
    /// Add or remove a structural line (table row, list item, …).
    Structural {
        remove: bool,
    },
}

/// What the caret's block is, for menus and command gating.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockContext {
    pub kind: SyntaxKind,
    /// Current ATX level (`None` for a plain block).
    pub heading: Option<u8>,
    /// Task state when the block is a task item.
    pub task: Option<bool>,
    pub list_depth: usize,
    pub quote_depth: usize,
    /// The heading uses a setext underline instead of an ATX run.
    pub setext: bool,
}

/// Describe the block under the caret, if any.
///
/// Blank separator lines have no block, so they report `None` and no commands.
/// The syntax node is the single source of block facts: heading level, task
/// state, list and quote depth, and the setext form all come from it.
#[must_use]
pub fn context(doc: &Document) -> Option<BlockContext> {
    let text = doc.text();
    let parsed = parse(text);
    let tree = SyntaxTree::build(text, &parsed);
    let root = *tree.path_at(doc.selection().head).last()?;
    let node = tree.node(root)?;
    Some(BlockContext {
        kind: node.kind.clone(),
        heading: node.heading_level(),
        task: node.task(),
        list_depth: node.list_depth(),
        quote_depth: node.quote_depth,
        setext: node.setext,
    })
}

/// The innermost inline construct under the caret, if any.
#[must_use]
pub fn inline_at(doc: &Document) -> Option<SyntaxKind> {
    let text = doc.text();
    let parsed = parse(text);
    let tree = SyntaxTree::build(text, &parsed);
    let node = tree.node(tree.node_at(doc.selection().head)?)?;
    node.kind.is_inline().then(|| node.kind.clone())
}

/// Apply a node command. Returns whether the document changed.
pub fn apply(doc: &mut Document, command: NodeCommand) -> bool {
    match command {
        NodeCommand::SetHeading(level) => set_heading(doc, level),
        NodeCommand::PromoteHeading => {
            let level = context(doc).and_then(|context| context.heading);
            set_heading(
                doc,
                match level {
                    Some(1) => None,
                    Some(level) => Some(level - 1),
                    None => Some(1),
                },
            )
        }
        NodeCommand::DemoteHeading => {
            let level = context(doc).and_then(|context| context.heading);
            set_heading(doc, Some(level.map_or(1, |level| (level + 1).min(6))))
        }
        NodeCommand::Unwrap => unwrap_inline(doc),
        NodeCommand::ToggleTask { at } => edit::toggle_task(doc, at),
        NodeCommand::Wrap(kind) => edit::wrap_inline(doc, kind),
        NodeCommand::Indent { outdent } => {
            let text = doc.text().to_owned();
            structure::indent_transaction(&text, doc.selection(), outdent)
                .is_some_and(|transaction| doc.apply_transaction(transaction))
        }
        NodeCommand::Structural { remove } => {
            if remove {
                structure::remove_structural_line(doc)
            } else {
                structure::extend_block(doc)
            }
        }
    }
}

fn set_heading(doc: &mut Document, level: Option<u8>) -> bool {
    let Some(level) = level.map(|level| level.clamp(1, 6)) else {
        return clear_heading(doc);
    };
    let text = doc.text().to_owned();
    let Some(block) = containing_block(&text, doc.selection().head) else {
        return false;
    };
    let marker = format!("{} ", "#".repeat(usize::from(level)));
    let setext = block
        .prefix
        .iter()
        .find(|prefix| prefix.kind == PrefixKind::HeadingUnderline);

    if let Some(underline) = setext {
        if level <= 2 {
            let bar = if level == 1 { "===" } else { "---" };
            let raw = &text[underline.range.clone()];
            if raw.trim() == bar {
                return false;
            }
            let suffix = line_ending(raw);
            return commit(
                doc,
                vec![Edit::replace(
                    underline.range.clone(),
                    format!("{bar}{suffix}"),
                )],
            );
        }
        // Levels 3-6 have no setext form: drop the underline and use ATX.
        return commit(
            doc,
            vec![
                Edit::insert(block.content.start, marker),
                Edit::delete(underline.range.clone()),
            ],
        );
    }

    let mut edits = Vec::new();
    if let Some(closing) = atx_closing(&block, &text) {
        edits.push(Edit::delete(closing));
    }
    match atx_opening(&block) {
        Some(opening) if heading_text(&text, &opening) == marker.as_str() => return false,
        Some(opening) => edits.push(Edit::replace(opening, marker)),
        None => edits.push(Edit::insert(block.content.start, marker)),
    }
    commit(doc, edits)
}

fn clear_heading(doc: &mut Document) -> bool {
    let text = doc.text().to_owned();
    let Some(block) = containing_block(&text, doc.selection().head) else {
        return false;
    };
    if block.heading_level().is_none() {
        return false;
    }
    let mut edits = Vec::new();
    if let Some(underline) = block
        .prefix
        .iter()
        .find(|prefix| prefix.kind == PrefixKind::HeadingUnderline)
    {
        edits.push(Edit::delete(underline.range.clone()));
    }
    if let Some(opening) = atx_opening(&block) {
        edits.push(Edit::delete(opening));
    }
    if let Some(closing) = atx_closing(&block, &text) {
        edits.push(Edit::delete(closing));
    }
    commit(doc, edits)
}

fn unwrap_inline(doc: &mut Document) -> bool {
    let text = doc.text().to_owned();
    let parsed = parse(&text);
    let tree = SyntaxTree::build(&text, &parsed);
    let Some(index) = tree.node_at(doc.selection().head) else {
        return false;
    };
    let Some(node) = tree.node(index) else {
        return false;
    };
    if !node.kind.is_inline() || node.markers.is_empty() {
        return false;
    }
    let edits: Vec<Edit> = node
        .markers
        .iter()
        .map(|marker| Edit::delete(marker.clone()))
        .collect();
    commit(doc, edits)
}

/// The block whose range contains `byte`.
fn containing_block(text: &str, byte: usize) -> Option<Block> {
    parse(text)
        .blocks
        .into_iter()
        .find(|block| block.range.start <= byte && byte < block.range.end)
}

fn atx_opening(block: &Block) -> Option<Range<usize>> {
    block
        .prefix
        .iter()
        .find(|prefix| {
            prefix.kind == PrefixKind::Heading && prefix.range.end <= block.content.start
        })
        .map(|prefix| prefix.range.clone())
}

fn atx_closing(block: &Block, text: &str) -> Option<Range<usize>> {
    // The parser leaves a multi-hash closing run (`## title ##`) inside the
    // block content, so the closing sequence is derived from the line itself:
    // trailing spaces, then a run of `#`, then the whitespace separating it
    // from the text.
    let line_end = block.range.start
        + text
            .get(block.range.clone())?
            .trim_end_matches(['\n', '\r'])
            .len();
    let line = text.get(block.range.start..line_end)?;
    let trimmed = line.trim_end_matches([' ', '\t']);
    let hash_run = trimmed.trim_end_matches('#');
    if hash_run.len() == trimmed.len() {
        return None;
    }
    let before = &trimmed[..hash_run.len()];
    if !(before.ends_with(' ') || before.ends_with('\t')) {
        return None;
    }
    Some(block.range.start + before.trim_end_matches([' ', '\t']).len()..line_end)
}

fn heading_text<'a>(text: &'a str, range: &Range<usize>) -> &'a str {
    text.get(range.clone()).unwrap_or("")
}

fn line_ending(text: &str) -> &'static str {
    if text.ends_with("\r\n") {
        "\r\n"
    } else if text.ends_with('\n') {
        "\n"
    } else {
        ""
    }
}

fn commit(doc: &mut Document, mut edits: Vec<Edit>) -> bool {
    edits.retain(|edit| !edit.is_noop());
    if edits.is_empty() {
        return false;
    }
    edits.sort_by_key(|edit| edit.range.start);
    let selection = doc.selection();
    let anchor = map_offset(selection.anchor, &edits);
    let head = map_offset(selection.head, &edits);
    let transaction = Transaction::new(edits, Selection::new(anchor, head), EditKind::Structural);
    doc.apply_transaction(transaction)
}

/// Map a byte offset in the before-text through a sorted edit list.
///
/// A position on an edit's edge moves past the replacement, so the caret
/// follows an inserted heading marker instead of staying in front of it.
fn map_offset(position: usize, edits: &[Edit]) -> usize {
    let mut shift: isize = 0;
    for edit in edits {
        if position < edit.range.start {
            break;
        }
        if position <= edit.range.end {
            return (edit.range.start as isize + edit.replacement.len() as isize + shift) as usize;
        }
        shift += edit.replacement.len() as isize - edit.removed_len() as isize;
    }
    (position as isize + shift).max(0) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_with(text: &str, caret: usize) -> Document {
        let mut doc = Document::default();
        doc.insert_text(text, EditKind::Insert);
        doc.set_selection(Selection::caret(caret));
        doc
    }

    #[test]
    fn context_describes_the_caret_block() {
        let source = "## Title\n\ntext\n\n- [x] task\n";
        let doc = doc_with(source, source.find("Title").unwrap());
        let ctx = context(&doc).unwrap();
        assert_eq!(ctx.kind, SyntaxKind::Heading(2));
        assert_eq!(ctx.heading, Some(2));
        assert!(!ctx.setext);

        let doc = doc_with(source, source.find("task").unwrap());
        let ctx = context(&doc).unwrap();
        assert_eq!(ctx.kind, SyntaxKind::Paragraph);
        assert_eq!(ctx.task, Some(true));
        assert_eq!(ctx.list_depth, 1);
    }

    #[test]
    fn context_reports_setext_and_quote_depth() {
        let source = "Title\n=====\n\n> quoted\n";
        let doc = doc_with(source, 2);
        let ctx = context(&doc).unwrap();
        assert_eq!(ctx.heading, Some(1));
        assert!(ctx.setext);

        let doc = doc_with(source, source.find("quoted").unwrap());
        let ctx = context(&doc).unwrap();
        assert_eq!(ctx.quote_depth, 1);
        assert_eq!(ctx.heading, None);
    }

    #[test]
    fn set_heading_inserts_replaces_and_clears() {
        let mut doc = doc_with("text\n", 2);
        assert!(apply(&mut doc, NodeCommand::SetHeading(Some(2))));
        assert_eq!(doc.text(), "## text\n");
        assert_eq!(doc.selection().head, 5);

        assert!(apply(&mut doc, NodeCommand::SetHeading(Some(3))));
        assert_eq!(doc.text(), "### text\n");

        assert!(apply(&mut doc, NodeCommand::SetHeading(None)));
        assert_eq!(doc.text(), "text\n");

        // Setting the same level again is a no-op.
        assert!(!apply(&mut doc, NodeCommand::SetHeading(None)));
    }

    #[test]
    fn heading_closing_hashes_are_removed() {
        let mut doc = doc_with("## title ##\n", 4);
        assert!(apply(&mut doc, NodeCommand::SetHeading(Some(1))));
        assert_eq!(doc.text(), "# title\n");
    }

    #[test]
    fn promote_and_demote_follow_the_level() {
        let mut doc = doc_with("# one\n", 3);
        assert!(apply(&mut doc, NodeCommand::PromoteHeading));
        assert_eq!(doc.text(), "one\n");
        assert!(apply(&mut doc, NodeCommand::DemoteHeading));
        assert_eq!(doc.text(), "# one\n");
        assert!(apply(&mut doc, NodeCommand::DemoteHeading));
        assert_eq!(doc.text(), "## one\n");
    }

    #[test]
    fn setext_headings_keep_or_convert_their_underline() {
        let mut doc = doc_with("Title\n=====\n", 2);
        assert!(apply(&mut doc, NodeCommand::SetHeading(Some(2))));
        assert_eq!(doc.text(), "Title\n---\n");

        let mut doc = doc_with("Title\n=====\n", 2);
        assert!(apply(&mut doc, NodeCommand::SetHeading(Some(4))));
        assert_eq!(doc.text(), "#### Title\n");

        let mut doc = doc_with("Title\n=====\n", 2);
        assert!(apply(&mut doc, NodeCommand::SetHeading(None)));
        assert_eq!(doc.text(), "Title\n");
    }

    #[test]
    fn heading_commands_do_not_touch_a_blank_line() {
        let mut doc = doc_with("a\n\nb\n", 2);
        assert!(!apply(&mut doc, NodeCommand::SetHeading(Some(1))));
        assert_eq!(doc.text(), "a\n\nb\n");
    }

    #[test]
    fn unwrap_removes_the_innermost_construct() {
        let mut doc = doc_with("a **bold** b\n", 5);
        assert_eq!(inline_at(&doc), Some(SyntaxKind::Strong));
        assert!(apply(&mut doc, NodeCommand::Unwrap));
        assert_eq!(doc.text(), "a bold b\n");
        assert_eq!(doc.selection().head, 3);
    }

    #[test]
    fn unwrap_outside_inline_syntax_is_a_no_op() {
        let mut doc = doc_with("plain text\n", 4);
        assert!(!apply(&mut doc, NodeCommand::Unwrap));
        assert_eq!(doc.text(), "plain text\n");
    }
}
