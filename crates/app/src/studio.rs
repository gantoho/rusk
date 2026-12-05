//! Standalone theme studio window.
//!
//! The main editor keeps its real document. This window opens separately and
//! shows a read-only sample that exercises every supported Markdown construct,
//! so theme work never edits or previews inside the user's document.

use std::path::PathBuf;

use iced::advanced::widget::Id;
use iced::border::Radius;
use iced::widget::{
    button, column, container, mouse_area, row, scrollable, space, text, text_input,
};
use iced::{Alignment, Border, Element, Font, Length, Padding, Task, Theme as IcedTheme};

use core::{Document, ViewMode};
use theme::{Color, Theme};

use crate::editor::{self, Projected};
use crate::native_dialog;
use crate::settings::{ColorField, FIELDS, group_title};
use crate::theme_ui::{self, IntoIced, ui};

const SAMPLE: &str = include_str!("../../../samples/full-markdown.md");

pub fn run(theme_request: Option<String>) -> iced::Result {
    let project_root = std::env::current_dir()
        .ok()
        .and_then(|dir| theme::project_root(&dir));
    let loaded = match theme::load(theme_request.as_deref(), project_root.as_deref()) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("rusk: theme: {error}; falling back to builtin:dark");
            theme::LoadedTheme::builtin()
        }
    };
    theme_ui::install(&loaded.theme);

    let theme = loaded.theme;
    let path = loaded.path;
    iced::application(
        move || Studio::new(theme.clone(), path.clone(), project_root.clone()),
        Studio::update,
        Studio::view,
    )
    .title("Rusk Theme Studio")
    .theme(IcedTheme::Dark)
    .default_font(ui().ui_font)
    .window_size(iced::Size::new(1320.0, 900.0))
    .centered()
    .run()
}

struct Studio {
    base: Theme,
    draft: Theme,
    path: Option<PathBuf>,
    project_root: Option<PathBuf>,
    project_dir: Option<PathBuf>,
    global_dir: Option<PathBuf>,
    doc: Document,
    projected: Projected,
    tab: PreviewTab,
    panel: PanelTab,
    /// Component shown in the Figma-style style inspector.
    component: usize,
    /// Whether the component picker list is expanded.
    picker: bool,
    name: String,
    search: String,
    /// What the token list is narrowed to: a UI region or a Markdown node.
    focus: Option<Focus>,
    inputs: Vec<String>,
    errors: Vec<bool>,
    metric_inputs: Vec<String>,
    metric_errors: Vec<bool>,
    status: Option<String>,
    dirty: bool,
    /// One-shot reveal flag for the preview editor; never set, because the
    /// preview caret is already visible.
    reveal: std::cell::Cell<bool>,
    /// One-shot focus request for the preview; never set, because the preview
    /// is read-only.
    preview_focus: std::cell::Cell<Option<editor::FocusRequest>>,
    /// The preview has no find bar, so the editor always holds the keyboard.
    find_keys: std::cell::Cell<bool>,
}

impl Studio {
    fn new(theme: Theme, path: Option<PathBuf>, project_root: Option<PathBuf>) -> Self {
        let project_dir = project_root.as_deref().map(theme::project_dir);
        let global_dir = theme::global_dir();
        let name = theme.meta.name.clone();
        let mut doc = Document::from_text(SAMPLE);
        doc.set_mode(ViewMode::Projection);
        let projected = {
            let selection = doc.selection();
            let (source, parsed) = doc.text_and_parsed();
            let base_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples");
            let base_dir = base_dir.exists().then_some(base_dir);
            Projected::new_with_base_dir(source, parsed, selection, base_dir.as_deref())
        };
        let mut studio = Self {
            base: theme.clone(),
            draft: theme,
            path,
            project_root,
            project_dir,
            global_dir,
            doc,
            projected,
            tab: PreviewTab::Document,
            panel: PanelTab::Style,
            component: COMPONENT_BUTTON,
            picker: false,
            name,
            search: String::new(),
            focus: None,
            inputs: Vec::new(),
            errors: Vec::new(),
            metric_inputs: Vec::new(),
            metric_errors: Vec::new(),
            status: None,
            dirty: false,
            reveal: std::cell::Cell::new(false),
            preview_focus: std::cell::Cell::new(None),
            find_keys: std::cell::Cell::new(false),
        };
        studio.refresh_inputs();
        studio
    }

    fn refresh_inputs(&mut self) {
        self.inputs = FIELDS
            .iter()
            .map(|field| field.effective(&self.draft).to_hex())
            .collect();
        self.errors = vec![false; FIELDS.len()];
        self.metric_inputs = METRICS
            .iter()
            .map(|field| format_metric((field.get)(&self.draft), field.step))
            .collect();
        self.metric_errors = vec![false; METRICS.len()];
    }

    fn mark_changed(&mut self) {
        self.dirty = self.draft != self.base;
    }

    fn install_draft(&mut self) {
        theme_ui::install(&self.draft);
        self.mark_changed();
    }

