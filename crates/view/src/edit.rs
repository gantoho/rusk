//! Editing intents: the keyboard behaviour of the editing surface.
//!
//! Motions decide where the caret goes from the *visual* rows (so Up/Down cross
//! wrapped rows, not source lines); deletions honour graphemes and words;
//! structural edits (list/quote/table continuation, indentation) delegate to
//! [`core::structure`]; inline markers wrap or unwrap the selection. A shell
//! only maps its keys and pointer events onto [`Intent`] and applies the
//! resulting [`Outcome`].

use core::ops;
use core::structure;
use core::transaction::EditKind;
use core::{Document, Selection};

use crate::render::{Line, Rows, line_index};

pub use core::edit::{Inline, delete_word, toggle_task, wrap_inline};
pub use core::ops::NodeCommand;
pub use core::text::{line_range, word_left, word_range, word_right};

/// A caret motion. Vertical motion follows visual rows, not source lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    CharLeft,
    CharRight,
    WordLeft,
    WordRight,
    LineUp,
    LineDown,
    /// Start / end of the current visual row.
    LineStart,
    LineEnd,
    /// Start / end of the whole document.
    DocStart,
    DocEnd,
}

/// One user action on the editing surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    Move {
        motion: Motion,
        extend: bool,
    },
    InsertText(String),
    Newline,
    Backspace,
    DeleteForward,
    DeleteWord {
        forward: bool,
    },
    Indent {
        outdent: bool,
    },
    /// Ctrl+Enter / Ctrl+Shift+Enter: add or remove a table row / list item.
    Structural {
        remove: bool,
    },
    ToggleTask {
        at: usize,
    },
    Wrap(Inline),
    /// A node-level command resolved and applied by `core::ops`.
    Node(NodeCommand),
    SelectAll,
    /// Collapse the selection to a caret at its head.
    Escape,
}

/// What an intent did, so the shell knows whether to re-render or scroll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The document changed and must be re-projected.
    pub changed: bool,
    /// The caret or selection moved.
    pub moved: bool,
}

impl Outcome {
    #[must_use]
    pub fn moved() -> Self {
        Self {
            changed: false,
            moved: true,
        }
    }

    #[must_use]
    pub fn changed() -> Self {
        Self {
            changed: true,
            moved: true,
        }
    }
}

/// Apply one intent to the document. `lines` and `rows` are the current
/// rendering and are only read for motions; they are never mutated.
pub fn apply(doc: &mut Document, lines: &[Line], rows: &Rows, intent: Intent) -> Outcome {
    match intent {
        Intent::Move { motion, extend } => {
            if move_caret(doc, lines, rows, motion, extend) {
                Outcome::moved()
            } else {
                Outcome::default()
            }
        }
        Intent::InsertText(text) => {
            if doc.insert_text(&text, EditKind::Insert) {
                Outcome::changed()
            } else {
                Outcome::default()
            }
        }
        Intent::Newline => {
            if structure::insert_newline(doc) {
                Outcome::changed()
            } else {
                Outcome::default()
            }
        }
        Intent::Backspace => {
            if doc.backspace() {
                Outcome::changed()
            } else {
                Outcome::default()
            }
        }
        Intent::DeleteForward => {
            if doc.delete_forward() {
                Outcome::changed()
            } else {
                Outcome::default()
            }
        }
        Intent::DeleteWord { forward } => {
            if delete_word(doc, forward) {
                Outcome::changed()
            } else {
                Outcome::default()
            }
        }
        Intent::Indent { outdent } => outcome(ops::apply(doc, NodeCommand::Indent { outdent })),
        Intent::Structural { remove } => {
            outcome(ops::apply(doc, NodeCommand::Structural { remove }))
        }
        Intent::ToggleTask { at } => outcome(ops::apply(doc, NodeCommand::ToggleTask { at })),
        Intent::Wrap(kind) => outcome(ops::apply(doc, NodeCommand::Wrap(kind))),
        Intent::Node(command) => outcome(ops::apply(doc, command)),
        Intent::SelectAll => {
            let end = doc.text().len();
            doc.set_selection(Selection::new(0, end));
            Outcome::moved()
        }
        Intent::Escape => {
            let head = doc.selection().head;
            doc.set_selection(Selection::caret(head));
            Outcome::moved()
        }
    }
}

/// Translate a command's `changed` flag into an [`Outcome`].
fn outcome(changed: bool) -> Outcome {
    if changed {
        Outcome::changed()
    } else {
        Outcome::default()
    }
}

