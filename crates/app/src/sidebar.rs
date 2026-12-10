//! The left sidebar: a file tree and a heading outline behind two tabs.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use iced::border::Radius;
use iced::font::Weight;
use iced::widget::{
    button, column, container, mouse_area, row, scrollable, space, text, text_input,
};
use iced::{Alignment, Border, Color, Element, Font, Length, Padding};

use core::Document;
use core::markdown::OutlineItem;

use crate::app::Message;
use crate::git;
use crate::studio;
use crate::theme_ui::{self, ui};

/// The inline rename field in the file tree.
pub const RENAME_INPUT_ID: &str = "rusk-rename-input";

/// The commit message field in the Git tab.
pub const GIT_MESSAGE_ID: &str = "rusk-git-message";

/// Which list the sidebar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Files,
    Outline,
    Git,
}

/// Sidebar state: the selected tab and the file tree.
pub struct Sidebar {
    tab: SidebarTab,
    explorer: Explorer,
    rename: Option<Rename>,
    /// Outline headings (by source byte) whose sub-headings are folded away.
    collapsed: HashSet<usize>,
    /// The commit message typed in the Git tab.
    git_message: String,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            tab: SidebarTab::Files,
            explorer: Explorer::default(),
            rename: None,
            collapsed: HashSet::new(),
            git_message: String::new(),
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

    /// The visible tab, so the app can wire keyboard handling to the Git field.
    pub fn tab(&self) -> SidebarTab {
        self.tab
    }

    /// The commit message typed in the Git tab.
    pub fn git_message(&self) -> &str {
        &self.git_message
    }

    pub fn set_git_message(&mut self, value: String) {
        self.git_message = value;
    }

    pub fn clear_git_message(&mut self) {
        self.git_message.clear();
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

    /// Fold or unfold the outline section that starts at `byte`.
    pub fn toggle_outline(&mut self, byte: usize) {
        if !self.collapsed.remove(&byte) {
            self.collapsed.insert(byte);
        }
    }

    /// Order the entries of every folder in the tree.
    pub fn set_sort(&mut self, sort: SortMode) {
        self.explorer.set_sort(sort);
    }

    /// Reverse (or restore) the current order, keeping the sort key.
    pub fn set_sort_reverse(&mut self, reverse: bool) {
        self.explorer.set_reverse(reverse);
    }

    /// The current tree order: the sort mode and whether it is reversed.
    pub fn sort(&self) -> (SortMode, bool) {
        (self.explorer.sort, self.explorer.reverse)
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

    pub fn view(
        &self,
        doc: &Document,
        outline: &[OutlineItem],
        git: Option<&git::Status>,
        sort_menu_open: bool,
    ) -> Element<'static, Message> {
        let mut body = column![tab_strip(self.tab)]
            .spacing(10)
            .width(Length::Fill)
            .height(Length::Fill);

        let header: Element<'static, Message> = match self.tab {
            SidebarTab::Files => column![
                header_row(
                    row![
                        section_label("工作区"),
                        sort_menu_button(self.explorer.sort, self.explorer.reverse, sort_menu_open),
                        refresh_button(),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center)
                    .into(),
                ),
                section_rule(),
            ]
            .spacing(6)
            .into(),
            SidebarTab::Outline => column![header_row(section_label("工作区")), section_rule(),]
                .spacing(6)
                .into(),
            SidebarTab::Git => column![header_row(section_label("版本控制")), section_rule(),]
                .spacing(6)
                .into(),
        };
        body = body.push(header);

        let tree: Element<'static, Message> = match self.tab {
            // The Git tab keeps its commit box pinned below the change list.
            SidebarTab::Git => self.git_panel(git),
            SidebarTab::Files => {
                let content = self.files_panel(doc, git);
                tree_container(scrollable(content).into())
            }
            SidebarTab::Outline => {
                let content = outline_items(doc, outline, &self.collapsed);
                tree_container(scrollable(content).into())
            }
        };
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

    /// The Git tab: the branch, the changed files and the commit box.
    fn git_panel(&self, git: Option<&git::Status>) -> Element<'static, Message> {
        let tree = ui().tree;
        let Some(status) = git else {
            return container(text("当前工作区不在 Git 仓库中").size(11).color(tree.muted))
                .padding(Padding {
                    top: 10.0,
                    right: 8.0,
                    bottom: 10.0,
                    left: 8.0,
                })
                .width(Length::Fill)
                .into();
        };