    fn write_to(&mut self, mut path: PathBuf) {
        if path.extension().is_none() {
            path.set_extension("toml");
        }
        let name = self.draft.meta.name.trim().to_owned();
        if name.is_empty() {
            self.status = Some("主题名称不能为空".to_owned());
            return;
        }

        let mut snapshot = self.draft.clone();
        snapshot.meta.name = name.clone();
        snapshot.meta.extends = None;
        match theme::save_file(&path, &snapshot) {
            Ok(()) => {
                self.name = name;
                self.draft = snapshot.clone();
                self.base = snapshot;
                self.path = Some(path.clone());
                self.dirty = false;
                self.status = Some(format!("已保存：{}", path.display()));
            }
            Err(error) => self.status = Some(format!("保存失败：{error}")),
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Ignore => {}
            Message::Close => {
                return iced::window::latest().and_then(iced::window::close::<Message>);
            }
            Message::Name(value) => {
                self.name = value.clone();
                self.draft.meta.name = value;
                self.mark_changed();
            }
            Message::Search(value) => self.search = value,
            Message::Panel(panel) => self.panel = panel,
            Message::SelectComponent(index) => {
                self.component = index;
                self.picker = false;
            }
            Message::TogglePicker => self.picker = !self.picker,
            Message::EditMetric(index, value) => {
                if let Some(slot) = self.metric_inputs.get_mut(index) {
                    *slot = value.clone();
                }
                let field = &METRICS[index];
                match value.trim().parse::<f32>() {
                    Ok(parsed) => {
                        let clamped = parsed.clamp(field.min, field.max);
                        (field.set)(&mut self.draft, clamped);
                        if let Some(error) = self.metric_errors.get_mut(index) {
                            *error = false;
                        }
                        if clamped != parsed
                            && let Some(slot) = self.metric_inputs.get_mut(index)
                        {
                            *slot = format_metric(clamped, field.step);
                        }
                        self.install_draft();
                    }
                    Err(_) => {
                        if let Some(error) = self.metric_errors.get_mut(index) {
                            *error = true;
                        }
                    }
                }
            }
            Message::StepMetric(index, delta) => {
                let field = &METRICS[index];
                let current = (field.get)(&self.draft);
                let next = (current + delta).clamp(field.min, field.max);
                (field.set)(&mut self.draft, next);
                if let Some(slot) = self.metric_inputs.get_mut(index) {
                    *slot = format_metric(next, field.step);
                }
                if let Some(error) = self.metric_errors.get_mut(index) {
                    *error = false;
                }
                self.install_draft();
            }
            Message::ResetMetric(index) => {
                let field = &METRICS[index];
                let value = (field.get)(&self.base);
                (field.set)(&mut self.draft, value);
                if let Some(slot) = self.metric_inputs.get_mut(index) {
                    *slot = format_metric(value, field.step);
                }
                if let Some(error) = self.metric_errors.get_mut(index) {
                    *error = false;
                }
                self.install_draft();
            }
            Message::ResetComponent(index) => {
                let spec = &COMPONENTS[index];
                for key in [spec.fill, spec.text, spec.muted, spec.border]
                    .into_iter()
                    .flatten()
                {
                    if let Some(field_index) = FIELDS.iter().position(|field| field.key == key) {
                        FIELDS[field_index].reset(&mut self.draft, &self.base);
                    }
                }
                self.refresh_inputs();
                self.install_draft();
            }
            Message::SwitchTab(tab) => {
                self.tab = tab;
                self.focus = None;
            }
            Message::FocusGroup(group) => {
                // Document colours live on the preview tab, chrome colours on
                // the map tab, so selecting an editor region follows it there.
                self.tab = if matches!(group, "editor" | "heading") {
                    PreviewTab::Document
                } else {
                    PreviewTab::Map
                };
                self.component = component_for_group(group);
                self.picker = false;
                self.focus = if self.focus == Some(Focus::Group(group)) {
                    None
                } else {
                    Some(Focus::Group(group))
                };
            }
            Message::FocusNode(index) => {
                self.tab = PreviewTab::Document;
                self.component = if MARKDOWN_NODES[index]
                    .keys
                    .first()
                    .is_some_and(|key| key.starts_with("heading."))
                {
                    COMPONENT_HEADING
                } else {
                    COMPONENT_EDITOR
                };
                self.focus = if self.focus == Some(Focus::Node(index)) {
                    None
                } else {
                    Some(Focus::Node(index))
                };
                self.picker = false;
            }
            Message::EditColor(index, value) => {
                if let Some(slot) = self.inputs.get_mut(index) {
                    *slot = value.clone();
                }
                let field = &FIELDS[index];
                match Color::from_hex(&value) {
                    Ok(color) => {
                        field.set(&mut self.draft, color);
                        if let Some(error) = self.errors.get_mut(index) {
                            *error = false;
                        }
                        self.install_draft();
                    }
                    Err(_) => {
                        if let Some(error) = self.errors.get_mut(index) {
                            *error = true;
                        }
                    }
                }
            }
            Message::PickColor(index) => {
                let field = &FIELDS[index];
                if let Some(color) = native_dialog::pick_color(field.effective(&self.draft)) {
                    field.set(&mut self.draft, color);
                    if let Some(slot) = self.inputs.get_mut(index) {
                        *slot = color.to_hex();
                    }
                    if let Some(error) = self.errors.get_mut(index) {
                        *error = false;
                    }
                    self.install_draft();
                }
            }
            Message::ResetColor(index) => {
                let field = &FIELDS[index];
                field.reset(&mut self.draft, &self.base);
                if let Some(slot) = self.inputs.get_mut(index) {
                    *slot = field.effective(&self.draft).to_hex();
                }
                if let Some(error) = self.errors.get_mut(index) {
                    *error = false;
                }
                self.install_draft();
            }
            Message::Save => match self.path.clone() {
                Some(path) => self.write_to(path),
                None => return save_dialog(&self.name),
            },
            Message::SaveAs => return save_dialog(&self.name),
            Message::SavePath(Some(path)) => self.write_to(path),
            Message::SavePath(None) => self.status = Some("已取消保存".to_owned()),
            Message::SaveToProject => match self
                .project_dir
                .clone()
                .or_else(|| self.project_root.as_deref().map(theme::project_dir))
            {
                Some(dir) => {
                    let path = dir.join(format!("{}.toml", theme::slug(&self.name)));
                    self.write_to(path);
                }
                None => self.status = Some("未找到项目主题目录".to_owned()),
            },
            Message::SaveToGlobal => match self.global_dir.clone() {
                Some(dir) => {
                    let path = dir.join(format!("{}.toml", theme::slug(&self.name)));
                    self.write_to(path);
                }
                None => self.status = Some("未找到全局主题目录".to_owned()),
            },
            Message::ResetDraft => {
                self.draft = self.base.clone();
                self.name = self.base.meta.name.clone();
                self.refresh_inputs();
                self.dirty = false;
                self.status = Some("已还原到已保存的主题".to_owned());
                theme_ui::install(&self.draft);
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let body: Element<'_, Message> = match self.tab {
            PreviewTab::Document => {
                let preview: Element<'_, Message> = container(Element::new(editor::editor(
                    &self.doc,
                    &self.projected,
                    Vec::new(),
                    &self.reveal,
                    &self.preview_focus,
                    &self.find_keys,
                    editor::Measure::Narrow,
                    |_| Message::Ignore,
                )))
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
                row![preview, markdown_map(self.focus)]
                    .height(Length::Fill)
                    .into()
            }
            PreviewTab::Map => map_view(self.component),
        };
        let preview = column![
            preview_header(self.tab, &self.draft),
            body,
            preview_status(&self.draft, self.dirty),
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        container(row![preview, token_panel(self)])
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewTab {
    Document,
    Map,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelTab {
    Style,
    Tokens,
}

/// The current token filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    /// A region of the interface, such as the sidebar.
    Group(&'static str),
    /// One Markdown node sample in the document map.
    Node(usize),
}

#[derive(Debug, Clone)]
enum Message {
    Ignore,
    Close,
    Name(String),
    Search(String),
    SwitchTab(PreviewTab),
    Panel(PanelTab),
    SelectComponent(usize),
    TogglePicker,
    EditMetric(usize, String),
    StepMetric(usize, f32),
    ResetMetric(usize),
    ResetComponent(usize),
    FocusGroup(&'static str),
    FocusNode(usize),
    EditColor(usize, String),
    PickColor(usize),
    ResetColor(usize),
    Save,
    SaveAs,
    SavePath(Option<PathBuf>),
    SaveToProject,
    SaveToGlobal,
    ResetDraft,
}

fn preview_header(tab: PreviewTab, theme: &Theme) -> Element<'static, Message> {
    let palette = ui().toolbar;
    container(
        row![
            preview_tab("文档预览", PreviewTab::Document, tab),
            preview_tab("界面映射", PreviewTab::Map, tab),
            space::horizontal(),
            text("只读预览").size(10).color(palette.muted),
            text(theme.meta.name.clone()).size(11).color(palette.text),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 8.0,
        right: 16.0,
        bottom: 8.0,
        left: 16.0,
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

/// One switch in the preview header.
fn preview_tab(
    label: &'static str,
    value: PreviewTab,
    current: PreviewTab,
) -> Element<'static, Message> {
    let active = value == current;
    button(text(label).size(11))
        .on_press(Message::SwitchTab(value))
        .padding(Padding {
            top: 4.0,
            right: 10.0,
            bottom: 4.0,
            left: 10.0,
        })
        .style(move |_theme, status| {
            let shell = ui().shell;
            let (background, text_color) = if active {
                (Some(shell.current.into()), shell.text)
            } else {
                let background = match status {
                    button::Status::Hovered => Some(shell.hover.into()),
                    button::Status::Pressed => Some(shell.pressed.into()),
                    _ => None,
                };
                (background, shell.muted)
            };
            button::Style {
                background,
                text_color,
                border: Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(6.0),
                },
                ..Default::default()
            }
        })
        .into()
}

fn preview_status(theme: &Theme, dirty: bool) -> Element<'static, Message> {
    let palette = ui().status_bar;
    container(
        row![
            text(if dirty {
                "草稿未保存"
            } else {
                "已同步"
            })
            .size(10)
            .color(palette.muted),
            space::horizontal(),
            text(format!(
                "{} · {} 个颜色 token",
                theme.meta.name,
                FIELDS.len()
            ))
            .size(10)
            .color(palette.muted),
        ]
        .spacing(10)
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
        background: Some(ui().status_bar.background.into()),
        ..Default::default()
    })
    .into()
}

fn token_panel(state: &Studio) -> Element<'static, Message> {
    let header = row![
        column![
            text("主题工作台").size(16).color(ui().shell.text),
            text("实时预览 · 文档与界面映射")
                .size(10)
                .color(ui().shell.muted),
        ]
        .spacing(2),
        space::horizontal(),
        icon_action("✕", Message::Close),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let tabs = row![
        panel_tab("样式", PanelTab::Style, state.panel),
        panel_tab("颜色 Token", PanelTab::Tokens, state.panel),
        space::horizontal(),
    ]
    .spacing(4)
    .align_y(Alignment::Center);

    let body: Element<'static, Message> = match state.panel {
        PanelTab::Style => style_body(state),
        PanelTab::Tokens => {
            let mut body = column![].spacing(12).width(Length::Fill);

            body = body.push(section_title("主题信息"));
            body = body.push(card(
                column![
                    text_input("主题名称", &state.name)
                        .id(Id::new("rusk-studio-name"))
                        .on_input(Message::Name)
                        .width(Length::Fill)
                        .padding(6)
                        .size(11)
                        .style(|_theme, status| input_style(status, false)),
                    info_row(
                        "保存位置",
                        state
                            .path
                            .as_deref()
                            .map(|path| path.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "（尚未保存）".to_owned()),
                    ),
                    text_input("搜索 token…", &state.search)
                        .id(Id::new("rusk-studio-search"))
                        .on_input(Message::Search)
                        .width(Length::Fill)
                        .padding(6)
                        .size(11)
                        .style(|_theme, status| input_style(status, false)),
                ]
                .spacing(10)
                .into(),
            ));

            body = body.push(section_title("对比度诊断"));
            let warnings = theme::contrast_warnings(&state.draft);
            if warnings.is_empty() {
                body = body.push(card(
                    text("✓ 没有对比度警告")
                        .size(10)
                        .color(ui().shell.muted)
                        .into(),
                ));
            } else {
                let mut list = column![].spacing(4);
                for warning in warnings {
                    list = list.push(text(warning).size(10).color(ui().editor.code));
                }
                body = body.push(card(list.into()));
            }

            body = body.push(section_title("颜色 token"));
            if let Some(focus) = state.focus {
                let (label, clear) = match focus {
                    Focus::Group(group) => (
                        format!("区域「{}」", group_title(group)),
                        Message::FocusGroup(group),
                    ),
                    Focus::Node(index) => (
                        format!("节点「{}」", MARKDOWN_NODES[index].label),
                        Message::FocusNode(index),
                    ),
                };
                body = body.push(
                    row![
                        text(format!("仅显示{label}的颜色"))
                            .size(9)
                            .color(ui().shell.muted),
                        tiny_action("× 清除筛选", clear),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                );
            } else {
                body = body.push(
                    text(match state.tab {
                        PreviewTab::Document => "当前页签：文档预览 · 仅显示编辑器与标题颜色",
                        PreviewTab::Map => "当前页签：界面映射 · 仅显示外壳与控件颜色",
                    })
                    .size(9)
                    .color(ui().shell.subtle),
                );
            }
            let filter = state.search.trim().to_ascii_lowercase();
            let mut current_group = None;
            let mut visible = 0usize;
            let mut tokens = column![].spacing(1).width(Length::Fill);
            for (index, field) in FIELDS.iter().enumerate() {
                let in_scope = match state.focus {
                    None => tab_groups(state.tab).contains(&field.group),
                    Some(Focus::Group(group)) => field.group == group,
                    Some(Focus::Node(node)) => MARKDOWN_NODES[node].keys.contains(&field.key),
                };
                if !in_scope {
                    continue;
                }
                if !filter.is_empty()
                    && !field.key.to_ascii_lowercase().contains(&filter)
                    && !group_title(field.group).contains(&filter)
                    && !token_hint(field.key).contains(&filter)
                {
                    continue;
                }
                if current_group != Some(field.group) {
                    current_group = Some(field.group);
                    tokens = tokens.push(group_heading(group_title(field.group)));
                }
                tokens = tokens.push(token_row(index, field, state));
                visible += 1;
            }
            if current_group.is_none() {
                tokens = tokens.push(text("没有匹配的 token").size(10).color(ui().shell.muted));
            } else {
                tokens = tokens.push(
                    container(
                        text(format!("共 {visible} 个 token"))
                            .size(8)
                            .color(ui().shell.subtle),
                    )
                    .padding(Padding {
                        top: 8.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: 2.0,
                    }),
                );
            }
            body = body.push(card(tokens.into()));
            body.into()
        }
    };

    let scroll = scrollable(container(body).padding(Padding {
        top: 0.0,
        right: 0.0,
        bottom: 8.0,
        left: 0.0,
    }))
    .height(Length::Fill)
    .direction(theme_ui::thin_scrollbar())
    .style(theme_ui::scrollbar_style);

    let content = column![
        header,
        tabs,
        divider_horizontal(),
        scroll,
        divider_horizontal(),
        footer(state),
    ]
    .spacing(12)
    .padding(Padding {
        top: 16.0,
        right: 10.0,
        bottom: 12.0,
        left: 16.0,
    })
    .height(Length::Fill);

    container(content)
        .width(Length::Fixed(480.0))
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(ui().editor.card_bg.into()),
            border: Border {
                color: ui().editor.card_border,
                width: 1.0,
                radius: Radius::from(0.0),
            },
            ..Default::default()
        })
        .into()
}

