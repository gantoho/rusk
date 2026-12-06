//! Iced application: a source-first Markdown editor.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use iced::border::Radius;
use iced::widget::space;
use iced::widget::{button, column, container, mouse_area, responsive, row, stack, text};
use iced::{
    Alignment, Border, Color, Element, Font, Length, Padding, Shadow, Subscription, Task, Theme,
    Vector,
};

use core::markdown::{Block, BlockKind, OutlineItem, ParsedDocument, PrefixKind};
use core::nodes::{line_of, line_starts, segment};
use core::{Document, Edit, EditKind, Selection, Transaction, ViewMode};

use crate::command;
use crate::editor::{self, Projected};
use crate::find;
use crate::git;
use crate::menu;
use crate::session::Session;
use crate::settings;
use crate::sidebar::{self, Sidebar, SidebarTab, SortMode};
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
    let mut theme_notice = None;
    let loaded = match theme::load(request, project_root.as_deref()) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("rusk: theme: {error}; falling back to builtin:dark");
            theme_notice = Some(format!("主题加载失败，已回退内置主题：{error}"));
            theme::LoadedTheme::builtin()
        }
    };
    theme_ui::install(&loaded.theme);
    let theme_path = loaded.path;
    let theme_spec = loaded.theme;

    iced::application(
        move || {
            let mut app = App::new(
                initial.clone(),
                theme_path.clone(),
                project_root.clone(),
                theme_spec.clone(),
                dev,
                theme_lab,
                true,
            );
            // A broken theme file is a real error: show it, do not only log it.
            if app.theme_status.is_none() {
                app.theme_status = theme_notice.clone();
            }
            app
        },
        App::update,
        App::view,
    )
    .title("Rusk")
    .theme(Theme::Dark)
    .default_font(ui().ui_font)
    .window(window_settings())
    .subscription(App::subscription)
    // The app decides when the last window goes away, so unsaved edits can be
    // intercepted before the close is honoured.
    .exit_on_close_request(false)
    .run()
}

/// The initial window geometry and the icon shown in the taskbar.
///
/// The window is undecorated: the title bar is drawn by the app itself.
fn window_settings() -> iced::window::Settings {
    iced::window::Settings {
        size: iced::Size::new(1240.0, 860.0),
        position: iced::window::Position::Centered,
        icon: window_icon(),
        decorations: false,
        ..iced::window::Settings::default()
    }
}

/// The bundled PNG decoded into the RGBA icon the window server wants.
fn window_icon() -> Option<iced::window::icon::Icon> {
    let image = image::load_from_memory(include_bytes!("../assets/rusk.png"))
        .ok()?
        .to_rgba8();
    let (width, height) = image.dimensions();
    iced::window::icon::from_rgba(image.into_raw(), width, height).ok()
}

/// The same icon, decoded once, for the in-app title bar.
fn title_icon() -> Option<&'static iced::widget::image::Handle> {
    static ICON: OnceLock<Option<iced::widget::image::Handle>> = OnceLock::new();
    ICON.get_or_init(|| {
        let image = image::load_from_memory(include_bytes!("../assets/rusk.png"))
            .ok()?
            .to_rgba8();
        let (width, height) = image.dimensions();
        Some(iced::widget::image::Handle::from_rgba(
            width,
            height,
            image.into_raw(),
        ))
    })
    .as_ref()
}

/// The app mark in the title bar, matching the window icon.
fn app_mark() -> Element<'static, Message> {
    if let Some(icon) = title_icon() {
        return iced::widget::image(icon.clone())
            .width(Length::Fixed(16.0))
            .height(Length::Fixed(16.0))
            .into();
    }
    container(
        text("R")
            .size(10)
            .font(Font {
                weight: iced::font::Weight::Bold,
                ..ui().ui_font
            })
            .color(Color::WHITE),
    )
    .width(Length::Fixed(16.0))
    .height(Length::Fixed(16.0))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(|_| container::Style {
        background: Some(Color::from_rgb(0.24, 0.36, 1.0).into()),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(999.0),
        },
        ..Default::default()
    })
    .into()
}

/// Invisible strips along the window edges and corners that start a resize.
fn resize_layer() -> Element<'static, Message> {
    let edge = 5.0;
    let corner = 7.0;
    column![
        row![
            resize_handle(iced::window::Direction::NorthWest, Length::Fixed(corner)),
            resize_handle(iced::window::Direction::North, Length::Fill),
            resize_handle(iced::window::Direction::NorthEast, Length::Fixed(corner)),
        ]
        .height(Length::Fixed(edge)),
        row![
            resize_handle(iced::window::Direction::West, Length::Fixed(edge)),
            space::horizontal(),
            resize_handle(iced::window::Direction::East, Length::Fixed(edge)),
        ]
        .height(Length::Fill),
        row![
            resize_handle(iced::window::Direction::SouthWest, Length::Fixed(corner)),
            resize_handle(iced::window::Direction::South, Length::Fill),
            resize_handle(iced::window::Direction::SouthEast, Length::Fixed(corner)),
        ]
        .height(Length::Fixed(edge)),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn resize_handle(direction: iced::window::Direction, width: Length) -> Element<'static, Message> {
    let area = container(space::horizontal())
        .width(width)
        .height(Length::Fill);
    mouse_area(area)
        .on_press(Message::ResizeWindow(direction))
        .interaction(resize_cursor(direction))
        .into()
}

fn resize_cursor(direction: iced::window::Direction) -> iced::mouse::Interaction {
    use iced::mouse::Interaction;
    use iced::window::Direction;
    match direction {
        Direction::North | Direction::South => Interaction::ResizingVertically,
        Direction::East | Direction::West => Interaction::ResizingHorizontally,
        Direction::NorthEast | Direction::SouthWest => Interaction::ResizingDiagonallyUp,
        Direction::NorthWest | Direction::SouthEast => Interaction::ResizingDiagonallyDown,
    }
}

