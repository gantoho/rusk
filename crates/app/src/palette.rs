//! The command palette.
//!
//! `Ctrl+Shift+P` (or the toolbar entry) opens a modal card with a search
//! field and the whole command registry. Text filters the list, the arrow
//! keys move the selection, Enter runs it and Esc dismisses the card. While
//! it is open the editor stands down through the same keyboard flag the find
//! bar uses, so typing in the field never edits the document.

use iced::border::Radius;
use iced::keyboard::{Key, key};
use iced::widget::operation::AbsoluteOffset;
use iced::widget::{button, column, container, row, scrollable, space, text, text_input};
use iced::{Alignment, Border, Color, Element, Length, Padding, Shadow, Vector};

use crate::app::Message as AppMessage;
use crate::command::{self, Command};
use crate::theme_ui::{self, ui};

/// The widget id of the query field, shared with the focus operation.
pub const INPUT_ID: &str = "rusk-palette-input";

/// The widget id of the result list, shared with the scroll operation.
pub const LIST_ID: &str = "rusk-palette-list";

const CARD_WIDTH: f32 = 560.0;
const ROW_HEIGHT: f32 = 31.0;
const VISIBLE_ROWS: usize = 8;

/// The palette state: the current query and the highlighted row.
#[derive(Debug, Clone, Default)]
pub struct State {
    pub query: String,
    pub selected: usize,
}

impl State {
    /// Move the highlight by `delta`, wrapping around the filtered list.
    pub fn step(&mut self, delta: isize) {
        let len = command::filtered(&self.query).len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let current = self.selected.min(len - 1) as isize;
        self.selected = (current + delta).rem_euclid(len as isize) as usize;
    }

    /// The scroll offset that keeps the highlighted row in view.
    pub fn scroll_offset(&self) -> f32 {
        let len = command::filtered(&self.query).len();
        if len <= VISIBLE_ROWS {
            return 0.0;
        }
        let selected = self.selected.min(len - 1);
        let first = selected.saturating_sub(VISIBLE_ROWS.saturating_sub(2));
        first as f32 * ROW_HEIGHT
    }
}

/// Actions emitted by the palette.
#[derive(Debug, Clone)]
pub enum Message {
    /// Open the palette (or close it when it is already open).
    Open,
    /// Dismiss the palette.
    Close,
    /// The query field changed.
    Query(String),
    /// Highlight the next command.
    Next,
    /// Highlight the previous command.
    Prev,
    /// Run the highlighted command.
    Activate,
    /// Run a command clicked in the list.
    Run(Command),
}

