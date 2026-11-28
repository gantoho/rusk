//! Iced application: a source-first Markdown editor.

use std::path::{Path, PathBuf};

use iced::border::Radius;
use iced::widget::space;
use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Border, Color, Element, Font, Length, Padding, Subscription, Task, Theme};

use core::markdown::{Block, BlockKind, OutlineItem, ParsedDocument, PrefixKind};
use core::nodes::{line_of, line_starts, segment};
use core::{Document, Edit, EditKind, Selection, Transaction, ViewMode};

use crate::editor::{self, Projected};
use crate::menu;
use crate::sidebar::{Sidebar, SidebarTab};
use crate::theme::*;

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

/// Shell font: a CJK-first family keeps Chinese labels the same size as Latin
/// in the sidebar, toolbar and status bar.
#[cfg(target_os = "windows")]
const UI_FONT: Font = Font::with_name("Microsoft YaHei UI");
#[cfg(not(target_os = "windows"))]
const UI_FONT: Font = Font::DEFAULT;

pub fn run(initial: Option<PathBuf>) -> iced::Result {
    iced::application(move || App::new(initial.clone()), App::update, App::view)
        .title("Rusk")
        .theme(Theme::Dark)
        .default_font(UI_FONT)
        .window_size(iced::Size::new(1180.0, 820.0))
        .centered()
        .subscription(App::subscription)
        .run()
}

struct App {
    doc: Document,
    projected: Projected,
    outline: Vec<OutlineItem>,
    sidebar: Sidebar,
    menu: Option<menu::MenuHandle>,
}

impl App {
    fn new(initial: Option<PathBuf>) -> Self {
        let mut doc = Document::new();
        if let Some(path) = initial {
            match Document::open(&path) {
                Ok(opened) => doc = opened,
                Err(err) => eprintln!("rusk: open failed: {err}"),
            }
        }
        let outline = doc.outline();
        let projected = project(&mut doc);
        let mut sidebar = Sidebar::default();
        if let Some(path) = doc.path() {
            sidebar.reveal(path);
        }
        Self {
            doc,
            projected,
            outline,
            sidebar,
            menu: None,
        }
    }
}

/// Recompute the projection from the document's current text and selection.
fn project(doc: &mut Document) -> Projected {
    let source = doc.text();
    if doc.mode() == ViewMode::Source {
        return Projected::from_source(&source);
    }
    let selection = doc.selection();
    let base_dir = doc
        .path()
        .and_then(|path| path.parent())
        .map(Path::to_path_buf);
    let parsed = doc.parsed();
    Projected::new_with_base_dir(&source, parsed, selection, base_dir.as_deref())
}

#[derive(Debug, Clone)]
pub enum Message {
    Editor(editor::Message),
    OpenFile(Option<PathBuf>),
    SaveFile(Option<PathBuf>),
    JumpTo(usize),
    OpenFolderDialog,
    OpenFolder(Option<PathBuf>),
    ToggleDir(PathBuf),
    SelectTab(SidebarTab),
    ToggleOpenMenu,
    WindowOpened(iced::window::Id),
    MenuReady(u64),
    Menu(menu::Action),
    Quit,
}