/// One of the minimize / maximize / close buttons at the right of the title bar.
fn window_control(glyph: char, message: Message, close: bool) -> Element<'static, Message> {
    let icon = container(
        text(glyph)
            .font(Font::with_name("Segoe MDL2 Assets"))
            .size(10.0),
    )
    .width(Length::Fixed(46.0))
    .height(Length::Fixed(menu::BAR_HEIGHT))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center);

    button(icon)
        .on_press(message)
        .padding(Padding::ZERO)
        .style(move |_theme, status| {
            let shell = ui().shell;
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let background = if close && hovered {
                Some(Color::from_rgb(0.769, 0.169, 0.110).into())
            } else if matches!(status, button::Status::Pressed) {
                Some(shell.pressed.into())
            } else if hovered {
                Some(shell.hover.into())
            } else {
                None
            };
            button::Style {
                background,
                text_color: if close && hovered {
                    Color::WHITE
                } else {
                    shell.subtle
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

/// How long "已保存" stays in the status bar after a successful save.
const SAVED_NOTICE: Duration = Duration::from_secs(2);

/// The editable range for the editor font size, matching the settings panel.
const MIN_FONT_SIZE: f32 = 8.0;
const MAX_FONT_SIZE: f32 = 48.0;

/// One Ctrl+wheel notch, clamped to what the settings panel allows.
fn zoom_size(current: f32, step: f32) -> f32 {
    (current + step).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
}

/// A one-line message in the status bar.
#[derive(Debug, Clone)]
enum Notice {
    /// A failure report. It is cleared as soon as the document changes,
    /// because the failure no longer describes the current state.
    Error(String),
    /// The result of the action that just ran (a match count, for example).
    /// It stays until the next action replaces or clears it, since it is the
    /// answer to what the user did.
    Info(String),
}

impl Notice {
    fn text(&self) -> &str {
        match self {
            Self::Error(text) | Self::Info(text) => text,
        }
    }
}

/// An action held back while unsaved changes wait for the user's decision.
#[derive(Debug, Clone)]
enum Pending {
    /// Switch the document to another file.
    OpenFile(PathBuf),
    /// Start an empty document.
    NewDocument,
    /// Quit the window; `None` resolves the latest window when it runs.
    Quit(Option<iced::window::Id>),
}

/// Memoised find results: one entry keyed by everything the match set
/// depends on. Any edit bumps the document revision, so a stale entry can
/// never be served.
struct FindCache {
    revision: u64,
    case_sensitive: bool,
    query: String,
    matches: Vec<std::ops::Range<usize>>,
}

/// An open right-click menu in the file tree.
struct ContextMenu {
    /// The file the menu acts on.
    path: PathBuf,
    /// Window coordinates where the menu is anchored.
    anchor: iced::Point,
}

struct App {
    doc: Document,
    projected: Projected,
    outline: Vec<OutlineItem>,
    /// The document inputs the cached projection was built from.
    projection_key: Option<(u64, Selection, ViewMode, Option<usize>)>,
    /// The document inputs the cached outline was built from.
    outline_key: Option<(u64, Option<usize>)>,
    /// A file error or action result shown in the status bar.
    notice: Option<Notice>,
    /// When the document was last saved, so the status bar can confirm it for
    /// a moment and then fall silent again.
    saved_at: Option<Instant>,
    /// The action waiting on the unsaved-changes decision, when one is open.
    confirm: Option<Pending>,
    /// The find & replace bar, when it is open.
    find: Option<find::State>,
    /// One-shot: ask the editor to scroll back to the caret on its next
    /// layout. Consumed there, because wheel scrolling never sends a message.
    reveal: std::cell::Cell<bool>,
    /// Whether the find input holds the keyboard. Key events reach every
    /// widget, so the editor gates on this flag while the bar is typing.
    find_keys: std::cell::Cell<bool>,
    /// One-shot ask to the editor: take or drop the caret.
    editor_focus: std::cell::Cell<Option<editor::FocusRequest>>,
    /// The last resolved match set, so typing a query does not rescan the
    /// document on every frame and every selection move.
    find_cache: std::cell::RefCell<Option<FindCache>>,
    sidebar: Sidebar,
    /// Whether the sidebar is shown beside the editor.
    sidebar_visible: bool,
    /// The width of the editor's text column.
    measure: editor::Measure,
    /// The Git repository around the open folder, when there is one.
    git: Option<git::Status>,
    /// The top-level menu currently open in the in-app menu bar.
    open_menu: Option<menu::Menu>,
    /// Whether the window is maximized, for the title bar's restore control.
    maximized: bool,
    /// When the maximize state was last queried after a resize.
    last_maximize_sync: Option<Instant>,
    /// The right-click menu in the file tree, when it is open.
    context_menu: Option<ContextMenu>,
    /// Window coordinates where the sort menu is anchored, when it is open.
    sort_menu: Option<iced::Point>,
    /// The last pointer position over the sidebar, in window coordinates.
    sidebar_cursor: iced::Point,
    /// The editor font size captured at startup, the target of "重置字号".
    base_font_size: f32,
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
    /// What to reopen on the next launch.
    session: Session,
    /// Where the session is stored; `None` disables persistence (tests).
    session_path: Option<PathBuf>,
}

impl App {
    fn new(
        initial: Option<PathBuf>,
        theme_path: Option<PathBuf>,
        project_root: Option<PathBuf>,
        theme_spec: theme::Theme,
        theme_dev: bool,
        theme_lab: bool,
        restore_session: bool,
    ) -> Self {
        let session_path = if restore_session {
            Session::path()
        } else {
            None
        };
        let mut session = match &session_path {
            Some(path) => Session::load(path),
            None => Session::default(),
        };
        // Never reopen a file or folder that was deleted or moved.
        if restore_session {
            session.prune();
        }

        let mut doc = Document::new();
        let mut folder = None;
        let mut notice = None;
        let target = match initial {
            Some(path) => Some(path),
            None => {
                // No command-line target: pick up where the last run left off.
                folder = session.folder.clone();
                session.file.clone()
            }
        };
        if let Some(path) = target {
            if path.is_dir() {
                folder = Some(path);
            } else {
                match Document::open(&path) {
                    Ok(opened) => doc = opened,
                    Err(err) => {
                        eprintln!("rusk: open failed: {err}");
                        notice = Some(format!("打开失败：{err}"));
                    }
                }
            }
        }
        let outline = doc.outline();
        let projected = project(&mut doc);
        let projection_key = Some((
            doc.revision(),
            doc.selection(),
            doc.mode(),
            doc.typing_line(),
        ));
        let outline_key = Some((doc.revision(), doc.typing_line()));
        let mut sidebar = Sidebar::default();
        let root = folder.clone();
        if let Some(root) = folder {
            sidebar.open_dir(root);
        }
        // A restored file is shown inside the restored folder when it is part
        // of it; a file from elsewhere stays open without hiding that folder.
        if let Some(path) = doc.path()
            && root.as_ref().is_none_or(|root| path.starts_with(root))
        {
            sidebar.reveal(path);
        }
        let git = sidebar
            .root()
            .map(Path::to_path_buf)
            .or_else(|| {
                doc.path()
                    .and_then(|path| path.parent().map(Path::to_path_buf))
            })
            .as_deref()
            .and_then(git::status);
        let theme_mtime = theme_path.as_deref().and_then(file_mtime);
        let base_font_size = theme_spec.fonts.size;
        let mut app = Self {
            doc,
            projected,
            outline,
            projection_key,
            outline_key,
            notice: notice.map(Notice::Error),
            saved_at: None,
            confirm: None,
            find: None,
            reveal: std::cell::Cell::new(false),
            find_keys: std::cell::Cell::new(false),
            editor_focus: std::cell::Cell::new(None),
            find_cache: std::cell::RefCell::new(None),
            sidebar,
            sidebar_visible: true,
            measure: editor::Measure::default(),
            git,
            open_menu: None,
            maximized: false,
            last_maximize_sync: None,
            context_menu: None,
            sort_menu: None,
            sidebar_cursor: iced::Point::ORIGIN,
            base_font_size,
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
            session,
            session_path,
        };
        if theme_lab {
            app.start_theme_lab();
        }
        app
    }

    /// Remember the open file and folder for the next launch. Persistence is
    /// disabled in tests, where `session_path` is `None`.
    fn remember_session(&mut self) {
        let Some(path) = self.session_path.as_deref() else {
            return;
        };
        self.session.file = self.doc.path().map(Path::to_path_buf);
        self.session.folder = self.sidebar.root().map(Path::to_path_buf);
        self.session.save(path);
    }

    /// Re-read the branch and the changed files of the surrounding repository.
    fn refresh_git(&mut self) {
        let base = self.sidebar.root().map(Path::to_path_buf).or_else(|| {
            self.doc
                .path()
                .and_then(|path| path.parent().map(Path::to_path_buf))
        });
        self.git = base.as_deref().and_then(git::status);
    }

    /// Stage every change in the repository shown by the Git tab.
    fn stage_all(&mut self) {
        let Some(root) = self.git.as_ref().map(|status| status.root.clone()) else {
            return;
        };
        match git::stage_all(&root) {
            Ok(()) => {
                self.refresh_git();
                self.notice = Some(Notice::Info("已暂存全部改动".to_owned()));
            }
            Err(error) => self.notice = Some(Notice::Error(format!("暂存失败：{error}"))),
        }
    }

    /// Commit the staged changes with the message typed in the Git tab.
    fn commit_git(&mut self) {
        let Some(root) = self.git.as_ref().map(|status| status.root.clone()) else {
            return;
        };
        let message = self.sidebar.git_message().trim().to_owned();
        if message.is_empty() {
            self.notice = Some(Notice::Info("请输入提交信息".to_owned()));
            return;
        }
        match git::commit(&root, &message) {
            Ok(()) => {
                self.sidebar.clear_git_message();
                self.refresh_git();
                self.notice = Some(Notice::Info("已提交".to_owned()));
            }
            Err(error) => self.notice = Some(Notice::Error(format!("提交失败：{error}"))),
        }
    }

    /// Open the settings dialog.
    fn open_panel(&mut self) {
        self.open_menu = None;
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
    if doc.mode() == ViewMode::Source {
        return Projected::from_source(doc.text());
    }
    let selection = doc.selection();
    let base_dir = doc
        .path()
        .and_then(|path| path.parent())
        .map(Path::to_path_buf);
    let (source, parsed) = doc.text_and_parsed();
    Projected::new_with_base_dir(source, parsed, selection, base_dir.as_deref())
}

#[derive(Debug, Clone)]
pub enum Message {
    Editor(editor::Message),
    OpenFile(Option<PathBuf>),
    SaveFile(Option<PathBuf>),
    /// The path chosen for a new document, or `None` if the dialog closed.
    CreateDocument(Option<PathBuf>),
    /// The new name typed in the sidebar's inline rename field.
    RenameChanged(String),
    /// Apply the inline rename.
    RenameSubmit,
    JumpTo(usize),
    /// Fold or unfold the outline section that starts at this source byte.
    ToggleOutline(usize),
    OpenFolderDialog,
    OpenFolder(Option<PathBuf>),
    ToggleDir(PathBuf),
    SelectTab(SidebarTab),
    /// Order the file tree by name, modification time or size.
    SetSort(SortMode),
    /// Open the sort menu under the current order.
    SortMenuRequest,
    /// Dismiss the sort menu.
    CloseSortMenu,
    /// The commit message in the Git tab changed.
    GitMessageChanged(String),
    /// Stage every change in the surrounding repository.
    GitStageAll,
    /// Commit the staged changes with the typed message.
    GitCommit,
    /// A press landed while the Git tab is open: ask whether its field still
    /// holds the keyboard.
    GitFocusCheck,
    /// The focus state of the Git commit field.
    GitFocus(bool),
    /// Re-read the sidebar tree from disk.
    RefreshFiles,
    /// The window regained focus: pick up files changed outside the editor.
    WindowFocused,
    /// A press on the title bar: hand the move to the window manager.
    DragWindow,
    /// Minimize the window from the title bar.
    MinimizeWindow,
    /// Toggle the window between maximized and restored.
    ToggleMaximizeWindow,
    /// The window's real maximize state, after a toggle.
    WindowMaximized(bool),
    /// The window was resized; maximizing and restoring go through here.
    WindowResized,
    /// Start resizing the window from one of its edges or corners.
    ResizeWindow(iced::window::Direction),
    /// Show or hide the sidebar.
    ToggleSidebar,
    /// Switch the editor between the narrow and wide text column.
    ToggleMeasure,
    /// Create a document in the workspace and start editing its name.
    NewDocument,
    /// Edit the name of the open file in the sidebar.
    RenameDocument,
    /// Start editing the name of the file at this path in the tree.
    StartRename(PathBuf),
    /// Show the file tree's context menu for this file.
    ContextMenuRequest(PathBuf),
    /// Dismiss the file tree's context menu.
    CloseContextMenu,
    /// The pointer moved over the sidebar, in tree-local coordinates.
    SidebarCursor(iced::Point),
    /// A press landed while a name was being edited: ask whether the field
    /// still holds the focus.
    RenameBlurCheck,
    /// The focus state of the rename field, asked after a press elsewhere.
    RenameFocus(bool),
    /// Restore the editor font size captured at startup.
    ResetFontSize,
    /// Explain the keyboard shortcuts in the status bar.
    ShowShortcuts,
    /// Describe the app in the status bar.
    About,
    /// Open or close a top-level menu in the in-app menu bar.
    ToggleMenu(menu::Menu),
    /// Move the open menu to another top-level entry.
    HoverMenu(menu::Menu),
    /// Dismiss the open menu.
    CloseMenu,
    /// Run an item chosen from an open menu.
    Menu(menu::Action),
    /// Poll the watched theme file for changes.
    ThemeTick,
    /// Repaint so the editor caret can blink.
    Blink,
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
    /// The window manager asked to close this window; held back while dirty.
    CloseRequested(iced::window::Id),
    /// The unsaved-changes dialog: save the document, then continue.
    ConfirmSave,
    /// The unsaved-changes dialog: discard the edits, then continue.
    ConfirmDiscard,
    /// The unsaved-changes dialog: do nothing.
    ConfirmCancel,
    /// An action from the find & replace bar.
    Find(find::Message),
}

impl App {
    fn update(&mut self, message: Message) -> Task<Message> {
        // Esc dismisses the file tree's context menu first, then leaves an
        // inline rename, then closes an open menu even when no find bar owns
        // the key.
        if matches!(&message, Message::Find(find::Message::Close)) {
            if self.sort_menu.is_some() {
                self.sort_menu = None;
                self.find_keys.set(false);
                return Task::none();
            }
            if self.context_menu.is_some() {
                self.context_menu = None;
                self.find_keys.set(false);
                return Task::none();
            }
            if self.sidebar.is_renaming() {
                self.sidebar.cancel_rename();
                self.find_keys.set(false);
                // The rename field had the keyboard; Esc gives it back.
                self.editor_focus.set(Some(editor::FocusRequest::Focus));
                return Task::none();
            }
            if self.find.is_none() && self.open_menu.is_some() {
                self.open_menu = None;
                return Task::none();
            }
        }
        // Anything but a find action (or a background tick) proves the user
        // stepped outside the bar: hand the keyboard back to the editor.
        // Clicks that produce no message at all are caught in find::key_event.
        if !matches!(
            message,
            Message::Find(_)
                | Message::RenameChanged(_)
                | Message::RenameSubmit
                | Message::SidebarCursor(_)
                | Message::ContextMenuRequest(_)
                | Message::CloseContextMenu
                | Message::SortMenuRequest
                | Message::CloseSortMenu
                | Message::RenameBlurCheck
                | Message::RenameFocus(_)
                | Message::GitMessageChanged(_)
                | Message::GitStageAll
                | Message::GitCommit
                | Message::GitFocusCheck
                | Message::GitFocus(_)
                | Message::WindowFocused
                | Message::ThemeTick
                | Message::LabTick
                | Message::Blink
                | Message::CloseRequested(_)
        ) {
            // Any other action also ends an inline rename and closes the
            // tree's context menu: neither can own the keyboard once the
            // user moves on.
            if self.sidebar.is_renaming() {
                self.sidebar.cancel_rename();
            }
            self.context_menu = None;
            self.sort_menu = None;
            self.find_keys.set(false);
        }
        // The settings dialog is modal: while it is open, editor messages are
        // ignored so the document behind it cannot change. Only its own
        // controls (and the ticks that keep the UI alive) may pass through.
        if self.panel.is_some()
            && !matches!(
                &message,
                Message::Panel(_)
                    | Message::ThemeTick
                    | Message::Quit
                    | Message::CloseRequested(_)
                    | Message::ConfirmSave
                    | Message::ConfirmDiscard
                    | Message::ConfirmCancel
                    | Message::SaveFile(_)
            )
        {
            return Task::none();
        }
        if self.confirm.is_some()
            && !matches!(
                &message,
                Message::ThemeTick
                    | Message::Quit
                    | Message::CloseRequested(_)
                    | Message::ConfirmSave
                    | Message::ConfirmDiscard
                    | Message::ConfirmCancel
                    | Message::SaveFile(_)
            )
        {
            return Task::none();
        }
        let revision_before = self.doc.revision();
        let mut find_task = Task::none();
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
            Message::Editor(editor::Message::WrapInline(kind)) => {
                if let Some(transaction) =
                    editor::inline_transaction(self.doc.text(), self.doc.selection(), kind)
                {
                    self.doc.apply_transaction(transaction);
                }
            }
            Message::Editor(editor::Message::AdjustFontSize(step)) => {
                let next = zoom_size(self.theme_spec.fonts.size, step);
                if (next - self.theme_spec.fonts.size).abs() > f32::EPSILON {
                    self.theme_spec.fonts.size = next;
                    // Reinstalling the theme relayouts every widget, including
                    // the editor's line metrics.
                    theme_ui::install(&self.theme_spec);
                }
            }
            Message::Editor(editor::Message::PasteImage) => {
                if let Err(message) = paste_image(&mut self.doc) {
                    self.notice = Some(Notice::Info(message));
                } else {
                    self.notice = None;
                }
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
                    match self.doc.save() {
                        Ok(_) => {
                            self.notice = None;
                            self.saved_at = Some(Instant::now());
                            self.refresh_git();
                        }
                        Err(err) => {
                            eprintln!("rusk: save failed: {err}");
                            self.notice = Some(Notice::Error(format!("保存失败：{err}")));
                        }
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
            Message::Editor(editor::Message::NewDocument) => {
                return self.request_new_document();
            }
            Message::OpenFile(Some(path)) => {
                // Clicking the file that is already open must not reload it and
                // throw away unsaved edits.
                if self.doc.path() != Some(path.as_path()) {
                    if self.doc.dirty() {
                        // Hold the switch back until the user has decided
                        // about the unsaved edits.
                        self.confirm = Some(Pending::OpenFile(path));
                        return Task::none();
                    }
                    self.open_file(path);
                } else {
                    self.sidebar.reveal(&path);
                }
                self.refresh_git();
            }
            Message::SaveFile(Some(path)) => match self.doc.save_to(path) {
                // The saved path feeds the projection's base directory for
                // relative links, so drop the cached projection.
                Ok(()) => {
                    self.projection_key = None;
                    self.notice = None;
                    self.saved_at = Some(Instant::now());
                    self.refresh_git();
                    self.remember_session();
                    // A save chosen by the unsaved-changes dialog resumes the
                    // action that was waiting for it.
                    if self.confirm.is_some() {
                        return self.run_pending();
                    }
                }
                // Keep the dialog open on failure: the decision is still
                // pending and the status bar now says why the save failed.
                Err(err) => {
                    eprintln!("rusk: save failed: {err}");
                    self.notice = Some(Notice::Error(format!("保存失败：{err}")));
                }
            },
            Message::OpenFile(None) | Message::SaveFile(None) => {}
            Message::CreateDocument(Some(path)) => self.create_document(path),
            Message::CreateDocument(None) => {}
            Message::RenameChanged(value) => self.sidebar.set_rename_value(value),
            Message::RenameSubmit => return self.commit_rename(),
            Message::JumpTo(byte) => {
                self.doc.set_selection(Selection::caret(byte));
            }
            Message::ToggleOutline(byte) => self.sidebar.toggle_outline(byte),
            Message::OpenFolderDialog => {
                return open_folder_dialog();
            }
            Message::OpenFolder(Some(path)) => {
                self.sidebar.open_dir(path);
                self.refresh_git();
                self.remember_session();
            }
            Message::OpenFolder(None) => {}
            Message::ToggleDir(path) => {
                self.sidebar.toggle_dir(&path);
            }
            Message::SelectTab(tab) => {
                self.sidebar.set_tab(tab);
            }
            Message::SetSort(sort) => self.sidebar.set_sort(sort),
            Message::GitMessageChanged(value) => {
                // Typing proves the commit field holds the keyboard, as the
                // find query does.
                self.find_keys.set(true);
                self.sidebar.set_git_message(value);
            }
            Message::GitStageAll => self.stage_all(),
            Message::GitCommit => self.commit_git(),
            Message::GitFocusCheck => {
                return iced::widget::operation::is_focused(sidebar::GIT_MESSAGE_ID)
                    .map(Message::GitFocus);
            }
            Message::GitFocus(focused) => self.find_keys.set(focused),
            Message::RefreshFiles => {
                self.sidebar.refresh();
                self.refresh_git();
            }
            Message::WindowFocused => {
                // Files may have changed while the editor was in the
                // background; refresh the tree and the repository markers.
                self.sidebar.refresh();
                self.refresh_git();
            }
            Message::DragWindow => {
                return iced::window::latest().and_then(iced::window::drag::<Message>);
            }
            Message::MinimizeWindow => {
                return iced::window::latest()
                    .and_then(|id| iced::window::minimize::<Message>(id, true));
            }
            Message::ToggleMaximizeWindow => {
                return iced::window::latest().and_then(|id| {
                    iced::window::toggle_maximize::<()>(id)
                        .then(move |_| iced::window::is_maximized(id))
                        .map(Message::WindowMaximized)
                });
            }
            Message::WindowMaximized(maximized) => {
                self.maximized = maximized;
            }
            Message::WindowResized => {
                // Maximizing, or dragging a maximized window back to its
                // floating size, only shows up as a resize; keep the title
                // bar's restore control in sync, at most a few times a second.
                let now = Instant::now();
                let due = self
                    .last_maximize_sync
                    .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(200));
                if due {
                    self.last_maximize_sync = Some(now);
                    return iced::window::latest()
                        .and_then(iced::window::is_maximized)
                        .map(Message::WindowMaximized);
                }
            }
            Message::ResizeWindow(direction) => {
                return iced::window::latest()
                    .and_then(move |id| iced::window::drag_resize::<Message>(id, direction));
            }
            Message::ToggleSidebar => {
                self.sidebar_visible = !self.sidebar_visible;
            }
            Message::ToggleMeasure => {
                self.measure = match self.measure {
                    editor::Measure::Narrow => editor::Measure::Wide,
                    editor::Measure::Wide => editor::Measure::Narrow,
                };
            }
            Message::NewDocument => {
                return self.request_new_document();
            }
            Message::RenameDocument => return self.rename_document(),
            Message::StartRename(path) => return self.start_rename_path(path),
            Message::RenameBlurCheck => {
                // The press that opened the rename is long gone; any press
                // that reaches here happened while the field was on screen.
                if self.sidebar.is_renaming() {
                    return iced::widget::operation::is_focused(sidebar::RENAME_INPUT_ID)
                        .map(Message::RenameFocus);
                }
            }
            Message::RenameFocus(focused) => {
                // Losing focus ends the rename, like a blurred text field.
                if !focused && self.sidebar.is_renaming() {
                    self.sidebar.cancel_rename();
                    self.find_keys.set(false);
                    self.editor_focus.set(Some(editor::FocusRequest::Focus));
                }
            }
            Message::ContextMenuRequest(path) => {
                // A menu is an operation outside the document, so the caret
                // lets go of the keyboard while it is open.
                self.sort_menu = None;
                self.context_menu = Some(ContextMenu {
                    path,
                    anchor: self.sidebar_cursor,
                });
                self.editor_focus.set(Some(editor::FocusRequest::Blur));
                self.find_keys.set(true);
            }
            Message::CloseContextMenu => {
                self.context_menu = None;
                self.find_keys.set(false);
            }
            Message::SortMenuRequest => {
                self.context_menu = None;
                self.sort_menu = Some(self.sidebar_cursor);
                self.editor_focus.set(Some(editor::FocusRequest::Blur));
                self.find_keys.set(true);
            }
            Message::CloseSortMenu => {
                self.sort_menu = None;
                self.find_keys.set(false);
            }
            Message::SidebarCursor(position) => {
                // The tree reports the pointer relative to its own bounds; the
                // overlay anchors its card in window coordinates. The sidebar
                // starts right below the menu bar at the left edge.
                self.sidebar_cursor = position + Vector::new(0.0, menu::BAR_HEIGHT);
            }
            Message::ResetFontSize => {
                if (self.theme_spec.fonts.size - self.base_font_size).abs() > f32::EPSILON {
                    self.theme_spec.fonts.size = self.base_font_size;
                    theme_ui::install(&self.theme_spec);
                }
            }
            Message::ShowShortcuts => {
                self.notice = Some(Notice::Info(
                    "Ctrl+F 查找 · Ctrl+S 保存 · Ctrl+O 打开 · Ctrl+M 预览 · F5 刷新".to_owned(),
                ));
            }
            Message::About => {
                self.notice = Some(Notice::Info("Rusk — 源码优先的 Markdown 编辑器".to_owned()));
            }
            Message::ToggleMenu(menu) => {
                self.open_menu = if self.open_menu == Some(menu) {
                    None
                } else {
                    Some(menu)
                };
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
            Message::Menu(action) => {
                self.open_menu = None;
                return match action {
                    menu::Action::Command(command) => self.update(command::message(command)),
                };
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
            Message::Blink => {
                // Nothing to recompute: the editor reads the clock in draw, so
                // this tick only exists to schedule a repaint.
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
                if self.doc.dirty() {
                    // Hold the quit back: unsaved edits need a decision first.
                    self.confirm = Some(Pending::Quit(None));
                } else {
                    self.remember_session();
                    return iced::window::latest().and_then(iced::window::close::<Message>);
                }
            }
            Message::CloseRequested(id) => {
                if self.doc.dirty() {
                    // The close must wait for the unsaved-changes decision;
                    // the newest intent (this window id) replaces any older one.
                    self.open_menu = None;
                    self.confirm = Some(Pending::Quit(Some(id)));
                } else {
                    self.remember_session();
                    return iced::window::close(id);
                }
            }
            Message::ConfirmSave => {
                if self.doc.path().is_none() {
                    // An untitled document needs a path first; `SaveFile`
                    // resumes the pending action once the dialog reports it.
                    return save_dialog();
                }
                match self.doc.save() {
                    Ok(_) => {
                        self.notice = None;
                        self.saved_at = Some(Instant::now());
                        return self.run_pending();
                    }
                    Err(err) => {
                        eprintln!("rusk: save failed: {err}");
                        self.notice = Some(Notice::Error(format!("保存失败：{err}")));
                    }
                }
            }
            Message::ConfirmDiscard => {
                self.notice = None;
                return self.run_pending();
            }
            Message::ConfirmCancel => {
                self.confirm = None;
            }
            // Menu clicks were translated before this match was reached.
            Message::Find(message) => {
                find_task = self.apply_find(message);
            }
        }

        self.normalize_typing_line();
        // A content change makes a stale error irrelevant: it no longer
        // describes the document. An action result stays, since it reports
        // the edit that just happened. Saving does not change the revision.
        if self.doc.revision() != revision_before {
            if matches!(self.notice, Some(Notice::Error(_))) {
                self.notice = None;
            }
            self.saved_at = None;
        }
        // Rebuild only when an input the projection or outline depends on
        // actually changed; save/sidebar/theme messages must not pay for it.
        let projection_key = (
            self.doc.revision(),
            self.doc.selection(),
            self.doc.mode(),
            self.doc.typing_line(),
        );
        if self.projection_key != Some(projection_key) {
            self.projected = project(&mut self.doc);
            self.projection_key = Some(projection_key);
        }
        let outline_key = (self.doc.revision(), self.doc.typing_line());
        if self.outline_key != Some(outline_key) {
            self.outline = self.doc.outline();
            self.outline_key = Some(outline_key);
        }
        find_task
    }

    /// Run one find-bar action. The returned task joins the update's result;
    /// actions that move the selection fall through to the rebuild above.
    fn apply_find(&mut self, message: find::Message) -> Task<Message> {
        // F3 and Esc also arrive while the bar is closed: ignore them there.
        if self.find.is_none() && !matches!(message, find::Message::Open { .. }) {
            return Task::none();
        }
        match message {
            find::Message::Open { replace } => {
                self.find_keys.set(true);
                // The bar takes the keyboard, so the caret stops blinking
                // behind it.
                self.editor_focus.set(Some(editor::FocusRequest::Blur));
                self.sidebar.cancel_rename();
                self.context_menu = None;
                let state = self.find.get_or_insert_with(find::State::default);
                state.in_replacement = false;
                if state.query.is_empty() {
                    // A single-line selection seeds the query, as editors do.
                    let selection = self.doc.selection();
                    if !selection.is_caret() {
                        let text = self.doc.selection_text();
                        if !text.is_empty() && !text.contains('\n') {
                            state.query = text;
                        }
                    }
                }
                if replace {
                    state.show_replace = true;
                }
                self.select_current_match();
                Task::batch([
                    iced::widget::operation::focus(find::INPUT_ID),
                    iced::widget::operation::select_all(find::INPUT_ID),
                ])
            }
            find::Message::Close => {
                // Closing hands the keyboard back to the editor: the flag is
                // what keeps the editor's sticky focus from eating keystrokes.
                self.find = None;
                self.find_keys.set(false);
                self.editor_focus.set(Some(editor::FocusRequest::Focus));
                Task::none()
            }
            find::Message::Query(query) => {
                // Text entered in the field proves the field holds the
                // keyboard, healing any window where the flag lagged behind.
                self.find_keys.set(true);
                if let Some(state) = &mut self.find {
                    state.query = query;
                    state.in_replacement = false;
                }
                self.select_current_match();
                Task::none()
            }
            find::Message::Replacement(value) => {
                self.find_keys.set(true);
                if let Some(state) = &mut self.find {
                    state.replacement = value;
                    state.in_replacement = true;
                }
                Task::none()
            }
            find::Message::ToggleReplace => {
                if let Some(state) = &mut self.find {
                    state.show_replace = !state.show_replace;
                }
                self.focus_query()
            }
            find::Message::ToggleCase => {
                if let Some(state) = &mut self.find {
                    state.case_sensitive = !state.case_sensitive;
                }
                // The match set just changed: re-resolve the current match
                // so the selection and highlight never disagree with the flag.
                self.select_current_match();
                // The click took focus off the query field: give it back,
                // as the other bar buttons do.
                self.focus_query()
            }
            find::Message::Next => {
                self.step_match(true);
                self.focus_query()
            }
            find::Message::Prev => {
                self.step_match(false);
                self.focus_query()
            }
            find::Message::ReplaceCurrent => {
                let applied = self.replace_current();
                Task::batch([applied, self.focus_query()])
            }
            find::Message::ReplaceAll => {
                let Some(state) = &self.find else {
                    return Task::none();
                };
                let count =
                    self.doc
                        .replace_all(&state.query, &state.replacement, state.case_sensitive);
                if count > 0 {
                    // replace_all skips the edit path: commit any provisional
                    // fence line before the replaced text is re-parsed.
                    self.doc.set_typing_line(None);
                    self.notice = Some(Notice::Info(format!("已替换 {count} 处")));
                }
                self.focus_query()
            }
            find::Message::Activate => {
                // A press inside the bar that no field claimed: the query
                // field takes the keyboard back.
                self.focus_query()
            }
            find::Message::Arm => {
                // A release over the bar: whichever field the press just
                // focused keeps its focus, but the bar holds the keyboard.
                self.find_keys.set(true);
                Task::none()
            }
            find::Message::Deactivate => {
                // A press outside every widget: the bar lets the keyboard
                // go so the editor can take it back. An inline rename ends
                // for the same reason.
                if self.sidebar.is_renaming() {
                    self.sidebar.cancel_rename();
                }
                self.find_keys.set(false);
                Task::none()
            }
            find::Message::Enter { shift } => {
                // The replacement field has no submit handler, so an Enter
                // it did not claim lands here.
                if !self.find_keys.get()
                    || !self.find.as_ref().is_some_and(|state| state.show_replace)
                {
                    return Task::none();
                }
                if let Some(state) = &mut self.find {
                    state.in_replacement = true;
                }
                if shift {
                    // Step without moving focus: the user is still typing
                    // replacements.
                    self.step_match(true);
                    Task::none()
                } else {
                    let applied = self.replace_current();
                    // The edit inside re-runs this update's keyboard rule;
                    // the replacement field still holds the keyboard.
                    self.find_keys.set(true);
                    applied
                }
            }
            find::Message::Tab { shift } => {
                // Tab is claimed by no widget: hop between the fields, but
                // only while the bar holds the keyboard and shows the row.
                let to_replacement = {
                    let Some(state) = &mut self.find else {
                        return Task::none();
                    };
                    if !state.show_replace || !self.find_keys.get() {
                        return Task::none();
                    }
                    let to_replacement = if shift {
                        state.in_replacement
                    } else {
                        !state.in_replacement
                    };
                    state.in_replacement = to_replacement;
                    to_replacement
                };
                if to_replacement {
                    iced::widget::operation::focus(find::REPLACEMENT_ID)
                } else {
                    self.focus_query()
                }
            }
        }
    }

    /// Replace the match the selection points at, if any. Moves no focus:
    /// the caller decides where the keyboard lands afterwards.
    fn replace_current(&mut self) -> Task<Message> {
        let Some(state) = &self.find else {
            return Task::none();
        };
        let matches = self.find_matches(&state.query, state.case_sensitive);
        let Some(index) = find::find_current(&matches, self.doc.selection()) else {
            return Task::none();
        };
        let range = matches[index].clone();
        let replacement = state.replacement.clone();
        self.reveal.set(true);
        // Reuse the edit arm so fence and typing-line rules apply.
        self.update(Message::Editor(editor::Message::Edit(
            Transaction::replace(range, &replacement, EditKind::Replace),
        )))
    }

    /// The matches for `query`, memoised on (revision, case, query). The
    /// document is the source of truth: any edit bumps the revision and
    /// invalidates the entry. An empty query never scans and never caches.
    fn find_matches(&self, query: &str, case_sensitive: bool) -> Vec<std::ops::Range<usize>> {
        if query.is_empty() {
            return Vec::new();
        }
        let revision = self.doc.revision();
        if let Some(hit) = self.find_cache.borrow().as_ref()
            && hit.revision == revision
            && hit.case_sensitive == case_sensitive
            && hit.query == query
        {
            return hit.matches.clone();
        }
        let matches = self.doc.find_all(query, case_sensitive);
        *self.find_cache.borrow_mut() = Some(FindCache {
            revision,
            case_sensitive,
            query: query.to_owned(),
            matches: matches.clone(),
        });
        matches
    }

    /// Return the keyboard to the find bar's query field: refocus it and mark
    /// it as the holder, so the editor stands down until the bar lets go.
    fn focus_query(&mut self) -> Task<Message> {
        self.find_keys.set(true);
        if let Some(state) = &mut self.find {
            state.in_replacement = false;
        }
        iced::widget::operation::focus(find::INPUT_ID)
    }

    /// Select the match the caret points at, if the query has any.
    fn select_current_match(&mut self) {
        let Some(state) = &self.find else {
            return;
        };
        if state.query.is_empty() {
            return;
        }
        let matches = self.find_matches(&state.query, state.case_sensitive);
        if let Some(index) = find::find_current(&matches, self.doc.selection()) {
            let range = matches[index].clone();
            self.doc
                .set_selection(Selection::new(range.start, range.end));
            self.reveal.set(true);
        }
    }

    /// Move the selection to the next (or previous) match, wrapping around.
    fn step_match(&mut self, forward: bool) {
        let Some(state) = &self.find else {
            return;
        };
        if state.query.is_empty() {
            return;
        }
        let matches = self.find_matches(&state.query, state.case_sensitive);
        if matches.is_empty() {
            return;
        }
        let current = find::find_current(&matches, self.doc.selection());
        let index = if forward {
            find::step_forward(current, matches.len())
        } else {
            find::step_backward(current, matches.len())
        };
        let range = matches[index].clone();
        self.doc
            .set_selection(Selection::new(range.start, range.end));
        self.reveal.set(true);
    }

    /// Drop the provisional fencing state once the caret leaves the line or the
    /// line no longer looks like a fence opener.
    fn normalize_typing_line(&mut self) {
        commit_typing_line(&mut self.doc);
    }

    /// Open `path` as the document, reporting failures in the status bar.
    fn open_file(&mut self, path: PathBuf) {
        let opened = match Document::open(&path) {
            Ok(doc) => {
                self.doc = doc;
                // A fresh document restarts revision numbering, so the cached
                // projection and outline must not survive.
                self.projection_key = None;
                self.outline_key = None;
                self.notice = None;
                self.saved_at = None;
                true
            }
            Err(err) => {
                eprintln!("rusk: open failed: {err}");
                self.notice = Some(Notice::Error(format!("打开失败：{err}")));
                false
            }
        };
        self.sidebar.reveal(&path);
        if opened {
            // A document opens without the caret, so it never steals the
            // keyboard from whatever the user was doing.
            self.editor_focus.set(Some(editor::FocusRequest::Blur));
            self.remember_session();
        }
    }

    /// Carry out the action the unsaved-changes dialog was holding back.
    fn run_pending(&mut self) -> Task<Message> {
        let Some(pending) = self.confirm.take() else {
            return Task::none();
        };
        match pending {
            Pending::Quit(Some(id)) => {
                self.remember_session();
                iced::window::close(id)
            }
            Pending::Quit(None) => {
                self.remember_session();
                iced::window::latest().and_then(iced::window::close::<Message>)
            }
            Pending::OpenFile(path) => {
                self.open_file(path);
                Task::none()
            }
            Pending::NewDocument => self.create_document_in_place(),
        }
    }

    /// Ask to start a new document, holding it back while edits are unsaved.
    fn request_new_document(&mut self) -> Task<Message> {
        if self.doc.dirty() {
            // Creating a document would discard the edits behind it.
            self.confirm = Some(Pending::NewDocument);
            Task::none()
        } else {
            self.create_document_in_place()
        }
    }

    /// Create a new document without asking for a path when the workspace
    /// already says where it belongs: next to the open file, or in the open
    /// folder. With no location to work from, fall back to the save dialog.
    fn create_document_in_place(&mut self) -> Task<Message> {
        let folder = self.sidebar.root().map(Path::to_path_buf);
        let directory = folder.clone().or_else(|| {
            self.doc
                .path()
                .and_then(|path| path.parent())
                .map(Path::to_path_buf)
        });
        let Some(directory) = directory else {
            return self.new_document_dialog();
        };
        let path = unique_document_path(&directory);
        if let Err(error) = std::fs::write(&path, "") {
            eprintln!("rusk: create failed: {error}");
            self.notice = Some(Notice::Error(format!("新建失败：{error}")));
            return Task::none();
        }
        self.open_file(path.clone());
        if folder.is_some() {
            // With a visible tree the name can be edited immediately.
            self.sidebar_visible = true;
            self.sidebar.set_tab(SidebarTab::Files);
            self.sidebar.start_rename(&path);
            self.find_keys.set(true);
            return iced::widget::operation::focus(sidebar::RENAME_INPUT_ID);
        }
        Task::none()
    }

    /// Edit the name of the open file in the tree.
    fn rename_document(&mut self) -> Task<Message> {
        let Some(path) = self.doc.path().map(Path::to_path_buf) else {
            self.notice = Some(Notice::Info("当前文档尚未保存，无法重命名".to_owned()));
            return Task::none();
        };
        self.sidebar.reveal(&path);
        self.start_rename_path(path)
    }

    /// Begin an inline rename of `path` in the tree.
    fn start_rename_path(&mut self, path: PathBuf) -> Task<Message> {
        if self.sidebar.is_renaming() {
            return Task::none();
        }
        self.context_menu = None;
        // Make sure the row is on screen before the field takes the keyboard.
        self.sidebar_visible = true;
        self.sidebar.set_tab(SidebarTab::Files);
        self.sidebar.start_rename(&path);
        self.find_keys.set(true);
        // Renaming is a sidebar operation, so the document lets go of the
        // caret; finishing the rename hands it back.
        self.editor_focus.set(Some(editor::FocusRequest::Blur));
        iced::widget::operation::focus(sidebar::RENAME_INPUT_ID)
    }

    /// Apply the inline rename of the freshly created file.
    fn commit_rename(&mut self) -> Task<Message> {
        let Some((old_path, name)) = self.sidebar.take_rename() else {
            return Task::none();
        };
        self.find_keys.set(false);
        // The rename field had the keyboard; give it back to the document.
        self.editor_focus.set(Some(editor::FocusRequest::Focus));
        let name = name.trim();
        if name.is_empty() {
            return Task::none();
        }
        let new_path = old_path.with_file_name(name);
        if new_path == old_path {
            return Task::none();
        }
        if new_path.exists() {
            self.notice = Some(Notice::Error("同名文件已存在".to_owned()));
            return Task::none();
        }
        match std::fs::rename(&old_path, &new_path) {
            Ok(()) => {
                if self.doc.path() == Some(old_path.as_path()) {
                    self.doc.relocate(new_path.clone());
                    self.projection_key = None;
                }
                self.sidebar.reveal(&new_path);
                self.remember_session();
            }
            Err(error) => {
                eprintln!("rusk: rename failed: {error}");
                self.notice = Some(Notice::Error(format!("重命名失败：{error}")));
            }
        }
        Task::none()
    }

    /// Ask where a new Markdown file should live. The file itself is written
    /// when the dialog returns a path.
    fn new_document_dialog(&self) -> Task<Message> {
        let directory = self
            .doc
            .path()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .or_else(|| self.sidebar.root().map(Path::to_path_buf));
        Task::perform(
            async move {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .add_filter("Markdown", &["md", "markdown"])
                    .set_file_name("untitled.md");
                if let Some(directory) = directory {
                    dialog = dialog.set_directory(directory);
                }
                dialog
                    .save_file()
                    .await
                    .map(|handle| handle.path().to_path_buf())
            },
            Message::CreateDocument,
        )
    }

    /// Create an empty file at `path` and open it as the document. The file
    /// exists from the start, so the editor never shows a buffer without a
    /// real name on disk.
    fn create_document(&mut self, path: PathBuf) {
        if let Err(error) = std::fs::write(&path, "") {
            eprintln!("rusk: create failed: {error}");
            self.notice = Some(Notice::Error(format!("新建失败：{error}")));
            return;
        }
        self.open_file(path);
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            // Closing the window goes through the app so unsaved edits can be
            // intercepted before the last window disappears.
            iced::window::close_requests().map(Message::CloseRequested),
            // A resize can mean maximize or restore; refresh the title bar.
            iced::window::resize_events().map(|_| Message::WindowResized),
            // The find bar listens globally: Ctrl+F / Ctrl+H open it, F3 steps
            // through matches and Esc closes it, wherever the focus is.
            iced::event::listen_with(find::key_event),
            // Dropping a file on the window opens it, through the same
            // unsaved-changes gate as the sidebar list.
            iced::event::listen_with(dropped_file),
            // F5 re-reads the sidebar tree, for files changed outside the editor.
            iced::event::listen_with(refresh_key),
            // Coming back from another window re-reads the tree and Git state.
            iced::event::listen_with(window_focus),
            // F2 renames the open file in the sidebar tree.
            iced::event::listen_with(rename_key),
        ];
        // While a name is being edited, any press may take the focus away
        // from the field, which ends the rename.
        if self.sidebar.is_renaming() {
            subscriptions.push(iced::event::listen_with(rename_blur));
        }
        // The Git tab's commit field is the editor's keyboard rival: after
        // every press, ask whether the field still holds the focus.
        if self.sidebar_visible && self.git.is_some() && self.sidebar.tab() == SidebarTab::Git {
            subscriptions.push(iced::event::listen_with(git_focus_check));
        }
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
        // The caret blink and the find bar share one cadence: repainting at
        // half the period flips the caret phase in the editor's draw.
        subscriptions.push(iced::time::every(Duration::from_millis(530)).map(|_| Message::Blink));
        Subscription::batch(subscriptions)
    }

    fn view(&self) -> Element<'_, Message> {
        let find_query = self.find.as_ref().map_or("", |state| state.query.as_str());
        let find_case = self.find.as_ref().is_some_and(|state| state.case_sensitive);
        // Resolved once per frame from the cache: the highlight, the count
        // label and the match stepping all read this same set.
        let matches = self.find_matches(find_query, find_case);
        // "3/12" or "无结果": resolved against the document like every
        // other find result, so the label can never drift from the matches.
        // The total is capped exactly where the highlight is, so the
        // numbers can never promise more rectangles than are drawn.
        let label = if find_query.is_empty() {
            String::new()
        } else {
            let total = if matches.len() > editor::FIND_MAX {
                format!("{}+", editor::FIND_MAX)
            } else {
                matches.len().to_string()
            };
            match find::find_current(&matches, self.doc.selection()) {
                Some(index) => format!("{}/{}", index + 1, total),
                None => "无结果".to_owned(),
            }
        };
        // The editor takes the matches by value: the element outlives the
        // frame that builds it, so it cannot borrow this local.
        let canvas: Element<'_, Message> = Element::new(editor::editor(
            &self.doc,
            &self.projected,
            matches,
            &self.reveal,
            &self.editor_focus,
            &self.find_keys,
            self.measure,
            Message::Editor,
        ));
        let mut editor_column = column![].width(Length::Fill).height(Length::Fill);
        if let Some(state) = &self.find {
            // The bar owns the keyboard: a press no field claimed lands on
            // the background and refocuses the query field; a release
            // re-arms the bar without stealing focus from the field the
            // press just focused.
            editor_column = editor_column.push(
                mouse_area(find::bar(state, &label, self.measure).map(Message::Find))
                    .on_press(Message::Find(find::Message::Activate))
                    .on_release(Message::Find(find::Message::Arm)),
            );
        }
        let mut editor_area: Element<'_, Message> = editor_column.push(canvas).into();
        if self.theme_dev {
            editor_area = row![
                editor_area,
                crate::inspector::view(&self.theme_spec, self.theme_status.as_deref()),
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        }

        let body: Element<'_, Message> = if self.sidebar_visible {
            row![
                self.sidebar.view(
                    &self.doc,
                    &self.outline,
                    self.git.as_ref(),
                    self.sort_menu.is_some(),
                ),
                sidebar_divider(),
                editor_area
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        } else {
            editor_area
        };

        let mut content: Element<'_, Message> =
            column![self.title_bar(), body, divider(), self.status_bar(),]
                .width(Length::Fill)
                .height(Length::Fill)
                .into();

        // The frameless window has no native resize border, so invisible edge
        // strips hand the drag to the window manager.
        if !self.maximized {
            content = stack![content, resize_layer()]
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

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
                space::vertical().height(Length::Fixed(menu::BAR_HEIGHT)),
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

        if let Some(context) = &self.context_menu {
            let path = context.path.clone();
            let anchor = context.anchor;
            let layer = responsive(move |size| {
                let card = context_menu_card(path.clone());
                // Keep the card inside the window, close to the pointer.
                let x = anchor.x.min((size.width - 168.0).max(8.0)).max(8.0);
                let y = anchor.y.min((size.height - 48.0).max(8.0)).max(8.0);
                container(card)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Start)
                    .align_y(Alignment::Start)
                    .padding(Padding {
                        top: y,
                        right: 0.0,
                        bottom: 0.0,
                        left: x,
                    })
                    .into()
            });
            // A press outside the card dismisses the menu; the card's own
            // widgets see the event first.
            content = stack![
                content,
                mouse_area(layer).on_press(Message::CloseContextMenu)
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        }

        if let Some(anchor) = self.sort_menu {
            let (sort, reverse) = self.sidebar.sort();
            let layer = responsive(move |size| {
                let card = sort_menu_card(sort, reverse);
                // Open below the button, with its right edge near the button.
                let x = (anchor.x - 120.0).clamp(8.0, (size.width - 148.0).max(8.0));
                let y = (anchor.y + 18.0).clamp(8.0, (size.height - 116.0).max(8.0));
                container(card)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Start)
                    .align_y(Alignment::Start)
                    .padding(Padding {
                        top: y,
                        right: 0.0,
                        bottom: 0.0,
                        left: x,
                    })
                    .into()
            });
            content = stack![content, mouse_area(layer).on_press(Message::CloseSortMenu)]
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

        if let Some(pending) = &self.confirm {
            let card = confirm_card(pending, self.doc.path().is_none());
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
            // Clicking the dimmed backdrop counts as "cancel": nothing is lost.
            .on_press(Message::ConfirmCancel);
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

    /// The document name shown in the status bar. The status bar is the only
    /// place the name is displayed: the editor has no header strip.
    fn document_name(&self) -> String {
        self.doc
            .path()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("未命名")
            .to_owned()
    }

    /// The window's title bar: app mark, menu entries and window controls in
    /// one strip that doubles as the drag handle.
    fn title_bar(&self) -> Element<'static, Message> {
        let title = container(
            mouse_area(
                row![app_mark(), text("Rusk").size(12).color(ui().shell.text)]
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .on_press(Message::DragWindow)
            .on_double_click(Message::ToggleMaximizeWindow)
            .interaction(iced::mouse::Interaction::Grab),
        )
        .width(Length::Fixed(menu::TITLE_WIDTH))
        .height(Length::Fill)
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 8.0,
        });

        // Any unused part of the strip moves the window, as a title bar should.
        let drag = mouse_area(space::horizontal().height(Length::Fill))
            .on_press(Message::DragWindow)
            .on_double_click(Message::ToggleMaximizeWindow)
            .interaction(iced::mouse::Interaction::Grab);

        container(
            row![
                title,
                menu::entries(self.open_menu),
                drag,
                window_control('\u{E921}', Message::MinimizeWindow, false),
                window_control(
                    if self.maximized {
                        '\u{E923}'
                    } else {
                        '\u{E922}'
                    },
                    Message::ToggleMaximizeWindow,
                    false,
                ),
                window_control('\u{E8BB}', Message::Quit, true),
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(menu::BAR_HEIGHT))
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
        if let Some(repository) = &self.git {
            document = document.push(
                text(format!("· {}", repository.branch))
                    .size(10)
                    .color(palette.muted),
            );
        }

        let mut meta = row![
            text(format!("行 {line}, 列 {column}"))
                .size(11)
                .color(palette.muted),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        if let Some(notice) = &self.notice {
            let color = match notice {
                Notice::Error(_) => palette.accent,
                Notice::Info(_) => palette.muted,
            };
            meta = meta.push(text(notice.text().to_owned()).size(10).color(color));
        }
        // The save confirmation lives for a moment, then the bar drops it; the
        // blink tick already repaints often enough for it to disappear.
        if self.saved_at.is_some_and(|at| at.elapsed() < SAVED_NOTICE) {
            meta = meta.push(text("已保存").size(10).color(palette.muted));
        }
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

/// Open a file dropped anywhere on the window. Directories and other
/// non-files are ignored rather than reported as open failures.
fn dropped_file(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Window(iced::window::Event::FileDropped(path)) if path.is_file() => {
            Some(Message::OpenFile(Some(path)))
        }
        _ => None,
    }
}

/// F2 renames the open file in the sidebar tree.
fn rename_key(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key: iced::keyboard::Key::Named(iced::keyboard::key::Named::F2),
            ..
        }) => Some(Message::RenameDocument),
        _ => None,
    }
}

/// Every left press while a name is being edited asks whether the rename
/// field still holds the focus; a press elsewhere blurs it.
fn rename_blur(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)) => {
            Some(Message::RenameBlurCheck)
        }
        _ => None,
    }
}

/// While the Git tab is open, every left press asks whether its commit field
/// still holds the keyboard; a press elsewhere releases it to the editor.
fn git_focus_check(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)) => {
            Some(Message::GitFocusCheck)
        }
        _ => None,
    }
}

