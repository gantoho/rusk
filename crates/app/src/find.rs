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

/// The widget id of the replacement field, the target of the Tab hop.
pub const REPLACEMENT_ID: &str = "rusk-find-replacement";

/// The bar state: both fields and whether the replacement row is revealed.
#[derive(Debug, Clone, Default)]
pub struct State {
    pub query: String,
    pub replacement: String,
    pub show_replace: bool,
    /// Whether matching is case-sensitive ("Match Case"), off by default.
    pub case_sensitive: bool,
    /// Which field holds the keyboard, as Tab understands it. Clicks and
    /// keystrokes keep it honest; a direct click heals it on the next Tab.
    pub in_replacement: bool,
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
    /// Toggle case-sensitive matching.
    ToggleCase,
    /// Select the next match.
    Next,
    /// Select the previous match.
    Prev,
    /// Replace the selected match.
    ReplaceCurrent,
    /// Replace every match in one undoable step.
    ReplaceAll,
    /// The user clicked inside the bar: the query field holds the keyboard
    /// again even though the widget itself does not report focus changes.
    Activate,
    /// A release over the bar: the bar holds the keyboard again while the
    /// field the press just focused keeps its focus.
    Arm,
    /// A press outside every widget: the bar lets the keyboard go.
    Deactivate,
    /// Enter arrived at a field that did not claim it (the replacement row
    /// has no submit): replace the current match, or step with Shift.
    Enter { shift: bool },
    /// Tab arrived unclaimed: hop between the query and replacement fields.
    Tab { shift: bool },
}

/// Global bindings for the bar, wired into the app's subscription. The bar's
/// own buttons and fields claim what they handle; this only sees what no
/// widget claimed, plus the shortcuts (F3, Esc, Ctrl+F/H, Alt+C) that must
/// work wherever the focus is.
pub fn key_event(
    event: iced::Event,
    status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<AppMessage> {
    match event {
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. }) => {
            match key {
                Key::Named(key::Named::F3) => Some(AppMessage::Find(if modifiers.shift() {
                    Message::Prev
                } else {
                    Message::Next
                })),
                Key::Named(key::Named::Escape) => Some(AppMessage::Find(Message::Close)),
                // The replacement field has no submit, so an unclaimed Enter
                // reaches here: plain Enter replaces, Shift steps forward.
                Key::Named(key::Named::Enter) if matches!(status, iced::event::Status::Ignored) => {
                    Some(AppMessage::Find(Message::Enter {
                        shift: modifiers.shift(),
                    }))
                }
                // No field claims Tab, so an unclaimed one hops between them.
                Key::Named(key::Named::Tab) if matches!(status, iced::event::Status::Ignored) => {
                    Some(AppMessage::Find(Message::Tab {
                        shift: modifiers.shift(),
                    }))
                }
                Key::Character(c) if modifiers.command() && c.eq_ignore_ascii_case("f") => {
                    Some(AppMessage::Find(Message::Open { replace: false }))
                }
                Key::Character(c) if modifiers.command() && c.eq_ignore_ascii_case("h") => {
                    Some(AppMessage::Find(Message::Open { replace: true }))
                }
                Key::Character(c) if modifiers.alt() && c.eq_ignore_ascii_case("c") => {
                    Some(AppMessage::Find(Message::ToggleCase))
                }
                _ => None,
            }
        }
        // A press no widget claimed (sidebar gaps, status bar, empty canvas)
        // hands the keyboard back to the editor; presses inside a widget are
        // that widget's business.
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left))
            if matches!(status, iced::event::Status::Ignored) =>
        {
            Some(AppMessage::Find(Message::Deactivate))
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
pub fn bar<'a>(state: &'a State, label: &str, measure: editor::Measure) -> Element<'a, Message> {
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
        // "Match Case": lit while matching is case-sensitive.
        ghost_on("Aa", Message::ToggleCase, state.case_sensitive),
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
                    .id(REPLACEMENT_ID)
                    .on_input(Message::Replacement)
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
        .max_width(measure.width() + padding * 2.0 + metrics.scrollbar_gutter);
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
    ghost_on(label, message, false)
}

/// A ghost button that stays lit while `active`, as the case switch does.
fn ghost_on(label: &'static str, message: Message, active: bool) -> Element<'static, Message> {
    button(text(label).size(10))
        .on_press(message)
        .padding(Padding {
            top: 4.0,
            right: 9.0,
            bottom: 4.0,
            left: 9.0,
        })
        .style(move |_theme, status| {
            let palette = ui().button;
            let background = match status {
                button::Status::Hovered => Some(palette.hover_bg.into()),
                button::Status::Pressed => Some(palette.pressed_bg.into()),
                _ if active => Some(palette.pressed_bg.into()),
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
