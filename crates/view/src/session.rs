//! Editor pointer gestures: the click and drag policy of the text surface.
//!
//! A shell turns platform events into a byte under the pointer and calls this
//! state machine. Word/line selection, shift-extend, ctrl+click links and the
//! drag flag therefore behave identically in every UI backend; timing and the
//! platform system double-click interval are inputs, not hidden globals.
//!
//! Scrolling, hit-testing pixels and opening URLs stay in the shell: they need
//! the platform.

use std::time::{Duration, Instant};

use core::{Document, Selection};

use crate::edit::{line_range, word_range};

/// Platform inputs for one press on the text.
#[derive(Clone, Copy, Debug)]
pub struct PressOptions {
    pub shift: bool,
    pub ctrl: bool,
    /// The press landed on a link label's hit box.
    pub over_link: bool,
    pub now: Instant,
    /// The system double-click interval.
    pub interval: Duration,
}

/// What the press did, so the shell can run its platform side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    /// The caret moved to the pressed byte.
    Caret,
    /// A word, line or shift-extended range was selected; a drag may follow.
    Range,
    /// Ctrl+click on a link label: the shell owns opening the destination.
    OpenLink(String),
    /// Nothing happened (a ctrl+click that resolved to no link).
    Ignored,
}

/// Click streak and drag state of the editing surface.
#[derive(Debug, Default)]
pub struct Session {
    last_press: Option<(Instant, usize, u8)>,
    dragging: bool,
}

impl Session {
    #[must_use]
    pub fn dragging(&self) -> bool {
        self.dragging
    }

    /// A release, focus loss or UI interaction ends the drag.
    pub fn release(&mut self) {
        self.dragging = false;
    }

    /// Forget the click streak, so the next press starts a fresh one.
    pub fn reset_streak(&mut self) {
        self.last_press = None;
    }

    /// Handle a press on the byte under the pointer.
    ///
    /// Repeated presses on the same byte inside `interval` select the word and
    /// then the line; shift extends from the selection anchor; ctrl+click on a
    /// link asks the shell to open it without moving the caret.
    pub fn press(&mut self, doc: &mut Document, byte: usize, options: PressOptions) -> Press {
        let byte = byte.min(doc.text().len());
        if options.ctrl && options.over_link {
            self.last_press = None;
            return match core::markdown::link_at(doc.text(), byte) {
                Some(url) => Press::OpenLink(url),
                None => Press::Ignored,
            };
        }
        if options.shift {
            self.last_press = None;
            let anchor = doc.selection().anchor;
            doc.set_selection(Selection::new(anchor, byte));
            self.dragging = true;
            return Press::Range;
        }
        let count = match self.last_press {
            Some((at, previous, count))
                if previous == byte && options.now.duration_since(at) < options.interval =>
            {
                count.saturating_add(1).min(3)
            }
            _ => 1,
        };
        self.last_press = Some((options.now, byte, count));
        if count > 1 {
            let text = doc.text();
            let range = if count == 2 {
                word_range(text, byte)
            } else {
                line_range(text, byte)
            };
            doc.set_selection(Selection::new(range.start, range.end));
            self.dragging = true;
            return Press::Range;
        }
        doc.set_selection(Selection::caret(byte));
        self.dragging = true;
        Press::Caret
    }

    /// Extend the selection while dragging. Returns whether it moved.
    pub fn drag(&mut self, doc: &mut Document, byte: usize) -> bool {
        if !self.dragging {
            return false;
        }
        let byte = byte.min(doc.text().len());
        let anchor = doc.selection().anchor;
        let selection = Selection::new(anchor, byte);
        if doc.selection() == selection {
            return false;
        }
        doc.set_selection(selection);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::transaction::EditKind;

    fn doc(text: &str) -> Document {
        let mut doc = Document::default();
        doc.insert_text(text, EditKind::Insert);
        doc.set_selection(Selection::caret(0));
        doc
    }

    fn options(now: Instant, shift: bool, ctrl: bool, over_link: bool) -> PressOptions {
        PressOptions {
            shift,
            ctrl,
            over_link,
            now,
            interval: Duration::from_millis(500),
        }
    }

    #[test]
    fn a_plain_press_places_the_caret_and_starts_a_drag() {
        let mut doc = doc("hello world");
        let mut session = Session::default();
        let now = Instant::now();
        assert_eq!(
            session.press(&mut doc, 3, options(now, false, false, false)),
            Press::Caret
        );
        assert_eq!(doc.selection().head, 3);
        assert!(session.dragging());
    }

    #[test]
    fn repeated_presses_select_word_then_line() {
        let source = "one two\nthree\n";
        let mut doc = doc(source);
        let mut session = Session::default();
        let now = Instant::now();
        let at = source.find("two").unwrap();
        session.press(&mut doc, at, options(now, false, false, false));
        assert_eq!(
            session.press(&mut doc, at, options(now, false, false, false)),
            Press::Range
        );
        assert_eq!(doc.selection_text(), "two");
        session.press(&mut doc, at, options(now, false, false, false));
        assert_eq!(doc.selection_text(), "one two");
    }

    #[test]
    fn a_slow_second_press_starts_a_new_caret() {
        let source = "one two";
        let mut doc = doc(source);
        let mut session = Session::default();
        let now = Instant::now();
        let at = source.find("two").unwrap();
        session.press(&mut doc, at, options(now, false, false, false));
        let later = now + Duration::from_millis(900);
        assert_eq!(
            session.press(&mut doc, at, options(later, false, false, false)),
            Press::Caret
        );
        assert!(doc.selection().is_caret());
    }

    #[test]
    fn shift_press_extends_from_the_anchor() {
        let mut doc = doc("abcdef");
        doc.set_selection(Selection::caret(1));
        let mut session = Session::default();
        let now = Instant::now();
        assert_eq!(
            session.press(&mut doc, 4, options(now, true, false, false)),
            Press::Range
        );
        assert_eq!(doc.selection().range(), 1..4);
        assert!(session.dragging());
    }

    #[test]
    fn ctrl_click_on_a_link_reports_the_destination_without_moving_the_caret() {
        let source = "see [label](https://example.com) here";
        let mut doc = doc(source);
        doc.set_selection(Selection::caret(0));
        let mut session = Session::default();
        let now = Instant::now();
        let at = source.find("label").unwrap();
        assert_eq!(
            session.press(&mut doc, at, options(now, false, true, true)),
            Press::OpenLink("https://example.com".to_owned())
        );
        assert_eq!(doc.selection().head, 0);
        assert!(!session.dragging());
    }

    #[test]
    fn ctrl_click_without_a_link_is_ignored() {
        let mut doc = doc("plain");
        let mut session = Session::default();
        let now = Instant::now();
        assert_eq!(
            session.press(&mut doc, 2, options(now, false, true, true)),
            Press::Ignored
        );
        assert!(!session.dragging());
    }

    #[test]
    fn dragging_extends_the_selection_until_released() {
        let mut doc = doc("abcdef");
        let mut session = Session::default();
        let now = Instant::now();
        session.press(&mut doc, 1, options(now, false, false, false));
        assert!(session.drag(&mut doc, 5));
        assert_eq!(doc.selection().range(), 1..5);
        session.release();
        assert!(!session.drag(&mut doc, 2));
        assert_eq!(doc.selection().range(), 1..5);
    }
}