fn panel_tab(label: &'static str, value: PanelTab, current: PanelTab) -> Element<'static, Message> {
    let active = value == current;
    button(text(label).size(10))
        .on_press(Message::Panel(value))
        .padding(Padding {
            top: 3.0,
            right: 10.0,
            bottom: 3.0,
            left: 10.0,
        })
        .style(move |_theme, status| {
            let shell = ui().shell;
            let (background, text_color) = if active {
                (Some(shell.current.into()), shell.text)
            } else {
                let background = match status {
                    button::Status::Hovered => Some(shell.hover.into()),
                    button::Status::Pressed => Some(shell.pressed.into()),
                    _ => None,
                };
                (background, shell.muted)
            };
            button::Style {
                background,
                text_color,
                border: Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(6.0),
                },
                ..Default::default()
            }
        })
        .into()
}

/// The Figma-style inspector: compact component picker, colour sections and
/// only the numeric properties that belong to the selected component.
fn style_body(state: &Studio) -> Element<'static, Message> {
    let shell = ui().shell;
    let spec = &COMPONENTS[state.component];
    let mut body = column![].spacing(8).width(Length::Fill);

    body = body.push(
        row![
            button(
                row![
                    text(spec.label).size(15).color(shell.text),
                    text(if state.picker { "\u{E70E}" } else { "\u{E70D}" })
                        .font(Font::with_name("Segoe MDL2 Assets"))
                        .size(10)
                        .color(shell.subtle),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .on_press(Message::TogglePicker)
            .padding(Padding {
                top: 2.0,
                right: 6.0,
                bottom: 2.0,
                left: 4.0,
            })
            .style(move |_theme, status| {
                let shell = ui().shell;
                let background = match status {
                    button::Status::Hovered => Some(shell.current.into()),
                    _ => None,
                };
                button::Style {
                    background,
                    text_color: shell.text,
                    border: Border {
                        color: iced::Color::TRANSPARENT,
                        width: 0.0,
                        radius: Radius::from(4.0),
                    },
                    ..Default::default()
                }
            }),
            space::horizontal(),
            tiny_action("还原颜色", Message::ResetComponent(state.component)),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    );
    if state.picker {
        body = body.push(component_list(state.component));
    }

    if let Some(key) = spec.fill {
        body = body.push(property_section("填充"));
        body = body.push(color_property(state, key, "背景"));
    }
    if spec.text.is_some() || spec.muted.is_some() {
        body = body.push(property_section("文字"));
        let mut rows = column![].spacing(3).width(Length::Fill);
        if let Some(key) = spec.text {
            rows = rows.push(color_property(state, key, "主文字"));
        }
        if let Some(key) = spec.muted {
            let label = if key == "input.placeholder" {
                "占位文字"
            } else {
                "次要文字"
            };
            rows = rows.push(color_property(state, key, label));
        }
        body = body.push(rows);
    }
    if let Some(key) = spec.border {
        body = body.push(property_section("描边"));
        body = body.push(color_property(state, key, "颜色"));
    }
    if let Some(index) = spec.radius {
        body = body.push(property_section("圆角"));
        body = body.push(metric_row(state, index));
    }

    if state.component == 2 {
        body = body.push(property_section("布局"));
        body = body.push(metric_row(state, 2));
    }
    if state.component == COMPONENT_EDITOR {
        body = body.push(property_section("布局"));
        let mut layout = column![].spacing(3).width(Length::Fill);
        for index in 3..=6 {
            layout = layout.push(metric_row(state, index));
        }
        body = body.push(layout);
        body = body.push(property_section("排版"));
        let mut typography = column![].spacing(3).width(Length::Fill);
        for index in 7..METRICS.len() {
            typography = typography.push(metric_row(state, index));
        }
        body = body.push(typography);
    }

    body = body.push(
        container(
            text("修改立即应用；保存后写入主题文件。")
                .size(8)
                .color(shell.subtle),
        )
        .padding(Padding {
            top: 6.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }),
    );

    body.into()
}

fn property_section(title: &'static str) -> Element<'static, Message> {
    container(text(title).size(9).color(ui().shell.muted))
        .width(Length::Fill)
        .padding(Padding {
            top: 6.0,
            right: 0.0,
            bottom: 2.0,
            left: 0.0,
        })
        .into()
}

fn component_list(current: usize) -> Element<'static, Message> {
    let mut left = column![].spacing(1).width(Length::Fill);
    let mut right = column![].spacing(1).width(Length::Fill);
    for (index, spec) in COMPONENTS.iter().enumerate() {
        let row = component_list_row(index, spec.label, index == current);
        if index < 6 {
            left = left.push(row);
        } else {
            right = right.push(row);
        }
    }
    card(row![left, right].spacing(4).into())
}

fn component_list_row(
    index: usize,
    label: &'static str,
    selected: bool,
) -> Element<'static, Message> {
    button(text(label).size(9))
        .on_press(Message::SelectComponent(index))
        .width(Length::Fill)
        .padding(Padding {
            top: 3.0,
            right: 6.0,
            bottom: 3.0,
            left: 6.0,
        })
        .style(move |_theme, status| {
            let shell = ui().shell;
            let (background, text_color) = if selected {
                (Some(shell.current.into()), shell.text)
            } else {
                let background = match status {
                    button::Status::Hovered => Some(shell.hover.into()),
                    _ => None,
                };
                (background, shell.muted)
            };
            button::Style {
                background,
                text_color,
                border: Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(4.0),
                },
                ..Default::default()
            }
        })
        .into()
}

