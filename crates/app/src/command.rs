//! The command registry.
//!
//! Every action the UI can trigger lives here once: the menu bar uses it for
//! labels and shortcuts. A command carries only its presentation metadata;
//! [`message`] translates it into the message that actually performs the work.

use crate::app::Message;
use crate::editor;
use crate::find;

/// One action offered by the menu bar and the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    NewDocument,
    OpenFile,
    OpenFolder,
    Save,
    SaveAs,
    Rename,
    Undo,
    Redo,
    Find,
    Replace,
    Bold,
    Italic,
    Link,
    ToggleMode,
    ToggleSidebar,
    ToggleMeasure,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    OpenSettings,
    OpenStudio,
    OpenThemeLab,
    Shortcuts,
    About,
    Quit,
}

/// How a command is presented.
#[derive(Debug, Clone, Copy)]
pub struct Meta {
    pub label: &'static str,
    pub shortcut: &'static str,
}

impl Meta {
    const fn new(label: &'static str, shortcut: &'static str) -> Self {
        Self { label, shortcut }
    }
}

/// The presentation metadata of a command.
pub fn meta(command: Command) -> Meta {
    match command {
        Command::NewDocument => Meta::new("新建文档", "Ctrl+N"),
        Command::OpenFile => Meta::new("打开文件…", "Ctrl+O"),
        Command::OpenFolder => Meta::new("打开文件夹…", ""),
        Command::Save => Meta::new("保存", "Ctrl+S"),
        Command::SaveAs => Meta::new("另存为…", "Ctrl+Shift+S"),
        Command::Rename => Meta::new("重命名", "F2"),
        Command::Undo => Meta::new("撤销", "Ctrl+Z"),
        Command::Redo => Meta::new("重做", "Ctrl+Shift+Z"),
        Command::Find => Meta::new("查找", "Ctrl+F"),
        Command::Replace => Meta::new("查找并替换", "Ctrl+H"),
        Command::Bold => Meta::new("加粗", "Ctrl+B"),
        Command::Italic => Meta::new("斜体", "Ctrl+I"),
        Command::Link => Meta::new("插入链接", "Ctrl+K"),
        Command::ToggleMode => Meta::new("切换预览 / 源码", "Ctrl+M"),
        Command::ToggleSidebar => Meta::new("显示 / 隐藏侧边栏", ""),
        Command::ToggleMeasure => Meta::new("宽 / 窄编辑区", ""),
        Command::ZoomIn => Meta::new("放大字号", ""),
        Command::ZoomOut => Meta::new("缩小字号", ""),
        Command::ZoomReset => Meta::new("重置字号", ""),
        Command::OpenSettings => Meta::new("设置…", ""),
        Command::OpenStudio => Meta::new("主题工作台…", ""),
        Command::OpenThemeLab => Meta::new("主题实验室（浏览器）…", ""),
        Command::Shortcuts => Meta::new("键盘快捷键", ""),
        Command::About => Meta::new("关于 Rusk", ""),
        Command::Quit => Meta::new("退出", ""),
    }
}

/// The message that performs `command`.
pub fn message(command: Command) -> Message {
    match command {
        Command::NewDocument => Message::NewDocument,
        Command::OpenFile => Message::Editor(editor::Message::Open),
        Command::OpenFolder => Message::OpenFolderDialog,
        Command::Save => Message::Editor(editor::Message::Save),
        Command::SaveAs => Message::Editor(editor::Message::SaveAs),
        Command::Rename => Message::RenameDocument,
        Command::Undo => Message::Editor(editor::Message::Undo),
        Command::Redo => Message::Editor(editor::Message::Redo),
        Command::Find => Message::Find(find::Message::Open { replace: false }),
        Command::Replace => Message::Find(find::Message::Open { replace: true }),
        Command::Bold => Message::Editor(editor::Message::WrapInline(editor::Inline::Bold)),
        Command::Italic => Message::Editor(editor::Message::WrapInline(editor::Inline::Italic)),
        Command::Link => Message::Editor(editor::Message::WrapInline(editor::Inline::Link)),
        Command::ToggleMode => Message::Editor(editor::Message::ToggleMode),
        Command::ToggleSidebar => Message::ToggleSidebar,
        Command::ToggleMeasure => Message::ToggleMeasure,
        Command::ZoomIn => Message::Editor(editor::Message::AdjustFontSize(1.0)),
        Command::ZoomOut => Message::Editor(editor::Message::AdjustFontSize(-1.0)),
        Command::ZoomReset => Message::ResetFontSize,
        Command::OpenSettings => Message::OpenSettings,
        Command::OpenStudio => Message::OpenStudio,
        Command::OpenThemeLab => Message::OpenThemeLab,
        Command::Shortcuts => Message::ShowShortcuts,
        Command::About => Message::About,
        Command::Quit => Message::Quit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_functional_command_has_a_label() {
        // The menu rows are the only remaining consumers, so the labels that
        // matter are the ones those rows render.
        for command in [
            Command::NewDocument,
            Command::OpenFile,
            Command::OpenFolder,
            Command::Save,
            Command::SaveAs,
            Command::Rename,
            Command::Undo,
            Command::Redo,
            Command::Find,
            Command::Replace,
            Command::Bold,
            Command::Italic,
            Command::Link,
            Command::ToggleMode,
            Command::ToggleSidebar,
            Command::ToggleMeasure,
            Command::ZoomIn,
            Command::ZoomOut,
            Command::ZoomReset,
            Command::OpenSettings,
            Command::OpenStudio,
            Command::OpenThemeLab,
            Command::Shortcuts,
            Command::About,
            Command::Quit,
        ] {
            assert!(!meta(command).label.is_empty());
        }
    }
}
