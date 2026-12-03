//! The command registry.
//!
//! Every action the UI can trigger lives here once: the toolbar uses it for
//! its icons and the command palette searches it. A command carries only its
//! presentation metadata; [`message`] translates it into the message that
//! actually performs the work.

use crate::app::Message;
use crate::editor;
use crate::find;

/// The section a command belongs to, shown in the palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    File,
    Edit,
    Format,
    View,
    Theme,
    Help,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::File => "文件",
            Group::Edit => "编辑",
            Group::Format => "格式",
            Group::View => "视图",
            Group::Theme => "主题",
            Group::Help => "帮助",
        }
    }
}

/// One action offered by the toolbar, the palette and the keyboard.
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
    pub group: Group,
}

impl Meta {
    const fn new(label: &'static str, shortcut: &'static str, group: Group) -> Self {
        Self {
            label,
            shortcut,
            group,
        }
    }
}

/// Every command, in palette order.
const ALL: [Command; 24] = [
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
    Command::ZoomIn,
    Command::ZoomOut,
    Command::ZoomReset,
    Command::OpenSettings,
    Command::OpenStudio,
    Command::OpenThemeLab,
    Command::Shortcuts,
    Command::About,
    Command::Quit,
];

/// The presentation metadata of a command.
pub fn meta(command: Command) -> Meta {
    match command {
        Command::NewDocument => Meta::new("新建文档", "Ctrl+N", Group::File),
        Command::OpenFile => Meta::new("打开文件…", "Ctrl+O", Group::File),
        Command::OpenFolder => Meta::new("打开文件夹…", "", Group::File),
        Command::Save => Meta::new("保存", "Ctrl+S", Group::File),
        Command::SaveAs => Meta::new("另存为…", "Ctrl+Shift+S", Group::File),
        Command::Rename => Meta::new("重命名", "F2", Group::File),
        Command::Undo => Meta::new("撤销", "Ctrl+Z", Group::Edit),
        Command::Redo => Meta::new("重做", "Ctrl+Shift+Z", Group::Edit),
        Command::Find => Meta::new("查找", "Ctrl+F", Group::Edit),
        Command::Replace => Meta::new("查找并替换", "Ctrl+H", Group::Edit),
        Command::Bold => Meta::new("加粗", "Ctrl+B", Group::Format),
        Command::Italic => Meta::new("斜体", "Ctrl+I", Group::Format),
        Command::Link => Meta::new("插入链接", "Ctrl+K", Group::Format),
        Command::ToggleMode => Meta::new("切换预览 / 源码", "Ctrl+M", Group::View),
        Command::ToggleSidebar => Meta::new("显示 / 隐藏侧边栏", "", Group::View),
        Command::ZoomIn => Meta::new("放大字号", "", Group::View),
        Command::ZoomOut => Meta::new("缩小字号", "", Group::View),
        Command::ZoomReset => Meta::new("重置字号", "", Group::View),
        Command::OpenSettings => Meta::new("设置…", "", Group::Theme),
        Command::OpenStudio => Meta::new("主题工作台…", "", Group::Theme),
        Command::OpenThemeLab => Meta::new("主题实验室（浏览器）…", "", Group::Theme),
        Command::Shortcuts => Meta::new("键盘快捷键", "", Group::Help),
        Command::About => Meta::new("关于 Rusk", "", Group::Help),
        Command::Quit => Meta::new("退出", "", Group::File),
    }
}

/// The commands matching `query`, in registry order. An empty query keeps
/// everything; otherwise the label, group name and shortcut are searched
/// case-insensitively.
pub fn filtered(query: &str) -> Vec<Command> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return ALL.to_vec();
    }
    ALL.iter()
        .copied()
        .filter(|command| {
            let meta = meta(*command);
            meta.label.to_lowercase().contains(&needle)
                || meta.group.label().to_lowercase().contains(&needle)
                || meta.shortcut.to_lowercase().contains(&needle)
        })
        .collect()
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
    fn every_command_has_a_label() {
        for command in ALL {
            assert!(!meta(command).label.is_empty());
        }
    }

    #[test]
    fn an_empty_query_keeps_the_registry_order() {
        assert_eq!(filtered(""), ALL.to_vec());
        assert_eq!(filtered("   "), ALL.to_vec());
    }

    #[test]
    fn queries_match_labels_groups_and_shortcuts() {
        assert!(filtered("保存").contains(&Command::Save));
        // The group name finds everything in that section.
        assert!(filtered("主题").contains(&Command::OpenStudio));
        // Shortcuts are searchable too.
        assert!(filtered("ctrl+s").contains(&Command::Save));
        // Matching is case-insensitive.
        assert_eq!(filtered("CTRL+S"), filtered("ctrl+s"));
        assert!(filtered("没有这个命令").is_empty());
    }
}
