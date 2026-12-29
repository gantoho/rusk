//! The find/replace session over the canonical source.
//!
//! The shell draws the bar and routes keystrokes, but what the session holds —
//! the query, its matches in source bytes, which match Enter acts on and what
//! Replace does — is the same in every shell, so it lives here. Matches are
//! recomputed from the document, never cached across revisions.

use core::transaction::EditKind;
use core::{Document, Selection, Transaction};

use crate::TextField;

/// Which control of the find bar owns the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    None,
    Find,
    Replace,
}

/// A find/replace session with the matches of its query.
///
/// The open/closed decision stays in the shell: an open session owns the find
/// bar and, usually, the keyboard.
#[derive(Clone, Debug)]
pub struct Find {
    pub query: TextField,
    pub replace: TextField,
    pub focus: Field,
    pub show_replace: bool,
    /// Match only when the case agrees, off by default.
    pub case_sensitive: bool,
    /// Byte ranges of every match, in source order.
    pub matches: Vec<(usize, usize)>,
    /// Index into `matches` that Enter and Replace act on.
    pub current: usize,
    /// Document revision the matches were computed for.
    revision: u64,
}

impl Find {
    #[must_use]
    pub fn new(query: String, replace: bool) -> Self {
        let mut query = TextField::new(query);
        if replace {
            query.move_to(0, false);
        } else {
            query.select_all();
        }
        Self {
            query,
            replace: TextField::default(),
            focus: if replace { Field::Replace } else { Field::Find },
            show_replace: replace,
            case_sensitive: false,
            matches: Vec::new(),
            current: 0,
            revision: 0,
        }
    }

    /// Re-focus an open bar, showing the replacement row when asked.
    pub fn open(&mut self, replace: bool) {
        self.show_replace |= replace;
        self.focus = if replace { Field::Replace } else { Field::Find };
        match self.focus {
            Field::Find => self.query.select_all(),
            Field::Replace => self.replace.select_all(),
            Field::None => {}
        }
    }

    /// Whether the matches were computed before the document last changed.
    #[must_use]
    pub fn stale(&self, doc: &Document) -> bool {
        self.revision != doc.revision()
    }

    /// Forget the matches when the document itself is replaced.
    ///
    /// The ranges belong to the old source even when the new document starts
    /// at the same revision, so the revision check alone cannot spot them.
    pub fn detach(&mut self) {
        self.focus = Field::None;
        self.matches.clear();
        self.current = 0;
        self.revision = u64::MAX;
    }

    /// Recompute the matches of the query and keep `current` in range.
    pub fn sync(&mut self, doc: &Document) {
        self.matches = doc
            .find_all(self.query.text(), self.case_sensitive)
            .into_iter()
            .map(|range| (range.start, range.end))
            .collect();
        self.revision = doc.revision();
        if self.matches.is_empty() {
            self.current = 0;
        } else if self.current >= self.matches.len() {
            self.current = self.matches.len() - 1;
        }
    }

    /// The byte range of the match Enter acts on.
    #[must_use]
    pub fn current_range(&self) -> Option<(usize, usize)> {
        self.matches.get(self.current).copied()
    }

    /// The selection that lands on the current match.
    #[must_use]
    pub fn selection(&self) -> Option<Selection> {
        self.current_range()
            .map(|(start, end)| Selection::new(start, end))
    }

    /// Append typed or pasted text to `field`.
    ///
    /// Only the query decides the matches, so only a query edit re-runs the
    /// search; replacement text can be typed while the highlights stay put.
    pub fn insert(&mut self, doc: &Document, field: Field, text: &str) {
        match field {
            Field::Find => {
                self.query.insert(text);
                self.current = 0;
                self.sync(doc);
            }
            Field::Replace => {
                self.replace.insert(text);
            }
            Field::None => {}
        }
    }

    /// Delete the last character of the focused field.
    pub fn backspace(&mut self, doc: &Document) {
        match self.focus {
            Field::Find => {
                self.query.delete_backward();
                self.current = 0;
                self.sync(doc);
            }
            Field::Replace => {
                self.replace.delete_backward();
            }
            Field::None => {}
        }
    }

    /// Flip case-sensitive matching and start over from the first match.
    pub fn toggle_case(&mut self, doc: &Document) {
        self.case_sensitive = !self.case_sensitive;
        self.current = 0;
        self.sync(doc);
    }

