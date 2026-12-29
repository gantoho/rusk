//! The command surface: menu structure and the commands every entry dispatches.
//!
//! The menu bar is drawn by the shell, but *what* it offers is data: the same
//! [`Command`] values come from menu rows, keyboard shortcuts and status pills,
//! so the labels and shortcuts shown in a drop-down are defined once here.

/// One command the shell can dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    New,
    Open,
    OpenFolder,
    Rename,
    Save,
    SaveAs,
    ExportHtml,
    Settings,
    OpenStudio,
    OpenThemeLab,
    ToggleInspector,
    RefreshFiles,
    SortName,
    SortModified,
    SortSize,
    Undo,
    Redo,
    SelectAll,
    Copy,
    Cut,
    Paste,
    Find,
    Replace,
    ToggleSidebar,
    ToggleMode,
    ToggleMeasure,
    Bold,
    Italic,
    Link,
    /// Make the block an ATX/setext heading, or body text when `None`.
    Heading(Option<u8>),
    PromoteHeading,
    DemoteHeading,
    /// Drop the block's heading, list or quote syntax.
    Unwrap,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Shortcuts,
    About,
    Quit,
}

/// A top-level entry of the in-app menu bar.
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
    pub const ALL: [Menu; 6] = [
        Menu::File,
        Menu::Edit,
        Menu::Format,
        Menu::View,
        Menu::Theme,
        Menu::Help,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Menu::File => "文件",
            Menu::Edit => "编辑",
            Menu::Format => "格式",
            Menu::View => "视图",
            Menu::Theme => "主题",
            Menu::Help => "帮助",
        }
    }

    pub fn index(self) -> usize {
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

/// One row of a drop-down; an item without a command is a separator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuRow {
    Command(Command),
    Separator,
}

use MenuRow::{Command as Cmd, Separator as Sep};

/// The contents of each drop-down.
pub fn menu_rows(menu: Menu) -> &'static [MenuRow] {
    match menu {
        Menu::File => &[
            Cmd(Command::New),
            Cmd(Command::Open),
            Cmd(Command::OpenFolder),
            Sep,
            Cmd(Command::Save),
            Cmd(Command::SaveAs),
            Cmd(Command::ExportHtml),
            Cmd(Command::Rename),
            Sep,
            Cmd(Command::Settings),
            Sep,
            Cmd(Command::Quit),
        ],
        Menu::Edit => &[
            Cmd(Command::Undo),
            Cmd(Command::Redo),
            Sep,
            Cmd(Command::SelectAll),
            Sep,
            Cmd(Command::Cut),
            Cmd(Command::Copy),
            Cmd(Command::Paste),
            Sep,
            Cmd(Command::Find),
            Cmd(Command::Replace),
        ],
        Menu::Format => &[
            Cmd(Command::Heading(Some(1))),
            Cmd(Command::Heading(Some(2))),
            Cmd(Command::Heading(Some(3))),
            Cmd(Command::Heading(Some(4))),
            Cmd(Command::Heading(Some(5))),
            Cmd(Command::Heading(Some(6))),
            Cmd(Command::Heading(None)),
            Sep,
            Cmd(Command::PromoteHeading),
            Cmd(Command::DemoteHeading),
            Sep,
            Cmd(Command::Bold),
            Cmd(Command::Italic),
            Cmd(Command::Link),
            Sep,
            Cmd(Command::Unwrap),
        ],
        Menu::View => &[
            Cmd(Command::ToggleMode),
            Cmd(Command::ToggleSidebar),
            Cmd(Command::ToggleMeasure),
            Sep,
            Cmd(Command::ZoomIn),
            Cmd(Command::ZoomOut),
            Cmd(Command::ZoomReset),
            Sep,
            Cmd(Command::SortName),
            Cmd(Command::SortModified),
            Cmd(Command::SortSize),
            Cmd(Command::RefreshFiles),
        ],
        Menu::Theme => &[
            Cmd(Command::OpenStudio),
            Cmd(Command::OpenThemeLab),
            Sep,
            Cmd(Command::ToggleInspector),
        ],
        Menu::Help => &[Cmd(Command::Shortcuts), Cmd(Command::About)],
    }
}

/// The label and shortcut shown for a command in a drop-down.
pub fn command_meta(command: Command) -> (&'static str, &'static str) {
    match command {
        Command::New => ("新建文档", "Ctrl+N"),
        Command::Open => ("打开文件…", "Ctrl+O"),
        Command::OpenFolder => ("打开文件夹…", "Ctrl+Shift+O"),
        Command::Rename => ("重命名", "F2"),
        Command::Save => ("保存", "Ctrl+S"),
        Command::SaveAs => ("另存为…", "Ctrl+Shift+S"),
        Command::ExportHtml => ("导出 HTML…", ""),
        Command::Settings => ("设置…", "Ctrl+,"),
        Command::OpenStudio => ("主题工作台…", ""),
        Command::OpenThemeLab => ("主题实验室（浏览器）…", ""),
        Command::ToggleInspector => ("主题检查器", ""),
        Command::RefreshFiles => ("刷新文件树", "F5"),
        Command::SortName => ("按名称排序", ""),
        Command::SortModified => ("按修改时间排序", ""),
        Command::SortSize => ("按大小排序", ""),
        Command::Undo => ("撤销", "Ctrl+Z"),
        Command::Redo => ("重做", "Ctrl+Shift+Z"),
        Command::SelectAll => ("全选", "Ctrl+A"),
        Command::Copy => ("复制", "Ctrl+C"),
        Command::Cut => ("剪切", "Ctrl+X"),
        Command::Paste => ("粘贴", "Ctrl+V"),
        Command::Find => ("查找", "Ctrl+F"),
        Command::Replace => ("查找并替换", "Ctrl+H"),
        Command::ToggleSidebar => ("显示 / 隐藏侧边栏", ""),
        Command::ToggleMode => ("切换预览 / 源码", "Ctrl+M"),
        Command::ToggleMeasure => ("宽 / 窄编辑区", "Ctrl+Shift+M"),
        Command::Bold => ("加粗", "Ctrl+B"),
        Command::Italic => ("斜体", "Ctrl+I"),
        Command::Link => ("插入链接", "Ctrl+K"),
        Command::Heading(None) => ("正文", "Ctrl+Alt+0"),
        Command::Heading(Some(1)) => ("一级标题", "Ctrl+Alt+1"),
        Command::Heading(Some(2)) => ("二级标题", "Ctrl+Alt+2"),
        Command::Heading(Some(3)) => ("三级标题", "Ctrl+Alt+3"),
        Command::Heading(Some(4)) => ("四级标题", "Ctrl+Alt+4"),
        Command::Heading(Some(5)) => ("五级标题", "Ctrl+Alt+5"),
        Command::Heading(Some(_)) => ("六级标题", "Ctrl+Alt+6"),
        Command::PromoteHeading => ("升级标题", "Ctrl+Alt+↑"),
        Command::DemoteHeading => ("降级标题", "Ctrl+Alt+↓"),
        Command::Unwrap => ("移除块格式", "Ctrl+Alt+U"),
        Command::ZoomIn => ("放大字号", "Ctrl++"),
        Command::ZoomOut => ("缩小字号", "Ctrl+-"),
        Command::ZoomReset => ("重置字号", "Ctrl+0"),
        Command::Shortcuts => ("键盘快捷键", ""),
        Command::About => ("关于 Rusk", ""),
        Command::Quit => ("退出", ""),
    }
}
