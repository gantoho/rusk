//! Structural edits that depend on Markdown meaning.
//!
//! Enter in a rendered list or quote must continue (or exit) the construct,
//! Ctrl+Enter extends a table row or list item, Ctrl+Shift+Enter removes one,
//! and Tab indents every selected line. These decide from the parsed blocks and
//! the source bytes, so they belong here rather than in a platform shell.

use crate::markdown::{Block, BlockKind, ParsedDocument, PrefixKind};
use crate::nodes::{line_of, line_starts, segment};
use crate::{Document, Edit, EditKind, Selection, Transaction};

/// Insert a newline at the caret, continuing a list or blockquote line.
///
/// Rendered lists and quotes hide their source markers, so plain Enter must add
/// the next marker itself; otherwise the "new line" would silently leave the
/// list or quote. An empty item or quote line exits it instead.
pub fn insert_newline(doc: &mut Document) -> bool {
    let head = doc.selection().head;
    enum Next {
        Insert(String),
        ClearPrefix(usize),
        /// Enter inside a rendered table adds a row rather than splitting the
        /// source row (which would corrupt the table).
        TableRow,
        /// Enter on a freshly typed, still-unclosed fence opener completes the
        /// block with a blank content line and its closer.
        CloseFence(char, usize),
    }

    let (next, line_start) = {
        let (text, parsed) = doc.text_and_parsed();
        let starts = line_starts(text);
        let caret_line = line_of(&starts, head);
        let line_start = starts[caret_line];
        let line_end = line_start
            + text[line_start..]
                .find('\n')
                .unwrap_or(text.len() - line_start);

        let opener = if head == line_end {
            block_at_caret(text, parsed, head).and_then(|block| {
                let opening_line = line_of(&starts, block.range.start);
                let last_line = line_of(&starts, block.range.end.saturating_sub(1));
                // An unclosed fence is demoted to a literal paragraph by the
                // parser, so this decides from the raw line: only a fence that
                // is the block's whole content is completed.
                (opening_line == caret_line && last_line == caret_line)
                    .then(|| fence_line(&text[line_start..line_end]))
                    .flatten()
            })
        } else {
            None
        };
        if let Some((fence, count)) = opener {
            (Next::CloseFence(fence, count), line_start)
        } else {
            let next = match block_at_caret(text, parsed, head) {
                Some(block)
                    if block.list_marker.is_some()
                        && !matches!(
                            &block.kind,
                            BlockKind::CodeBlock(_) | BlockKind::Table | BlockKind::FrontMatter
                        )
                        && line_start <= block.content.start =>
                {
                    let prefix_end = block.content.start.min(line_end);
                    if text[prefix_end..line_end].trim().is_empty() {
                        Next::ClearPrefix(prefix_end)
                    } else {
                        Next::Insert(format!(
                            "\n{}",
                            next_list_prefix(&text[line_start..prefix_end])
                        ))
                    }
                }
                Some(block) if block.quote_depth > 0 => {
                    let line = &text[line_start..line_end];
                    let prefix_len = quote_prefix_len(line);
                    if prefix_len > 0 && line[prefix_len..].trim().is_empty() {
                        Next::ClearPrefix(line_start + prefix_len)
                    } else {
                        Next::Insert(format!("\n{}", "> ".repeat(block.quote_depth)))
                    }
                }
                Some(block) if matches!(&block.kind, BlockKind::Table) => Next::TableRow,
                _ => {
                    // An empty quote line (`> `) belongs to no block, so the quote
                    // arm above never sees it. Enter there should still exit the
                    // quote by clearing the marker instead of adding a plain line.
                    let line = &text[line_start..line_end];
                    let prefix_len = quote_prefix_len(line);
                    if prefix_len > 0 && line[prefix_len..].trim().is_empty() {
                        Next::ClearPrefix(line_start + prefix_len)
                    } else {
                        Next::Insert("\n".to_owned())
                    }
                }
            };
            (next, line_start)
        }
    };

    let changed = match next {
        Next::Insert(insertion) => {
            let caret = head + insertion.len();
            doc.apply_transaction(Transaction::new(
                vec![Edit::replace(head..head, insertion)],
                Selection::caret(caret),
                EditKind::Structural,
            ))
        }
        Next::ClearPrefix(end) => doc.apply_transaction(Transaction::new(
            vec![Edit::delete(line_start..end)],
            Selection::caret(line_start),
            EditKind::Structural,
        )),
        Next::TableRow => return extend_block(doc),
        Next::CloseFence(fence, count) => {
            let closer = fence.to_string().repeat(count.max(3));
            doc.apply_transaction(Transaction::new(
                vec![Edit::replace(head..head, format!("\n\n{closer}"))],
                Selection::caret(head + 1),
                EditKind::Structural,
            ))
        }
    };
    doc.set_typing_line(None);
    changed
}

