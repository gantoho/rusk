//! Iced application: a source-first Markdown editor.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use iced::border::Radius;
use iced::widget::space;
use iced::widget::{button, column, container, mouse_area, row, stack, text};
use iced::{Alignment, Border, Color, Element, Length, Padding, Subscription, Task, Theme};

use core::markdown::{Block, BlockKind, OutlineItem, ParsedDocument, PrefixKind};
use core::nodes::{line_of, line_starts, segment};
use core::{Document, Edit, EditKind, Selection, Transaction, ViewMode};

use crate::editor::{self, Projected};
use crate::menu;
use crate::settings;
use crate::sidebar::{Sidebar, SidebarTab};
use crate::theme_lab;
use crate::theme_ui::{self, ui};

pub fn run(
    initial: Option<PathBuf>,
    theme_request: Option<String>,
    theme_dev: Option<String>,
    theme_lab: bool,
) -> iced::Result {
    // Resolve the theme once at startup; widgets read it from the slot. A bad
    // theme file must never prevent the editor from opening.
    let project_root = std::env::current_dir()
        .ok()
        .and_then(|dir| theme::project_root(&dir));
    let dev = theme_dev.is_some();
    let request = theme_dev.as_deref().or(theme_request.as_deref());
    let loaded = match theme::load(request, project_root.as_deref()) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("rusk: theme: {error}; falling back to builtin:dark");
            theme::LoadedTheme::builtin()
        }
    };
    theme_ui::install(&loaded.theme);
    let theme_path = loaded.path;
    let theme_spec = loaded.theme;

    iced::application(
        move || {
            App::new(
                initial.clone(),
                theme_path.clone(),
                project_root.clone(),
                theme_spec.clone(),
                dev,
                theme_lab,
            )
        },
        App::update,
        App::view,
    )
    .title("Rusk")
    .theme(Theme::Dark)
    .default_font(ui().ui_font)
    .window_size(iced::Size::new(1240.0, 860.0))
    .centered()
    .subscription(App::subscription)
    .run()
}

struct App {
    doc: Document,
    projected: Projected,
    outline: Vec<OutlineItem>,
    sidebar: Sidebar,
    /// The top-level menu currently open in the in-app menu bar.
    open_menu: Option<menu::Menu>,
    /// The theme file being watched, if the active theme came from disk.
    theme_path: Option<PathBuf>,
    theme_mtime: Option<SystemTime>,
    /// The last reload result, shown in the status bar.
    theme_status: Option<String>,
    project_root: Option<PathBuf>,
    /// The resolved theme, kept for the inspector.
    theme_spec: theme::Theme,
    /// Whether `--theme-dev` opened the inspector.
    theme_dev: bool,
    /// Whether the watched theme file is polled for changes.
    auto_reload: bool,
    /// The in-app settings / theme studio panel.
    panel: Option<settings::PanelState>,
    /// The browser-based theme lab, when its server is running.
    lab: Option<theme_lab::Lab>,
    /// The last lab status line, shown beside the theme status.
    lab_status: Option<String>,
}

impl App {
    fn new(
        initial: Option<PathBuf>,
        theme_path: Option<PathBuf>,
        project_root: Option<PathBuf>,
        theme_spec: theme::Theme,
        theme_dev: bool,
        theme_lab: bool,
    ) -> Self {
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
        let theme_mtime = theme_path.as_deref().and_then(file_mtime);
        let mut app = Self {
            doc,
            projected,
            outline,
            sidebar,
            open_menu: None,
            theme_path,
            theme_mtime,
            theme_status: None,
            project_root,
            theme_spec,
            theme_dev,
            auto_reload: true,
            panel: None,
            lab: None,
            lab_status: None,
        };
        if theme_lab {
            app.start_theme_lab();
        }
        app
    }

