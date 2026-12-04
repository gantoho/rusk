//! The left sidebar: a file tree and a heading outline behind two tabs.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use iced::border::Radius;
use iced::widget::{button, column, container, mouse_area, row, scrollable, text, text_input};
use iced::{Alignment, Border, Color, Element, Length, Padding};

use core::Document;
use core::markdown::OutlineItem;

use crate::app::Message;
use crate::studio;
use crate::theme_ui::{self, ui};

/// The inline rename field in the file tree.
pub const RENAME_INPUT_ID: &str = "rusk-rename-input";

/// Which list the sidebar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Files,
    Outline,
}

/// Sidebar state: the selected tab and the file tree.
pub struct Sidebar {
    tab: SidebarTab,
    explorer: Explorer,
    rename: Option<Rename>,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            tab: SidebarTab::Files,
            explorer: Explorer::default(),
            rename: None,
        }
    }
}

/// A file name being edited in the tree.
struct Rename {
    path: PathBuf,
    value: String,
}

impl Sidebar {
    pub fn set_tab(&mut self, tab: SidebarTab) {
        self.tab = tab;
    }

    pub fn open_dir(&mut self, root: PathBuf) {
        self.explorer.open_dir(root);
    }

    pub fn reveal(&mut self, file: &Path) {
        self.explorer.reveal(file);
    }

    /// The folder the tree browses, when it shows a folder rather than a
    /// single file. Used to remember the workspace between launches.
    pub fn root(&self) -> Option<&Path> {
        self.explorer.root.as_deref().filter(|root| root.is_dir())
    }

    pub fn toggle_dir(&mut self, dir: &Path) {
        self.explorer.toggle(dir);
    }

    /// Start editing the name of `path` in the tree.
    pub fn start_rename(&mut self, path: &Path) {
        let value = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.rename = Some(Rename {
            path: path.to_path_buf(),
            value,
        });
    }

    /// Whether a row is currently being renamed.
    pub fn is_renaming(&self) -> bool {
        self.rename.is_some()
    }

    /// Replace the text in the rename field.
    pub fn set_rename_value(&mut self, value: String) {
        if let Some(rename) = &mut self.rename {
            rename.value = value;
        }
    }

    /// Take the rename in progress: the file it applies to and the typed name.
    pub fn take_rename(&mut self) -> Option<(PathBuf, String)> {
        self.rename.take().map(|rename| (rename.path, rename.value))
    }

    /// Abandon the rename in progress.
    pub fn cancel_rename(&mut self) {
        self.rename = None;
    }

    /// Re-read the tree from disk, keeping the folders that are expanded.
    pub fn refresh(&mut self) {
        self.explorer.refresh();
    }

    pub fn view(&self, doc: &Document, outline: &[OutlineItem]) -> Element<'static, Message> {
        let mut body = column![tab_strip(self.tab)]
            .spacing(10)
            .width(Length::Fill)
            .height(Length::Fill);

        body = body.push(match self.tab {
            SidebarTab::Files => row![section_label("工作区"), refresh_button()]
                .align_y(Alignment::Center)
                .into(),
            SidebarTab::Outline => section_label("工作区"),
        });