/// Commit a fence line that is still being typed once the caret has left it.
///
/// A freshly typed opener stays literal until it is clear the user is done with
/// it; leaving the line means the block is real, so a closer is appended to
/// keep it from pairing with an unrelated fence below.
pub fn commit_typing_line(doc: &mut Document) {
    let Some(line) = doc.typing_line() else {
        return;
    };
    // Read the fence state first: the text borrow must end before the typing
    // flag is cleared, so everything needed later is owned here.
    let decision = {
        let text = doc.text();
        let head = doc.selection().head.min(text.len());
        let caret_line_start = text[..head].rfind('\n').map_or(0, |i| i + 1);
        let Some(rest) = text.get(line..) else {
            doc.set_typing_line(None);
            return;
        };
        let line_end = line + rest.find('\n').unwrap_or(rest.len());
        let Some((fence, count)) = fence_line(&text[line..line_end]) else {
            doc.set_typing_line(None);
            return;
        };
        if caret_line_start == line {
            // Still editing the fence line itself; keep it literal.
            None
        } else {
            Some((line_end, fence, count))
        }
    };
    let Some((line_end, fence, count)) = decision else {
        return;
    };
    doc.set_typing_line(None);

    let selection = doc.selection();
    let (text, parsed) = doc.text_and_parsed();
    let starts = line_starts(text);
    let opening_line = line_of(&starts, line);
    let Some(block) = parsed.blocks.iter().find(|block| {
        matches!(&block.kind, BlockKind::CodeBlock(_))
            && line_of(&starts, block.range.start) == opening_line
    }) else {
        return;
    };
    let fences = block
        .prefix
        .iter()
        .filter(|prefix| prefix.kind == PrefixKind::Fence)
        .count();
    // Another fence opener inside the body means this block was closed by an
    // unrelated, distant fence rather than by its own closer.
    let nested = text[block.content.clone()]
        .split('\n')
        .any(|body| fence_line(body).is_some());
    if fences >= 2 && !nested {
        return;
    }

    let closer = fence.to_string().repeat(count.max(3));
    let insertion = format!("\n{closer}");
    let shift = insertion.len();
    let anchor = if selection.anchor >= line_end {
        selection.anchor + shift
    } else {
        selection.anchor
    };
    let head = if selection.head >= line_end {
        selection.head + shift
    } else {
        selection.head
    };
    doc.apply_transaction(Transaction::new(
        vec![Edit::replace(line_end..line_end, insertion)],
        Selection::new(anchor, head),
        EditKind::Structural,
    ));
}

/// Keep an empty fence's closing line on its own line when typing starts.
///
/// In a two-line empty block (` ```lang ` / ` ``` `) the first character would
/// otherwise land at the start of the closing fence, turning it into
/// ` ```langhello ` / ` ``` `. Insert the text plus a newline instead, with the
/// caret right after the text.
pub fn normalize_empty_code_insertion(doc: &mut Document, transaction: Transaction) -> Transaction {
    let [edit] = transaction.edits.as_slice() else {
        return transaction;
    };
    if edit.range.start != edit.range.end
        || edit.replacement.is_empty()
        || edit.replacement.ends_with('\n')
    {
        return transaction;
    }
    let at = edit.range.start;
    let parsed = doc.parsed();
    let empty_fence = parsed.blocks.iter().any(|block| {
        matches!(&block.kind, BlockKind::CodeBlock(_))
            && block.content.start == at
            && block.content.end == at
            && block
                .prefix
                .iter()
                .any(|prefix| prefix.kind == PrefixKind::Fence && prefix.range.start == at)
    });
    if !empty_fence {
        return transaction;
    }
    Transaction::new(
        vec![Edit::replace(at..at, format!("{}\n", edit.replacement))],
        Selection::caret(at + edit.replacement.len()),
        transaction.kind,
    )
}