        let mut list = column![].spacing(1).width(Length::Fill);
        if status.changes.is_empty() {
            list = list.push(
                container(text("没有未提交的改动").size(11).color(tree.muted)).padding(Padding {
                    top: 10.0,
                    right: 8.0,
                    bottom: 10.0,
                    left: 8.0,
                }),
            );
        }
        for change in &status.changes {
            list = list.push(self.git_change_row(status, change));
        }

        let list = scrollable(list)
            .height(Length::Fill)
            .direction(theme_ui::thin_scrollbar())
            .style(theme_ui::scrollbar_style);

        let composer = column![
            text_input("提交信息", &self.git_message)
                .id(GIT_MESSAGE_ID)
                .on_input(Message::GitMessageChanged)
                .on_submit(Message::GitCommit)
                .size(12)
                .padding(Padding {
                    top: 5.0,
                    right: 6.0,
                    bottom: 5.0,
                    left: 6.0,
                })
                .width(Length::Fill)
                .style(|_theme, status| studio::input_style(status, false)),
            row![
                action_button("暂存全部", Message::GitStageAll),
                action_button("提交", Message::GitCommit),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(6)
        .width(Length::Fill);

        column![
            row![
                text("分支").size(10).color(tree.muted),
                text(status.branch.clone()).size(11).color(tree.text),
                space::horizontal(),
                text(format!("{} 个改动", status.changes.len()))
                    .size(10)
                    .color(tree.muted),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            list,
            composer,
        ]
        .spacing(10)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    /// One changed file in the Git tab; Markdown files open on click.
    fn git_change_row(
        &self,
        status: &git::Status,
        change: &git::Change,
    ) -> Element<'static, Message> {
        let tree = ui().tree;
        let relative = change
            .path
            .strip_prefix(&status.root)
            .unwrap_or(&change.path);
        let name = relative.to_string_lossy().replace('\\', "/");
        let code = change
            .code
            .chars()
            .find(|character| *character != ' ')
            .unwrap_or('?');

        let label = container(
            row![
                text(code.to_string())
                    .size(10)
                    .color(ui().status_bar.accent)
                    .width(Length::Fixed(14.0)),
                text(name.clone()).size(11).color(tree.text),
            ]
            .spacing(4)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .padding(Padding {
            top: 5.0,
            right: 8.0,
            bottom: 5.0,
            left: 4.0,
        })
        .width(Length::Fill);

        if is_markdown(&name) {
            button(label)
                .on_press(Message::OpenFile(Some(change.path.clone())))
                .width(Length::Fill)
                .padding(0)
                .style(|_theme, status| row_style(status, false))
                .into()
        } else {
            label.into()
        }
    }

    /// The file tree shown in the "Files" tab.
    fn files_panel(&self, doc: &Document, git: Option<&git::Status>) -> Element<'static, Message> {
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
            tree = tree.push(self.explorer_row(doc, entry, git));
        }
        tree.into()
    }

    /// One row of the file tree: a folder that toggles, or a file that opens.
    fn explorer_row(
        &self,
        doc: &Document,
        entry: &ExplorerEntry,
        git: Option<&git::Status>,
    ) -> Element<'static, Message> {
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
        let (glyph, glyph_size) = if entry.is_dir {
            if self.explorer.expanded.contains(&entry.path) {
                ('\u{E70D}', 10.0)
            } else {
                ('\u{E76C}', 10.0)
            }
        } else {
            ('\u{E8A5}', 13.0)
        };
        let tree = ui().tree;
        let color = if selected {
            tree.selected_text
        } else {
            tree.text
        };

        let changed =
            !entry.is_dir && git.is_some_and(|status| status.modified.contains(&entry.path));
        let mut content = row![
            row_icon(glyph, glyph_size, tree.muted, 14.0),
            text(entry.name.clone()).size(12).color(color),
        ]
        .spacing(4)
        .align_y(Alignment::Center)
        .width(Length::Fill);
        if changed {
            content = content.push(space::horizontal());
            content = content.push(text("●").size(7).color(ui().status_bar.accent));
        }

        let label = container(content)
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

/// The heading outline, which jumps the caret to a section. A heading with
/// sub-headings carries a chevron that folds its section away.
fn outline_items(
    doc: &Document,
    outline: &[OutlineItem],
    collapsed: &HashSet<usize>,
) -> Element<'static, Message> {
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
        let tree = ui().tree;
        for index in visible_outline(outline, collapsed) {
            let item = &outline[index];
            let selected = current == Some(index);
            let color = if selected {
                tree.selected_text
            } else {
                tree.text
            };
            // The chevron and the label shift together, so each level reads as
            // a step in a tree rather than as a differently padded label.
            let indent = 6.0 + 14.0 * f32::from(item.level.saturating_sub(1));
            let (size, weight) = match item.level {
                1 => (13.0, Weight::Bold),
                2 => (12.0, Weight::Normal),
                _ => (11.5, Weight::Normal),
            };
            let font = Font {
                weight,
                ..ui().ui_font
            };
            let has_children = outline
                .get(index + 1)
                .is_some_and(|next| next.level > item.level);
            let folded = collapsed.contains(&item.byte);

            let toggle: Element<'static, Message> = if has_children {
                button(row_icon(
                    if folded { '\u{E76C}' } else { '\u{E70D}' },
                    10.0,
                    tree.muted,
                    16.0,
                ))
                .on_press(Message::ToggleOutline(item.byte))
                .width(Length::Fixed(16.0))
                .padding(0)
                .style(|_theme, _status| button::Style::default())
                .into()
            } else {
                container(text("")).width(Length::Fixed(16.0)).into()
            };

            let label = container(text(item.text.clone()).size(size).font(font).color(color))
                .padding(Padding {
                    top: 6.0,
                    right: 10.0,
                    bottom: 6.0,
                    left: 4.0,
                });

            items = items.push(
                container(
                    row![
                        toggle,
                        button(label)
                            .on_press(Message::JumpTo(item.byte))
                            .width(Length::Fill)
                            .padding(0)
                            .style(move |_theme, status| row_style(status, selected)),
                    ]
                    .align_y(Alignment::Center)
                    .width(Length::Fill),
                )
                .width(Length::Fill)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: indent,
                }),
            );
        }
    }

    items.into()
}