    /// Open the settings dialog.
    fn open_panel(&mut self) {
        let choices = self.theme_choices();
        let project_dir = self.project_root.as_deref().map(theme::project_dir);
        let global_dir = theme::global_dir();
        let mut panel = settings::PanelState::new(
            self.theme_spec.clone(),
            self.theme_path.clone(),
            choices,
            project_dir,
            global_dir,
        );
        panel.status = self.theme_status.clone();
        self.panel = Some(panel);
    }

    /// Launch the theme studio in its own process and window.
    fn open_studio(&mut self) {
        let request = self
            .theme_path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                if self.theme_spec == theme::Theme::builtin_light() {
                    "builtin:light".to_owned()
                } else {
                    "builtin:dark".to_owned()
                }
            });
        match spawn_studio(&request) {
            Ok(()) => self.theme_status = Some("已打开主题工作台".to_owned()),
            Err(error) => self.theme_status = Some(format!("无法打开主题工作台：{error}")),
        }
    }

    /// Start the browser-based theme lab, or reopen its page if it is running.
    fn start_theme_lab(&mut self) {
        if let Some(lab) = &self.lab {
            self.lab_status = Some(match lab.open_browser() {
                Ok(()) => format!("主题实验室已重新打开：{}", lab.url),
                Err(error) => format!("浏览器未打开（{error}），请手动访问：{}", lab.url),
            });
            return;
        }

        match theme_lab::Lab::start(
            self.theme_spec.clone(),
            self.theme_path.clone(),
            self.project_root.clone(),
        ) {
            Ok(lab) => {
                self.lab_status = Some(match lab.open_browser() {
                    Ok(()) => format!("主题实验室已启动：{}", lab.url),
                    Err(error) => format!("浏览器未打开（{error}），请手动访问：{}", lab.url),
                });
                self.lab = Some(lab);
            }
            Err(error) => self.lab_status = Some(format!("无法启动主题实验室：{error}")),
        }
    }

    /// Apply previews and saved paths reported by the lab server.
    fn drain_lab(&mut self) {
        let events = self
            .lab
            .as_ref()
            .map(theme_lab::Lab::drain)
            .unwrap_or_default();
        for event in events {
            match event {
                theme_lab::LabEvent::Theme(theme) => {
                    theme_ui::install(&theme);
                    self.theme_spec = *theme;
                    self.theme_status = Some("主题实验室：预览已更新".to_owned());
                }
                theme_lab::LabEvent::Saved(path) => {
                    self.theme_path = Some(path.clone());
                    self.theme_mtime = file_mtime(&path);
                    self.theme_status = Some(format!("已保存：{}", path.display()));
                }
            }
        }
    }

    /// Built-in themes plus every theme found on disk.
    fn theme_choices(&self) -> Vec<settings::ThemeChoice> {
        let mut choices = vec![
            settings::ThemeChoice {
                label: "Rusk Dark".to_owned(),
                request: "builtin:dark".to_owned(),
                source: "内置",
                path: None,
            },
            settings::ThemeChoice {
                label: "Rusk Light".to_owned(),
                request: "builtin:light".to_owned(),
                source: "内置",
                path: None,
            },
        ];
        for info in theme::list(self.project_root.as_deref()) {
            let source = match info.source {
                theme::Source::Project => "项目",
                theme::Source::Global => "全局",
                theme::Source::Builtin | theme::Source::Path => "文件",
            };
            choices.push(settings::ThemeChoice {
                label: info.name,
                request: info.path.to_string_lossy().into_owned(),
                source,
                path: Some(info.path),
            });
        }
        choices
    }

    /// Install the panel draft as the live theme.
    fn install_panel_draft(&mut self, panel: &mut settings::PanelState) {
        theme_ui::install(&panel.draft);
        self.theme_spec = panel.draft.clone();
        panel.mark_changed();
    }

    /// Write the panel draft to a file and adopt it as the saved theme.
    fn write_panel(&mut self, panel: &mut settings::PanelState, mut path: PathBuf) {
        if path.extension().is_none() {
            path.set_extension("toml");
        }
        let name = panel.draft.meta.name.trim().to_owned();
        if name.is_empty() {
            panel.status = Some("主题名称不能为空".to_owned());
            return;
        }
        // The studio writes a complete theme, so drop inheritance: a copied
        // theme must not depend on a parent that may not sit beside it.
        let mut snapshot = panel.draft.clone();
        snapshot.meta.name = name;
        snapshot.meta.extends = None;

        match theme::save_file(&path, &snapshot) {
            Ok(()) => {
                panel.draft = snapshot.clone();
                panel.base = snapshot;
                panel.path = Some(path.clone());
                panel.dirty = false;
                panel.status = Some(format!("已保存：{}", path.display()));
                self.theme_path = Some(path.clone());
                self.theme_mtime = file_mtime(&path);
                self.theme_spec = panel.draft.clone();
                self.theme_status = panel.status.clone();
                panel.choices = self.theme_choices();
            }
            Err(error) => panel.status = Some(format!("保存失败：{error}")),
        }
    }

    /// Handle a message from the settings / studio panel.
    fn update_panel(&mut self, message: settings::Message) -> Task<Message> {
        let Some(mut panel) = self.panel.take() else {
            return Task::none();
        };
        let mut task = Task::none();

        match message {
            settings::Message::Ignore => {}
            settings::Message::SelectTab(tab) => {
                panel.tab = tab;
            }
            settings::Message::Close => {
                theme_ui::install(&panel.base);
                self.theme_spec = panel.base.clone();
                self.theme_status = Some(if panel.dirty {
                    "主题改动已还原".to_owned()
                } else {
                    "主题面板已关闭".to_owned()
                });
                return Task::none();
            }
            settings::Message::ApplyTheme(index) => {
                let choice = panel.choices.get(index).cloned();
                if let Some(choice) = choice {
                    match theme::load(Some(&choice.request), self.project_root.as_deref()) {
                        Ok(loaded) => {
                            panel.replace(loaded.theme.clone(), loaded.path.clone());
                            panel.status = Some(format!("已应用：{}", loaded.theme.meta.name));
                            self.theme_spec = loaded.theme;
                            self.theme_path = loaded.path;
                            self.theme_mtime = self.theme_path.as_deref().and_then(file_mtime);
                            theme_ui::install(&panel.draft);
                        }
                        Err(error) => panel.status = Some(format!("无法应用主题：{error}")),
                    }
                }
            }
            settings::Message::RefreshThemes => {
                panel.choices = self.theme_choices();
                panel.status = Some("已重新扫描主题目录".to_owned());
            }
            settings::Message::SetFontSize(value) => {
                panel.draft.fonts.size = value;
                self.install_panel_draft(&mut panel);
            }
            settings::Message::SetLineHeight(value) => {
                panel.draft.fonts.line_height = value;
                self.install_panel_draft(&mut panel);
            }
            settings::Message::SetSidebarWidth(value) => {
                panel.draft.metrics.sidebar_width = value;
                self.install_panel_draft(&mut panel);
            }
            settings::Message::SetRadius(value) => {
                panel.draft.metrics.radius = value;
                self.install_panel_draft(&mut panel);
            }
            settings::Message::SetCardRadius(value) => {
                panel.draft.metrics.card_radius = value;
                self.install_panel_draft(&mut panel);
            }
            settings::Message::SetPaddingX(value) => {
                panel.draft.metrics.content_padding_x = value;
                self.install_panel_draft(&mut panel);
            }
            settings::Message::SetPaddingTop(value) => {
                panel.draft.metrics.content_padding_top = value;
                self.install_panel_draft(&mut panel);
            }
            settings::Message::ToggleAutoReload => {
                self.auto_reload = !self.auto_reload;
                panel.status = Some(if self.auto_reload {
                    "自动重载已开启".to_owned()
                } else {
                    "自动重载已关闭".to_owned()
                });
            }
            settings::Message::ReloadTheme => match panel.path.clone() {
                Some(path) => {
                    let request = path.to_string_lossy().into_owned();
                    match theme::load(Some(&request), self.project_root.as_deref()) {
                        Ok(loaded) => {
                            panel.replace(loaded.theme.clone(), loaded.path.clone());
                            panel.status = Some("主题已重新载入".to_owned());
                            self.theme_spec = loaded.theme;
                            self.theme_path = loaded.path;
                            self.theme_mtime = self.theme_path.as_deref().and_then(file_mtime);
                            theme_ui::install(&panel.draft);
                        }
                        Err(error) => panel.status = Some(format!("重载失败：{error}")),
                    }
                }
                None => panel.status = Some("内置主题没有可重载的文件".to_owned()),
            },
            settings::Message::OpenStudio => {
                self.open_studio();
                panel.status = Some("已打开主题工作台".to_owned());
            }
            settings::Message::PickUiFont => {
                if let Some((family, size)) = crate::native_dialog::pick_font(
                    panel.draft.fonts.ui_family.as_deref(),
                    panel.draft.fonts.size,
                ) {
                    panel.draft.fonts.ui_family = Some(family);
                    panel.draft.fonts.size = size;
                    self.install_panel_draft(&mut panel);
                }
            }
            settings::Message::PickEditorFont => {
                if let Some((family, size)) = crate::native_dialog::pick_font(
                    panel.draft.fonts.mono_family.as_deref(),
                    panel.draft.fonts.size,
                ) {
                    panel.draft.fonts.mono_family = Some(family);
                    panel.draft.fonts.size = size;
                    self.install_panel_draft(&mut panel);
                }
            }
            settings::Message::Save => match panel.path.clone() {
                Some(path) => self.write_panel(&mut panel, path),
                None => task = save_theme_dialog(&panel.draft.meta.name),
            },
            settings::Message::SaveAs => task = save_theme_dialog(&panel.draft.meta.name),
            settings::Message::SavePath(Some(path)) => self.write_panel(&mut panel, path),
            settings::Message::SavePath(None) => {
                panel.status = Some("已取消保存".to_owned());
            }
            settings::Message::SaveToProject => {
                match panel
                    .project_dir
                    .clone()
                    .or_else(|| self.project_root.as_deref().map(theme::project_dir))
                {
                    Some(dir) => {
                        let path =
                            dir.join(format!("{}.toml", theme::slug(&panel.draft.meta.name)));
                        self.write_panel(&mut panel, path);
                    }
                    None => panel.status = Some("未找到项目主题目录".to_owned()),
                }
            }
            settings::Message::SaveToGlobal => match panel.global_dir.clone() {
                Some(dir) => {
                    let path = dir.join(format!("{}.toml", theme::slug(&panel.draft.meta.name)));
                    self.write_panel(&mut panel, path);
                }
                None => panel.status = Some("未找到全局主题目录".to_owned()),
            },
            settings::Message::ResetDraft => {
                panel.draft = panel.base.clone();
                panel.dirty = false;
                panel.status = Some("已还原到已保存的主题".to_owned());
                theme_ui::install(&panel.draft);
                self.theme_spec = panel.draft.clone();
            }
        }

        self.theme_status = panel.status.clone();
        self.panel = Some(panel);
        task
    }

    /// Reload the watched theme when the file changed.
    fn reload_theme(&mut self) {
        if !self.auto_reload || self.panel.is_some() {
            return;
        }
        let Some(path) = self.theme_path.clone() else {
            return;
        };
        let modified = file_mtime(&path);
        if modified.is_none() || modified == self.theme_mtime {
            return;
        }
        // Record the stamp first so a broken file is not retried every tick.
        self.theme_mtime = modified;

        let request = path.to_string_lossy().into_owned();
        match theme::load(Some(&request), self.project_root.as_deref()) {
            Ok(loaded) => {
                theme_ui::install(&loaded.theme);
                self.theme_spec = loaded.theme;
                self.theme_status = Some("Theme: reloaded".to_owned());
            }
            Err(error) => {
                self.theme_status = Some(format!("Theme error: {error}"));
            }
        }
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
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
    /// Open or close a top-level menu in the in-app menu bar.
    ToggleMenu(menu::Menu),
    /// Move the open menu to another top-level entry.
    HoverMenu(menu::Menu),
    /// Dismiss the open menu.
    CloseMenu,
    Menu(menu::Action),
    /// Poll the watched theme file for changes.
    ThemeTick,
    /// Copy a token name from the inspector.
    CopyToken(String),
    /// Open the native settings panel.
    OpenSettings,
    /// Open the in-app theme studio.
    OpenStudio,
    /// Open the browser-based theme lab.
    OpenThemeLab,
    /// Poll the lab server for previews and save results.
    LabTick,
    /// A message from the settings / studio panel.
    Panel(settings::Message),
    Quit,
}