/// Regaining the window focus picks up changes made while it was in the
/// background.
fn window_focus(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Window(iced::window::Event::Focused) => Some(Message::WindowFocused),
        _ => None,
    }
}

/// F5 re-reads the sidebar tree.
fn refresh_key(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key: iced::keyboard::Key::Named(iced::keyboard::key::Named::F5),
            ..
        }) => Some(Message::RefreshFiles),
        _ => None,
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

/// The one-pixel rule between the sidebar and the editor.
fn sidebar_divider() -> Element<'static, Message> {
    container(space::horizontal())
        .width(Length::Fixed(1.0))
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(ui().sidebar.border.into()),
            ..Default::default()
        })
        .into()
}

/// The right-click menu for a file in the tree.
fn context_menu_card(path: PathBuf) -> Element<'static, Message> {
    let shell = ui().shell;
    container(
        button(text("重命名").size(11).color(shell.text))
            .on_press(Message::StartRename(path))
            .width(Length::Fill)
            .padding(Padding {
                top: 6.0,
                right: 10.0,
                bottom: 6.0,
                left: 10.0,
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
            }),
    )
    .width(Length::Fixed(160.0))
    .padding(4)
    .style(|_| container::Style {
        background: Some(ui().editor.card_bg.into()),
        border: Border {
            color: ui().editor.card_border,
            width: 1.0,
            radius: Radius::from(8.0),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        },
        ..Default::default()
    })
    .into()
}