impl App {
    fn update(&mut self, message: Message) -> Task<Message> {
        // A menu click is just another way to trigger an editor command.
        let message = match message {
            Message::Menu(action) => match menu_message(action) {
                Some(message) => message,
                None => return Task::none(),
            },
            message => message,
        };
        match message {
            Message::Editor(editor::Message::Edit(transaction)) => {
                let transaction = normalize_empty_code_insertion(&mut self.doc, transaction);
                let edits_fence = transaction
                    .edits
                    .iter()
                    .any(|edit| edit.replacement.chars().any(|c| c == '`' || c == '~'));
                let edits_newline = transaction
                    .edits
                    .iter()
                    .any(|edit| edit.replacement.contains('\n'));
                self.doc.apply_transaction(transaction);

                // A fence line being typed stays literal until it is committed,
                // so it cannot swallow or merge with a neighbouring code block.
                if edits_newline {
                    self.doc.set_typing_line(None);
                } else if edits_fence {
                    let text = self.doc.text();
                    let head = self.doc.selection().head.min(text.len());
                    let line_start = text[..head].rfind('\n').map_or(0, |i| i + 1);
                    let line_end = text[line_start..]
                        .find('\n')
                        .map_or(text.len(), |o| line_start + o);
                    if editor::fence_line(&text[line_start..line_end]).is_some() {
                        self.doc.set_typing_line(Some(line_start));
                    }
                }
            }
            Message::Editor(editor::Message::InsertStructuralLine) => {
                extend_block(&mut self.doc);
            }
            Message::Editor(editor::Message::DeleteStructuralLine) => {
                remove_structural_line(&mut self.doc);
            }
            Message::Editor(editor::Message::Enter) => {
                insert_newline(&mut self.doc);
            }
            Message::Editor(editor::Message::Select(selection)) => {
                self.doc.set_selection(selection);
            }
            Message::Editor(editor::Message::ToggleMode) => {
                self.doc.toggle_mode();
            }
            Message::Editor(editor::Message::Undo) => {
                self.doc.undo();
            }
            Message::Editor(editor::Message::Redo) => {
                self.doc.redo();
            }
            Message::Editor(editor::Message::Save) => {
                if self.doc.path().is_some() {
                    if let Err(err) = self.doc.save() {
                        eprintln!("rusk: save failed: {err}");
                    }
                } else {
                    return save_dialog();
                }
            }
            Message::Editor(editor::Message::SaveAs) => {
                return save_dialog();
            }
            Message::Editor(editor::Message::Open) => {
                self.sidebar.close_open_menu();
                return open_dialog();
            }
            Message::OpenFile(Some(path)) => {
                // Clicking the file that is already open must not reload it and
                // throw away unsaved edits.
                if self.doc.path() != Some(path.as_path()) {
                    match Document::open(&path) {
                        Ok(doc) => self.doc = doc,
                        Err(err) => eprintln!("rusk: open failed: {err}"),
                    }
                }
                self.sidebar.reveal(&path);
            }
            Message::SaveFile(Some(path)) => {
                if let Err(err) = self.doc.save_to(path) {
                    eprintln!("rusk: save failed: {err}");
                }
            }
            Message::OpenFile(None) | Message::SaveFile(None) => {}
            Message::JumpTo(byte) => {
                self.doc.set_selection(Selection::caret(byte));
            }
            Message::OpenFolderDialog => {
                self.sidebar.close_open_menu();
                return open_folder_dialog();
            }
            Message::OpenFolder(Some(path)) => {
                self.sidebar.open_dir(path);
            }
            Message::OpenFolder(None) => {}
            Message::ToggleDir(path) => {
                self.sidebar.toggle_dir(&path);
            }
            Message::SelectTab(tab) => {
                self.sidebar.set_tab(tab);
            }
            Message::ToggleOpenMenu => {
                self.sidebar.toggle_open_menu();
            }
            Message::WindowOpened(id) => {
                if self.menu.is_none() {
                    return iced::window::raw_id::<Message>(id).map(Message::MenuReady);
                }
            }
            Message::MenuReady(raw) => {
                self.menu = menu::MenuHandle::install(raw as isize);
            }
            Message::Quit => {
                return iced::window::latest().and_then(iced::window::close::<Message>);
            }
            // Menu clicks are translated before this match is reached.
            Message::Menu(_) => {}
        }

        self.normalize_typing_line();
        let projected = project(&mut self.doc);
        self.projected = projected;
        self.outline = self.doc.outline();
        Task::none()
    }