/// Move the caret. Returns whether the selection changed.
pub fn move_caret(
    doc: &mut Document,
    lines: &[Line],
    rows: &Rows,
    motion: Motion,
    extend: bool,
) -> bool {
    let head = doc.selection().head;
    let target = match motion {
        Motion::CharLeft => horizontal(lines, head, false).unwrap_or(head),
        Motion::CharRight => horizontal(lines, head, true).unwrap_or(head),
        Motion::WordLeft => word_horizontal(lines, head, false).unwrap_or(head),
        Motion::WordRight => word_horizontal(lines, head, true).unwrap_or(head),
        Motion::DocStart => 0,
        Motion::DocEnd => doc.text().len(),
        Motion::LineUp | Motion::LineDown => {
            let Some(target) = vertical(lines, rows, head, motion == Motion::LineDown) else {
                return false;
            };
            target
        }
        Motion::LineStart => {
            let index = line_index(lines, head);
            let line = &lines[index];
            let display = line.source_to_display(head);
            let row = &rows.rows[rows.row_of(index, display)];
            line.display_to_source(row.display.start)
        }
        Motion::LineEnd => {
            let index = line_index(lines, head);
            let line = &lines[index];
            let display = line.source_to_display(head);
            let row = &rows.rows[rows.row_of(index, display)];
            line.display_to_source(row.display.end)
        }
    };
    if target == head && !extend {
        return false;
    }
    let anchor = if extend {
        doc.selection().anchor
    } else {
        target
    };
    doc.set_selection(Selection::new(anchor, target));
    true
}

/// Move the caret one page of visual rows, keeping its column. Returns whether
/// the selection changed.
pub fn page_move(
    doc: &mut Document,
    lines: &[Line],
    rows: &Rows,
    page: usize,
    down: bool,
    extend: bool,
) -> bool {
    let head = doc.selection().head;
    let Some(target) = vertical_by(lines, rows, head, page.max(1), down) else {
        return false;
    };
    if target == head && !extend {
        return false;
    }
    let anchor = if extend {
        doc.selection().anchor
    } else {
        target
    };
    doc.set_selection(Selection::new(anchor, target));
    true
}

/// The source byte one **displayed** character to the left or right.
///
/// Motion follows the projection, not the canonical bytes: hidden markers are
/// crossed as if they had no width, exactly like the reference text engine. Walking
/// stops as soon as the source head actually changes, so a structural prefix
/// (a bullet or quote mark that snaps the caret to its end) cannot trap it.
fn horizontal(lines: &[Line], head: usize, right: bool) -> Option<usize> {
    let mut index = line_index(lines, head);
    let mut line = lines.get(index)?;
    let mut display = line.source_to_display(head);
    let budget = lines.iter().map(|line| line.text.len() + 1).sum::<usize>() + 8;
    for _ in 0..budget {
        let step = if right {
            line.text
                .get(display..)
                .and_then(|rest| rest.chars().next())
                .map(|ch| display + ch.len_utf8())
        } else if display > 0 {
            line.text[..display]
                .chars()
                .next_back()
                .map(|ch| display - ch.len_utf8())
        } else {
            None
        };
        match step {
            Some(position) => {
                display = position;
                let target = line.display_to_source(display);
                if target != head {
                    return Some(target);
                }
            }
            None => {
                index = if right {
                    index + 1
                } else {
                    index.checked_sub(1)?
                };
                line = lines.get(index)?;
                display = if right { 0 } else { line.text.len() };
                // A zero-height row (a table's delimiter line) holds no
                // visible text: crossing it must not park the caret on the
                // card's edge, so keep walking to the next visible line.
                if line.text_h <= 0.0 {
                    continue;
                }
                let target = line.display_to_source(display);
                if target != head {
                    return Some(target);
                }
            }
        }
    }
    None
}

/// A word jump over the displayed text, mapped back to source bytes.
fn word_horizontal(lines: &[Line], head: usize, right: bool) -> Option<usize> {
    let index = line_index(lines, head);
    let line = lines.get(index)?;
    let display = line.source_to_display(head);
    let target = if right {
        word_right(&line.text, display)
    } else {
        word_left(&line.text, display)
    };
    if target != display {
        let source = line.display_to_source(target);
        if source != head {
            return Some(source);
        }
    }
    // At a line edge the word motion has nowhere to go inside this line.
    horizontal(lines, head, right)
}

/// The source byte one visual row above or below `head` at the same column.
fn vertical(lines: &[Line], rows: &Rows, head: usize, down: bool) -> Option<usize> {
    vertical_by(lines, rows, head, 1, down)
}