/// The sort menu for the file tree: pick a mode, or reverse the active one.
fn sort_menu_card(current: SortMode, reverse: bool) -> Element<'static, Message> {
    let shell = ui().shell;
    let modes = [
        (SortMode::Name, "名称"),
        (SortMode::Modified, "时间"),
        (SortMode::Size, "大小"),
    ];

    let mut list = column![].spacing(1).width(Length::Fill);
    for (mode, label) in modes {
        let active = mode == current;
        let row = row![
            text(label)
                .size(11.5)
                .color(if active { shell.text } else { shell.muted }),
            space::horizontal(),
            text(if active {
                sidebar::sort_glyph(mode, reverse)
            } else {
                ""
            })
            .size(10)
            .color(shell.accent),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill);

        list = list.push(
            button(row)
                .on_press(Message::SetSort(mode))
                .width(Length::Fill)
                .padding(Padding {
                    top: 6.0,
                    right: 10.0,
                    bottom: 6.0,
                    left: 10.0,
                })
                .style(move |_theme, status| {
                    let shell = ui().shell;
                    let background = match status {
                        button::Status::Hovered => Some(shell.hover.into()),
                        button::Status::Pressed => Some(shell.pressed.into()),
                        _ if active => Some(shell.current.into()),
                        _ => None,
                    };
                    button::Style {
                        background,
                        text_color: if active { shell.text } else { shell.muted },
                        border: Border {
                            color: Color::TRANSPARENT,
                            width: 0.0,
                            radius: Radius::from(6.0),
                        },
                        ..Default::default()
                    }
                }),
        );
    }

    container(list)
        .width(Length::Fixed(140.0))
        .padding(4)
        .style(|_| container::Style {
            background: Some(ui().editor.card_bg.into()),
            border: Border {
                color: ui().editor.card_border,
                width: 1.0,
                radius: Radius::from(8.0),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
                offset: Vector::new(0.0, 6.0),
                blur_radius: 18.0,
            },
            ..Default::default()
        })
        .into()
}