/// Indices of the outline items visible with `collapsed` headings folded.
///
/// A folded heading hides every following heading deeper than it, up to the
/// next heading at its own level or above.
fn visible_outline(outline: &[OutlineItem], collapsed: &HashSet<usize>) -> Vec<usize> {
    let mut visible = Vec::new();
    // Levels of the folded headings whose sections we are inside.
    let mut folded_levels: Vec<u8> = Vec::new();
    for (index, item) in outline.iter().enumerate() {
        while folded_levels
            .last()
            .is_some_and(|level| item.level <= *level)
        {
            folded_levels.pop();
        }
        if !folded_levels.is_empty() {
            continue;
        }
        visible.push(index);
        if collapsed.contains(&item.byte) {
            folded_levels.push(item.level);
        }
    }
    visible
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

/// The scrolling card shared by the file tree and the outline.
fn tree_container(content: Element<'static, Message>) -> Element<'static, Message> {
    container(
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
    })
    .into()
}

/// The Files / Outline / Git switch, closed by a hairline that divides it from
/// the workspace controls below.
fn tab_strip(current: SidebarTab) -> Element<'static, Message> {
    column![
        row![
            tab_button("文件", SidebarTab::Files, current == SidebarTab::Files),
            tab_button("大纲", SidebarTab::Outline, current == SidebarTab::Outline),
            tab_button("Git", SidebarTab::Git, current == SidebarTab::Git),
        ]
        .spacing(4)
        .width(Length::Fill),
        section_rule(),
    ]
    .width(Length::Fill)
    .into()
}

fn section_label(label: &'static str) -> Element<'static, Message> {
    let font = Font {
        weight: Weight::Medium,
        ..ui().ui_font
    };
    container(text(label).size(11).font(font).color(ui().shell.subtle))
        .width(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: 2.0,
            bottom: 0.0,
            left: 2.0,
        })
        .into()
}