/// Insert a new table row or list item after the caret's line.
///
/// Rendered tables and lists never expose their raw source, so this maps the
/// structural line straight into the document instead of asking the user to
/// switch to source mode.
pub fn extend_block(doc: &mut Document) -> bool {
    enum Target {
        Table {
            columns: usize,
            delimiter_line: usize,
        },
        List {
            prefix: String,
        },
    }

    let (target, caret_line) = {
        let head = doc.selection().head;
        let (text, parsed) = doc.text_and_parsed();
        let starts = line_starts(text);
        let caret_line = line_of(&starts, head);
        let target = block_at_caret(text, parsed, head).and_then(|block| match &block.kind {
            BlockKind::Table => {
                let columns = block
                    .table
                    .as_ref()
                    .map(|table| {
                        table
                            .rows
                            .iter()
                            .map(|row| row.cells.len())
                            .max()
                            .unwrap_or(0)
                    })
                    .unwrap_or(0)
                    .max(1);
                Some(Target::Table {
                    columns,
                    delimiter_line: line_of(&starts, block.range.start) + 1,
                })
            }
            _ => {
                block.list_marker.as_ref()?;
                let prefix_end = block.content.start.min(text.len());
                let prefix_start = text[..prefix_end].rfind('\n').map_or(0, |i| i + 1);
                Some(Target::List {
                    prefix: next_list_prefix(&text[prefix_start..prefix_end]),
                })
            }
        });
        (target, caret_line)
    };

    let Some(target) = target else {
        return false;
    };

    let (text, starts) = {
        let text = doc.text();
        (text.to_owned(), line_starts(text))
    };
    let (line, line_text, caret_offset) = match target {
        Target::Table {
            columns,
            delimiter_line,
        } => {
            // A row inserted above the delimiter row would not be part of the
            // table, so clamp the insertion point to the delimiter.
            (
                caret_line.max(delimiter_line),
                format!("|{}", "  |".repeat(columns)),
                2,
            )
        }
        Target::List { prefix } => {
            let offset = prefix.len();
            (caret_line, prefix, offset)
        }
    };

    let (insert_at, insertion, caret) = match starts.get(line + 1).copied() {
        Some(next) => (next, format!("{line_text}\n"), next + caret_offset),
        None => (
            text.len(),
            format!("\n{line_text}"),
            text.len() + 1 + caret_offset,
        ),
    };

    let changed = doc.apply_transaction(Transaction::new(
        vec![Edit::replace(insert_at..insert_at, insertion)],
        Selection::caret(caret),
        EditKind::Structural,
    ));
    doc.set_typing_line(None);
    changed
}