    /// Drop the provisional fencing state once the caret leaves the line or the
    /// line no longer looks like a fence opener.
    fn normalize_typing_line(&mut self) {
        commit_typing_line(&mut self.doc);
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            iced::window::open_events().map(Message::WindowOpened),
            menu::events().map(Message::Menu),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        #[allow(unused_mut)]
        let mut main = column![
            Element::new(editor::editor(&self.doc, &self.projected, Message::Editor,)),
            divider(),
            self.status_bar(),
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        // Platforms without a native menu bar keep the in-app toolbar.
        #[cfg(not(windows))]
        {
            main = column![self.toolbar(), main]
                .width(Length::Fill)
                .height(Length::Fill);
        }

        container(row![self.sidebar.view(&self.doc, &self.outline), main])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(WINDOW_BG.into()),
                ..Default::default()
            })
            .into()
    }

    /// The document name shown in the status bar.
    fn document_name(&self) -> String {
        self.doc
            .path()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("Untitled.md")
            .to_owned()
    }

    /// A slim status bar: document, caret position and the view mode.
    fn status_bar(&self) -> Element<'static, Message> {
        let (line, column) = self.doc.line_col();
        let mode = match self.doc.mode() {
            ViewMode::Source => "SOURCE",
            ViewMode::Projection => "PREVIEW",
        };

        let mut document = row![text(self.document_name()).size(12).color(TEXT)]
            .spacing(6)
            .align_y(Alignment::Center);
        if self.doc.dirty() {
            document = document.push(text("●").size(8).color(ACCENT));
        }

        container(
            row![
                document,
                space::horizontal(),
                text(format!("Ln {line}, Col {column}"))
                    .size(11)
                    .color(SUBTLE),
                mode_pill(mode),
            ]
            .spacing(14)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(Padding {
            top: 4.0,
            right: 16.0,
            bottom: 4.0,
            left: 16.0,
        })
        .style(|_| container::Style {
            background: Some(TOOLBAR_BG.into()),
            ..Default::default()
        })
        .into()
    }

    #[cfg(not(windows))]
    fn toolbar(&self) -> Element<'static, Message> {
        let mode = match self.doc.mode() {
            ViewMode::Source => "SOURCE",
            ViewMode::Projection => "PREVIEW",
        };

        let document = column![
            text(self.document_name()).size(14).color(TEXT),
            text("Markdown document").size(10).color(SUBTLE),
        ]
        .spacing(1);

        let mode_badge = button(text(mode).size(9).color(ACCENT))
            .on_press(Message::Editor(editor::Message::ToggleMode))
            .padding(Padding {
                top: 4.0,
                right: 10.0,
                bottom: 4.0,
                left: 10.0,
            })
            .style(|_theme, status| {
                let background = match status {
                    button::Status::Hovered => Color::from_rgba(0.478, 0.635, 0.968, 0.24),
                    _ => ACCENT_SOFT,
                };
                button::Style {
                    background: Some(background.into()),
                    text_color: ACCENT,
                    border: Border {
                        color: ACCENT_SOFT,
                        width: 1.0,
                        radius: Radius::from(999.0),
                    },
                    ..Default::default()
                }
            });

        container(
            row![
                document,
                space::horizontal(),
                mode_badge,
                ghost_button("Undo", Message::Editor(editor::Message::Undo)),
                ghost_button("Redo", Message::Editor(editor::Message::Redo)),
                ghost_button("Open", Message::Editor(editor::Message::Open)),
                primary_button("Save", Message::Editor(editor::Message::Save)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding(Padding {
            top: 10.0,
            right: 16.0,
            bottom: 10.0,
            left: 20.0,
        })
        .style(|_| container::Style {
            background: Some(TOOLBAR_BG.into()),
            border: Border {
                color: BORDER,
                width: 1.0,
                radius: Radius::from(0.0),
            },
            ..Default::default()
        })
        .into()
    }
}

fn divider() -> Element<'static, Message> {
    container(space::horizontal())
        .height(Length::Fixed(1.0))
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(BORDER.into()),
            ..Default::default()
        })
        .into()
}

