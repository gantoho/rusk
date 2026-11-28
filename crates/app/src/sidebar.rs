//! The left sidebar: a file tree and a heading outline behind two tabs.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use iced::border::Radius;
use iced::widget::space;
use iced::widget::{button, column, container, row, scrollable, text};
use iced::{Alignment, Border, Color, Element, Length, Padding};

use core::Document;
use core::markdown::OutlineItem;

use crate::app::Message;
use crate::editor;
use crate::theme::*;

/// Which list the sidebar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Files,
    Outline,
}

/// Sidebar state: the selected tab, the open panel, and the file tree.
pub struct Sidebar {
    tab: SidebarTab,
    open_menu: bool,
    explorer: Explorer,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            tab: SidebarTab::Files,
            open_menu: false,
            explorer: Explorer::default(),
        }
    }
}

impl Sidebar {
    pub fn set_tab(&mut self, tab: SidebarTab) {
        self.tab = tab;
        self.open_menu = false;
    }

    pub fn toggle_open_menu(&mut self) {
        self.open_menu = !self.open_menu;
    }

    pub fn close_open_menu(&mut self) {
        self.open_menu = false;
    }

    pub fn open_dir(&mut self, root: PathBuf) {
        self.explorer.open_dir(root);
    }

    pub fn reveal(&mut self, file: &Path) {
        self.explorer.reveal(file);
    }

    pub fn toggle_dir(&mut self, dir: &Path) {
        self.explorer.toggle(dir);
    }

    pub fn view(&self, doc: &Document, outline: &[OutlineItem]) -> Element<'static, Message> {
        let tabs = row![
            tab_button("Files", SidebarTab::Files, self.tab == SidebarTab::Files),
            tab_button(
                "Outline",
                SidebarTab::Outline,
                self.tab == SidebarTab::Outline
            ),
        ]
        .spacing(2);

        let header =
            row![tabs, space::horizontal(), open_button(self.open_menu)].align_y(Alignment::Center);

        let mut body = column![header]
            .spacing(8)
            .padding(Padding {
                top: 12.0,
                right: 8.0,
                bottom: 12.0,
                left: 8.0,
            })
            .height(Length::Fill);

        if self.open_menu {
            body = body.push(self.open_panel());
        }

        let content = match self.tab {
            SidebarTab::Files => self.files_panel(doc),
            SidebarTab::Outline => outline_items(doc, outline),
        };
        body = body.push(scrollable(content).height(Length::Fill));

        container(body)
            .width(Length::Fixed(240.0))
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(SIDEBAR_BG.into()),
                border: Border {
                    color: BORDER,
                    width: 1.0,
                    radius: Radius::from(0.0),
                },
                ..Default::default()
            })
            .into()
    }

    /// The file tree shown in the "Files" tab.
    fn files_panel(&self, doc: &Document) -> Element<'static, Message> {
        let mut tree = column![].spacing(1).width(Length::Fill);
        if self.explorer.entries.is_empty() {
            let hint = if self.explorer.root.is_some() {
                "No Markdown files here"
            } else {
                "Open a folder or a file"
            };
            tree = tree.push(
                container(text(hint).size(12).color(SUBTLE))
                    .padding(Padding {
                        top: 8.0,
                        right: 8.0,
                        bottom: 8.0,
                        left: 4.0,
                    })
                    .width(Length::Fill),
            );
        }
        for entry in &self.explorer.entries {
            tree = tree.push(self.explorer_row(doc, entry));
        }
        tree.into()
    }

    /// The small drop-down panel behind the "Open" button.
    fn open_panel(&self) -> Element<'static, Message> {
        container(
            column![
                panel_item("Open Folder…", Message::OpenFolderDialog),
                panel_item("Open File…", Message::Editor(editor::Message::Open)),
            ]
            .spacing(1),
        )
        .width(Length::Fill)
        .padding(4)
        .style(|_| container::Style {
            background: Some(TOOLBAR_BG.into()),
            border: Border {
                color: BORDER,
                width: 1.0,
                radius: Radius::from(8.0),
            },
            ..Default::default()
        })
        .into()
    }

    /// One row of the file tree: a folder that toggles, or a file that opens.
    fn explorer_row(&self, doc: &Document, entry: &ExplorerEntry) -> Element<'static, Message> {
        let selected = !entry.is_dir && doc.path() == Some(entry.path.as_path());
        let arrow = if entry.is_dir {
            if self.explorer.expanded.contains(&entry.path) {
                "▾"
            } else {
                "▸"
            }
        } else {
            " "
        };
        let indent = 6.0 + 12.0 * entry.depth as f32;
        let color = if selected { TEXT } else { MUTED };

        let label = container(
            row![
                text(arrow)
                    .size(11)
                    .color(SUBTLE)
                    .width(Length::Fixed(12.0)),
                text(entry.name.clone()).size(13).color(color),
            ]
            .align_y(Alignment::Center),
        )
        .padding(Padding {
            top: 4.0,
            right: 8.0,
            bottom: 4.0,
            left: indent,
        })
        .width(Length::Fill);

        let message = if entry.is_dir {
            Message::ToggleDir(entry.path.clone())
        } else {
            Message::OpenFile(Some(entry.path.clone()))
        };

        button(label)
            .on_press(message)
            .width(Length::Fill)
            .padding(0)
            .style(move |_theme, status| row_style(status, selected))
            .into()
    }
}