/// Remove the table row or list item at the caret.
///
/// Table rows are removed line by line, with the header and delimiter rows
/// protected. A list item removes its whole leaf block, marker included.
pub fn remove_structural_line(doc: &mut Document) -> bool {
    let head = doc.selection().head;
    let range = {
        let (text, parsed) = doc.text_and_parsed();
        let head = head.min(text.len());
        let line_start = text[..head].rfind('\n').map_or(0, |index| index + 1);
        let line_end = text[line_start..]
            .find('\n')
            .map_or(text.len(), |offset| line_start + offset);
        let starts = line_starts(text);

        let Some(block) = block_at_caret(text, parsed, head) else {
            return false;
        };
        if matches!(&block.kind, BlockKind::Table) {
            let row =
                line_of(&starts, line_start).saturating_sub(line_of(&starts, block.range.start));
            if row <= 1 {
                return false; // keep the header and the delimiter row
            }
            (line_start, (line_end + 1).min(text.len()))
        } else if block.list_marker.is_some()
            && !matches!(
                &block.kind,
                BlockKind::CodeBlock(_) | BlockKind::Table | BlockKind::FrontMatter
            )
        {
            // The leaf block's range starts after the marker, so remove whole
            // source lines: from the marker line to the block's last line.
            let first_line = line_of(&starts, block.range.start);
            let last_byte = block.range.end.saturating_sub(1).max(block.range.start);
            let last_line = line_of(&starts, last_byte);
            let start = starts[first_line];
            let last_start = starts[last_line];
            let end = text[last_start..]
                .find('\n')
                .map_or(text.len(), |offset| last_start + offset + 1);
            (start, end)
        } else {
            return false;
        }
    };
    let (start, end) = range;
    if start >= end {
        return false;
    }
    let changed = doc.apply_transaction(Transaction::new(
        vec![Edit::replace(start..end, String::new())],
        Selection::caret(start),
        EditKind::Structural,
    ));
    doc.set_typing_line(None);
    changed
}

/// The two-space unit Tab inserts.
const INDENT: &str = "  ";

/// The edit that indents or outdents every line the selection touches.
///
/// A caret indents the line it sits on. When a range ends exactly at the start
/// of the following line, that line is left alone: it is not part of what the
/// user selected.
pub fn indent_transaction(text: &str, selection: Selection, outdent: bool) -> Option<Transaction> {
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

/// The block whose node owns the caret's line, if any.
///
/// Blank separator lines are owned by no node, which is what keeps Enter on a
/// blank line from continuing a list or quote above it.
fn block_at_caret<'a>(text: &str, parsed: &'a ParsedDocument, head: usize) -> Option<&'a Block> {
    let map = segment(text, parsed);
    let index = map.active(head)?;
    parsed.blocks.get(map.nodes[index].block)
}

/// The fence run that opens a line, if the line is a fenced-code opener: at
/// least three backticks or tildes, optionally followed by an info string that
/// does not itself contain the fence character.
pub fn fence_line(line: &str) -> Option<(char, usize)> {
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

/// The byte length of a line's leading blockquote markers (`> ` repeats).
fn quote_prefix_len(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut index = 0;
    loop {
        let spaces_start = index;
        while index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'>' {
            return spaces_start;
        }
        index += 1;
        if index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
            index += 1;
        }
        if index >= bytes.len() {
            return index;
        }
    }
}