/// A header row of fixed height, so the rule below it does not move when the
/// tab changes the controls it holds.
fn header_row(content: Element<'static, Message>) -> Element<'static, Message> {
    container(content)
        .width(Length::Fill)
        .height(Length::Fixed(23.0))
        .align_y(Alignment::Center)
        .into()
}

/// A hairline under a section heading, separating the controls from the list.
fn section_rule() -> Element<'static, Message> {
    container(space::horizontal())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(|_| container::Style {
            background: Some(ui().tabs.border.into()),
            ..Default::default()
        })
        .into()
}

/// The short line under the active tab, sitting on the section rule.
fn tab_indicator(selected: bool) -> Element<'static, Message> {
    container(space::horizontal())
        .width(Length::Fixed(22.0))
        .height(Length::Fixed(2.0))
        .style(move |_| container::Style {
            background: if selected {
                Some(ui().tabs.active_text.into())
            } else {
                None
            },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(1.0),
            },
            ..Default::default()
        })
        .into()
}

/// A sidebar tab ("Files" / "Outline").
fn tab_button(label: &'static str, tab: SidebarTab, selected: bool) -> Element<'static, Message> {
    let font = Font {
        weight: if selected {
            Weight::Medium
        } else {
            Weight::Normal
        },
        ..ui().ui_font
    };
    button(
        column![text(label).size(12).font(font), tab_indicator(selected)]
            .spacing(3)
            .align_x(Alignment::Center)
            .width(Length::Fill),
    )
    .on_press(Message::SelectTab(tab))
    .width(Length::Fill)
    .padding(Padding {
        top: 5.0,
        right: 8.0,
        bottom: 0.0,
        left: 8.0,
    })
    .style(move |_theme, status| {
        let shell = ui().shell;
        let tabs = ui().tabs;
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: None,
            text_color: if selected || hovered {
                tabs.active_text
            } else {
                shell.muted
            },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(0.0),
            },
            ..Default::default()
        }
    })
    .into()
}