/// The card of the unsaved-changes dialog: save, discard, or cancel.
fn confirm_card(pending: &Pending, untitled: bool) -> Element<'static, Message> {
    let shell = ui().shell;
    let title = match pending {
        Pending::OpenFile(_) => "打开其他文件",
        Pending::NewDocument => "新建文档",
        Pending::Quit(_) => "退出 Rusk",
    };
    let save_label = if untitled { "另存为…" } else { "保存" };
    container(
        column![
            text(title).size(15).color(shell.text),
            text("当前文档有未保存的修改。").size(11).color(shell.muted),
            row![
                space::horizontal().width(Length::Fill),
                confirm_primary(save_label, Message::ConfirmSave),
                confirm_ghost("不保存", Message::ConfirmDiscard),
                confirm_ghost("取消", Message::ConfirmCancel),
            ]
            .width(Length::Fill)
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(12)
        .padding(Padding {
            top: 20.0,
            right: 22.0,
            bottom: 18.0,
            left: 22.0,
        }),
    )
    .width(Length::Fixed(360.0))
    .style(|_| container::Style {
        background: Some(ui().editor.card_bg.into()),
        border: Border {
            color: ui().editor.card_border,
            width: 1.0,
            radius: Radius::from(ui().metrics.card_radius),
        },
        shadow: iced::Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.55),
            offset: iced::Vector::new(0.0, 12.0),
            blur_radius: 36.0,
        },
        ..Default::default()
    })
    .into()
}