/// The marker for the next sibling item: the same bullet/prefix, with an
/// ordered number incremented.
fn next_list_prefix(prefix: &str) -> String {
    // The marker may sit behind blockquote markers (`> 1. `), so find the
    // first digit run followed by `.` or `)` instead of looking at the start.
    let Some(start) = prefix
        .char_indices()
        .find(|(_, c)| c.is_ascii_digit())
        .map(|(index, _)| index)
    else {
        return prefix.to_owned();
    };
    let digits = prefix[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .count();
    let after = &prefix[start + digits..];
    if !after.starts_with('.') && !after.starts_with(')') {
        return prefix.to_owned();
    }
    let number: u64 = prefix[start..start + digits].parse().unwrap_or(0);
    format!("{}{}{}", &prefix[..start], number + 1, after)
}

/// Where `position` lands after every edit strictly before it is applied.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_list_prefix_increments_ordered_markers() {
        assert_eq!(next_list_prefix("- "), "- ");
        assert_eq!(next_list_prefix("  1. "), "  2. ");
        assert_eq!(next_list_prefix("12) "), "13) ");
        assert_eq!(next_list_prefix("> 1. "), "> 2. ");
        assert_eq!(next_list_prefix("> > 9) "), "> > 10) ");
    }

    #[test]
    fn enter_continues_a_list() {
        let mut doc = Document::from_text("- one\n");
        doc.set_selection(Selection::caret(5));
        assert!(insert_newline(&mut doc));
        assert_eq!(doc.text(), "- one\n- \n");
    }

    #[test]
    fn enter_continues_a_quote() {
        let mut doc = Document::from_text("> quoted\n");
        doc.set_selection(Selection::caret(8));
        assert!(insert_newline(&mut doc));
        assert_eq!(doc.text(), "> quoted\n> \n");
    }

    #[test]
    fn enter_on_an_empty_item_exits_the_list() {
        let mut doc = Document::from_text("- \n");
        doc.set_selection(Selection::caret(2));
        assert!(insert_newline(&mut doc));
        assert_eq!(doc.text(), "\n");
    }

    #[test]
    fn enter_on_an_empty_quote_line_exits_the_quote() {
        // `> ` is not owned by any block, so this must be handled by the line
        // itself rather than the block lookup.
        let mut doc = Document::from_text("> quoted\n> \n");
        doc.set_selection(Selection::caret(11));
        assert!(insert_newline(&mut doc));
        assert_eq!(doc.text(), "> quoted\n\n");
    }

    #[test]
    fn enter_closes_a_freshly_typed_fence() {
        let mut doc = Document::from_text("```rust");
        doc.set_selection(Selection::caret(7));
        assert!(insert_newline(&mut doc));
        assert_eq!(doc.text(), "```rust\n\n```");
        assert_eq!(doc.selection().head, 8);
    }

    #[test]
    fn ctrl_enter_adds_a_list_item() {
        let mut doc = Document::from_text("- one\n");
        doc.set_selection(Selection::caret(3));
        assert!(extend_block(&mut doc));
        assert_eq!(doc.text(), "- one\n- \n");
    }

    #[test]
    fn ctrl_enter_adds_a_table_row() {
        let source = "| a | b |\n| - | - |\n| 1 | 2 |\n";
        let mut doc = Document::from_text(source);
        let head = doc.text().find('1').expect("first cell");
        doc.set_selection(Selection::caret(head));
        assert!(extend_block(&mut doc));
        assert!(
            doc.text().contains("\n|  |  |\n"),
            "new empty row: {:?}",
            doc.text()
        );
    }

    #[test]
    fn ctrl_shift_enter_removes_a_table_row() {
        let source = "| a | b |\n| - | - |\n| 1 | 2 |\n| 3 | 4 |\n";
        let mut doc = Document::from_text(source);
        let head = doc.text().find('3').expect("cell");
        doc.set_selection(Selection::caret(head));
        assert!(remove_structural_line(&mut doc));
        assert!(!doc.text().contains("| 3 | 4 |"), "{:?}", doc.text());
        assert!(doc.text().contains("| 1 | 2 |"), "{:?}", doc.text());
    }

    #[test]
    fn ctrl_shift_enter_keeps_the_table_header() {
        let source = "| a | b |\n| - | - |\n| 1 | 2 |\n";
        let mut doc = Document::from_text(source);
        doc.set_selection(Selection::caret(2));
        assert!(!remove_structural_line(&mut doc));
        assert_eq!(doc.text(), source);
    }

    #[test]
    fn ctrl_shift_enter_removes_a_list_item() {
        let mut doc = Document::from_text("- one\n- two\n- three\n");
        let head = doc.text().find("two").expect("item");
        doc.set_selection(Selection::caret(head));
        assert!(remove_structural_line(&mut doc));
        assert_eq!(doc.text(), "- one\n- three\n");
    }

    #[test]
    fn tab_indents_and_shift_tab_outdents_every_selected_line() {
        let mut doc = Document::from_text("alpha\nbeta\n");
        doc.set_selection(Selection::new(0, 11));
        let transaction = indent_transaction(doc.text(), doc.selection(), false).expect("indent");
        assert!(doc.apply_transaction(transaction));
        assert_eq!(doc.text(), "  alpha\n  beta\n");

        let transaction = indent_transaction(doc.text(), doc.selection(), true).expect("outdent");
        assert!(doc.apply_transaction(transaction));
        assert_eq!(doc.text(), "alpha\nbeta\n");
    }
}