/// The clickable view-mode pill shown in the status bar.
fn mode_pill(mode: &'static str) -> Element<'static, Message> {
    button(text(mode).size(9).color(ACCENT))
        .on_press(Message::Editor(editor::Message::ToggleMode))
        .padding(Padding {
            top: 3.0,
            right: 9.0,
            bottom: 3.0,
            left: 9.0,
        })
        .style(|_theme, status| {
            let background = match status {
                button::Status::Hovered => Color::from_rgba(0.478, 0.635, 0.968, 0.24),
                _ => ACCENT_SOFT,
            };
            button::Style {
                background: Some(background.into()),
                text_color: ACCENT,
                border: Border {
                    color: ACCENT_SOFT,
                    width: 1.0,
                    radius: Radius::from(999.0),
                },
                ..Default::default()
            }
        })
        .into()
}

#[cfg(not(windows))]
fn ghost_button(label: &'static str, message: Message) -> Element<'static, Message> {
    button(text(label).size(12).color(TEXT))
        .on_press(message)
        .padding(Padding {
            top: 6.0,
            right: 12.0,
            bottom: 6.0,
            left: 12.0,
        })
        .style(|_theme, status| {
            let background: Option<iced::Background> = match status {
                button::Status::Hovered => Some(HOVER.into()),
                button::Status::Pressed => Some(PRESSED.into()),
                _ => None,
            };
            button::Style {
                background,
                text_color: TEXT,
                border: Border {
                    color: BORDER,
                    width: 1.0,
                    radius: Radius::from(7.0),
                },
                ..Default::default()
            }
        })
        .into()
}

#[cfg(not(windows))]
fn primary_button(label: &'static str, message: Message) -> Element<'static, Message> {
    button(text(label).size(12).color(INK))
        .on_press(message)
        .padding(Padding {
            top: 6.0,
            right: 14.0,
            bottom: 6.0,
            left: 14.0,
        })
        .style(|_theme, status| {
            let background = match status {
                button::Status::Hovered => Color::from_rgb(0.560, 0.705, 0.995),
                button::Status::Pressed => Color::from_rgb(0.400, 0.560, 0.900),
                _ => ACCENT,
            };
            button::Style {
                background: Some(background.into()),
                text_color: INK,
                border: Border {
                    color: background,
                    width: 1.0,
                    radius: Radius::from(7.0),
                },
                ..Default::default()
            }
        })
        .into()
}

/// Translate a native menu action into the message that performs it.
fn menu_message(action: menu::Action) -> Option<Message> {
    Some(match action {
        menu::Action::OpenFile => Message::Editor(editor::Message::Open),
        menu::Action::OpenFolder => Message::OpenFolderDialog,
        menu::Action::Save => Message::Editor(editor::Message::Save),
        menu::Action::SaveAs => Message::Editor(editor::Message::SaveAs),
        menu::Action::Undo => Message::Editor(editor::Message::Undo),
        menu::Action::Redo => Message::Editor(editor::Message::Redo),
        menu::Action::ToggleMode => Message::Editor(editor::Message::ToggleMode),
        menu::Action::Exit => Message::Quit,
    })
}

/// Commit a fence line that is being typed once the caret leaves it.
///
/// A half-typed opener must not stay "open" in the parse: if a later closing
/// fence exists (an older code block below), CommonMark would pair the two and
/// swallow everything in between. When the user moves away, insert the missing
/// closer so the blocks stay separate. An intentional, already-closed block is
/// left untouched.
fn commit_typing_line(doc: &mut Document) {
    let Some(line) = doc.typing_line() else {
        return;
    };
    let text = doc.text();
    let head = doc.selection().head.min(text.len());
    let caret_line_start = text[..head].rfind('\n').map_or(0, |i| i + 1);
    let Some(rest) = text.get(line..) else {
        doc.set_typing_line(None);
        return;
    };
    let line_end = line + rest.find('\n').unwrap_or(rest.len());
    let Some((fence, count)) = editor::fence_line(&text[line..line_end]) else {
        doc.set_typing_line(None);
        return;
    };
    if caret_line_start == line {
        return; // still editing the fence line itself
    }
    doc.set_typing_line(None);

    let parsed = doc.parsed();
    let starts = line_starts(&text);
    let opening_line = line_of(&starts, line);
    let Some(block) = parsed.blocks.iter().find(|block| {
        matches!(&block.kind, BlockKind::CodeBlock(_))
            && line_of(&starts, block.range.start) == opening_line
    }) else {
        return;
    };
    let fences = block
        .prefix
        .iter()
        .filter(|prefix| prefix.kind == PrefixKind::Fence)
        .count();
    // Another fence opener inside the body means this block was closed by an
    // unrelated, distant fence rather than by its own closer.
    let nested = text[block.content.clone()]
        .split('\n')
        .any(|body| editor::fence_line(body).is_some());
    if fences >= 2 && !nested {
        return;
    }

    let closer = fence.to_string().repeat(count.max(3));
    let insertion = format!("\n{closer}");
    let selection = doc.selection();
    let shift = insertion.len();
    let anchor = if selection.anchor >= line_end {
        selection.anchor + shift
    } else {
        selection.anchor
    };
    let head = if selection.head >= line_end {
        selection.head + shift
    } else {
        selection.head
    };
    doc.apply_transaction(Transaction::new(
        vec![Edit::replace(line_end..line_end, insertion)],
        Selection::new(anchor, head),
        EditKind::Structural,
    ));
}

/// Keep an empty fence's closing line on its own line when typing starts.
///
/// In a two-line empty block (` ```lang ` / ` ``` `) the first character would
/// otherwise land at the start of the closing fence, turning it into
/// ` ```langhello ` / ` ``` `. Insert the text plus a newline instead, with the
/// caret right after the text.
fn normalize_empty_code_insertion(doc: &mut Document, transaction: Transaction) -> Transaction {
    let [edit] = transaction.edits.as_slice() else {
        return transaction;
    };
    if edit.range.start != edit.range.end
        || edit.replacement.is_empty()
        || edit.replacement.ends_with('\n')
    {
        return transaction;
    }
    let at = edit.range.start;
    let parsed = doc.parsed();
    let empty_fence = parsed.blocks.iter().any(|block| {
        matches!(&block.kind, BlockKind::CodeBlock(_))
            && block.content.start == at
            && block.content.end == at
            && block
                .prefix
                .iter()
                .any(|prefix| prefix.kind == PrefixKind::Fence && prefix.range.start == at)
    });
    if !empty_fence {
        return transaction;
    }
    Transaction::new(
        vec![Edit::replace(at..at, format!("{}\n", edit.replacement))],
        Selection::caret(at + edit.replacement.len()),
        transaction.kind,
    )
}

/// Remove the table row or list item at the caret.
///
/// Table rows are removed line by line, with the header and delimiter rows
/// protected. A list item removes its whole leaf block, marker included.
fn remove_structural_line(doc: &mut Document) {
    let text = doc.text();
    let head = doc.selection().head.min(text.len());
    let line_start = text[..head].rfind('\n').map_or(0, |index| index + 1);
    let line_end = text[line_start..]
        .find('\n')
        .map_or(text.len(), |offset| line_start + offset);
    let starts = line_starts(&text);

    let range = {
        let parsed = doc.parsed();
        let Some(block) = block_at_caret(&text, parsed, head) else {
            return;
        };
        if matches!(&block.kind, BlockKind::Table) {
            let row =
                line_of(&starts, line_start).saturating_sub(line_of(&starts, block.range.start));
            if row <= 1 {
                return; // keep the header and the delimiter row
            }
            (line_start, (line_end + 1).min(text.len()))
        } else if block.list_marker.is_some()
            && !matches!(
                &block.kind,
                BlockKind::CodeBlock(_) | BlockKind::Table | BlockKind::FrontMatter
            )
        {
            // The leaf block's range starts after the marker, so remove whole
            // source lines: from the marker line to the block's last line.
            let first_line = line_of(&starts, block.range.start);
            let last_byte = block.range.end.saturating_sub(1).max(block.range.start);
            let last_line = line_of(&starts, last_byte);
            let start = starts[first_line];
            let last_start = starts[last_line];
            let end = text[last_start..]
                .find('\n')
                .map_or(text.len(), |offset| last_start + offset + 1);
            (start, end)
        } else {
            return;
        }
    };
    let (start, end) = range;
    if start >= end {
        return;
    }
    doc.apply_transaction(Transaction::new(
        vec![Edit::replace(start..end, String::new())],
        Selection::caret(start),
        EditKind::Structural,
    ));
}

/// Insert a new table row or list item after the caret's line.
///
/// Rendered tables and lists never expose their raw source, so this maps the
/// structural line straight into the document instead of asking the user to
/// switch to source mode.
fn extend_block(doc: &mut Document) {
    let head = doc.selection().head;
    let text = doc.text();
    let starts = line_starts(&text);
    let caret_line = line_of(&starts, head);

    enum Target {
        Table {
            columns: usize,
            delimiter_line: usize,
        },
        List {
            prefix: String,
        },
    }

    let target = {
        let parsed = doc.parsed();
        block_at_caret(&text, parsed, head).and_then(|block| match &block.kind {
            BlockKind::Table => {
                let columns = block
                    .table
                    .as_ref()
                    .map(|table| {
                        table
                            .rows
                            .iter()
                            .map(|row| row.cells.len())
                            .max()
                            .unwrap_or(0)
                    })
                    .unwrap_or(0)
                    .max(1);
                Some(Target::Table {
                    columns,
                    delimiter_line: line_of(&starts, block.range.start) + 1,
                })
            }
            _ => {
                block.list_marker.as_ref()?;
                let prefix_end = block.content.start.min(text.len());
                let prefix_start = text[..prefix_end].rfind('\n').map_or(0, |i| i + 1);
                Some(Target::List {
                    prefix: next_list_prefix(&text[prefix_start..prefix_end]),
                })
            }
        })
    };

    let Some(target) = target else {
        return;
    };

    let (line, line_text, caret_offset) = match target {
        Target::Table {
            columns,
            delimiter_line,
        } => {
            // A row inserted above the delimiter row would not be part of the
            // table, so clamp the insertion point to the delimiter.
            (
                caret_line.max(delimiter_line),
                format!("|{}", "  |".repeat(columns)),
                2,
            )
        }
        Target::List { prefix } => {
            let offset = prefix.len();
            (caret_line, prefix, offset)
        }
    };

    let (insert_at, insertion, caret) = match starts.get(line + 1).copied() {
        Some(next) => (next, format!("{line_text}\n"), next + caret_offset),
        None => (
            text.len(),
            format!("\n{line_text}"),
            text.len() + 1 + caret_offset,
        ),
    };

    doc.apply_transaction(Transaction::new(
        vec![Edit::replace(insert_at..insert_at, insertion)],
        Selection::caret(caret),
        EditKind::Structural,
    ));
    doc.set_typing_line(None);
}

/// Insert a newline at the caret, continuing a list or blockquote line.
///
/// Rendered lists and quotes hide their source markers, so plain Enter must add
/// the next marker itself; otherwise the "new line" would silently leave the
/// list or quote. An empty item or quote line exits it instead.
fn insert_newline(doc: &mut Document) {
    let head = doc.selection().head;
    let text = doc.text();
    let starts = line_starts(&text);
    let caret_line = line_of(&starts, head);
    let line_start = starts[caret_line];
    let line_end = line_start
        + text[line_start..]
            .find('\n')
            .unwrap_or(text.len() - line_start);

    enum Next {
        Insert(String),
        ClearPrefix(usize),
        /// Enter inside a rendered table adds a row rather than splitting the
        /// source row (which would corrupt the table).
        TableRow,
    }

    let next = {
        let parsed = doc.parsed();
        match block_at_caret(&text, parsed, head) {
            Some(block)
                if block.list_marker.is_some()
                    && !matches!(
                        &block.kind,
                        BlockKind::CodeBlock(_) | BlockKind::Table | BlockKind::FrontMatter
                    )
                    && line_start <= block.content.start =>
            {
                let prefix_end = block.content.start.min(line_end);
                if text[prefix_end..line_end].trim().is_empty() {
                    Next::ClearPrefix(prefix_end)
                } else {
                    Next::Insert(format!(
                        "\n{}",
                        next_list_prefix(&text[line_start..prefix_end])
                    ))
                }
            }
            Some(block) if block.quote_depth > 0 => {
                let line = &text[line_start..line_end];
                let prefix_len = quote_prefix_len(line);
                if prefix_len > 0 && line[prefix_len..].trim().is_empty() {
                    Next::ClearPrefix(line_start + prefix_len)
                } else {
                    Next::Insert(format!("\n{}", "> ".repeat(block.quote_depth)))
                }
            }
            Some(block) if matches!(&block.kind, BlockKind::Table) => Next::TableRow,
            _ => {
                // An empty quote line (`> `) belongs to no block, so the quote
                // arm above never sees it. Enter there should still exit the
                // quote by clearing the marker instead of adding a plain line.
                let line = &text[line_start..line_end];
                let prefix_len = quote_prefix_len(line);
                if prefix_len > 0 && line[prefix_len..].trim().is_empty() {
                    Next::ClearPrefix(line_start + prefix_len)
                } else {
                    Next::Insert("\n".to_owned())
                }
            }
        }
    };

    match next {
        Next::Insert(insertion) => {
            let caret = head + insertion.len();
            doc.apply_transaction(Transaction::new(
                vec![Edit::replace(head..head, insertion)],
                Selection::caret(caret),
                EditKind::Structural,
            ));
        }
        Next::ClearPrefix(end) => {
            doc.apply_transaction(Transaction::new(
                vec![Edit::delete(line_start..end)],
                Selection::caret(line_start),
                EditKind::Structural,
            ));
        }
        Next::TableRow => {
            extend_block(doc);
            return;
        }
    }
    doc.set_typing_line(None);
}

/// The block whose node owns the caret's line, if any.
///
/// Blank separator lines are owned by no node, which is what keeps Enter on a
/// blank line from continuing a list or quote above it.
fn block_at_caret<'a>(text: &str, parsed: &'a ParsedDocument, head: usize) -> Option<&'a Block> {
    let map = segment(text, parsed);
    let index = map.active(head)?;
    parsed.blocks.get(map.nodes[index].block)
}

/// The byte length of a line's leading blockquote markers (`> ` repeats).
fn quote_prefix_len(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut index = 0;
    loop {
        let spaces_start = index;
        while index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'>' {
            return spaces_start;
        }
        index += 1;
        if index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
            index += 1;
        }
        if index >= bytes.len() {
            return index;
        }
    }
}