        let content = match self.tab {
            SidebarTab::Files => self.files_panel(doc),
            SidebarTab::Outline => outline_items(doc, outline),
        };
        let tree = container(
            scrollable(content)
                .height(Length::Fill)
                .direction(theme_ui::thin_scrollbar())
                .style(theme_ui::scrollbar_style),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(ui().tree.background.into()),
            ..Default::default()
        });
        body = body.push(tree);

        let sidebar = ui().sidebar;
        // Track the cursor while it is over the tree, so a right-click can
        // place its context menu at the pointer without listening globally.
        mouse_area(
            container(body)
                .width(Length::Fixed(ui().metrics.sidebar_width))
                .height(Length::Fill)
                .padding(Padding {
                    top: 14.0,
                    right: 10.0,
                    bottom: 10.0,
                    left: 10.0,
                })
                // The separator next to the sidebar draws the only edge; a
                // border here would stack on the menu bar and status bar
                // rules and read as a heavier line over the sidebar.
                .style(move |_| container::Style {
                    background: Some(sidebar.background.into()),
                    ..Default::default()
                }),
        )
        .on_move(Message::SidebarCursor)
        .into()
    }

    /// The file tree shown in the "Files" tab.
    fn files_panel(&self, doc: &Document) -> Element<'static, Message> {
        let mut tree = column![].spacing(1).width(Length::Fill);
        if self.explorer.entries.is_empty() {
            let hint = if self.explorer.root.is_some() {
                "这里没有 Markdown 文件"
            } else {
                "打开文件夹或文件"
            };
            tree = tree.push(
                container(text(hint).size(11).color(ui().tree.muted))
                    .padding(Padding {
                        top: 10.0,
                        right: 8.0,
                        bottom: 10.0,
                        left: 8.0,
                    })
                    .width(Length::Fill),
            );
        }
        for entry in &self.explorer.entries {
            tree = tree.push(self.explorer_row(doc, entry));
        }
        tree.into()
    }

    /// One row of the file tree: a folder that toggles, or a file that opens.
    fn explorer_row(&self, doc: &Document, entry: &ExplorerEntry) -> Element<'static, Message> {
        let indent = 4.0 + 12.0 * entry.depth as f32;
        if !entry.is_dir
            && let Some(rename) = &self.rename
            && rename.path == entry.path
        {
            return container(
                text_input("文件名", &rename.value)
                    .id(RENAME_INPUT_ID)
                    .on_input(Message::RenameChanged)
                    .on_submit(Message::RenameSubmit)
                    .size(12)
                    .padding(Padding {
                        top: 4.0,
                        right: 6.0,
                        bottom: 4.0,
                        left: 6.0,
                    })
                    .width(Length::Fill)
                    .style(|_theme, status| studio::input_style(status, false)),
            )
            .padding(Padding {
                top: 2.0,
                right: 8.0,
                bottom: 2.0,
                left: indent,
            })
            .width(Length::Fill)
            .into();
        }
        let selected = !entry.is_dir && doc.path() == Some(entry.path.as_path());
        let icon = if entry.is_dir {
            if self.explorer.expanded.contains(&entry.path) {
                "▾"
            } else {
                "▸"
            }
        } else {
            "▤"
        };
        let tree = ui().tree;
        let color = if selected {
            tree.selected_text
        } else {
            tree.text
        };

        let label = container(
            row![
                text(icon)
                    .size(10)
                    .color(tree.muted)
                    .width(Length::Fixed(14.0)),
                text(entry.name.clone()).size(12).color(color),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding(Padding {
            top: 6.0,
            right: 8.0,
            bottom: 6.0,
            left: indent,
        })
        .width(Length::Fill);

        let message = if entry.is_dir {
            Message::ToggleDir(entry.path.clone())
        } else {
            Message::OpenFile(Some(entry.path.clone()))
        };

        let row = button(label)
            .on_press(message)
            .width(Length::Fill)
            .padding(0)
            .style(move |_theme, status| row_style(status, selected));

        if entry.is_dir {
            row.into()
        } else {
            // A right-click asks for the file's context menu.
            mouse_area(row)
                .on_right_press(Message::ContextMenuRequest(entry.path.clone()))
                .into()
        }
    }
}

