//! Single-line text field model shared by the shell's inline editors.
//!
//! The editor surface is not the only place text is typed: the file filter,
//! find/replace bar, Git commit box, inline rename and theme-studio fields all
//! need the same caret, selection, deletion and clipboard rules. Keeping that
//! model here makes those controls behave like text fields instead of
//! append-only labels.

use std::ops::Range;

const UNDO_LIMIT: usize = 100;

#[derive(Clone, Debug)]
struct Snapshot {
    text: String,
    caret: usize,
    anchor: usize,
}

/// One editable line of text with a character-indexed caret and selection.
#[derive(Clone, Debug, Default)]
pub struct TextField {
    text: String,
    /// Caret position as a character index into `text`.
    caret: usize,
    /// Fixed end of the selection, also a character index. Equal to `caret`
    /// when nothing is selected.
    anchor: usize,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Consecutive insertions coalesce into one undo step until the caret or
    /// selection moves or another kind of edit happens.
    typing: bool,
}

impl TextField {
    /// A field containing `text`, with the caret at the end.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let end = text.chars().count();
        Self {
            text,
            caret: end,
            anchor: end,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
        }
    }

    /// A field with `anchor..caret` selected. Both indices are clamped.
    pub fn with_selection(text: impl Into<String>, anchor: usize, caret: usize) -> Self {
        let text = text.into();
        let len = text.chars().count();
        Self {
            text,
            caret: caret.min(len),
            anchor: anchor.min(len),
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
        }
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    #[must_use]
    pub fn caret(&self) -> usize {
        self.caret
    }

    #[must_use]
    pub fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Selected character range, smaller end first.
    #[must_use]
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    /// Byte offset of a character index, clamped to the string's end.
    #[must_use]
    pub fn byte_at(&self, chars: usize) -> usize {
        self.text
            .char_indices()
            .nth(chars)
            .map_or(self.text.len(), |(byte, _)| byte)
    }

    /// The selected text, or an empty slice when nothing is selected.
    #[must_use]
    pub fn selected_text(&self) -> &str {
        let range = self.selection();
        &self.text[self.byte_at(range.start)..self.byte_at(range.end)]
    }

    fn char_at(&self, byte: usize) -> usize {
        self.text[..byte.min(self.text.len())].chars().count()
    }

    fn byte_range(&self) -> Range<usize> {
        let range = self.selection();
        self.byte_at(range.start)..self.byte_at(range.end)
    }

    /// Replace the field with `text`, leaving the caret at the end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        *self = Self::new(text);
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            caret: self.caret,
            anchor: self.anchor,
        }
    }

    fn record(&mut self, coalesce: bool) {
        if coalesce && self.typing {
            self.redo.clear();
            return;
        }
        self.undo.push(self.snapshot());
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.typing = coalesce;
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.caret = snapshot.caret;
        self.anchor = snapshot.anchor;
        self.typing = false;
    }

    /// Undo the last edit run. Returns whether anything changed.
    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo.pop() else {
            return false;
        };
        let current = self.snapshot();
        self.redo.push(current);
        self.restore(snapshot);
        true
    }

    /// Redo the last undone edit run. Returns whether anything changed.
    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo.pop() else {
            return false;
        };
        let current = self.snapshot();
        self.undo.push(current);
        self.restore(snapshot);
        true
    }

    pub fn clear(&mut self) {
        self.set_text("");
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.char_count();
        self.typing = false;
    }

    /// Move the caret, optionally extending the selection.
    pub fn move_to(&mut self, to: usize, extend: bool) {
        self.caret = to.min(self.char_count());
        if !extend {
            self.anchor = self.caret;
        }
        self.typing = false;
    }

    pub fn move_left(&mut self, extend: bool) {
        if !extend && !self.selection().is_empty() {
            self.move_to(self.selection().start, false);
            return;
        }
        self.move_to(self.caret.saturating_sub(1), extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend && !self.selection().is_empty() {
            self.move_to(self.selection().end, false);
            return;
        }
        self.move_to(self.caret + 1, extend);
    }

    pub fn move_word_left(&mut self, extend: bool) {
        if !extend && !self.selection().is_empty() {
            self.move_to(self.selection().start, false);
            return;
        }
        let byte = self.byte_at(self.caret);
        let target = core::text::word_left(&self.text, byte);
        self.move_to(self.char_at(target), extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        if !extend && !self.selection().is_empty() {
            self.move_to(self.selection().end, false);
            return;
        }
        let byte = self.byte_at(self.caret);
        let target = core::text::word_right(&self.text, byte);
        self.move_to(self.char_at(target), extend);
    }

    pub fn move_home(&mut self, extend: bool) {
        self.move_to(0, extend);
    }

    pub fn move_end(&mut self, extend: bool) {
        self.move_to(self.char_count(), extend);
    }

    /// Replace the selection (or insert at the caret) with `text`.
    pub fn replace_selection(&mut self, text: &str) -> bool {
        let text = sanitize(text);
        let start = self.selection().start;
        let range = self.byte_range();
        let before = self.text[..range.start].to_owned();
        let after = self.text[range.end..].to_owned();
        let changed = text != self.text[range.clone()];
        if changed {
            self.record(!text.is_empty());
        }
        self.text = format!("{before}{text}{after}");
        self.caret = start + text.chars().count();
        self.anchor = self.caret;
        if !changed {
            self.typing = false;
        }
        changed
    }

    pub fn insert(&mut self, text: &str) -> bool {
        self.replace_selection(text)
    }

    pub fn delete_backward(&mut self) -> bool {
        if !self.selection().is_empty() {
            return self.replace_selection("");
        }
        if self.caret == 0 {
            return false;
        }
        self.record(false);
        let end = self.byte_at(self.caret);
        let start = self.byte_at(self.caret - 1);
        self.text.replace_range(start..end, "");
        self.caret -= 1;
        self.anchor = self.caret;
        self.typing = false;
        true
    }

    pub fn delete_forward(&mut self) -> bool {
        if !self.selection().is_empty() {
            return self.replace_selection("");
        }
        if self.caret >= self.char_count() {
            return false;
        }
        self.record(false);
        let start = self.byte_at(self.caret);
        let end = self.byte_at(self.caret + 1);
        self.text.replace_range(start..end, "");
        self.typing = false;
        true
    }

    pub fn delete_word_backward(&mut self) -> bool {
        if !self.selection().is_empty() {
            return self.replace_selection("");
        }
        if self.caret == 0 {
            return false;
        }
        self.record(false);
        let end = self.byte_at(self.caret);
        let start = core::text::word_left(&self.text, end);
        let start_char = self.char_at(start);
        self.text.replace_range(start..end, "");
        self.move_to(start_char, false);
        self.typing = false;
        true
    }

    pub fn delete_word_forward(&mut self) -> bool {
        if !self.selection().is_empty() {
            return self.replace_selection("");
        }
        let start = self.byte_at(self.caret);
        if start >= self.text.len() {
            return false;
        }
        self.record(false);
        let end = core::text::word_right(&self.text, start);
        self.text.replace_range(start..end, "");
        self.typing = false;
        true
    }

    /// Copy the selection to a new string; empty when nothing is selected.
    #[must_use]
    pub fn copy(&self) -> String {
        self.selected_text().to_owned()
    }

    /// Remove and return the selection; empty when nothing is selected.
    pub fn cut(&mut self) -> String {
        let range = self.byte_range();
        if range.is_empty() {
            return String::new();
        }
        self.record(false);
        let text = self.text[range.clone()].to_owned();
        let start = self.selection().start;
        self.text.replace_range(range, "");
        self.caret = start;
        self.anchor = start;
        self.typing = false;
        text
    }
}

/// Shell input is single-line: a pasted line break or tab becomes a space and
/// other control characters are dropped, so a field never grows a second line.
fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(' ');
            }
            '\n' | '\t' => out.push(' '),
            ch if ch.is_control() => {}
            ch => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_field_puts_the_caret_at_the_end() {
        let field = TextField::new("notes");
        assert_eq!(field.caret(), 5);
        assert_eq!(field.selection(), 5..5);
    }

    #[test]
    fn selection_is_replaced_and_the_caret_follows_the_insertion() {
        let mut field = TextField::new("alpha beta");
        field.move_to(10, false);
        field.move_word_left(true);
        assert_eq!(field.selection(), 6..10);
        assert_eq!(field.selected_text(), "beta");
        field.insert("gamma");
        assert_eq!(field.text(), "alpha gamma");
        assert_eq!(field.caret(), 11);
        assert_eq!(field.selected_text(), "");
    }

    #[test]
    fn arrow_keys_collapse_a_selection_at_its_near_edge() {
        let mut field = TextField::new("12345");
        field.move_to(1, false);
        field.move_to(4, true);
        field.move_left(false);
        assert_eq!(field.caret(), 1);
        field.move_to(1, false);
        field.move_to(4, true);
        field.move_right(false);
        assert_eq!(field.caret(), 4);
    }

    #[test]
    fn editing_is_unicode_scalar_safe() {
        let mut field = TextField::new("a中😀b");
        assert_eq!(field.caret(), 4);
        field.delete_backward();
        assert_eq!(field.text(), "a中😀");
        field.move_left(false);
        field.delete_backward();
        assert_eq!(field.text(), "a😀");
        field.delete_forward();
        assert_eq!(field.text(), "a");
    }

    #[test]
    fn ctrl_backspace_removes_the_previous_word() {
        let mut field = TextField::new("alpha beta  ");
        field.delete_word_backward();
        assert_eq!(field.text(), "alpha ");
        field.delete_word_backward();
        assert_eq!(field.text(), "");
    }

    #[test]
    fn pasted_line_breaks_become_spaces() {
        let mut field = TextField::new("");
        field.insert("one\r\ntwo\nthree\tfour");
        assert_eq!(field.text(), "one two three four");
    }

    #[test]
    fn cut_removes_the_selected_text_and_copy_leaves_it() {
        let mut field = TextField::new("one two");
        field.move_to(0, false);
        field.move_to(3, true);
        assert_eq!(field.copy(), "one");
        assert_eq!(field.cut(), "one");
        assert_eq!(field.text(), " two");
        assert_eq!(field.caret(), 0);
        assert_eq!(field.copy(), "");
    }

    #[test]
    fn typing_runs_undo_as_one_step_and_redo_restores_them() {
        let mut field = TextField::new("");
        field.insert("a");
        field.insert("bc");
        assert_eq!(field.text(), "abc");
        assert!(field.undo());
        assert_eq!(field.text(), "");
        assert!(field.redo());
        assert_eq!(field.text(), "abc");
        assert_eq!(field.caret(), 3);
        assert!(!field.redo());
    }

    #[test]
    fn moving_the_caret_starts_a_new_undo_step() {
        let mut field = TextField::new("");
        field.insert("x");
        field.move_left(false);
        field.insert("y");
        assert_eq!(field.text(), "yx");
        assert!(field.undo());
        assert_eq!(field.text(), "x");
        assert!(field.undo());
        assert_eq!(field.text(), "");
    }

    #[test]
    fn deletions_and_cut_can_be_undone() {
        let mut field = TextField::new("abc");
        field.delete_backward();
        assert_eq!(field.text(), "ab");
        assert!(field.undo());
        assert_eq!(field.text(), "abc");

        field.select_all();
        assert_eq!(field.cut(), "abc");
        assert_eq!(field.text(), "");
        assert!(field.undo());
        assert_eq!(field.text(), "abc");
    }
}
