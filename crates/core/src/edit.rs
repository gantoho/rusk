//! Pure single-document edit transactions: word deletion, task boxes and
//! inline markers.
//!
//! Everything here builds a [`Transaction`] from source text and the selection
//! only, so every shell gets the same editing semantics. Visual rows, fonts and
//! key bindings live in the shells or in `view`, never here.

use crate::text::{word_left, word_right};
use crate::transaction::EditKind;
use crate::{Document, Edit, Selection, Transaction};

/// An inline marker toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inline {
    Bold,
    Italic,
    Link,
}

/// Delete a word (or the selection) in either direction.
pub fn delete_word(doc: &mut Document, forward: bool) -> bool {
    if !doc.selection().is_empty() {
        return doc.delete_selection(EditKind::Delete);
    }
    let head = doc.selection().head;
    let text = doc.text();
    if forward {
        let end = word_right(text, head);
        if end > head {
            doc.set_selection(Selection::new(head, end));
            return doc.delete_selection(EditKind::Delete);
        }
    } else {
        let start = word_left(text, head);
        if start < head {
            doc.set_selection(Selection::new(start, head));
            return doc.delete_selection(EditKind::Delete);
        }
    }
    false
}

/// Toggle a `[ ]` / `[x]` marker at or after `at` on its line.
///
/// A click lands on the item's rendered prefix rather than the marker itself,
/// so the marker is resolved from the line before toggling. The caret does not
/// move: toggling a box is not a text entry.
pub fn toggle_task(doc: &mut Document, at: usize) -> bool {
    let text = doc.text().to_owned();
    let at = at.min(text.len());
    let end = text[at..]
        .find('\n')
        .map_or(text.len(), |offset| at + offset);
    let Some(open) = text[at..end].find('[').map(|offset| at + offset) else {
        return false;
    };
    let Some(marker) = text.get(open..open + 3) else {
        return false;
    };
    let replacement = if marker == "[ ]" {
        "[x]"
    } else if marker.eq_ignore_ascii_case("[x]") {
        "[ ]"
    } else {
        return false;
    };
    let selection = doc.selection();
    let changed = doc.replace_range(open..open + 3, replacement, EditKind::Replace);
    if changed {
        doc.set_selection(selection);
    }
    changed
}

/// Wrap or unwrap the selection with an inline marker.
pub fn wrap_inline(doc: &mut Document, kind: Inline) -> bool {
    let text = doc.text().to_owned();
    let selection = doc.selection();
    inline_transaction(&text, selection, kind)
        .is_some_and(|transaction| doc.apply_transaction(transaction))
}

/// The edit that wraps the selection in an inline marker, or unwraps it when
/// the markers are already there.
#[must_use]
pub fn inline_transaction(text: &str, selection: Selection, kind: Inline) -> Option<Transaction> {
    let range = selection.range();

    if kind == Inline::Link {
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

    let marker = if kind == Inline::Bold { "**" } else { "*" };
    // `**bold**` ends and starts with a single `*` too, so italic must not
    // read a bold span as already wrapped.
    let doubled = text[..range.start].ends_with("**") || text[range.end..].starts_with("**");
    let wrapped = !selection.is_caret()
        && text[..range.start].ends_with(marker)
        && text[range.end..].starts_with(marker)
        && !(kind == Inline::Italic && doubled);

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
    fn deleting_a_word_removes_it() {
        let mut doc = doc_with("one two", 7);
        assert!(delete_word(&mut doc, false));
        assert_eq!(doc.text(), "one ");
    }

    #[test]
    fn inline_bold_wraps_and_unwraps() {
        let mut doc = doc_with("abc", 3);
        doc.set_selection(Selection::new(0, 3));
        assert!(wrap_inline(&mut doc, Inline::Bold));
        assert_eq!(doc.text(), "**abc**");
        doc.set_selection(Selection::new(2, 5));
        assert!(wrap_inline(&mut doc, Inline::Bold));
        assert_eq!(doc.text(), "abc");
    }

    #[test]
    fn a_task_marker_toggles() {
        let mut doc = doc_with("- [ ] job", 0);
        doc.set_selection(Selection::caret(7));
        // The click lands on the item prefix, and the caret must not move.
        assert!(toggle_task(&mut doc, 0));
        assert_eq!(doc.text(), "- [x] job");
        assert_eq!(doc.selection().head, 7);
    }
}