fn field_index(key: &str) -> usize {
    FIELDS
        .iter()
        .position(|field| field.key == key)
        .unwrap_or(0)
}

fn color_property(
    state: &Studio,
    key: &'static str,
    label: &'static str,
) -> Element<'static, Message> {
    let index = field_index(key);
    let field = &FIELDS[index];
    let color = field.effective(&state.draft);
    let overridden = field.is_overridden(&state.draft);
    let error = state.errors.get(index).copied().unwrap_or(false);
    let value = state
        .inputs
        .get(index)
        .cloned()
        .unwrap_or_else(|| color.to_hex());

    let mut controls = row![
        text(label)
            .size(9)
            .color(ui().shell.text)
            .width(Length::Fill),
        swatch(color),
        text_input("", &value)
            .id(Id::from(format!("rusk-color-{index}")))
            .on_input(move |value| Message::EditColor(index, value))
            .width(Length::Fixed(78.0))
            .padding(3)
            .size(9)
            .style(move |_theme, status| input_style(status, error)),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    if native_dialog::supported() {
        controls = controls.push(tiny_action("…", Message::PickColor(index)));
    }
    if overridden {
        controls = controls.push(tiny_action("↺", Message::ResetColor(index)));
    }

    container(controls)
        .width(Length::Fill)
        .padding(Padding {
            top: 2.0,
            right: 0.0,
            bottom: 2.0,
            left: 0.0,
        })
        .into()
}

fn metric_row(state: &Studio, index: usize) -> Element<'static, Message> {
    let field = &METRICS[index];
    let value = state.metric_inputs.get(index).cloned().unwrap_or_default();
    let error = state.metric_errors.get(index).copied().unwrap_or(false);
    let overridden = (field.get)(&state.draft) != (field.get)(&state.base);

    let mut controls = row![
        text(field.label)
            .size(9)
            .color(ui().shell.text)
            .width(Length::Fill),
        tiny_action("−", Message::StepMetric(index, -field.step)),
        text_input("", &value)
            .id(Id::from(format!("rusk-metric-{index}")))
            .on_input(move |value| Message::EditMetric(index, value))
            .width(Length::Fixed(46.0))
            .padding(3)
            .size(9)
            .style(move |_theme, status| input_style(status, error)),
        tiny_action("+", Message::StepMetric(index, field.step)),
        text(field.suffix)
            .size(8)
            .color(ui().shell.subtle)
            .width(Length::Fixed(14.0)),
    ]
    .spacing(4)
    .align_y(Alignment::Center);

    if overridden {
        controls = controls.push(tiny_action("↺", Message::ResetMetric(index)));
    }

    container(controls)
        .width(Length::Fill)
        .padding(Padding {
            top: 2.0,
            right: 0.0,
            bottom: 2.0,
            left: 0.0,
        })
        .into()
}