/// The marker for the next sibling item: the same bullet/prefix, with an
/// ordered number incremented.
fn next_list_prefix(prefix: &str) -> String {
    // The marker may sit behind blockquote markers (`> 1. `), so find the
    // first digit run followed by `.` or `)` instead of looking at the start.
    let Some(start) = prefix
        .char_indices()
        .find(|(_, c)| c.is_ascii_digit())
        .map(|(index, _)| index)
    else {
        return prefix.to_owned();
    };
    let digits = prefix[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .count();
    let after = &prefix[start + digits..];
    if !after.starts_with('.') && !after.starts_with(')') {
        return prefix.to_owned();
    }
    let number: u64 = prefix[start..start + digits].parse().unwrap_or(0);
    format!("{}{}{}", &prefix[..start], number + 1, after)
}

/// Open a native "save as" dialog and report the chosen path.
fn save_dialog() -> Task<Message> {
    Task::perform(
        async {
            rfd::AsyncFileDialog::new()
                .add_filter("Markdown", &["md", "markdown"])
                .set_file_name("untitled.md")
                .save_file()
                .await
                .map(|handle| handle.path().to_path_buf())
        },
        Message::SaveFile,
    )
}

/// Open a native "open" dialog and report the chosen path.
fn open_dialog() -> Task<Message> {
    Task::perform(
        async {
            rfd::AsyncFileDialog::new()
                .add_filter("Markdown", &["md", "markdown", "txt"])
                .pick_file()
                .await
                .map(|handle| handle.path().to_path_buf())
        },
        Message::OpenFile,
    )
}

/// Open a native "pick folder" dialog and report the chosen path.
fn open_folder_dialog() -> Task<Message> {
    Task::perform(
        async {
            rfd::AsyncFileDialog::new()
                .pick_folder()
                .await
                .map(|handle| handle.path().to_path_buf())
        },
        Message::OpenFolder,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_list_prefix_increments_ordered_markers() {
        assert_eq!(next_list_prefix("- "), "- ");
        assert_eq!(next_list_prefix("  1. "), "  2. ");
        assert_eq!(next_list_prefix("12) "), "13) ");
        assert_eq!(next_list_prefix("> 1. "), "> 2. ");
        assert_eq!(next_list_prefix("> > 9) "), "> > 10) ");
    }

    #[test]
    fn ctrl_enter_adds_a_table_row_after_the_caret() {
        let source = "| a | b |\n| - | - |\n| 1 | 2 |\n";
        let mut doc = Document::from_text(source);
        let head = doc.text().find('1').expect("first cell");
        doc.set_selection(Selection::caret(head));

        extend_block(&mut doc);
        assert!(
            doc.text().contains("\n|  |  |\n"),
            "new empty row: {:?}",
            doc.text()
        );
    }

    #[test]
    fn ctrl_enter_adds_a_list_item() {
        let source = "- one\n";
        let mut doc = Document::from_text(source);
        doc.set_selection(Selection::caret(3));

        extend_block(&mut doc);
        assert_eq!(doc.text(), "- one\n- \n");
    }

    #[test]
    fn enter_continues_a_list() {
        let mut doc = Document::from_text("- one\n");
        doc.set_selection(Selection::caret(5));

        insert_newline(&mut doc);
        assert_eq!(doc.text(), "- one\n- \n");
    }

    #[test]
    fn enter_continues_a_quote() {
        let mut doc = Document::from_text("> quoted\n");
        doc.set_selection(Selection::caret(8));

        insert_newline(&mut doc);
        assert_eq!(doc.text(), "> quoted\n> \n");
    }

    #[test]
    fn enter_on_an_empty_item_exits_the_list() {
        let mut doc = Document::from_text("- \n");
        doc.set_selection(Selection::caret(2));

        insert_newline(&mut doc);
        assert_eq!(doc.text(), "\n");
    }

    #[test]
    fn enter_on_an_empty_quote_line_exits_the_quote() {
        // `> ` is not owned by any block, so this must be handled by the line
        // itself rather than the block lookup.
        let mut doc = Document::from_text("> quoted\n> \n");
        doc.set_selection(Selection::caret(11));

        insert_newline(&mut doc);
        assert_eq!(doc.text(), "> quoted\n\n");
    }

    #[test]
    fn leaving_an_unclosed_fence_commits_a_closer() {
        // The first fence would otherwise pair with the older block's closer
        // and swallow ` ```rust ` and its body.
        let mut doc = Document::from_text("```\n```rust\nfn x() {}\n```\n");
        doc.set_typing_line(Some(0));
        doc.set_selection(Selection::caret(10));

        commit_typing_line(&mut doc);

        assert_eq!(doc.typing_line(), None);
        assert_eq!(doc.text(), "```\n```\n```rust\nfn x() {}\n```\n");
    }

    #[test]
    fn leaving_a_closed_fence_keeps_it_intact() {
        let mut doc = Document::from_text("```rust\nfn x() {}\n```\n");
        doc.set_typing_line(Some(0));
        doc.set_selection(Selection::caret(20));

        commit_typing_line(&mut doc);

        assert_eq!(doc.text(), "```rust\nfn x() {}\n```\n");
    }

    #[test]
    fn typing_into_a_two_line_empty_fence_adds_a_content_line() {
        let mut doc = Document::from_text("```rust\n```\n");
        let transaction = Transaction::new(
            vec![Edit::replace(8..8, "hello")],
            Selection::caret(13),
            EditKind::Insert,
        );

        let transaction = normalize_empty_code_insertion(&mut doc, transaction);
        doc.apply_transaction(transaction);

        assert_eq!(doc.text(), "```rust\nhello\n```\n");
        assert_eq!(doc.selection().head, 13);
    }

    #[test]
    fn ctrl_shift_enter_removes_a_table_row() {
        let source = "| a | b |\n| - | - |\n| 1 | 2 |\n| 3 | 4 |\n";
        let mut doc = Document::from_text(source);
        let head = doc.text().find('3').expect("cell");
        doc.set_selection(Selection::caret(head));

        remove_structural_line(&mut doc);

        assert!(!doc.text().contains("| 3 | 4 |"), "{:?}", doc.text());
        assert!(doc.text().contains("| 1 | 2 |"), "{:?}", doc.text());
    }

    #[test]
    fn ctrl_shift_enter_keeps_the_table_header() {
        let source = "| a | b |\n| - | - |\n| 1 | 2 |\n";
        let mut doc = Document::from_text(source);
        doc.set_selection(Selection::caret(2));

        remove_structural_line(&mut doc);

        assert_eq!(doc.text(), source);
    }

    #[test]
    fn ctrl_shift_enter_removes_a_list_item() {
        let mut doc = Document::from_text("- one\n- two\n- three\n");
        let head = doc.text().find("two").expect("item");
        doc.set_selection(Selection::caret(head));

        remove_structural_line(&mut doc);

        assert_eq!(doc.text(), "- one\n- three\n");
    }
}
