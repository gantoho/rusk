//! The find & replace bar.
//!
//! `Ctrl+F` opens the bar with the current selection as the query, `Ctrl+H`
//! also reveals the replacement row, `F3` / `Shift+F3` step through the matches
//! and `Esc` closes it. The document stays the source of truth: every action
//! resolves against `Document::find_all` and is applied by the app as either a
//! selection move or a single transaction.

use std::ops::Range;

use iced::border::Radius;
use iced::keyboard::{Key, key};
use iced::widget::{button, column, container, row, text, text_input};
use iced::{Alignment, Border, Element, Length, Padding};

use crate::app::Message as AppMessage;
use crate::editor;
use crate::studio;
use crate::theme_ui::ui;
use core::Selection;

/// The widget id of the query field, shared with the focus operations.
pub const INPUT_ID: &str = "rusk-find-input";

/// The bar state: both fields and whether the replacement row is revealed.
#[derive(Debug, Clone, Default)]
pub struct State {
    pub query: String,
    pub replacement: String,
    pub show_replace: bool,
}

/// Actions emitted by the bar.
#[derive(Debug, Clone)]
pub enum Message {
    /// Open the bar; `replace` also reveals the replacement row.
    Open { replace: bool },
    /// Close the bar.
    Close,
    /// The query field changed.
    Query(String),
    /// The replacement field changed.
    Replacement(String),
    /// Show or hide the replacement row.
    ToggleReplace,
    /// Select the next match.
    Next,
    /// Select the previous match.
    Prev,
    /// Replace the selected match.
    ReplaceCurrent,
    /// Replace every match in one undoable step.
    ReplaceAll,
}

/// Global bindings for the bar, wired into the app's subscription. The bar's
/// own buttons and fields handle Enter and Esc themselves; this only sees what
/// the focused widget did not claim.
pub fn key_event(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<AppMessage> {
    let iced::event::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. }) =
        event
    else {
        return None;
    };
    match key {
        Key::Named(key::Named::F3) => Some(AppMessage::Find(if modifiers.shift() {
            Message::Prev
        } else {
            Message::Next
        })),
        Key::Named(key::Named::Escape) => Some(AppMessage::Find(Message::Close)),
        Key::Character(c) if modifiers.command() && c.eq_ignore_ascii_case("f") => {
            Some(AppMessage::Find(Message::Open { replace: false }))
        }
        Key::Character(c) if modifiers.command() && c.eq_ignore_ascii_case("h") => {
            Some(AppMessage::Find(Message::Open { replace: true }))
        }
        _ => None,
    }
}

/// The match the selection points at: an exact selection first, then a match
/// the caret touches, then the first match at or after the caret, then the
/// last one ending before the anchor. `None` only when there are no matches.
pub fn find_current(matches: &[Range<usize>], selection: Selection) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let range = selection.range();
    if let Some(index) = matches.iter().position(|found| *found == range) {
        return Some(index);
    }
    let head = selection.head;
    if let Some(index) = matches
        .iter()
        .position(|found| found.start <= head && head <= found.end)
    {
        return Some(index);
    }
    if let Some(index) = matches.iter().position(|found| found.start >= head) {
        return Some(index);
    }
    matches
        .iter()
        .rposition(|found| found.end <= selection.anchor)
        .or(Some(matches.len() - 1))
}

/// The match after `current`, wrapping to the first.
pub fn step_forward(current: Option<usize>, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        current.map_or(0, |index| (index + 1) % len)
    }
}

/// The match before `current`, wrapping to the last.
pub fn step_backward(current: Option<usize>, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        current.map_or(len - 1, |index| (index + len - 1) % len)
    }
}

