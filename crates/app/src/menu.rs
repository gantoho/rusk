//! In-app menu bar.
//!
//! The platform menu is deliberately not used: a self-drawn bar follows the
//! theme on every platform and sits inside the same surface as the rest of the
//! chrome. Each top-level entry opens a drop-down card below it.
//!
//! The bar is grouped by task — 文件 / 编辑 / 格式 / 视图 / 主题 / 帮助 — and
//! every item comes from the command registry, so labels, shortcuts and
//! behaviour stay in one place. The command palette remains available from
//! 视图 and from its `Ctrl+Shift+P` shortcut.

use iced::border::Radius;
use iced::widget::{button, column, container, mouse_area, row, space, text};
use iced::{Alignment, Border, Color, Element, Length, Padding, Shadow, Vector};

use crate::app::Message;
use crate::command::{self, Command};
use crate::theme_ui::ui;

/// The height of the menu bar strip, in logical pixels.
pub const BAR_HEIGHT: f32 = 28.0;

const ITEM_WIDTH: f32 = 48.0;
const ITEM_GAP: f32 = 2.0;
const BAR_LEFT: f32 = 8.0;
const CARD_WIDTH: f32 = 240.0;

/// A click in an open menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Run a registry command.
    Command(Command),
    /// Open the command palette.
    Palette,
}

/// A top-level menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    File,
    Edit,
    Format,
    View,
    Theme,
    Help,
}

impl Menu {
    const ALL: [Menu; 6] = [
        Menu::File,
        Menu::Edit,
        Menu::Format,
        Menu::View,
        Menu::Theme,
        Menu::Help,
    ];

    fn label(self) -> &'static str {
        match self {
            Menu::File => "文件",
            Menu::Edit => "编辑",
            Menu::Format => "格式",
            Menu::View => "视图",
            Menu::Theme => "主题",
            Menu::Help => "帮助",
        }
    }

    fn index(self) -> usize {
        match self {
            Menu::File => 0,
            Menu::Edit => 1,
            Menu::Format => 2,
            Menu::View => 3,
            Menu::Theme => 4,
            Menu::Help => 5,
        }
    }
}

/// One row of a drop-down. An item without an action is a separator.
#[derive(Debug, Clone, Copy)]
enum Row {
    Command(Command),
    Palette,
    Separator,
}

use Row::{Command as Cmd, Palette as PaletteRow, Separator as Sep};

/// The planned contents of each menu.
fn rows(menu: Menu) -> &'static [Row] {
    match menu {
        Menu::File => &[
            Cmd(Command::NewDocument),
            Cmd(Command::OpenFile),
            Cmd(Command::OpenFolder),
            Sep,
            Cmd(Command::Save),
            Cmd(Command::SaveAs),
            Cmd(Command::Rename),
            Sep,
            Cmd(Command::Quit),
        ],
        Menu::Edit => &[
            Cmd(Command::Undo),
            Cmd(Command::Redo),
            Sep,
            Cmd(Command::Find),
            Cmd(Command::Replace),
        ],
        Menu::Format => &[Cmd(Command::Bold), Cmd(Command::Italic), Cmd(Command::Link)],
        Menu::View => &[
            PaletteRow,
            Sep,
            Cmd(Command::ToggleMode),
            Cmd(Command::ToggleSidebar),
            Sep,
            Cmd(Command::ZoomIn),
            Cmd(Command::ZoomOut),
            Cmd(Command::ZoomReset),
        ],
        Menu::Theme => &[
            Cmd(Command::OpenSettings),
            Cmd(Command::OpenStudio),
            Cmd(Command::OpenThemeLab),
        ],
        Menu::Help => &[Cmd(Command::Shortcuts), Cmd(Command::About)],
    }
}

/// The horizontal position of a menu's drop-down card.
pub fn offset(menu: Menu) -> f32 {
    BAR_LEFT + menu.index() as f32 * (ITEM_WIDTH + ITEM_GAP)
}

