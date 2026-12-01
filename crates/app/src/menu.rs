//! In-app menu bar.
//!
//! The platform menu is deliberately not used: a self-drawn bar follows the
//! theme on every platform and sits inside the same surface as the rest of the
//! chrome. Each top-level entry opens a drop-down card below it.

use iced::border::Radius;
use iced::widget::{button, column, container, mouse_area, row, space, text};
use iced::{Alignment, Border, Color, Element, Length, Padding, Shadow, Vector};

use crate::app::Message;
use crate::theme_ui::ui;

/// The height of the menu bar strip, in logical pixels.
pub const BAR_HEIGHT: f32 = 28.0;

const ITEM_WIDTH: f32 = 46.0;
const ITEM_GAP: f32 = 2.0;
const BAR_LEFT: f32 = 6.0;

/// A command chosen from the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    OpenFile,
    OpenFolder,
    Save,
    SaveAs,
    Undo,
    Redo,
    Find,
    Replace,
    Bold,
    Italic,
    Link,
    ToggleMode,
    OpenStudio,
    OpenThemeLab,
    OpenSettings,
    Exit,
}

/// A top-level menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    File,
    Edit,
    View,
    Theme,
}

impl Menu {
    const ALL: [Menu; 4] = [Menu::File, Menu::Edit, Menu::View, Menu::Theme];

    fn label(self) -> &'static str {
        match self {
            Menu::File => "文件",
            Menu::Edit => "编辑",
            Menu::View => "查看",
            Menu::Theme => "主题",
        }
    }

    fn index(self) -> usize {
        match self {
            Menu::File => 0,
            Menu::Edit => 1,
            Menu::View => 2,
            Menu::Theme => 3,
        }
    }
}

/// One row of a drop-down. An item without an action is a separator.
struct Item {
    label: &'static str,
    shortcut: &'static str,
    action: Option<Action>,
}

fn items(menu: Menu) -> &'static [Item] {
    match menu {
        Menu::File => &[
            Item {
                label: "打开文件",
                shortcut: "Ctrl+O",
                action: Some(Action::OpenFile),
            },
            Item {
                label: "打开文件夹…",
                shortcut: "",
                action: Some(Action::OpenFolder),
            },
            Item {
                label: "",
                shortcut: "",
                action: None,
            },
            Item {
                label: "保存",
                shortcut: "Ctrl+S",
                action: Some(Action::Save),
            },
            Item {
                label: "另存为…",
                shortcut: "Ctrl+Shift+S",
                action: Some(Action::SaveAs),
            },
            Item {
                label: "",
                shortcut: "",
                action: None,
            },
            Item {
                label: "退出",
                shortcut: "",
                action: Some(Action::Exit),
            },
        ],
        Menu::Edit => &[
            Item {
                label: "撤销",
                shortcut: "Ctrl+Z",
                action: Some(Action::Undo),
            },
            Item {
                label: "重做",
                shortcut: "Ctrl+Shift+Z",
                action: Some(Action::Redo),
            },
            Item {
                label: "",
                shortcut: "",
                action: None,
            },
            Item {
                label: "查找",
                shortcut: "Ctrl+F",
                action: Some(Action::Find),
            },
            Item {
                label: "替换",
                shortcut: "Ctrl+H",
                action: Some(Action::Replace),
            },
            Item {
                label: "",
                shortcut: "",
                action: None,
            },
            Item {
                label: "粗体",
                shortcut: "Ctrl+B",
                action: Some(Action::Bold),
            },
            Item {
                label: "斜体",
                shortcut: "Ctrl+I",
                action: Some(Action::Italic),
            },
            Item {
                label: "链接",
                shortcut: "Ctrl+K",
                action: Some(Action::Link),
            },
        ],
        Menu::View => &[Item {
            label: "切换预览 / 源码",
            shortcut: "Ctrl+M",
            action: Some(Action::ToggleMode),
        }],
        Menu::Theme => &[
            Item {
                label: "设置…",
                shortcut: "",
                action: Some(Action::OpenSettings),
            },
            Item {
                label: "主题工作台…",
                shortcut: "",
                action: Some(Action::OpenStudio),
            },
            Item {
                label: "主题实验室（浏览器）…",
                shortcut: "",
                action: Some(Action::OpenThemeLab),
            },
        ],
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
            right: 6.0,
            bottom: 0.0,
            left: BAR_LEFT,
        })
        .style(|_| container::Style {
            background: Some(ui().toolbar.background.into()),
            border: Border {
                color: ui().shell.border,
                width: 1.0,
                radius: Radius::from(0.0),
            },
            ..Default::default()
        })
        .into()
}

fn menu_button(menu: Menu, open: bool) -> Element<'static, Message> {
    let button = button(text(menu.label()).size(11))
        .on_press(Message::ToggleMenu(menu))
        .width(Length::Fixed(ITEM_WIDTH))
        .padding(Padding {
            top: 3.0,
            right: 5.0,
            bottom: 3.0,
            left: 5.0,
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
                text_color: if open { shell.text } else { shell.muted },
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
    for item in items(menu) {
        if item.action.is_some() {
            list = list.push(item_row(item));
        } else {
            list = list.push(separator());
        }
    }

    container(list)
        .width(Length::Fixed(224.0))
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

fn item_row(item: &Item) -> Element<'static, Message> {
    let action = item.action.expect("only actionable items are rendered");
    button(
        row![
            text(item.label)
                .size(11)
                .color(ui().shell.text)
                .width(Length::Fill),
            text(item.shortcut).size(9).color(ui().shell.subtle),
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