/// The bar itself: the query row, plus the replacement row when it is open.
pub fn bar<'a>(state: &'a State, label: &str) -> Element<'a, Message> {
    let metrics = ui().metrics;
    let padding = metrics.content_padding_x;

    let query_row = row![
        text_input("查找", &state.query)
            .id(INPUT_ID)
            .on_input(Message::Query)
            .on_submit(Message::Next)
            .width(Length::Fixed(280.0))
            .padding(5)
            .size(11)
            .style(|_theme, status| studio::input_style(status, false)),
        // "3/12" or "无结果", kept wide so the buttons do not jump around.
        text(label.to_owned())
            .size(10)
            .color(ui().shell.muted)
            .width(Length::Fixed(64.0)),
        ghost("上一个", Message::Prev),
        ghost("下一个", Message::Next),
        ghost(
            if state.show_replace {
                "收起"
            } else {
                "替换"
            },
            Message::ToggleReplace,
        ),
        ghost("关闭", Message::Close),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let mut content = column![query_row].spacing(6);
    if state.show_replace {
        content = content.push(
            row![
                text_input("替换为", &state.replacement)
                    .on_input(Message::Replacement)
                    .on_submit(Message::ReplaceCurrent)
                    .width(Length::Fixed(280.0))
                    .padding(5)
                    .size(11)
                    .style(|_theme, status| studio::input_style(status, false)),
                ghost("替换当前", Message::ReplaceCurrent),
                ghost("全部替换", Message::ReplaceAll),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }

    // Follow the header's centred measure so the bar lines up with the text.
    let strip = container(content)
        .width(Length::Fill)
        .max_width(editor::MEASURE + padding * 2.0 + metrics.scrollbar_gutter);
    container(strip)
        .width(Length::Fill)
        .center_x(Length::Fill)
        .padding(Padding {
            top: 6.0,
            right: 0.0,
            bottom: 6.0,
            left: 0.0,
        })
        .style(|_| container::Style {
            background: Some(ui().shell.toolbar_bg.into()),
            ..Default::default()
        })
        .into()
}

/// A quiet outline button for the bar.
fn ghost(label: &'static str, message: Message) -> Element<'static, Message> {
    button(text(label).size(10))
        .on_press(message)
        .padding(Padding {
            top: 4.0,
            right: 9.0,
            bottom: 4.0,
            left: 9.0,
        })
        .style(|_theme, status| {
            let palette = ui().button;
            let background = match status {
                button::Status::Hovered => Some(palette.hover_bg.into()),
                button::Status::Pressed => Some(palette.pressed_bg.into()),
                _ => None,
            };
            button::Style {
                background,
                text_color: palette.text,
                border: Border {
                    color: palette.border,
                    width: 1.0,
                    radius: Radius::from(ui().metrics.radius),
                },
                ..Default::default()
            }
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(ranges: &[(usize, usize)]) -> Vec<Range<usize>> {
        ranges.iter().map(|(start, end)| *start..*end).collect()
    }

    #[test]
    fn current_match_prefers_an_exact_selection() {
        let found = matches(&[(0, 3), (8, 11), (16, 19)]);
        // A selection exactly on a match wins, whatever its direction.
        assert_eq!(find_current(&found, Selection::new(8, 11)), Some(1));
        assert_eq!(find_current(&found, Selection::new(11, 8)), Some(1));
        // The caret inside a match counts as that match.
        assert_eq!(find_current(&found, Selection::caret(1)), Some(0));
        // A caret in the gap between matches points at the next one.
        assert_eq!(find_current(&found, Selection::caret(5)), Some(1));
        // A caret past the last match points back at it.
        assert_eq!(find_current(&found, Selection::caret(30)), Some(2));
        // No matches at all.
        assert_eq!(find_current(&[], Selection::caret(0)), None);
    }

    #[test]
    fn stepping_wraps_in_both_directions() {
        assert_eq!(step_forward(Some(2), 3), 0);
        assert_eq!(step_backward(Some(0), 3), 2);
        // With no current match: forward starts at the first, back at the last.
        assert_eq!(step_forward(None, 3), 0);
        assert_eq!(step_backward(None, 3), 2);
        // A single match steps onto itself.
        assert_eq!(step_forward(Some(0), 1), 0);
        assert_eq!(step_backward(Some(0), 1), 0);
    }
}