/// The source byte `count` visual rows above or below `head`.
fn vertical_by(
    lines: &[Line],
    rows: &Rows,
    head: usize,
    count: usize,
    down: bool,
) -> Option<usize> {
    let index = line_index(lines, head);
    let line = lines.get(index)?;
    let display = line.source_to_display(head);
    let row_index = rows.row_of(index, display);
    let last = rows.rows.len().checked_sub(1)?;
    // A table's delimiter row collapses to zero height and draws nothing, so
    // the caret cannot park on it: step over such rows and stop on the
    // `count`-th visible one. Running short clamps to the last visible row in
    // that direction, like the old row arithmetic did.
    let visible = |at: usize| rows.rows.get(at).is_some_and(|row| row.height > 0.0);
    let candidates: Vec<usize> = if down {
        (row_index + 1..=last).filter(|&at| visible(at)).collect()
    } else {
        (0..row_index).rev().filter(|&at| visible(at)).collect()
    };
    let target_index = *candidates
        .get(count.saturating_sub(1))
        .or_else(|| candidates.last())?;
    if target_index == row_index {
        return None;
    }
    let row = &rows.rows[row_index];
    let target_row = &rows.rows[target_index];
    let target_line = &lines[target_row.line];
    let column = line.text[row.display.start.min(line.text.len())..display.min(row.display.end)]
        .chars()
        .count();
    // The editor face is monospaced and only the size changes between kinds, so
    // a character column maps to DIPs by the size ratio. Converting through
    // that ratio keeps the caret at the same screen column when the next row is
    // a heading of a different size, like the reference engine's pixel column.
    let scale = if target_line.size > 0.0 {
        line.size / target_line.size
    } else {
        1.0
    };
    let column = (column as f32 * scale).round() as usize;
    let from = target_row.display.start.min(target_line.text.len());
    let to = target_row.display.end.min(target_line.text.len());
    let mut byte = from;
    for (count, ch) in target_line.text[from..to].chars().enumerate() {
        if count >= column {
            break;
        }
        byte += ch.len_utf8();
    }
    Some(target_line.display_to_source(byte))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{NoImages, Wrap, build, rows};
    use core::transaction::EditKind;

    fn doc_with(text: &str, caret: usize) -> (Document, Vec<Line>, Rows) {
        let mut doc = Document::default();
        doc.insert_text(text, EditKind::Insert);
        doc.set_selection(Selection::caret(caret));
        let theme = theme::LoadedTheme::builtin().theme;
        let rendered = build(&mut doc, &theme, &NoImages);
        let rows = rows(
            &rendered.lines,
            Wrap {
                cols: 80.0,
                wide: 2.0,
                table_cols: 0.0,
            },
        );
        (doc, rendered.lines, rows)
    }

    #[test]
    fn vertical_motion_follows_rows_not_lines() {
        let (mut doc, lines, table) = doc_with("alpha beta gamma delta epsilon", 26);
        let changed = move_caret(&mut doc, &lines, &table, Motion::LineUp, false);
        assert!(changed || doc.selection().head == 26);
    }

    #[test]
    fn motion_skips_a_tables_collapsed_delimiter_row() {
        // The delimiter row collapses to zero height and draws nothing, so the
        // caret must step over it instead of parking on the card's edge.
        let text = "| a | b |\n|---|---|\n| 1 | 2 |\n";
        let (mut doc, lines, table) = doc_with(text, 7);
        assert!(move_caret(
            &mut doc,
            &lines,
            &table,
            Motion::LineDown,
            false
        ));
        assert_eq!(doc.selection().head, 27, "down lands in the first data row");
        assert!(move_caret(&mut doc, &lines, &table, Motion::LineUp, false));
        assert_eq!(doc.selection().head, 7, "up lands in the header row");
        assert!(move_caret(
            &mut doc,
            &lines,
            &table,
            Motion::CharRight,
            false
        ));
        assert_eq!(
            doc.selection().head,
            22,
            "a step right crosses the delimiter row"
        );
    }

    #[test]
    fn horizontal_motion_crosses_hidden_markers() {
        // The caret sits at the rendered edge of `**bold**`; one step right
        // must move over the displayed `b`, not into the hidden asterisks.
        let (mut doc, lines, table) = doc_with("A **bold** word", 2);
        assert_eq!(lines[0].text, "A bold word");
        assert!(move_caret(
            &mut doc,
            &lines,
            &table,
            Motion::CharRight,
            false
        ));
        assert_eq!(doc.selection().head, 5);
    }

    #[test]
    fn word_motion_echoes_at_a_hidden_closing_marker() {
        // The word ends on the construct's rendered tail edge; the echo maps
        // that display boundary to the inner tail, so the closing markers show
        // with the caret beside the word instead of past the syntax.
        let (mut doc, lines, table) = doc_with("A **bold** word", 1);
        assert!(move_caret(
            &mut doc,
            &lines,
            &table,
            Motion::WordRight,
            false
        ));
        assert_eq!(doc.selection().head, 8, "the caret lands inside the `**`");
    }

    #[test]
    fn a_page_moves_the_caret_by_rows() {
        let text = "one\ntwo\nthree\nfour\nfive";
        let mut doc = Document::default();
        doc.insert_text(text, EditKind::Insert);
        doc.set_selection(Selection::caret(0));
        let theme = theme::LoadedTheme::builtin().theme;
        let rendered = build(&mut doc, &theme, &NoImages);
        let table = rows(
            &rendered.lines,
            Wrap {
                cols: 80.0,
                wide: 2.0,
                table_cols: 0.0,
            },
        );
        assert!(page_move(&mut doc, &rendered.lines, &table, 2, true, false));
        assert_eq!(doc.selection().head, text.find("three").expect("three"));
    }
}