fn token_row(index: usize, field: &ColorField, state: &Studio) -> Element<'static, Message> {
    let color = field.effective(&state.draft);
    let overridden = field.is_overridden(&state.draft);
    let error = state.errors.get(index).copied().unwrap_or(false);
    let value = state
        .inputs
        .get(index)
        .cloned()
        .unwrap_or_else(|| color.to_hex());

    let mut controls = row![
        swatch(color),
        column![
            text(field.key).size(9).color(ui().shell.text),
            text(token_hint(field.key)).size(8).color(ui().shell.subtle),
        ]
        .spacing(0)
        .width(Length::Fill),
        text_input("", &value)
            .id(Id::from(format!("rusk-color-{index}")))
            .on_input(move |value| Message::EditColor(index, value))
            .width(Length::Fixed(86.0))
            .padding(4)
            .size(9)
            .style(move |_theme, status| input_style(status, error)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if native_dialog::supported() {
        controls = controls.push(tiny_action("…", Message::PickColor(index)));
    }
    if overridden {
        controls = controls.push(tiny_action("↺", Message::ResetColor(index)));
    }

    container(controls)
        .width(Length::Fill)
        .padding(Padding {
            top: 3.0,
            right: 2.0,
            bottom: 3.0,
            left: 2.0,
        })
        .into()
}

fn footer(state: &Studio) -> Element<'static, Message> {
    let shell = ui().shell;
    column![
        row![
            ghost_action("还原", Message::ResetDraft),
            space::horizontal(),
            ghost_action("保存到项目", Message::SaveToProject),
            ghost_action("保存到全局", Message::SaveToGlobal),
            ghost_action("另存为…", Message::SaveAs),
            primary_action("保存", Message::Save),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        row![
            if state.dirty {
                text("● 未保存").size(9).color(shell.accent)
            } else {
                text("已同步").size(9).color(shell.subtle)
            },
            space::horizontal(),
            text(state.status.clone().unwrap_or_default())
                .size(9)
                .color(shell.subtle),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    ]
    .spacing(8)
    .into()
}

/// A raised group inside the panel, matching the settings dialog.
fn card(content: Element<'static, Message>) -> Element<'static, Message> {
    container(content)
        .width(Length::Fill)
        .padding(Padding {
            top: 10.0,
            right: 12.0,
            bottom: 10.0,
            left: 12.0,
        })
        .style(|_| container::Style {
            background: Some(ui().shell.pressed.into()),
            border: Border {
                color: ui().editor.card_border,
                width: 1.0,
                radius: Radius::from(10.0),
            },
            ..Default::default()
        })
        .into()
}

const COMPONENT_EDITOR: usize = 5;
const COMPONENT_HEADING: usize = 6;
const COMPONENT_BUTTON: usize = 8;

struct ComponentSpec {
    label: &'static str,
    fill: Option<&'static str>,
    text: Option<&'static str>,
    muted: Option<&'static str>,
    border: Option<&'static str>,
    /// Index into [`METRICS`] when the component has its own corner radius.
    radius: Option<usize>,
}

/// Components selectable in the style inspector, in display order.
static COMPONENTS: &[ComponentSpec] = &[
    ComponentSpec {
        label: "窗口",
        fill: Some("shell.window_bg"),
        text: Some("shell.text"),
        muted: Some("shell.muted"),
        border: Some("shell.border"),
        radius: None,
    },
    ComponentSpec {
        label: "菜单栏",
        fill: Some("toolbar.background"),
        text: Some("toolbar.text"),
        muted: Some("toolbar.muted"),
        border: Some("toolbar.border"),
        radius: None,
    },
    ComponentSpec {
        label: "侧栏",
        fill: Some("sidebar.background"),
        text: Some("sidebar.text"),
        muted: Some("sidebar.muted"),
        border: Some("sidebar.border"),
        radius: None,
    },
    ComponentSpec {
        label: "标签",
        fill: Some("tabs.background"),
        text: Some("tabs.text"),
        muted: None,
        border: Some("tabs.border"),
        radius: Some(0),
    },
    ComponentSpec {
        label: "文件树",
        fill: Some("tree.background"),
        text: Some("tree.text"),
        muted: Some("tree.muted"),
        border: None,
        radius: None,
    },
    ComponentSpec {
        label: "编辑器",
        fill: Some("editor.background"),
        text: Some("editor.text"),
        muted: Some("shell.muted"),
        border: None,
        radius: None,
    },
    ComponentSpec {
        label: "标题",
        fill: None,
        text: Some("heading.1"),
        muted: None,
        border: None,
        radius: None,
    },
    ComponentSpec {
        label: "输入框",
        fill: Some("input.background"),
        text: Some("input.text"),
        muted: Some("input.placeholder"),
        border: Some("input.border"),
        radius: Some(0),
    },
    ComponentSpec {
        label: "按钮",
        fill: Some("button.background"),
        text: Some("button.text"),
        muted: None,
        border: Some("button.border"),
        radius: Some(0),
    },
    ComponentSpec {
        label: "状态栏",
        fill: Some("status_bar.background"),
        text: Some("status_bar.text"),
        muted: Some("status_bar.muted"),
        border: None,
        radius: None,
    },
    ComponentSpec {
        label: "卡片",
        fill: Some("editor.card_bg"),
        text: None,
        muted: None,
        border: Some("editor.card_border"),
        radius: Some(1),
    },
];

struct MetricField {
    label: &'static str,
    min: f32,
    max: f32,
    step: f32,
    suffix: &'static str,
    get: fn(&Theme) -> f32,
    set: fn(&mut Theme, f32),
}

/// Numeric properties exposed by the Figma-style inspector.
static METRICS: &[MetricField] = &[
    MetricField {
        label: "控件圆角",
        min: 0.0,
        max: 24.0,
        step: 1.0,
        suffix: "px",
        get: |theme| theme.metrics.radius,
        set: |theme, value| theme.metrics.radius = value,
    },
    MetricField {
        label: "卡片圆角",
        min: 0.0,
        max: 32.0,
        step: 1.0,
        suffix: "px",
        get: |theme| theme.metrics.card_radius,
        set: |theme, value| theme.metrics.card_radius = value,
    },
    MetricField {
        label: "侧栏宽度",
        min: 160.0,
        max: 480.0,
        step: 10.0,
        suffix: "px",
        get: |theme| theme.metrics.sidebar_width,
        set: |theme, value| theme.metrics.sidebar_width = value,
    },
    MetricField {
        label: "左右边距",
        min: 0.0,
        max: 120.0,
        step: 2.0,
        suffix: "px",
        get: |theme| theme.metrics.content_padding_x,
        set: |theme, value| theme.metrics.content_padding_x = value,
    },
    MetricField {
        label: "上边距",
        min: 0.0,
        max: 120.0,
        step: 2.0,
        suffix: "px",
        get: |theme| theme.metrics.content_padding_top,
        set: |theme, value| theme.metrics.content_padding_top = value,
    },
    MetricField {
        label: "下边距",
        min: 0.0,
        max: 120.0,
        step: 2.0,
        suffix: "px",
        get: |theme| theme.metrics.content_padding_bottom,
        set: |theme, value| theme.metrics.content_padding_bottom = value,
    },
    MetricField {
        label: "滚动条宽度",
        min: 2.0,
        max: 16.0,
        step: 1.0,
        suffix: "px",
        get: |theme| theme.metrics.scrollbar_width,
        set: |theme, value| theme.metrics.scrollbar_width = value,
    },
    MetricField {
        label: "正文字号",
        min: 8.0,
        max: 48.0,
        step: 1.0,
        suffix: "px",
        get: |theme| theme.fonts.size,
        set: |theme, value| theme.fonts.size = value,
    },
    MetricField {
        label: "行高倍数",
        min: 1.0,
        max: 3.0,
        step: 0.1,
        suffix: "×",
        get: |theme| theme.fonts.line_height,
        set: |theme, value| theme.fonts.line_height = value,
    },
];

fn format_metric(value: f32, step: f32) -> String {
    if step < 0.1 {
        format!("{value:.2}")
    } else if step < 1.0 {
        format!("{value:.1}")
    } else if value.fract().abs() < 0.05 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

fn component_for_group(group: &str) -> usize {
    match group {
        "shell" => 0,
        "toolbar" => 1,
        "sidebar" => 2,
        "tabs" => 3,
        "tree" => 4,
        "editor" => COMPONENT_EDITOR,
        "heading" => COMPONENT_HEADING,
        "input" => 7,
        "button" => COMPONENT_BUTTON,
        "status_bar" => 9,
        _ => 0,
    }
}
struct MarkdownNode {
    label: &'static str,
    keys: &'static [&'static str],
    kind: MarkdownSample,
}

#[derive(Clone, Copy)]
enum MarkdownSample {
    Heading(usize),
    Text,
    Bold,
    Emphasis,
    Strike,
    Code,
    Link,
    Quote,
    Bullet,
    Table,
    Image,
    Rule,
}

/// Every Markdown format node that the preview can show, with the colour
/// tokens that control it.
static MARKDOWN_NODES: &[MarkdownNode] = &[
    MarkdownNode {
        label: "一级标题",
        keys: &["heading.1"],
        kind: MarkdownSample::Heading(0),
    },
    MarkdownNode {
        label: "二级标题",
        keys: &["heading.2"],
        kind: MarkdownSample::Heading(1),
    },
    MarkdownNode {
        label: "三级标题",
        keys: &["heading.3"],
        kind: MarkdownSample::Heading(2),
    },
    MarkdownNode {
        label: "四级标题",
        keys: &["heading.4"],
        kind: MarkdownSample::Heading(3),
    },
    MarkdownNode {
        label: "五级标题",
        keys: &["heading.5"],
        kind: MarkdownSample::Heading(4),
    },
    MarkdownNode {
        label: "六级标题",
        keys: &["heading.6"],
        kind: MarkdownSample::Heading(5),
    },
    MarkdownNode {
        label: "正文",
        keys: &["editor.text"],
        kind: MarkdownSample::Text,
    },
    MarkdownNode {
        label: "粗体",
        keys: &["editor.bold"],
        kind: MarkdownSample::Bold,
    },
    MarkdownNode {
        label: "强调",
        keys: &["editor.emphasis"],
        kind: MarkdownSample::Emphasis,
    },
    MarkdownNode {
        label: "删除线",
        keys: &["editor.strike"],
        kind: MarkdownSample::Strike,
    },
    MarkdownNode {
        label: "行内代码",
        keys: &["editor.code", "editor.code_bg"],
        kind: MarkdownSample::Code,
    },
    MarkdownNode {
        label: "链接",
        keys: &["editor.link"],
        kind: MarkdownSample::Link,
    },
    MarkdownNode {
        label: "引用块",
        keys: &["editor.quote_bg", "editor.quote_bar"],
        kind: MarkdownSample::Quote,
    },
    MarkdownNode {
        label: "列表符号",
        keys: &["editor.bullet"],
        kind: MarkdownSample::Bullet,
    },
    MarkdownNode {
        label: "表格",
        keys: &["editor.table_header_bg", "editor.table_rule"],
        kind: MarkdownSample::Table,
    },
    MarkdownNode {
        label: "图片占位",
        keys: &["editor.image"],
        kind: MarkdownSample::Image,
    },
    MarkdownNode {
        label: "分隔线",
        keys: &["editor.rule"],
        kind: MarkdownSample::Rule,
    },
];

/// A clickable palette of Markdown nodes shown beside the document preview.
fn markdown_map(focus: Option<Focus>) -> Element<'static, Message> {
    let shell = ui().shell;
    let mut rows = column![].spacing(2).width(Length::Fill);
    for (index, node) in MARKDOWN_NODES.iter().enumerate() {
        rows = rows.push(node_row(index, node, focus));
    }

    let content = column![
        text("Markdown 节点映射").size(12).color(shell.text),
        text("点击任一节点，右侧只显示控制该样式的颜色；再次点击取消。")
            .size(9)
            .color(shell.subtle),
        card(rows.into()),
    ]
    .spacing(10)
    .width(Length::Fill)
    .padding(Padding {
        top: 24.0,
        right: 20.0,
        bottom: 24.0,
        left: 20.0,
    });

    container(
        scrollable(content)
            .height(Length::Fill)
            .direction(theme_ui::thin_scrollbar())
            .style(theme_ui::scrollbar_style),
    )
    .width(Length::Fixed(300.0))
    .height(Length::Fill)
    .style(|_| container::Style {
        background: Some(ui().sidebar.background.into()),
        border: Border {
            color: ui().sidebar.border,
            width: 1.0,
            radius: Radius::from(0.0),
        },
        ..Default::default()
    })
    .into()
}

fn node_row(index: usize, node: &MarkdownNode, focus: Option<Focus>) -> Element<'static, Message> {
    let selected = focus == Some(Focus::Node(index));
    let shell = ui().shell;
    let mut content = column![
        text(node.label).size(9).color(shell.muted),
        node_sample(node.kind),
    ]
    .spacing(4);
    if selected {
        content = content.push(text(node.keys.join(" · ")).size(8).color(shell.subtle));
    }

    button(content)
        .on_press(Message::FocusNode(index))
        .width(Length::Fill)
        .padding(8)
        .style(move |_theme, status| {
            let shell = ui().shell;
            let (background, border) = if selected {
                (shell.current, shell.accent)
            } else {
                let background = match status {
                    button::Status::Hovered => shell.hover,
                    button::Status::Pressed => shell.pressed,
                    _ => iced::Color::TRANSPARENT,
                };
                (background, iced::Color::TRANSPARENT)
            };
            button::Style {
                background: Some(background.into()),
                text_color: shell.text,
                border: Border {
                    color: border,
                    width: 1.0,
                    radius: Radius::from(8.0),
                },
                ..Default::default()
            }
        })
        .into()
}

fn node_sample(kind: MarkdownSample) -> Element<'static, Message> {
    let editor = ui().editor;
    match kind {
        MarkdownSample::Heading(level) => text(format!("标题 {}", level + 1))
            .size(match level {
                0 => 20.0,
                1 => 17.0,
                2 => 15.0,
                3 => 13.0,
                4 => 12.0,
                _ => 11.0,
            })
            .color(ui().heading[level.min(5)])
            .into(),
        MarkdownSample::Text => text("正文文本").size(11).color(editor.text).into(),
        MarkdownSample::Bold => text("粗体文本").size(11).color(editor.bold).into(),
        MarkdownSample::Emphasis => text("强调文本").size(11).color(editor.emphasis).into(),
        MarkdownSample::Strike => text("删除线文本").size(11).color(editor.strike).into(),
        MarkdownSample::Code => container(text("inline code").size(10).color(editor.code))
            .padding(Padding {
                top: 2.0,
                right: 6.0,
                bottom: 2.0,
                left: 6.0,
            })
            .style(move |_| container::Style {
                background: Some(editor.code_bg.into()),
                border: Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(4.0),
                },
                ..Default::default()
            })
            .into(),
        MarkdownSample::Link => text("链接文本").size(11).color(editor.link).into(),
        MarkdownSample::Quote => container(
            row![
                container(space())
                    .width(Length::Fixed(3.0))
                    .height(Length::Fixed(22.0))
                    .style(move |_| container::Style {
                        background: Some(editor.quote_bar.into()),
                        border: Border {
                            color: iced::Color::TRANSPARENT,
                            width: 0.0,
                            radius: Radius::from(2.0),
                        },
                        ..Default::default()
                    }),
                text("引用文本").size(11).color(editor.text),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding(Padding {
            top: 4.0,
            right: 8.0,
            bottom: 4.0,
            left: 8.0,
        })
        .style(move |_| container::Style {
            background: Some(editor.quote_bg.into()),
            border: Border {
                color: iced::Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(4.0),
            },
            ..Default::default()
        })
        .into(),
        MarkdownSample::Bullet => row![
            text("•").size(12).color(editor.bullet),
            text("列表项").size(11).color(editor.text),
        ]
        .spacing(6)
        .into(),
        MarkdownSample::Table => column![
            container(text("表头").size(9).color(editor.text))
                .width(Length::Fill)
                .padding(3)
                .style(move |_| container::Style {
                    background: Some(editor.table_header_bg.into()),
                    border: Border {
                        color: iced::Color::TRANSPARENT,
                        width: 0.0,
                        radius: Radius::from(3.0),
                    },
                    ..Default::default()
                }),
            container(space())
                .width(Length::Fill)
                .height(Length::Fixed(1.0))
                .style(move |_| container::Style {
                    background: Some(editor.table_rule.into()),
                    ..Default::default()
                }),
            text("单元格").size(9).color(editor.text),
        ]
        .spacing(3)
        .into(),
        MarkdownSample::Image => container(space())
            .width(Length::Fill)
            .height(Length::Fixed(26.0))
            .style(move |_| container::Style {
                background: Some(editor.image.into()),
                border: Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(4.0),
                },
                ..Default::default()
            })
            .into(),
        MarkdownSample::Rule => container(space())
            .width(Length::Fill)
            .height(Length::Fixed(1.0))
            .style(move |_| container::Style {
                background: Some(editor.rule.into()),
                ..Default::default()
            })
            .into(),
    }
}

