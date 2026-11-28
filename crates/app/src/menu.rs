//! Native application menu.
//!
//! iced has no menu-bar API, so on Windows the bar is built with `muda` and
//! attached to the window's native handle. Menu clicks arrive on muda's global
//! channel; a small relay thread forwards them into an iced subscription.
//!
//! Other platforms compile to a no-op, keeping their in-app toolbar.

use iced::Subscription;

/// A command chosen from the native menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    OpenFile,
    OpenFolder,
    Save,
    SaveAs,
    Undo,
    Redo,
    ToggleMode,
    Exit,
}

impl Action {
    #[cfg(windows)]
    fn from_id(id: &str) -> Option<Self> {
        Some(match id {
            "open-file" => Self::OpenFile,
            "open-folder" => Self::OpenFolder,
            "save" => Self::Save,
            "save-as" => Self::SaveAs,
            "undo" => Self::Undo,
            "redo" => Self::Redo,
            "toggle-mode" => Self::ToggleMode,
            "exit" => Self::Exit,
            _ => return None,
        })
    }
}

/// Keeps the native menu bar alive for as long as the application runs.
///
/// Dropping the menu would detach (and destroy) it, so the application stores
/// the handle.
pub struct MenuHandle {
    #[cfg(windows)]
    _menu: muda::Menu,
}

impl MenuHandle {
    /// Attach the menu bar to the window with the given native handle.
    pub fn install(hwnd: isize) -> Option<Self> {
        #[cfg(windows)]
        {
            let menu = build()?;
            // SAFETY: `hwnd` is the live window iced created for this app.
            unsafe { menu.init_for_hwnd(hwnd).ok()? };
            Some(Self { _menu: menu })
        }
        #[cfg(not(windows))]
        {
            let _ = hwnd;
            None
        }
    }
}

/// The stream of menu actions.
pub fn events() -> Subscription<Action> {
    #[cfg(windows)]
    {
        Subscription::run(relay)
    }
    #[cfg(not(windows))]
    {
        Subscription::none()
    }
}

#[cfg(windows)]
fn relay() -> impl iced::futures::Stream<Item = Action> + Send + 'static {
    use iced::futures::channel::mpsc;

    let (sender, receiver) = mpsc::unbounded();
    std::thread::spawn(move || {
        let events = muda::MenuEvent::receiver();
        while let Ok(event) = events.recv() {
            let Some(action) = Action::from_id(event.id().as_ref()) else {
                continue;
            };
            if sender.unbounded_send(action).is_err() {
                break;
            }
        }
    });
    receiver
}

#[cfg(windows)]
fn build() -> Option<muda::Menu> {
    use muda::{Menu, MenuItem, PredefinedMenuItem, Submenu};

    let open_file = MenuItem::with_id("open-file", "&Open File...", true, None);
    let open_folder = MenuItem::with_id("open-folder", "Open F&older...", true, None);
    let save = MenuItem::with_id("save", "&Save", true, None);
    let save_as = MenuItem::with_id("save-as", "Save &As...", true, None);
    let exit = MenuItem::with_id("exit", "E&xit", true, None);
    let before_save = PredefinedMenuItem::separator();
    let before_exit = PredefinedMenuItem::separator();
    let file = Submenu::with_items(
        "&File",
        true,
        &[
            &open_file,
            &open_folder,
            &before_save,
            &save,
            &save_as,
            &before_exit,
            &exit,
        ],
    )
    .ok()?;

    let undo = MenuItem::with_id("undo", "&Undo", true, None);
    let redo = MenuItem::with_id("redo", "&Redo", true, None);
    let edit = Submenu::with_items("&Edit", true, &[&undo, &redo]).ok()?;

    let toggle = MenuItem::with_id("toggle-mode", "Toggle &Preview", true, None);
    let view = Submenu::with_items("&View", true, &[&toggle]).ok()?;

    Menu::with_items(&[&file, &edit, &view]).ok()
}