/// Global bindings: the shortcut that opens the palette, plus the keys the
/// modal card understands. Messages that arrive while the palette is closed
/// are ignored by the app.
pub fn key_event(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<AppMessage> {
    match event {
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. }) => {
            match key {
                Key::Character(c)
                    if modifiers.command() && modifiers.shift() && c.eq_ignore_ascii_case("p") =>
                {
                    Some(AppMessage::Palette(Message::Open))
                }
                Key::Named(key::Named::Escape) => Some(AppMessage::Palette(Message::Close)),
                Key::Named(key::Named::ArrowDown) => Some(AppMessage::Palette(Message::Next)),
                Key::Named(key::Named::ArrowUp) => Some(AppMessage::Palette(Message::Prev)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The command the highlight points at.
pub fn selected_command(state: &State) -> Option<Command> {
    let commands = command::filtered(&state.query);
    if commands.is_empty() {
        return None;
    }
    commands
        .get(state.selected.min(commands.len() - 1))
        .copied()
}

/// The scroll task that follows a selection change.
pub fn scroll_task(state: &State) -> iced::Task<AppMessage> {
    iced::widget::operation::scroll_to(
        LIST_ID,
        AbsoluteOffset {
            x: 0.0,
            y: state.scroll_offset(),
        },
    )
}

/// Build the modal card. The caller dims and centres it.
pub fn dialog(state: &State) -> Element<'static, AppMessage> {
    let commands = command::filtered(&state.query);
    let selected = if commands.is_empty() {
        0
    } else {
        state.selected.min(commands.len() - 1)
    };

    let query = row![
        text_input("输入命令或搜索…", &state.query)
            .id(INPUT_ID)
            .on_input(|query| AppMessage::Palette(Message::Query(query)))
            .on_submit(AppMessage::Palette(Message::Activate))
            .padding(Padding {
                top: 10.0,
                right: 6.0,
                bottom: 10.0,
                left: 12.0,
            })
            .size(13)
            .width(Length::Fill)
            .style(|_theme, status| input_style(status)),
        text("Esc").size(9).color(ui().shell.subtle),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .padding(Padding {
        top: 0.0,
        right: 12.0,
        bottom: 0.0,
        left: 14.0,
    });

    let mut list = column![].spacing(1).width(Length::Fill);
    if commands.is_empty() {
        list = list.push(
            container(text("没有匹配的命令").size(11).color(ui().shell.muted))
                .width(Length::Fill)
                .padding(Padding {
                    top: 14.0,
                    right: 12.0,
                    bottom: 14.0,
                    left: 12.0,
                }),
        );
    }
    for (index, command) in commands.iter().enumerate() {
        list = list.push(command_row(*command, index == selected));
    }

    let list_height = if commands.is_empty() {
        52.0
    } else {
        commands.len().clamp(1, VISIBLE_ROWS) as f32 * ROW_HEIGHT + 8.0
    };
    let results = scrollable(list)
        .id(LIST_ID)
        .height(Length::Fixed(list_height))
        .direction(theme_ui::thin_scrollbar())
        .style(theme_ui::scrollbar_style);

    let footer = container(
        row![
            text("上下键选择").size(9).color(ui().shell.subtle),
            text("Enter 运行").size(9).color(ui().shell.subtle),
            space::horizontal(),
            text("Esc 关闭").size(9).color(ui().shell.subtle),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 6.0,
        right: 12.0,
        bottom: 8.0,
        left: 14.0,
    });

    container(column![query, rule(), results, rule(), footer].width(Length::Fill))
        .width(Length::Fixed(CARD_WIDTH))
        .style(|_| container::Style {
            background: Some(ui().editor.card_bg.into()),
            border: Border {
                color: ui().editor.card_border,
                width: 1.0,
                radius: Radius::from(ui().metrics.card_radius),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.55),
                offset: Vector::new(0.0, 18.0),
                blur_radius: 48.0,
            },
            ..Default::default()
        })
        .into()
}

fn command_row(command: Command, selected: bool) -> Element<'static, AppMessage> {
    let meta = command::meta(command);
    let shell = ui().shell;
    button(
        row![
            text(meta.group.label())
                .size(9)
                .color(shell.subtle)
                .width(Length::Fixed(30.0)),
            text(meta.label).size(12).color(shell.text),
            space::horizontal(),
            text(meta.shortcut).size(10).color(shell.subtle),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .on_press(AppMessage::Palette(Message::Run(command)))
    .width(Length::Fill)
    .height(Length::Fixed(ROW_HEIGHT))
    .padding(Padding {
        top: 0.0,
        right: 10.0,
        bottom: 0.0,
        left: 8.0,
    })
    .style(move |_theme, status| {
        let shell = ui().shell;
        let active =
            selected || matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: active.then(|| shell.current.into()),
            text_color: shell.text,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(6.0),
            },
            ..Default::default()
        }
    })
    .into()
}

/// A hairline rule spanning the card.
fn rule() -> Element<'static, AppMessage> {
    container(space::horizontal())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(|_| container::Style {
            background: Some(ui().editor.rule.into()),
            ..Default::default()
        })
        .into()
}

/// The query field blends into the card: no box of its own, just the card.
fn input_style(status: text_input::Status) -> text_input::Style {
    let input = ui().input;
    let border = match status {
        text_input::Status::Focused { .. } => Some(input.focus_border),
        _ => None,
    };
    text_input::Style {
        background: Color::TRANSPARENT.into(),
        border: Border {
            color: border.unwrap_or(Color::TRANSPARENT),
            width: 1.0,
            radius: Radius::from(0.0),
        },
        icon: input.placeholder,
        placeholder: input.placeholder,
        value: input.text,
        selection: input.selection,
    }
}