/// The left pane's interface map, with padding and a scroll area so it stays
/// usable when the window is short.
fn map_view(component: usize) -> Element<'static, Message> {
    let content = container(ui_map(component))
        .width(Length::Fill)
        .padding(Padding {
            top: 24.0,
            right: 28.0,
            bottom: 24.0,
            left: 28.0,
        })
        .style(|_| container::Style {
            background: Some(ui().editor.background.into()),
            ..Default::default()
        });

    scrollable(content)
        .height(Length::Fill)
        .direction(theme_ui::thin_scrollbar())
        .style(theme_ui::scrollbar_style)
        .into()
}

/// A miniature of the application chrome, tinted with the live draft theme.
/// Clicking a region filters the token list to that region.
fn ui_map(component: usize) -> Element<'static, Message> {
    let shell = ui().shell;
    let editor = ui().editor;

    let menu = map_region(
        row![
            text("文件").size(11).color(ui().toolbar.muted),
            text("编辑").size(11).color(ui().toolbar.muted),
            text("查看").size(11).color(ui().toolbar.muted),
            text("主题").size(11).color(ui().toolbar.muted),
        ]
        .spacing(16)
        .into(),
        "toolbar",
        component,
        ui().toolbar.background,
        ui().toolbar.border,
        6.0,
        34.0,
    );

    let tabs = map_region(
        row![map_tab("文件", true), map_tab("大纲", false)]
            .spacing(3)
            .into(),
        "tabs",
        component,
        ui().tabs.background,
        ui().tabs.border,
        6.0,
        28.0,
    );

    let tree = column![
        map_region(
            text("文档.md")
                .size(10)
                .color(ui().tree.selected_text)
                .into(),
            "tree",
            component,
            ui().tree.selected_bg,
            iced::Color::TRANSPARENT,
            4.0,
            28.0,
        ),
        map_region(
            text("notes.md").size(10).color(ui().tree.text).into(),
            "tree",
            component,
            iced::Color::TRANSPARENT,
            iced::Color::TRANSPARENT,
            4.0,
            28.0,
        ),
        map_region(
            text("todo.md").size(10).color(ui().tree.text).into(),
            "tree",
            component,
            iced::Color::TRANSPARENT,
            iced::Color::TRANSPARENT,
            4.0,
            28.0,
        ),
        map_region(
            text("changelog.md").size(10).color(ui().tree.muted).into(),
            "tree",
            component,
            iced::Color::TRANSPARENT,
            iced::Color::TRANSPARENT,
            4.0,
            28.0,
        ),
    ]
    .spacing(2);

    let sidebar = map_surface(
        column![tabs, text("工作区").size(9).color(ui().sidebar.muted), tree,]
            .spacing(6)
            .into(),
        ui().sidebar.background,
        ui().sidebar.border,
        8.0,
        280.0,
    );

    let heading = map_inline(
        text("标题 Heading")
            .size(20)
            .color(ui().heading.first().copied().unwrap_or(editor.text))
            .into(),
        "heading",
        component,
    );
    let paragraph = map_inline(
        row![
            text("正文").size(12).color(editor.text),
            text("粗体").size(12).color(editor.bold),
            text("链接").size(12).color(editor.link),
        ]
        .spacing(10)
        .into(),
        "editor",
        component,
    );
    let code = map_inline(
        container(text("code").size(10).color(editor.code))
            .padding(Padding {
                top: 2.0,
                right: 6.0,
                bottom: 2.0,
                left: 6.0,
            })
            .style(move |_| container::Style {
                background: Some(editor.code_bg.into()),
                border: Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(4.0),
                },
                ..Default::default()
            })
            .into(),
        "editor",
        component,
    );
    let quote = map_inline(
        row![
            container(space())
                .width(Length::Fixed(3.0))
                .height(Length::Fixed(26.0))
                .style(move |_| container::Style {
                    background: Some(editor.quote_bar.into()),
                    border: Border {
                        color: iced::Color::TRANSPARENT,
                        width: 0.0,
                        radius: Radius::from(2.0),
                    },
                    ..Default::default()
                }),
            text("引用文字").size(11).color(editor.text),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into(),
        "editor",
        component,
    );
    let editor_pane = map_surface(
        column![heading, paragraph, code, quote].spacing(12).into(),
        editor.background,
        shell.border,
        8.0,
        280.0,
    );

    let body = row![
        container(sidebar).width(Length::FillPortion(2)),
        container(editor_pane).width(Length::FillPortion(3)),
    ]
    .spacing(6);

    let controls = row![
        map_region(
            text("输入框").size(11).color(ui().input.placeholder).into(),
            "input",
            component,
            ui().input.background,
            ui().input.border,
            6.0,
            44.0,
        ),
        map_region(
            text("按钮").size(11).color(ui().button.text).into(),
            "button",
            component,
            ui().button.background,
            ui().button.border,
            6.0,
            44.0,
        ),
        map_region(
            text("保存").size(11).color(ui().button.primary_text).into(),
            "button",
            component,
            ui().button.primary_bg,
            ui().button.primary_bg,
            6.0,
            44.0,
        ),
    ]
    .spacing(6);

    let status = map_region(
        row![
            text("Untitled.md").size(10).color(ui().status_bar.text),
            space::horizontal(),
            text("行 1，列 1").size(10).color(ui().status_bar.muted),
            text("预览").size(10).color(ui().status_bar.accent),
        ]
        .spacing(10)
        .into(),
        "status_bar",
        component,
        ui().status_bar.background,
        ui().status_bar.border,
        6.0,
        28.0,
    );

    column![
        column![
            text("界面映射").size(12).color(shell.text),
            text("点击图中区域或下方标签，右侧只显示该界面对应的颜色 token；再次点击取消。")
                .size(10)
                .color(shell.subtle),
        ]
        .spacing(2),
        menu,
        body,
        controls,
        status,
        row![
            group_chip("shell", "外壳", component),
            group_chip("editor", "编辑器", component),
            group_chip("heading", "标题", component),
            group_chip("sidebar", "侧栏", component),
            group_chip("toolbar", "菜单栏", component),
        ]
        .spacing(6),
        row![
            group_chip("status_bar", "状态栏", component),
            group_chip("tabs", "标签", component),
            group_chip("tree", "文件树", component),
            group_chip("input", "输入框", component),
            group_chip("button", "按钮", component),
        ]
        .spacing(6),
    ]
    .spacing(10)
    .into()
}