/// The heading outline, which jumps the caret to a section.
fn outline_items(doc: &Document, outline: &[OutlineItem]) -> Element<'static, Message> {
    let current = current_outline(doc, outline);
    let mut items = column![].spacing(2).width(Length::Fill);

    if outline.is_empty() {
        items = items.push(
            container(text("No headings yet").size(12).color(SUBTLE))
                .padding(Padding {
                    top: 8.0,
                    right: 10.0,
                    bottom: 8.0,
                    left: 10.0,
                })
                .width(Length::Fill),
        );
    } else {
        for (index, item) in outline.iter().enumerate() {
            let selected = current == Some(index);
            let color = if selected { TEXT } else { MUTED };
            let indent = 8.0 + 14.0 * f32::from(item.level.saturating_sub(1));

            let label = container(text(item.text.clone()).size(13).color(color)).padding(Padding {
                top: 5.0,
                right: 10.0,
                bottom: 5.0,
                left: indent,
            });

            items = items.push(
                button(label)
                    .on_press(Message::JumpTo(item.byte))
                    .width(Length::Fill)
                    .padding(0)
                    .style(move |_theme, status| row_style(status, selected)),
            );
        }
    }

    items.into()
}

/// The outline entry whose section contains the caret.
fn current_outline(doc: &Document, outline: &[OutlineItem]) -> Option<usize> {
    let caret = doc.selection().head;
    let mut current = None;
    for (index, item) in outline.iter().enumerate() {
        if item.byte <= caret {
            current = Some(index);
        } else {
            break;
        }
    }
    current
}

/// A sidebar tab ("Files" / "Outline").
fn tab_button(label: &'static str, tab: SidebarTab, selected: bool) -> Element<'static, Message> {
    let color = if selected { TEXT } else { SUBTLE };
    button(text(label).size(12).color(color))
        .on_press(Message::SelectTab(tab))
        .padding(Padding {
            top: 5.0,
            right: 10.0,
            bottom: 5.0,
            left: 10.0,
        })
        .style(move |_theme, status| button::Style {
            background: match status {
                button::Status::Hovered => Some(HOVER.into()),
                _ if selected => Some(CURRENT.into()),
                _ => None,
            },
            text_color: color,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(6.0),
            },
            ..Default::default()
        })
        .into()
}

/// The "Open" button that reveals the open panel.
fn open_button(open: bool) -> Element<'static, Message> {
    let color = if open { TEXT } else { MUTED };
    let label = if open { "Open ▴" } else { "Open ▾" };
    button(text(label).size(11).color(color))
        .on_press(Message::ToggleOpenMenu)
        .padding(Padding {
            top: 4.0,
            right: 10.0,
            bottom: 4.0,
            left: 10.0,
        })
        .style(move |_theme, status| button::Style {
            background: match status {
                button::Status::Hovered => Some(HOVER.into()),
                _ if open => Some(CURRENT.into()),
                _ => None,
            },
            text_color: color,
            border: Border {
                color: BORDER,
                width: 1.0,
                radius: Radius::from(6.0),
            },
            ..Default::default()
        })
        .into()
}