    /// Show or hide the replacement row, keeping the keyboard on a live field.
    pub fn toggle_replace(&mut self) {
        self.show_replace = !self.show_replace;
        if !self.show_replace && self.focus == Field::Replace {
            self.focus = Field::Find;
        }
    }

    /// Move to the next (or previous) match, wrapping at the ends. Returns
    /// whether the session holds a match to select.
    pub fn step(&mut self, forward: bool) -> bool {
        let len = self.matches.len();
        if len == 0 {
            return false;
        }
        self.current = if forward {
            (self.current + 1) % len
        } else {
            (self.current + len - 1) % len
        };
        true
    }

    /// Replace the current match. Returns whether the document changed.
    pub fn replace_current(&mut self, doc: &mut Document) -> bool {
        let Some((start, end)) = self.current_range() else {
            return false;
        };
        let changed = doc.apply_transaction(Transaction::replace(
            start..end,
            self.replace.text().to_owned(),
            EditKind::Replace,
        ));
        self.sync(doc);
        changed
    }

    /// Replace every match and return how many were replaced.
    pub fn replace_all(&mut self, doc: &mut Document) -> usize {
        let count = doc.replace_all(self.query.text(), self.replace.text(), self.case_sensitive);
        self.sync(doc);
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_with(text: &str) -> Document {
        let mut doc = Document::default();
        doc.insert_text(text, EditKind::Insert);
        doc
    }

    #[test]
    fn typing_a_query_finds_every_match() {
        let doc = doc_with("one two one\nthree one");
        let mut find = Find::new(String::new(), false);
        find.insert(&doc, Field::Find, "one");
        assert_eq!(find.matches.len(), 3);
        assert_eq!(find.matches[0], (0, 3));
        assert_eq!(find.current, 0);
    }

    #[test]
    fn case_matching_follows_the_toggle() {
        let doc = doc_with("One one ONE");
        let mut find = Find::new("one".to_owned(), false);
        find.sync(&doc);
        assert_eq!(find.matches.len(), 3);
        find.toggle_case(&doc);
        assert_eq!(find.matches.len(), 1);
        assert_eq!(find.current_range(), Some((4, 7)));
    }

    #[test]
    fn stepping_wraps_in_both_directions() {
        let doc = doc_with("a a a");
        let mut find = Find::new("a".to_owned(), false);
        find.sync(&doc);
        assert!(find.step(true));
        assert_eq!(find.current, 1);
        assert!(find.step(false));
        assert_eq!(find.current, 0);
        assert!(find.step(false));
        assert_eq!(find.current, 2, "wraps to the last match");
        assert!(find.selection().is_some());
    }

    #[test]
    fn an_empty_session_has_nowhere_to_step() {
        let doc = doc_with("nothing here");
        let mut find = Find::new("missing".to_owned(), false);
        find.sync(&doc);
        assert!(!find.step(true));
        assert!(find.selection().is_none());
    }

    #[test]
    fn replacing_the_current_match_moves_the_highlights() {
        let mut doc = doc_with("cat dog cat");
        let mut find = Find::new("cat".to_owned(), true);
        find.sync(&doc);
        find.insert(&doc, Field::Replace, "fox");
        assert_eq!(doc.text(), "cat dog cat", "replacement text is pending");
        assert!(find.replace_current(&mut doc));
        assert_eq!(doc.text(), "fox dog cat");
        assert_eq!(find.matches.len(), 1);
        assert_eq!(find.current_range(), Some((8, 11)));
    }

    #[test]
    fn replace_all_counts_and_clears_the_matches() {
        let mut doc = doc_with("cat dog cat");
        let mut find = Find::new("cat".to_owned(), true);
        find.sync(&doc);
        find.insert(&doc, Field::Replace, "fox");
        assert_eq!(find.replace_all(&mut doc), 2);
        assert_eq!(doc.text(), "fox dog fox");
        assert!(find.matches.is_empty(), "the query is gone");
    }

    #[test]
    fn a_document_edit_makes_the_matches_stale() {
        let doc = doc_with("one");
        let mut find = Find::new("one".to_owned(), false);
        find.sync(&doc);
        assert!(!find.stale(&doc));
        let mut doc = doc;
        doc.insert_text(" one", EditKind::Insert);
        assert!(find.stale(&doc));
    }

    #[test]
    fn hiding_the_replacement_row_returns_the_keyboard_to_the_query() {
        let mut find = Find::new(String::new(), true);
        assert_eq!(find.focus, Field::Replace);
        find.toggle_replace();
        assert_eq!(find.focus, Field::Find);
    }
}