/// The emphasized action of the unsaved-changes dialog.
fn confirm_primary(label: &'static str, message: Message) -> Element<'static, Message> {
    button(text(label).size(11))
        .on_press(message)
        .padding(Padding {
            top: 5.0,
            right: 14.0,
            bottom: 5.0,
            left: 14.0,
        })
        .style(|_theme, status| {
            let palette = ui().button;
            let background = match status {
                button::Status::Hovered => palette.primary_hover_bg,
                button::Status::Pressed => palette.primary_pressed_bg,
                _ => palette.primary_bg,
            };
            button::Style {
                background: Some(background.into()),
                text_color: palette.primary_text,
                border: Border {
                    color: background,
                    width: 1.0,
                    radius: Radius::from(ui().metrics.radius),
                },
                ..Default::default()
            }
        })
        .into()
}

/// A quiet action of the unsaved-changes dialog.
fn confirm_ghost(label: &'static str, message: Message) -> Element<'static, Message> {
    button(text(label).size(10))
        .on_press(message)
        .padding(Padding {
            top: 5.0,
            right: 9.0,
            bottom: 5.0,
            left: 9.0,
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

/// The clickable view-mode pill shown in the status bar.
fn mode_pill(mode: &'static str) -> Element<'static, Message> {
    button(text(mode).size(11))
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
    // Read the fence state first: the text borrow must end before the typing
    // flag is cleared, so everything needed later is owned here.
    let decision = {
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
            // Still editing the fence line itself; keep it literal.
            None
        } else {
            Some((line_end, fence, count))
        }
    };
    let Some((line_end, fence, count)) = decision else {
        return;
    };
    doc.set_typing_line(None);

    let selection = doc.selection();
    let (text, parsed) = doc.text_and_parsed();
    let starts = line_starts(text);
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
    let head = doc.selection().head;
    let (text, parsed) = doc.text_and_parsed();
    let head = head.min(text.len());
    let line_start = text[..head].rfind('\n').map_or(0, |index| index + 1);
    let line_end = text[line_start..]
        .find('\n')
        .map_or(text.len(), |offset| line_start + offset);
    let starts = line_starts(text);

    let range = {
        let Some(block) = block_at_caret(text, parsed, head) else {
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
    let (text, parsed) = doc.text_and_parsed();
    let starts = line_starts(text);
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
        block_at_caret(text, parsed, head).and_then(|block| match &block.kind {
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

/// Save the clipboard image next to the document and insert a link to it.
///
/// Images live in an `assets` folder beside the file, so the Markdown only
/// carries a relative path and the note stays portable. The link goes on its
/// own paragraph unless the caret already sits on a blank line.
fn paste_image(doc: &mut Document) -> Result<(), String> {
    let Some(path) = doc.path().map(Path::to_path_buf) else {
        return Err("请先保存文档，再粘贴图片".to_owned());
    };
    let Some(image) = crate::clipboard_image::read() else {
        return Err("剪贴板中没有图片".to_owned());
    };
    let directory = path.parent().unwrap_or(Path::new("")).join("assets");
    std::fs::create_dir_all(&directory).map_err(|error| format!("无法创建图片目录：{error}"))?;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    let mut name = format!("image-{stamp}.png");
    let mut file = directory.join(&name);
    let mut suffix = 1;
    while file.exists() {
        name = format!("image-{stamp}-{suffix}.png");
        file = directory.join(&name);
        suffix += 1;
    }
    image
        .save(&file)
        .map_err(|error| format!("无法保存图片：{error}"))?;

    let link = format!("![image](assets/{name})");
    let range = doc.selection().range();
    let text = doc.text();
    let leading = if range.start == 0 || text[..range.start].ends_with("\n\n") {
        ""
    } else if text[..range.start].ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let rest = &text[range.end..];
    let trailing = if rest.is_empty() || rest.starts_with('\n') {
        ""
    } else {
        "\n\n"
    };
    let insertion = format!("{leading}{link}{trailing}");
    let caret = range.start + leading.len() + link.len();
    doc.apply_transaction(Transaction::new(
        vec![Edit::replace(range, insertion)],
        Selection::caret(caret),
        EditKind::Structural,
    ));
    Ok(())
}

/// Insert a newline at the caret, continuing a list or blockquote line.
///
/// Rendered lists and quotes hide their source markers, so plain Enter must add
/// the next marker itself; otherwise the "new line" would silently leave the
/// list or quote. An empty item or quote line exits it instead.
fn insert_newline(doc: &mut Document) {
    let head = doc.selection().head;
    let (text, parsed) = doc.text_and_parsed();
    let starts = line_starts(text);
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
        match block_at_caret(text, parsed, head) {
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

/// The first free `未命名.md`, `未命名 2.md`, … in `directory`.
fn unique_document_path(directory: &Path) -> PathBuf {
    let mut path = directory.join("未命名.md");
    let mut index = 2;
    while path.exists() {
        path = directory.join(format!("未命名 {index}.md"));
        index += 1;
    }
    path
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

    fn test_app() -> App {
        App::new(
            None,
            None,
            None,
            theme::Theme::builtin_dark(),
            false,
            false,
            false,
        )
    }

    fn temp_file(name: &str, text: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("rusk_p0_{name}_{}.md", std::process::id()));
        std::fs::write(&path, text).expect("write temp file");
        path
    }

    fn make_dirty(app: &mut App) {
        let transaction = Transaction::new(
            vec![Edit::replace(0..0, "x")],
            Selection::caret(1),
            EditKind::Insert,
        );
        app.doc.apply_transaction(transaction);
        assert!(app.doc.dirty());
    }

    #[test]
    fn dirty_document_holds_back_a_file_switch() {
        let mut app = test_app();
        let target = temp_file("switch", "# target\n");
        make_dirty(&mut app);

        let _ = app.update(Message::OpenFile(Some(target.clone())));
        // The switch waits for a decision; the document is untouched.
        assert!(matches!(app.confirm.as_ref(), Some(Pending::OpenFile(_))));
        assert!(app.doc.path().is_none());

        let _ = app.update(Message::ConfirmDiscard);
        assert!(app.confirm.is_none());
        assert_eq!(app.doc.path(), Some(target.as_path()));
        assert!(!app.doc.dirty());

        let _ = std::fs::remove_file(&target);
    }

    #[test]
    fn saving_from_the_dialog_resumes_the_held_action() {
        let mut app = test_app();
        let current = temp_file("current", "# current\n");
        let target = temp_file("target", "# target\n");
        app.doc.save_to(&current).expect("save");
        make_dirty(&mut app);

        let _ = app.update(Message::OpenFile(Some(target.clone())));
        assert!(app.confirm.is_some());

        let _ = app.update(Message::ConfirmSave);
        // The edits landed on disk and the held switch ran.
        assert!(app.confirm.is_none());
        assert_eq!(app.doc.path(), Some(target.as_path()));
        let saved = std::fs::read_to_string(&current).expect("read back");
        assert!(saved.starts_with('x'), "{saved:?}");

        let _ = std::fs::remove_file(&current);
        let _ = std::fs::remove_file(&target);
    }

    #[test]
    fn quit_and_close_wait_while_the_document_is_dirty() {
        let mut app = test_app();
        make_dirty(&mut app);

        let _ = app.update(Message::Quit);
        assert!(matches!(app.confirm.as_ref(), Some(Pending::Quit(None))));

        let id = iced::window::Id::unique();
        let _ = app.update(Message::CloseRequested(id));
        assert!(matches!(
            app.confirm.as_ref(),
            Some(Pending::Quit(Some(close))) if *close == id
        ));

        let _ = app.update(Message::ConfirmCancel);
        assert!(app.confirm.is_none());
    }

    #[test]
    fn a_clean_document_quits_and_closes_without_a_dialog() {
        let mut app = test_app();

        let _ = app.update(Message::Quit);
        assert!(app.confirm.is_none());

        let _ = app.update(Message::CloseRequested(iced::window::Id::unique()));
        assert!(app.confirm.is_none());
    }

    #[test]
    fn a_failed_open_is_reported_in_the_status_bar() {
        let mut app = test_app();
        let missing =
            std::env::temp_dir().join(format!("rusk_p0_missing_{}.md", std::process::id()));
        let _ = std::fs::remove_file(&missing);

        let _ = app.update(Message::OpenFile(Some(missing)));

        assert!(
            app.notice
                .as_ref()
                .is_some_and(|notice| notice.text().starts_with("打开失败"))
        );
        assert!(app.doc.path().is_none());
    }

    #[test]
    fn a_failed_save_is_reported_in_the_status_bar() {
        let mut app = test_app();

        // Writing to a directory path always fails.
        let _ = app.update(Message::SaveFile(Some(std::env::temp_dir())));

        assert!(
            app.notice
                .as_ref()
                .is_some_and(|notice| notice.text().starts_with("保存失败"))
        );
    }

    #[test]
    fn ctrl_wheel_zoom_clamps_to_the_editable_range() {
        assert_eq!(zoom_size(12.0, 1.0), 13.0);
        assert_eq!(zoom_size(8.0, -1.0), 8.0);
        assert_eq!(zoom_size(48.0, 1.0), 48.0);
    }

    #[test]
    fn a_successful_save_confirms_in_the_status_bar() {
        let mut app = test_app();
        insert_text(&mut app, "hello");
        let path = std::env::temp_dir().join(format!("rusk_saved_{}.md", std::process::id()));

        let _ = app.update(Message::SaveFile(Some(path.clone())));

        assert!(app.notice.is_none(), "a save shows no error");
        assert!(app.saved_at.is_some(), "the save is confirmed");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn editing_clears_a_stale_status_message() {
        let mut app = test_app();
        let _ = app.update(Message::SaveFile(Some(std::env::temp_dir())));
        assert!(app.notice.is_some(), "the failure is reported");

        let transaction = Transaction::new(
            vec![Edit::insert(0, "x")],
            Selection::caret(1),
            EditKind::Insert,
        );
        let _ = app.update(Message::Editor(editor::Message::Edit(transaction)));

        assert!(app.notice.is_none(), "editing clears the stale error");
    }

    /// Replace the whole document with `text` and put the caret at its start.
    fn insert_text(app: &mut App, text: &str) {
        let length = app.doc.text().len();
        let transaction = Transaction::new(
            vec![Edit::replace(0..length, text)],
            Selection::caret(text.len()),
            EditKind::Replace,
        );
        app.doc.apply_transaction(transaction);
        app.doc.set_selection(Selection::caret(0));
    }

    fn open_find(app: &mut App, replace: bool) {
        let _ = app.update(Message::Find(find::Message::Open { replace }));
    }

    #[test]
    fn opening_find_seeds_the_query_from_a_single_line_selection() {
        let mut app = test_app();
        insert_text(&mut app, "alpha beta alpha");
        app.doc.set_selection(Selection::new(6, 10));

        open_find(&mut app, true);

        let state = app.find.as_ref().expect("find bar open");
        assert_eq!(state.query, "beta");
        assert!(state.show_replace);
        let selection = app.doc.selection();
        assert_eq!((selection.anchor, selection.head), (6, 10));
    }

    #[test]
    fn find_steps_wrap_in_both_directions() {
        let mut app = test_app();
        insert_text(&mut app, "one two one two one");
        open_find(&mut app, false);
        let _ = app.update(Message::Find(find::Message::Query("one".to_owned())));
        let selection = app.doc.selection();
        assert_eq!((selection.anchor, selection.head), (0, 3));

        let _ = app.update(Message::Find(find::Message::Next));
        let selection = app.doc.selection();
        assert_eq!((selection.anchor, selection.head), (8, 11));

        let _ = app.update(Message::Find(find::Message::Next));
        let selection = app.doc.selection();
        assert_eq!((selection.anchor, selection.head), (16, 19));

        let _ = app.update(Message::Find(find::Message::Next));
        let selection = app.doc.selection();
        assert_eq!((selection.anchor, selection.head), (0, 3), "wraps forward");

        let _ = app.update(Message::Find(find::Message::Prev));
        let selection = app.doc.selection();
        assert_eq!(
            (selection.anchor, selection.head),
            (16, 19),
            "wraps backward"
        );
    }

    #[test]
    fn replace_all_rewrites_every_match_and_reports_the_count() {
        let mut app = test_app();
        insert_text(&mut app, "a a a");
        open_find(&mut app, false);
        let _ = app.update(Message::Find(find::Message::Query("a".to_owned())));
        let _ = app.update(Message::Find(find::Message::Replacement("b".to_owned())));

        let _ = app.update(Message::Find(find::Message::ReplaceAll));

        assert_eq!(app.doc.text(), "b b b");
        assert!(
            app.notice
                .as_ref()
                .is_some_and(|notice| notice.text().contains('3'))
        );
    }

    #[test]
    fn replace_current_edits_only_the_selected_match() {
        let mut app = test_app();
        insert_text(&mut app, "one two one");
        open_find(&mut app, false);
        let _ = app.update(Message::Find(find::Message::Query("one".to_owned())));
        let _ = app.update(Message::Find(find::Message::Replacement("1".to_owned())));

        let _ = app.update(Message::Find(find::Message::ReplaceCurrent));

        assert_eq!(app.doc.text(), "1 two one");
    }

    #[test]
    fn the_format_command_wraps_the_selection_like_the_shortcut() {
        let mut app = test_app();
        insert_text(&mut app, "hello world");
        app.doc.set_selection(Selection::new(6, 11));

        let _ = app.update(command::message(command::Command::Bold));

        assert_eq!(app.doc.text(), "hello **world**");
    }

    #[test]
    fn escape_dismisses_an_open_menu() {
        let mut app = test_app();
        let _ = app.update(Message::ToggleMenu(menu::Menu::Edit));
        assert_eq!(app.open_menu, Some(menu::Menu::Edit), "the menu opens");

        let _ = app.update(Message::Find(find::Message::Close));

        assert!(app.open_menu.is_none(), "Esc dismisses the menu");
    }

    #[test]
    fn choosing_a_menu_item_runs_its_command() {
        let mut app = test_app();
        let _ = app.update(Message::Menu(menu::Action::Command(
            command::Command::ToggleSidebar,
        )));

        assert!(app.open_menu.is_none(), "the menu closes");
        assert!(!app.sidebar_visible, "the command ran");
    }

    #[test]
    fn the_find_bar_stays_closed_while_a_dialog_is_open() {
        let mut app = test_app();
        app.open_panel();

        let _ = app.update(Message::Find(find::Message::Open { replace: false }));

        assert!(app.find.is_none());
    }

    #[test]
    fn opening_find_takes_the_keyboard_from_the_editor() {
        let mut app = test_app();
        assert!(!app.find_keys.get(), "editor starts with the keyboard");

        open_find(&mut app, false);

        assert!(app.find_keys.get(), "the open bar claims the keyboard");
    }

    #[test]
    fn closing_find_returns_the_keyboard_to_the_editor() {
        let mut app = test_app();
        open_find(&mut app, false);
        assert!(app.find_keys.get());

        let _ = app.update(Message::Find(find::Message::Close));

        assert!(app.find.is_none());
        assert!(
            !app.find_keys.get(),
            "closing hands the keyboard back to the editor"
        );
    }

    #[test]
    fn activate_reclaims_the_keyboard_only_while_the_bar_is_open() {
        let mut app = test_app();
        open_find(&mut app, false);
        // A canvas click already handed the keyboard to the editor.
        app.find_keys.set(false);

        let _ = app.update(Message::Find(find::Message::Activate));
        assert!(app.find_keys.get(), "a click in the bar claims it back");

        let _ = app.update(Message::Find(find::Message::Close));
        let _ = app.update(Message::Find(find::Message::Activate));
        assert!(
            !app.find_keys.get(),
            "Activate is ignored once the bar is gone"
        );
    }
}