/// A bordered action button for the Git tab.
fn action_button(label: &'static str, message: Message) -> Element<'static, Message> {
    button(text(label).size(11))
        .on_press(message)
        .padding(Padding {
            top: 4.0,
            right: 10.0,
            bottom: 4.0,
            left: 10.0,
        })
        .style(|_theme, status| {
            let palette = ui().button;
            let background = match status {
                button::Status::Hovered => Some(palette.hover_bg.into()),
                button::Status::Pressed => Some(palette.pressed_bg.into()),
                _ => Some(palette.background.into()),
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

/// The icon font Windows ships for its own UI glyphs.
fn icon_font() -> Font {
    Font::with_name("Segoe MDL2 Assets")
}

/// A glyph from the icon font, centred in a fixed-width cell so tree rows
/// keep their indent.
fn row_icon(glyph: char, size: f32, color: Color, width: f32) -> Element<'static, Message> {
    container(
        text(glyph.to_string())
            .font(icon_font())
            .size(size)
            .color(color),
    )
    .width(Length::Fixed(width))
    .align_x(Alignment::Center)
    .into()
}

/// Re-read the tree from disk; F5 and the header button share this action.
fn refresh_button() -> Element<'static, Message> {
    button(row_icon('\u{E72C}', 13.0, ui().tree.muted, 15.0))
        .on_press(Message::RefreshFiles)
        .padding(Padding {
            top: 4.0,
            right: 6.0,
            bottom: 4.0,
            left: 6.0,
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
                    radius: Radius::from((ui().metrics.radius - 2.0).max(1.0)),
                },
                ..Default::default()
            }
        })
        .into()
}

/// The current order as a small select; pressing it opens the sort menu.
fn sort_menu_button(
    current: SortMode,
    reverse: bool,
    menu_open: bool,
) -> Element<'static, Message> {
    let label = match current {
        SortMode::Name => "名称",
        SortMode::Modified => "时间",
        SortMode::Size => "大小",
    };
    let font = Font {
        weight: Weight::Medium,
        ..ui().ui_font
    };
    button(
        row![
            text(format!("{label} {}", sort_glyph(current, reverse)))
                .size(11)
                .font(font),
            text('\u{E70D}')
                .font(icon_font())
                .size(10.0)
                .color(ui().tree.muted),
        ]
        .spacing(3)
        .align_y(Alignment::Center),
    )
    .on_press(Message::SortMenuRequest)
    .padding(Padding {
        top: 4.0,
        right: 6.0,
        bottom: 4.0,
        left: 8.0,
    })
    .style(move |_theme, status| {
        let shell = ui().shell;
        let tabs = ui().tabs;
        let background = match status {
            button::Status::Hovered | button::Status::Pressed => tabs.active_bg,
            _ if menu_open => tabs.active_bg,
            _ => tabs.hover_bg,
        };
        button::Style {
            background: Some(background.into()),
            text_color: tabs.active_text,
            border: Border {
                color: if menu_open { shell.subtle } else { tabs.border },
                width: 1.0,
                radius: Radius::from((ui().metrics.radius - 2.0).max(1.0)),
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

/// How the tree orders the files of a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortMode {
    /// A→Z by name.
    #[default]
    Name,
    /// Newest first.
    Modified,
    /// Largest first.
    Size,
}

/// The arrow that matches `mode` under the current reverse flag.
pub fn sort_glyph(mode: SortMode, reverse: bool) -> &'static str {
    // "time" and "size" read best newest/largest first, so their natural order
    // is the descending one.
    let descending = match mode {
        SortMode::Name => reverse,
        SortMode::Modified | SortMode::Size => !reverse,
    };
    if descending { "↓" } else { "↑" }
}

/// A Markdown file plus the metadata the tree can sort it by.
struct FileEntry {
    name: String,
    path: PathBuf,
    modified: Option<std::time::SystemTime>,
    size: u64,
}

/// Order one folder's files. The metadata orders put the newest/largest first
/// and fall back to the name, so equal keys keep a predictable order. `reverse`
/// flips the whole order, including the name tie-break.
fn sort_files(files: &mut [FileEntry], mode: SortMode, reverse: bool) {
    let by_name = |a: &FileEntry, b: &FileEntry| a.name.to_lowercase().cmp(&b.name.to_lowercase());
    files.sort_by(|a, b| {
        let order = match mode {
            SortMode::Name => by_name(a, b),
            SortMode::Modified => b.modified.cmp(&a.modified).then_with(|| by_name(a, b)),
            SortMode::Size => b.size.cmp(&a.size).then_with(|| by_name(a, b)),
        };
        if reverse { order.reverse() } else { order }
    });
}

/// The file tree: a folder to browse, or a single file.
#[derive(Default)]
struct Explorer {
    root: Option<PathBuf>,
    entries: Vec<ExplorerEntry>,
    expanded: HashSet<PathBuf>,
    sort: SortMode,
    /// Whether the chosen order is flipped.
    reverse: bool,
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

    fn set_sort(&mut self, sort: SortMode) {
        if self.sort != sort {
            self.sort = sort;
            self.rebuild();
        }
    }

    /// Flip or restore the chosen order without touching the key.
    fn set_reverse(&mut self, reverse: bool) {
        if self.reverse != reverse {
            self.reverse = reverse;
            self.rebuild();
        }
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
                // The repository metadata is never part of the document tree.
                if name != ".git" {
                    folders.push((name, path));
                }
            } else if kind.is_file() && is_markdown(&name) {
                let metadata = entry.metadata().ok();
                files.push(FileEntry {
                    name,
                    path,
                    modified: metadata.as_ref().and_then(|meta| meta.modified().ok()),
                    size: metadata.map_or(0, |meta| meta.len()),
                });
            }
        }

        folders.sort_by(|a, b| {
            let order = a.0.to_lowercase().cmp(&b.0.to_lowercase());
            if self.reverse { order.reverse() } else { order }
        });
        sort_files(&mut files, self.sort, self.reverse);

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
        for file in files {
            self.entries.push(ExplorerEntry {
                path: file.path,
                name: file.name,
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
    use super::{Explorer, FileEntry, Sidebar, SortMode, is_markdown, sort_files, visible_outline};
    use core::markdown::OutlineItem;
    use std::collections::HashSet;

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
    fn the_git_directory_stays_out_of_the_tree() {
        let dir = std::env::temp_dir().join(format!("rusk_sidebar_git_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git")).expect("create git dir");
        std::fs::create_dir_all(dir.join("notes")).expect("create notes");
        std::fs::write(dir.join("a.md"), "# a").expect("write a");

        let mut explorer = Explorer::default();
        explorer.open_dir(dir.clone());

        let names: Vec<&str> = explorer
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert!(!names.contains(&".git"), "git metadata stays hidden");
        assert!(names.contains(&"notes"));
        assert!(names.contains(&"a.md"));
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

    /// A heading at `byte` with the given level; the text and line do not
    /// matter for folding.
    fn heading(level: u8, byte: usize) -> OutlineItem {
        OutlineItem {
            level,
            text: format!("h{level}"),
            byte,
            line: 0,
        }
    }

    #[test]
    fn a_folded_heading_hides_only_its_section() {
        let outline = vec![
            heading(1, 0),
            heading(2, 10),
            heading(3, 20),
            heading(2, 30),
            heading(1, 40),
        ];

        let open = HashSet::new();
        assert_eq!(visible_outline(&outline, &open), vec![0, 1, 2, 3, 4]);

        // Folding the first H1 hides everything up to the next H1.
        let mut folded = HashSet::new();
        folded.insert(0);
        assert_eq!(visible_outline(&outline, &folded), vec![0, 4]);

        // Folding an inner H2 keeps its parent and siblings visible.
        let mut folded = HashSet::new();
        folded.insert(10);
        assert_eq!(visible_outline(&outline, &folded), vec![0, 1, 3, 4]);

        // Folding a heading without children changes nothing.
        let mut folded = HashSet::new();
        folded.insert(20);
        assert_eq!(visible_outline(&outline, &folded), vec![0, 1, 2, 3, 4]);
    }

    /// A file entry with just the metadata the sort orders read.
    fn file(name: &str, age: u64, size: u64) -> FileEntry {
        FileEntry {
            name: name.to_owned(),
            path: name.into(),
            modified: Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(age)),
            size,
        }
    }

    fn names(files: &[FileEntry]) -> Vec<&str> {
        files.iter().map(|file| file.name.as_str()).collect()
    }

    #[test]
    fn file_sort_orders_by_name_time_and_size() {
        let mut files = vec![
            file("b.md", 20, 10),
            file("a.md", 10, 30),
            file("c.md", 30, 20),
        ];
        // A file whose metadata is unavailable still sorts consistently.
        files.push(FileEntry {
            name: "z.md".into(),
            path: "z.md".into(),
            modified: None,
            size: 0,
        });

        sort_files(&mut files, SortMode::Name, false);
        assert_eq!(names(&files), vec!["a.md", "b.md", "c.md", "z.md"]);

        sort_files(&mut files, SortMode::Modified, false);
        assert_eq!(names(&files), vec!["c.md", "b.md", "a.md", "z.md"]);

        sort_files(&mut files, SortMode::Size, false);
        assert_eq!(names(&files), vec!["a.md", "c.md", "b.md", "z.md"]);

        sort_files(&mut files, SortMode::Name, true);
        assert_eq!(names(&files), vec!["z.md", "c.md", "b.md", "a.md"]);

        sort_files(&mut files, SortMode::Modified, true);
        assert_eq!(names(&files), vec!["z.md", "a.md", "b.md", "c.md"]);

        sort_files(&mut files, SortMode::Size, true);
        assert_eq!(names(&files), vec!["z.md", "b.md", "c.md", "a.md"]);
    }

    #[test]
    fn the_panel_picks_mode_and_direction_separately() {
        let mut explorer = Explorer::default();

        explorer.set_sort(SortMode::Size);
        assert_eq!((explorer.sort, explorer.reverse), (SortMode::Size, false));

        explorer.set_sort(SortMode::Size);
        assert_eq!(
            (explorer.sort, explorer.reverse),
            (SortMode::Size, false),
            "picking the active mode keeps the direction"
        );

        explorer.set_reverse(true);
        assert_eq!((explorer.sort, explorer.reverse), (SortMode::Size, true));

        explorer.set_sort(SortMode::Name);
        assert_eq!(
            (explorer.sort, explorer.reverse),
            (SortMode::Name, true),
            "a new mode keeps the chosen direction"
        );
    }
}