/// The heading outline, which jumps the caret to a section.
fn outline_items(doc: &Document, outline: &[OutlineItem]) -> Element<'static, Message> {
    let current = current_outline(doc, outline);
    let mut items = column![].spacing(2).width(Length::Fill);

    if outline.is_empty() {
        items = items.push(
            container(text("还没有标题").size(11).color(ui().tree.muted))
                .padding(Padding {
                    top: 10.0,
                    right: 10.0,
                    bottom: 10.0,
                    left: 10.0,
                })
                .width(Length::Fill),
        );
    } else {
        for (index, item) in outline.iter().enumerate() {
            let selected = current == Some(index);
            let tree = ui().tree;
            let color = if selected {
                tree.selected_text
            } else {
                tree.text
            };
            let indent = 8.0 + 14.0 * f32::from(item.level.saturating_sub(1));

            let label = container(text(item.text.clone()).size(12).color(color)).padding(Padding {
                top: 6.0,
                right: 10.0,
                bottom: 6.0,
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

/// The Files / Outline switch, drawn as one rounded segment track.
fn tab_strip(current: SidebarTab) -> Element<'static, Message> {
    container(
        row![
            tab_button("文件", SidebarTab::Files, current == SidebarTab::Files),
            tab_button("大纲", SidebarTab::Outline, current == SidebarTab::Outline),
        ]
        .spacing(2),
    )
    .width(Length::Fill)
    .padding(2)
    .style(|_| {
        let tabs = ui().tabs;
        container::Style {
            background: Some(tabs.background.into()),
            border: Border {
                color: tabs.border,
                width: 1.0,
                radius: Radius::from(ui().metrics.radius),
            },
            ..Default::default()
        }
    })
    .into()
}

fn section_label(label: &'static str) -> Element<'static, Message> {
    container(text(label).size(10).color(ui().sidebar.muted))
        .width(Length::Fill)
        .padding(Padding {
            top: 2.0,
            right: 2.0,
            bottom: 0.0,
            left: 2.0,
        })
        .into()
}

/// A sidebar tab ("Files" / "Outline").
fn tab_button(label: &'static str, tab: SidebarTab, selected: bool) -> Element<'static, Message> {
    button(text(label).size(11))
        .on_press(Message::SelectTab(tab))
        .width(Length::Fill)
        .padding(Padding {
            top: 4.0,
            right: 8.0,
            bottom: 4.0,
            left: 8.0,
        })
        .style(move |_theme, status| {
            let tabs = ui().tabs;
            let background = if selected {
                Some(tabs.active_bg.into())
            } else {
                match status {
                    button::Status::Hovered => Some(tabs.hover_bg.into()),
                    button::Status::Pressed => Some(tabs.active_bg.into()),
                    _ => None,
                }
            };
            button::Style {
                background,
                text_color: if selected {
                    tabs.active_text
                } else {
                    tabs.text
                },
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from((ui().metrics.radius - 2.0).max(1.0)),
                },
                ..Default::default()
            }
        })
        .into()
}

/// Re-read the tree from disk; F5 and the header button share this action.
fn refresh_button() -> Element<'static, Message> {
    button(text("↻").size(11))
        .on_press(Message::RefreshFiles)
        .padding(Padding {
            top: 1.0,
            right: 5.0,
            bottom: 1.0,
            left: 5.0,
        })
        .style(|_theme, status| {
            let tree = ui().tree;
            button::Style {
                background: match status {
                    button::Status::Hovered => Some(tree.hover_bg.into()),
                    button::Status::Pressed => Some(tree.selected_bg.into()),
                    _ => None,
                },
                text_color: tree.muted,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(ui().metrics.radius),
                },
                ..Default::default()
            }
        })
        .into()
}

/// Rounded row background shared by tree and outline entries.
fn row_style(status: button::Status, selected: bool) -> button::Style {
    let tree = ui().tree;
    let background = match status {
        button::Status::Hovered => Some(tree.hover_bg.into()),
        button::Status::Pressed => Some(tree.selected_bg.into()),
        _ if selected => Some(tree.selected_bg.into()),
        _ => None,
    };

    button::Style {
        background,
        text_color: if selected {
            tree.selected_text
        } else {
            tree.text
        },
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(ui().metrics.radius),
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
            let mut changed = false;
            while let Some(current) = dir {
                if current == root || !current.starts_with(&root) {
                    break;
                }
                if self.expanded.insert(current.to_path_buf()) {
                    changed = true;
                }
                dir = current.parent();
            }
            // Switching between files in a folder that is already expanded
            // changes nothing visible, and a rebuild would rescan every open
            // folder on disk. Only pay for it when the tree can differ.
            let known = self.entries.iter().any(|entry| entry.path == file);
            if changed || !known {
                self.rebuild();
            }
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

    /// Re-read the folders currently expanded, picking up files added or
    /// removed outside the editor.
    fn refresh(&mut self) {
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
    use super::{Explorer, Sidebar, is_markdown};

    #[test]
    fn rename_starts_with_the_current_file_name() {
        let mut sidebar = Sidebar::default();
        sidebar.start_rename(std::path::Path::new("notes/today.md"));

        assert!(sidebar.is_renaming());
        assert_eq!(
            sidebar.take_rename(),
            Some((
                std::path::PathBuf::from("notes/today.md"),
                "today.md".to_owned()
            ))
        );
        assert!(!sidebar.is_renaming());
    }

    #[test]
    fn refresh_picks_up_files_created_on_disk() {
        let dir = std::env::temp_dir().join(format!("rusk_sidebar_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        std::fs::write(dir.join("a.md"), "# a").expect("write a");

        let mut explorer = Explorer::default();
        explorer.open_dir(dir.clone());
        assert_eq!(explorer.entries.len(), 1);

        std::fs::write(dir.join("b.md"), "# b").expect("write b");
        explorer.refresh();

        assert_eq!(explorer.entries.len(), 2, "the new file shows up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn markdown_file_filter() {
        assert!(is_markdown("README.md"));
        assert!(is_markdown("notes.MARKDOWN"));
        assert!(is_markdown("todo.txt"));
        assert!(!is_markdown("image.png"));
        assert!(!is_markdown("no-extension"));
    }
}