/// One row inside the open panel.
fn panel_item(label: &'static str, message: Message) -> Element<'static, Message> {
    button(
        container(text(label).size(12).color(TEXT))
            .width(Length::Fill)
            .padding(Padding {
                top: 5.0,
                right: 8.0,
                bottom: 5.0,
                left: 8.0,
            }),
    )
    .on_press(message)
    .width(Length::Fill)
    .padding(0)
    .style(|_theme, status| row_style(status, false))
    .into()
}

/// Rounded row background shared by tree, outline, and panel entries.
fn row_style(status: button::Status, selected: bool) -> button::Style {
    let background = match status {
        button::Status::Hovered => Some(HOVER.into()),
        button::Status::Pressed => Some(PRESSED.into()),
        _ if selected => Some(CURRENT.into()),
        _ => None,
    };

    button::Style {
        background,
        text_color: if selected { TEXT } else { MUTED },
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(6.0),
        },
        ..Default::default()
    }
}

/// One visible row of the file tree.
struct ExplorerEntry {
    path: PathBuf,
    name: String,
    depth: usize,
    is_dir: bool,
}

/// The file tree: a folder to browse, or a single file.
#[derive(Default)]
struct Explorer {
    root: Option<PathBuf>,
    entries: Vec<ExplorerEntry>,
    expanded: HashSet<PathBuf>,
}

impl Explorer {
    /// Browse a folder, with its subfolders collapsed.
    fn open_dir(&mut self, root: PathBuf) {
        self.root = Some(root);
        self.expanded.clear();
        self.rebuild();
    }

    /// Show the folder of an opened file (keeping an open folder if the file is
    /// inside it) and expand the path down to it.
    fn reveal(&mut self, file: &Path) {
        let inside = self
            .root
            .as_ref()
            .is_some_and(|root| root.is_dir() && file.starts_with(root));
        if inside {
            let root = self.root.clone().expect("checked above");
            let mut dir = file.parent();
            while let Some(current) = dir {
                if current == root || !current.starts_with(&root) {
                    break;
                }
                self.expanded.insert(current.to_path_buf());
                dir = current.parent();
            }
            self.rebuild();
        } else {
            self.root = Some(file.to_path_buf());
            self.expanded.clear();
            self.rebuild();
        }
    }

    fn toggle(&mut self, dir: &Path) {
        if !self.expanded.remove(dir) {
            self.expanded.insert(dir.to_path_buf());
        }
        self.rebuild();
    }

    /// Flatten the visible part of the tree into `entries`.
    fn rebuild(&mut self) {
        self.entries.clear();
        let Some(root) = self.root.clone() else {
            return;
        };
        if root.is_dir() {
            self.push_dir(&root, 0);
        } else {
            let name = root
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned);
            if let Some(name) = name {
                self.entries.push(ExplorerEntry {
                    path: root,
                    name,
                    depth: 0,
                    is_dir: false,
                });
            }
        }
    }

    fn push_dir(&mut self, dir: &Path, depth: usize) {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };

        let mut folders = Vec::new();
        let mut files = Vec::new();
        for entry in read.flatten() {
            let path = entry.path();
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                folders.push((name, path));
            } else if kind.is_file() && is_markdown(&name) {
                files.push((name, path));
            }
        }

        folders.sort_by_key(|(name, _)| name.to_lowercase());
        files.sort_by_key(|(name, _)| name.to_lowercase());

        for (name, path) in folders {
            let expanded = self.expanded.contains(&path);
            self.entries.push(ExplorerEntry {
                path: path.clone(),
                name,
                depth,
                is_dir: true,
            });
            if expanded {
                self.push_dir(&path, depth + 1);
            }
        }
        for (name, path) in files {
            self.entries.push(ExplorerEntry {
                path,
                name,
                depth,
                is_dir: false,
            });
        }
    }
}

/// Whether a file name is one the editor opens.
fn is_markdown(name: &str) -> bool {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    ["md", "markdown", "txt"]
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
}

#[cfg(test)]
mod tests {
    use super::is_markdown;

    #[test]
    fn markdown_file_filter() {
        assert!(is_markdown("README.md"));
        assert!(is_markdown("notes.MARKDOWN"));
        assert!(is_markdown("todo.txt"));
        assert!(!is_markdown("image.png"));
        assert!(!is_markdown("no-extension"));
    }
}