impl App {
    fn update(&mut self, message: Message) -> Task<Message> {
        // The settings dialog is modal: while it is open, editor and menu
        // messages are ignored so the document behind it cannot change.
        if self.panel.is_some()
            && !matches!(
                &message,
                Message::Panel(_) | Message::ThemeTick | Message::Quit
            )
        {
            return Task::none();
        }
        // A menu click is just another way to trigger an editor command.
        let message = match message {
            Message::Menu(action) => {
                self.open_menu = None;
                match menu_message(action) {
                    Some(message) => message,
                    None => return Task::none(),
                }
            }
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
            Message::Editor(editor::Message::ToggleTask(at)) => {
                toggle_task(&mut self.doc, at);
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
            Message::ToggleMenu(menu) => {
                self.open_menu = if self.open_menu == Some(menu) {
                    None
                } else {
                    Some(menu)
                };
                // Menu visibility does not touch the document.
                return Task::none();
            }
            Message::HoverMenu(menu) => {
                if self.open_menu.is_some() {
                    self.open_menu = Some(menu);
                }
                return Task::none();
            }
            Message::CloseMenu => {
                self.open_menu = None;
                return Task::none();
            }
            Message::CopyToken(token) => {
                return iced::clipboard::write(token);
            }
            Message::ThemeTick => {
                // Reloading only touches the theme; projection and outline stay
                // as they are, so the caret and scroll position survive.
                self.reload_theme();
                return Task::none();
            }
            Message::OpenSettings => {
                self.open_panel();
            }
            Message::OpenStudio => {
                self.open_studio();
            }
            Message::OpenThemeLab => {
                self.start_theme_lab();
                return Task::none();
            }
            Message::LabTick => {
                self.drain_lab();
                return Task::none();
            }
            Message::Panel(message) => {
                return self.update_panel(message);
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
        let mut subscriptions = Vec::new();
        // While the lab is open its unsaved preview owns the theme; reloading
        // the file underneath it would revert the preview on every tick.
        if self.auto_reload
            && self.theme_path.is_some()
            && self.panel.is_none()
            && self.lab.is_none()
        {
            // Polling also catches the "write a temp file and rename" style of
            // saving that a naive file watch would miss.
            subscriptions
                .push(iced::time::every(Duration::from_millis(500)).map(|_| Message::ThemeTick));
        }
        if self.lab.is_some() {
            // The server pushes as soon as a stylesheet parses; this only bounds
            // how long a preview waits before the app applies it.
            subscriptions
                .push(iced::time::every(theme_lab::POLL_INTERVAL).map(|_| Message::LabTick));
        }
        Subscription::batch(subscriptions)
    }

    fn view(&self) -> Element<'_, Message> {
        let metrics = ui().metrics;
        let padding = metrics.content_padding_x;
        // The header follows the editor's centred measure: a max-width strip
        // centred in the pane, so the two line up on wide windows.
        let crumbs = container(text(self.breadcrumb()).size(10).color(ui().editor.syntax))
            .width(Length::Fill)
            .padding(Padding {
                top: 0.0,
                right: padding,
                bottom: 0.0,
                left: padding,
            })
            .max_width(editor::MEASURE + padding * 2.0 + metrics.scrollbar_gutter);
        let header = container(crumbs)
            .width(Length::Fill)
            .center_x(Length::Fill)
            .padding(Padding {
                top: 10.0,
                right: 0.0,
                bottom: 8.0,
                left: 0.0,
            })
            .style(|_| container::Style {
                background: Some(ui().editor.background.into()),
                ..Default::default()
            });

        let canvas: Element<'_, Message> =
            Element::new(editor::editor(&self.doc, &self.projected, Message::Editor));
        let mut editor_area: Element<'_, Message> = column![header, canvas]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        if self.theme_dev {
            editor_area = row![
                editor_area,
                crate::inspector::view(&self.theme_spec, self.theme_status.as_deref()),
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        }

        let body = row![self.sidebar.view(&self.doc, &self.outline), editor_area]
            .width(Length::Fill)
            .height(Length::Fill);

        let mut content: Element<'_, Message> = column![
            menu::bar(self.open_menu),
            body,
            divider(),
            self.status_bar(),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into();

        if self.panel.is_none()
            && let Some(menu) = self.open_menu
        {
            // Clicking anywhere below the bar closes the menu; the click
            // catcher starts under the bar so the bar itself stays usable.
            let catcher = column![
                space::vertical().height(Length::Fixed(menu::BAR_HEIGHT)),
                mouse_area(
                    container(space::horizontal())
                        .width(Length::Fill)
                        .height(Length::Fill)
                )
                .on_press(Message::CloseMenu),
            ]
            .width(Length::Fill)
            .height(Length::Fill);

            let layer = column![
                space::vertical().height(Length::Fixed(menu::BAR_HEIGHT - 2.0)),
                row![
                    space::horizontal().width(Length::Fixed(menu::offset(menu))),
                    menu::dropdown(menu),
                ]
                .width(Length::Fill),
            ]
            .width(Length::Fill)
            .height(Length::Fill);

            content = stack![content, catcher, layer]
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

        if let Some(panel) = &self.panel {
            let card = settings::dialog(panel, self.auto_reload);
            let overlay = mouse_area(
                container(card)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding(32)
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .style(|_| container::Style {
                        background: Some(Color::from_rgba(0.0, 0.0, 0.0, 0.62).into()),
                        ..Default::default()
                    }),
            )
            .on_press(Message::Panel(settings::Message::Ignore));
            content = stack![content, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(ui().shell.window_bg.into()),
                ..Default::default()
            })
            .into()
    }

    /// The trailing path segments shown above the editor, like a breadcrumb.
    fn breadcrumb(&self) -> String {
        let Some(path) = self.doc.path() else {
            return "未命名".to_owned();
        };
        let text = path.display().to_string().replace('\\', "/");
        let parts: Vec<&str> = text.split('/').filter(|part| !part.is_empty()).collect();
        if parts.is_empty() {
            return text;
        }
        let start = parts.len().saturating_sub(2);
        parts[start..].join(" / ")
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
            ViewMode::Source => "源码",
            ViewMode::Projection => "预览",
        };

        let palette = ui().status_bar;
        let mut document = row![text(self.document_name()).size(11).color(palette.text)]
            .spacing(6)
            .align_y(Alignment::Center);
        if self.doc.dirty() {
            document = document.push(text("●").size(7).color(palette.accent));
        }

        let mut meta = row![
            text(format!("行 {line}, 列 {column}"))
                .size(10)
                .color(palette.muted),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        if let Some(message) = &self.theme_status {
            meta = meta.push(text(message.clone()).size(10).color(palette.muted));
        }
        if let Some(message) = &self.lab_status {
            meta = meta.push(text(message.clone()).size(10).color(palette.muted));
        }
        meta = meta.push(mode_pill(mode));

        container(row![document, space::horizontal(), meta].align_y(Alignment::Center))
            .width(Length::Fill)
            .padding(Padding {
                top: 4.0,
                right: 12.0,
                bottom: 4.0,
                left: 16.0,
            })
            .style(|_| container::Style {
                background: Some(ui().status_bar.background.into()),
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
            background: Some(ui().status_bar.border.into()),
            ..Default::default()
        })
        .into()
}

/// The clickable view-mode pill shown in the status bar.
fn mode_pill(mode: &'static str) -> Element<'static, Message> {
    button(text(mode).size(10))
        .on_press(Message::Editor(editor::Message::ToggleMode))
        .padding(Padding {
            top: 3.0,
            right: 10.0,
            bottom: 3.0,
            left: 10.0,
        })
        .style(|_theme, status| {
            let shell = ui().shell;
            let active = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: active.then(|| shell.hover.into()),
                text_color: if active { shell.text } else { shell.muted },
                border: Border {
                    color: shell.border,
                    width: 1.0,
                    radius: Radius::from(999.0),
                },
                ..Default::default()
            }
        })
        .into()
}

/// Translate a menu action into the message that performs it.
fn menu_message(action: menu::Action) -> Option<Message> {
    Some(match action {
        menu::Action::OpenFile => Message::Editor(editor::Message::Open),
        menu::Action::OpenFolder => Message::OpenFolderDialog,
        menu::Action::Save => Message::Editor(editor::Message::Save),
        menu::Action::SaveAs => Message::Editor(editor::Message::SaveAs),
        menu::Action::Undo => Message::Editor(editor::Message::Undo),
        menu::Action::Redo => Message::Editor(editor::Message::Redo),
        menu::Action::ToggleMode => Message::Editor(editor::Message::ToggleMode),
        menu::Action::OpenStudio => Message::OpenStudio,
        menu::Action::OpenThemeLab => Message::OpenThemeLab,
        menu::Action::OpenSettings => Message::OpenSettings,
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

/// Flip a task list item's checkbox between `[ ]` and `[x]`.
///
/// The rendered box covers the source marker, so the click is resolved to the
/// item's source start instead of a caret position.
fn toggle_task(doc: &mut Document, at: usize) {
    let text = doc.text();
    let at = at.min(text.len());
    let end = text[at..]
        .find('\n')
        .map_or(text.len(), |offset| at + offset);
    let Some(open) = text[at..end].find('[').map(|offset| at + offset) else {
        return;
    };
    let rest = &text[open..end];
    let replacement = if rest.starts_with("[ ]") {
        "[x]"
    } else if rest.starts_with("[x]") || rest.starts_with("[X]") {
        "[ ]"
    } else {
        return;
    };
    // Same width, so the caret and every other offset stay valid.
    doc.apply_transaction(Transaction::new(
        vec![Edit::replace(open..open + 3, replacement.to_owned())],
        doc.selection(),
        EditKind::Structural,
    ));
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

/// Spawn the same binary in the standalone theme studio mode.
fn spawn_studio(request: &str) -> std::io::Result<()> {
    let executable = std::env::current_exe()?;
    let mut command = std::process::Command::new(executable);
    command.arg("--theme-studio").arg("--theme").arg(request);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Do not flash a console window for the secondary GUI process.
        command.creation_flags(0x0800_0000);
    }
    command.spawn().map(|_| ())
}

/// Open a native "save theme" dialog and report the chosen path.
fn save_theme_dialog(name: &str) -> Task<Message> {
    let file_name = format!("{}.toml", theme::slug(name));
    Task::perform(
        async move {
            rfd::AsyncFileDialog::new()
                .add_filter("Rusk theme", &["toml", "json"])
                .set_file_name(file_name)
                .save_file()
                .await
                .map(|handle| handle.path().to_path_buf())
        },
        |path| Message::Panel(settings::Message::SavePath(path)),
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