/// A non-interactive block inside the miniature map. Only leaf widgets are
/// clickable, so nested regions never compete for the same click.
fn map_surface(
    content: Element<'static, Message>,
    background: iced::Color,
    border: iced::Color,
    radius: f32,
    height: f32,
) -> Element<'static, Message> {
    container(content)
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .padding(10)
        .style(move |_| container::Style {
            background: Some(background.into()),
            border: Border {
                color: border,
                width: 1.0,
                radius: Radius::from(radius),
            },
            ..Default::default()
        })
        .into()
}

/// A clickable block inside the miniature map.
fn map_region(
    content: Element<'static, Message>,
    group: &'static str,
    component: usize,
    background: iced::Color,
    border: iced::Color,
    radius: f32,
    height: f32,
) -> Element<'static, Message> {
    let selected = component_for_group(group) == component;
    let outline = if selected { ui().shell.accent } else { border };
    mouse_area(
        container(content)
            .width(Length::Fill)
            .height(Length::Fixed(height))
            .padding(6)
            .align_y(Alignment::Center)
            .style(move |_| container::Style {
                background: Some(background.into()),
                border: Border {
                    color: outline,
                    width: 1.0,
                    radius: Radius::from(radius),
                },
                ..Default::default()
            }),
    )
    .on_press(Message::FocusGroup(group))
    .into()
}

/// A clickable inline sample, such as a heading or inline code.
fn map_inline(
    content: Element<'static, Message>,
    group: &'static str,
    component: usize,
) -> Element<'static, Message> {
    let selected = component_for_group(group) == component;
    let background = if selected {
        Some(ui().shell.hover.into())
    } else {
        None
    };
    mouse_area(
        container(content)
            .padding(Padding {
                top: 3.0,
                right: 6.0,
                bottom: 3.0,
                left: 6.0,
            })
            .style(move |_| container::Style {
                background,
                border: Border {
                    color: if selected {
                        ui().shell.accent
                    } else {
                        iced::Color::TRANSPARENT
                    },
                    width: 1.0,
                    radius: Radius::from(4.0),
                },
                ..Default::default()
            }),
    )
    .on_press(Message::FocusGroup(group))
    .into()
}

fn map_tab(label: &'static str, active: bool) -> Element<'static, Message> {
    let tabs = ui().tabs;
    container(
        text(label)
            .size(10)
            .color(if active { tabs.active_text } else { tabs.text }),
    )
    .padding(Padding {
        top: 2.0,
        right: 8.0,
        bottom: 2.0,
        left: 8.0,
    })
    .style(move |_| container::Style {
        background: if active {
            Some(tabs.active_bg.into())
        } else {
            None
        },
        border: Border {
            color: iced::Color::TRANSPARENT,
            width: 0.0,
            radius: Radius::from(4.0),
        },
        ..Default::default()
    })
    .into()
}

/// A filter chip that shows which region is currently selected.
fn group_chip(
    group: &'static str,
    label: &'static str,
    component: usize,
) -> Element<'static, Message> {
    let selected = component_for_group(group) == component;
    button(text(label).size(10))
        .on_press(Message::FocusGroup(group))
        .padding(Padding {
            top: 4.0,
            right: 9.0,
            bottom: 4.0,
            left: 9.0,
        })
        .style(move |_theme, status| {
            let shell = ui().shell;
            let (background, border, text_color) = if selected {
                (Some(shell.current.into()), shell.accent, shell.text)
            } else {
                let background = match status {
                    button::Status::Hovered => Some(shell.hover.into()),
                    button::Status::Pressed => Some(shell.pressed.into()),
                    _ => None,
                };
                (background, shell.border, shell.muted)
            };
            button::Style {
                background,
                text_color,
                border: Border {
                    color: border,
                    width: 1.0,
                    radius: Radius::from(999.0),
                },
                ..Default::default()
            }
        })
        .into()
}

/// Token groups that the active preview tab actually renders.
fn tab_groups(tab: PreviewTab) -> &'static [&'static str] {
    match tab {
        PreviewTab::Document => &["editor", "heading"],
        PreviewTab::Map => &[
            "shell",
            "sidebar",
            "toolbar",
            "status_bar",
            "tabs",
            "tree",
            "input",
            "button",
        ],
    }
}