/// Build the menu bar itself.
pub fn bar(open: Option<Menu>) -> Element<'static, Message> {
    let mut entries = row![].spacing(ITEM_GAP).align_y(Alignment::Center);
    for menu in Menu::ALL {
        entries = entries.push(menu_button(menu, open == Some(menu)));
    }

    container(entries)
        .width(Length::Fill)
        .height(Length::Fixed(BAR_HEIGHT))
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 0.0,
            right: 10.0,
            bottom: 0.0,
            left: BAR_LEFT,
        })
        .style(|_| container::Style {
            background: Some(ui().toolbar.background.into()),
            border: Border {
                color: ui().toolbar.border,
                width: 1.0,
                radius: Radius::from(0.0),
            },
            ..Default::default()
        })
        .into()
}

fn menu_button(menu: Menu, open: bool) -> Element<'static, Message> {
    // Centre the label in the fixed-width cell; a button lays its content out
    // from the top-left, so a full-width container does the centring.
    let label = container(text(menu.label()).size(11))
        .width(Length::Fill)
        .align_x(Alignment::Center);
    let button = button(label)
        .on_press(Message::ToggleMenu(menu))
        .width(Length::Fixed(ITEM_WIDTH))
        .padding(Padding {
            // iced centres the line box, but CJK glyphs have no descenders and
            // sit high inside it. One extra pixel at the top optically centres
            // the ink in the 28px strip.
            top: 5.0,
            right: 4.0,
            bottom: 3.0,
            left: 4.0,
        })
        .style(move |_theme, status| {
            let shell = ui().shell;
            let background = if open {
                Some(shell.current.into())
            } else {
                match status {
                    button::Status::Hovered => Some(shell.hover.into()),
                    button::Status::Pressed => Some(shell.pressed.into()),
                    _ => None,
                }
            };
            button::Style {
                background,
                text_color: shell.text,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(6.0),
                },
                ..Default::default()
            }
        });

    mouse_area(button).on_enter(Message::HoverMenu(menu)).into()
}

/// Build the drop-down card for an open menu.
pub fn dropdown(menu: Menu) -> Element<'static, Message> {
    let mut list = column![].spacing(1).width(Length::Fill);
    for row in rows(menu) {
        if matches!(row, Row::Separator) {
            list = list.push(separator());
        } else {
            list = list.push(item_row(*row));
        }
    }

    container(list)
        .width(Length::Fixed(CARD_WIDTH))
        .padding(4)
        .style(|_| container::Style {
            background: Some(ui().editor.card_bg.into()),
            border: Border {
                color: ui().editor.card_border,
                width: 1.0,
                radius: Radius::from(10.0),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.5),
                offset: Vector::new(0.0, 8.0),
                blur_radius: 24.0,
            },
            ..Default::default()
        })
        .into()
}

fn item_row(row: Row) -> Element<'static, Message> {
    let (label, shortcut) = match row {
        Row::Command(command) => {
            let meta = command::meta(command);
            (meta.label, meta.shortcut)
        }
        Row::Palette => ("命令面板…", "Ctrl+Shift+P"),
        Row::Separator => ("", ""),
    };
    let action = match row {
        Row::Command(command) => Action::Command(command),
        Row::Palette => Action::Palette,
        Row::Separator => return separator(),
    };

    button(
        row![
            text(label)
                .size(11)
                .color(ui().shell.text)
                .width(Length::Fill),
            text(shortcut).size(9).color(ui().shell.subtle),
        ]
        .spacing(16)
        .align_y(Alignment::Center),
    )
    .on_press(Message::Menu(action))
    .width(Length::Fill)
    .padding(Padding {
        top: 6.0,
        right: 8.0,
        bottom: 6.0,
        left: 8.0,
    })
    .style(|_theme, status| {
        let shell = ui().shell;
        let background = match status {
            button::Status::Hovered => Some(shell.hover.into()),
            button::Status::Pressed => Some(shell.pressed.into()),
            _ => None,
        };
        button::Style {
            background,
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

fn separator() -> Element<'static, Message> {
    container(
        container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fixed(1.0))
            .style(|_| container::Style {
                background: Some(ui().editor.rule.into()),
                ..Default::default()
            }),
    )
    .padding(Padding {
        top: 4.0,
        right: 6.0,
        bottom: 4.0,
        left: 6.0,
    })
    .into()
}