/// A short Chinese description so a token name can be understood at a glance.
fn token_hint(key: &str) -> &'static str {
    if let Some(level) = key.strip_prefix("heading.") {
        return match level {
            "1" => "一级标题",
            "2" => "二级标题",
            "3" => "三级标题",
            "4" => "四级标题",
            "5" => "五级标题",
            _ => "六级标题",
        };
    }
    let suffix = key.rsplit('.').next().unwrap_or(key);
    match suffix {
        "window_bg" => "窗口底色",
        "sidebar_bg" => "侧栏底色",
        "toolbar_bg" => "菜单栏底色",
        "background" => "背景",
        "text" => "文字",
        "muted" => "次要文字",
        "subtle" => "弱提示文字",
        "border" => "边框线",
        "accent" => "强调色",
        "accent_soft" => "强调色（淡）",
        "hover" | "hover_bg" => "悬停底色",
        "pressed" | "pressed_bg" => "按下底色",
        "current" => "选中底色",
        "selected_bg" => "选中底色",
        "selected_text" => "选中文字",
        "ink" => "强调色上的文字",
        "bold" => "粗体文字",
        "emphasis" => "强调文字",
        "caret" => "输入光标",
        "selection" => "选区",
        "syntax" => "语法符号",
        "code" => "行内代码",
        "code_bg" => "行内代码底色",
        "code_comment" => "代码注释",
        "code_keyword" => "代码关键字",
        "code_string" => "代码字符串",
        "code_number" => "代码数字",
        "link" => "链接",
        "card_bg" => "卡片底色",
        "card_border" => "卡片边框",
        "rule" => "分隔线",
        "image" => "图片占位",
        "bullet" => "列表符号",
        "quote_bar" => "引用竖线",
        "quote_bg" => "引用底色",
        "table_header_bg" => "表头底色",
        "table_rule" => "表格线",
        "strike" => "删除线",
        "scroll_track" => "滚动轨道",
        "scroll_thumb" => "滚动滑块",
        "scroll_thumb_active" => "滚动滑块（活动）",
        "active_bg" => "选中底色",
        "active_text" => "选中文字",
        "placeholder" => "占位文字",
        "focus_border" => "聚焦边框",
        "primary_bg" => "主按钮底色",
        "primary_text" => "主按钮文字",
        "primary_hover_bg" => "主按钮悬停",
        "primary_pressed_bg" => "主按钮按下",
        _ => "颜色",
    }
}

fn divider_horizontal() -> Element<'static, Message> {
    container(space::horizontal())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(|_| container::Style {
            background: Some(ui().editor.rule.into()),
            ..Default::default()
        })
        .into()
}

fn section_title(label: &'static str) -> Element<'static, Message> {
    container(text(label).size(11).color(ui().shell.text))
        .padding(Padding {
            top: 6.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        })
        .into()
}

fn group_heading(label: &'static str) -> Element<'static, Message> {
    container(text(label).size(9).color(ui().shell.muted))
        .padding(Padding {
            top: 8.0,
            right: 0.0,
            bottom: 2.0,
            left: 2.0,
        })
        .into()
}

fn info_row(label: &'static str, value: String) -> Element<'static, Message> {
    column![
        text(label).size(9).color(ui().shell.muted),
        text(value)
            .size(10)
            .color(ui().shell.text)
            .width(Length::Fill),
    ]
    .spacing(2)
    .width(Length::Fill)
    .into()
}

fn ghost_action(label: impl Into<String>, message: Message) -> Element<'static, Message> {
    let label = label.into();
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

/// A compact icon-only button, used for the close control and per-token actions.
fn tiny_action(label: &'static str, message: Message) -> Element<'static, Message> {
    button(text(label).size(10))
        .on_press(message)
        .padding(Padding {
            top: 3.0,
            right: 5.0,
            bottom: 3.0,
            left: 5.0,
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
                text_color: shell.muted,
                border: Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(5.0),
                },
                ..Default::default()
            }
        })
        .into()
}

fn icon_action(label: &'static str, message: Message) -> Element<'static, Message> {
    button(text(label).size(12))
        .on_press(message)
        .padding(Padding {
            top: 4.0,
            right: 7.0,
            bottom: 4.0,
            left: 7.0,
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
                text_color: shell.muted,
                border: Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(6.0),
                },
                ..Default::default()
            }
        })
        .into()
}

fn primary_action(label: impl Into<String>, message: Message) -> Element<'static, Message> {
    let label = label.into();
    button(text(label).size(10))
        .on_press(message)
        .padding(Padding {
            top: 5.0,
            right: 12.0,
            bottom: 5.0,
            left: 12.0,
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

fn swatch(color: Color) -> Element<'static, Message> {
    container(space())
        .width(Length::Fixed(18.0))
        .height(Length::Fixed(14.0))
        .style(move |_| container::Style {
            background: Some(color.into_iced().into()),
            border: Border {
                color: ui().shell.border,
                width: 1.0,
                radius: Radius::from(4.0),
            },
            ..Default::default()
        })
        .into()
}

pub(crate) fn input_style(status: text_input::Status, error: bool) -> text_input::Style {
    let palette = ui().input;
    let border = if error {
        ui().editor.code
    } else {
        match status {
            text_input::Status::Focused { .. } | text_input::Status::Hovered => {
                palette.focus_border
            }
            _ => palette.border,
        }
    };
    text_input::Style {
        background: palette.background.into(),
        border: Border {
            color: border,
            width: 1.0,
            radius: Radius::from(ui().metrics.radius),
        },
        icon: palette.placeholder,
        placeholder: palette.placeholder,
        value: palette.text,
        selection: palette.selection,
    }
}

fn save_dialog(name: &str) -> Task<Message> {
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
        Message::SavePath,
    )
}

#[cfg(test)]
mod tests {
    use super::SAMPLE;
    use core::Document;
    use core::markdown::{BlockKind, TokenKind};

    #[test]
    fn sample_covers_every_supported_block_kind() {
        let mut doc = Document::from_text(SAMPLE);
        let parsed = doc.parsed();

        let mut headings = [false; 7];
        let mut paragraph = false;
        let mut fenced = false;
        let mut indented = false;
        let mut rule = false;
        let mut table = false;
        let mut html = false;
        let mut image = false;
        let mut front_matter = false;

        for block in &parsed.blocks {
            match &block.kind {
                BlockKind::Paragraph => paragraph = true,
                BlockKind::Heading(level) => headings[*level as usize] = true,
                BlockKind::CodeBlock(info) => {
                    if info.fenced {
                        fenced = true;
                    } else {
                        indented = true;
                    }
                }
                BlockKind::Rule => rule = true,
                BlockKind::Table => table = true,
                BlockKind::Html => html = true,
                BlockKind::Image(_) => image = true,
                BlockKind::FrontMatter => front_matter = true,
            }
        }

        assert!(paragraph, "paragraph");
        assert!(headings[1..=6].iter().all(|seen| *seen), "headings 1-6");
        assert!(fenced, "fenced code block");
        assert!(indented, "indented code block");
        assert!(rule, "horizontal rule");
        assert!(table, "table");
        assert!(html, "html block");
        assert!(image, "image");
        assert!(front_matter, "front matter");
    }

    #[test]
    fn sample_covers_inline_styles() {
        let mut doc = Document::from_text(SAMPLE);
        let parsed = doc.parsed();
        let tokens = parsed.blocks.iter().flat_map(|block| &block.tokens);

        let mut bold = false;
        let mut italic = false;
        let mut strikethrough = false;
        let mut code = false;
        let mut link = false;
        let mut math = false;
        let mut footnote = false;
        let mut html = false;

        for token in tokens {
            bold |= token.style.bold;
            italic |= token.style.italic;
            strikethrough |= token.style.strikethrough;
            code |= token.style.code;
            link |= token.style.link;
            math |= token.style.math;
            footnote |= token.style.footnote;
            html |= token.kind == TokenKind::Html;
        }

        assert!(bold, "bold");
        assert!(italic, "italic");
        assert!(strikethrough, "strikethrough");
        assert!(code, "inline code");
        assert!(link, "link");
        assert!(math, "math");
        assert!(footnote, "footnote");
        assert!(html, "inline html");
    }
}
