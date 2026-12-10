#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Rusk's native shell: raw Win32 windowing plus Direct2D drawing.

mod app;
mod cli;
mod clipboard_image;
mod gfx;
mod git;
mod images;
mod inspector;
mod paint;
mod platform;
mod session;
mod studio;
mod theme_fields;
mod theme_lab;
mod theme_ui;

/// The editor core lives in a GUI-free crate; the shell reaches it under the
/// same `text` name it used before the split.
use view as text;

use std::ffi::c_void;
use std::path::PathBuf;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient, UpdateWindow,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::Ime::{
    CFS_POINT, COMPOSITIONFORM, CPS_CANCEL, CPS_COMPLETE, GCS_COMPSTR, GCS_CURSORPOS,
    GCS_RESULTSTR, HIMC, IACE_CHILDREN, IACE_DEFAULT, IME_COMPOSITION_STRING,
    ISC_SHOWUICOMPOSITIONWINDOW, ImmAssociateContextEx, ImmGetCompositionStringW, ImmGetContext,
    ImmNotifyIME, ImmReleaseContext, ImmSetCompositionWindow, NI_COMPOSITIONSTR,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_C,
    VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use app::{App, Command, TITLE_H};

const MENU_FILE_NEW: usize = 1001;
const MENU_FILE_OPEN: usize = 1002;
const MENU_FILE_OPEN_FOLDER: usize = 1006;
const MENU_FILE_RENAME: usize = 1007;
const MENU_FILE_SAVE: usize = 1003;
const MENU_FILE_SAVE_AS: usize = 1004;
const MENU_FILE_EXIT: usize = 1005;
const MENU_FILE_SETTINGS: usize = 1008;
const MENU_EDIT_UNDO: usize = 1011;
const MENU_EDIT_REDO: usize = 1012;
const MENU_EDIT_CUT: usize = 1013;
const MENU_EDIT_COPY: usize = 1014;
const MENU_EDIT_PASTE: usize = 1015;
const MENU_EDIT_SELECT_ALL: usize = 1016;
const MENU_EDIT_FIND: usize = 1017;
const MENU_EDIT_REPLACE: usize = 1018;
const MENU_EDIT_BOLD: usize = 1019;
const MENU_EDIT_ITALIC: usize = 1020;
const MENU_EDIT_LINK: usize = 1041;
const MENU_VIEW_SIDEBAR: usize = 1021;
const MENU_VIEW_MODE: usize = 1022;
const MENU_VIEW_MEASURE: usize = 1023;
const MENU_VIEW_ZOOM_IN: usize = 1024;
const MENU_VIEW_ZOOM_OUT: usize = 1025;
const MENU_VIEW_ZOOM_RESET: usize = 1026;
const MENU_VIEW_SORT_NAME: usize = 1051;
const MENU_VIEW_SORT_MODIFIED: usize = 1052;
const MENU_VIEW_SORT_SIZE: usize = 1053;
const MENU_VIEW_REFRESH: usize = 1054;
const MENU_THEME_STUDIO: usize = 1042;
const MENU_THEME_LAB: usize = 1043;
const MENU_HELP_SHORTCUTS: usize = 1032;
const MENU_HELP_ABOUT: usize = 1031;

/// `WM_MOUSELEAVE` (0x02A3) is not re-exported by every windows crate build.
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pressed {
    Minimize,
    Maximize,
    Close,
}

struct Window {
    hwnd: HWND,
    app: App,
    gfx: Option<gfx::Gfx>,
    pressed: Option<Pressed>,
    pointer: (f32, f32),
    /// First half of a UTF-16 surrogate pair waiting for its partner.
    high_surrogate: Option<u16>,
    /// Whether the IME is allowed to compose for this window's fields. It is
    /// allowed only while one of them holds the keyboard.
    ime_live: bool,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn low(value: isize) -> i32 {
    i32::from(value as u16 as i16)
}

fn high(value: isize) -> i32 {
    i32::from((value >> 16) as u16 as i16)
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.first().map(String::as_str) == Some("theme") {
        std::process::exit(cli::run(&argv[1..]));
    }

    unsafe {
        // WIC needs an initialized apartment for the image previews.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let mut file: Option<PathBuf> = None;
    let mut theme_name: Option<String> = None;
    let mut theme_dev: Option<String> = None;
    let mut theme_studio = false;
    let mut theme_lab = false;
    let mut args = argv.into_iter();
    while let Some(arg) = args.next() {
        if let Some(value) = arg.strip_prefix("--theme=") {
            theme_name = Some(value.to_owned());
        } else if arg == "--theme" {
            theme_name = args.next();
        } else if let Some(value) = arg.strip_prefix("--theme-dev=") {
            theme_dev = Some(value.to_owned());
        } else if arg == "--theme-dev" {
            theme_dev = args.next();
        } else if arg == "--theme-studio" {
            theme_studio = true;
        } else if arg == "--theme-lab" {
            theme_lab = true;
        } else if !arg.starts_with('-') && file.is_none() {
            file = Some(PathBuf::from(arg));
        }
    }

    let mut remembered = session::Session::default();
    if let Some(path) = session::Session::path() {
        remembered = session::Session::load(&path);
        remembered.prune();
    }
    // A remembered theme wins over the command line default, but `--theme-dev`
    // names the theme it is inspecting and so wins over both.
    let theme_request = theme_dev
        .clone()
        .or_else(|| remembered.theme.clone())
        .or(theme_name);
    let theme = theme::load(theme_request.as_deref(), None)
        .map(|loaded| loaded.theme)
        .unwrap_or_else(|_| theme::LoadedTheme::builtin().theme);

    if theme_studio {
        // The workbench gets a window of its own, the way the iced shell
        // spawns `--theme-studio` as a separate process.
        if let Err(error) = unsafe { run_studio(theme, theme_request) } {
            platform::message(
                HWND::default(),
                "Rusk Theme Studio",
                &format!("Rusk Theme Studio could not start: {error}"),
            );
        }
        return;
    }

    // The command line wins over the session: a bare directory opens the
    // folder in the sidebar rather than being read as a document, and any
    // explicit argument suppresses the remembered file.
    let (file, dir) = match file {
        Some(path) if path.is_dir() => (None, Some(path)),
        Some(path) => (Some(path), None),
        None => (remembered.file.take(), None),
    };
    let folder = dir.or_else(|| remembered.folder.take());
    let doc = file
        .and_then(|path| core::Document::open(path).ok())
        .unwrap_or_default();

    if let Err(error) = unsafe {
        run(
            doc,
            theme,
            folder,
            theme_request,
            theme_dev.is_some(),
            theme_lab,
            remembered.sidebar_width,
        )
    } {
        platform::message(
            HWND::default(),
            "Rusk",
            &format!("Rusk could not start: {error}"),
        );
    }
}

unsafe fn run(
    doc: core::Document,
    theme: theme::Theme,
    folder: Option<PathBuf>,
    theme_request: Option<String>,
    theme_dev: bool,
    theme_lab: bool,
    sidebar_width: Option<f32>,
) -> windows::core::Result<()> {
    let module = unsafe { GetModuleHandleW(None)? };
    let instance = HINSTANCE(module.0);
    let class_name = w!("RuskNativeWindow");

    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: window_icon(instance),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: class_name,
    };
    let _ = unsafe { RegisterClassW(&class) };

    let mut app = App::new(doc, theme);
    app.set_theme_request(theme_request);
    if let Some(width) = sidebar_width {
        app.set_sidebar_width(width);
    }
    if let Some(folder) = folder {
        app.open_folder(folder);
    }
    if theme_dev {
        app.open_studio_at_startup();
        app.inspector.toggle();
    }
    if theme_lab {
        app.open_theme_lab();
    }
    let state = Box::into_raw(Box::new(Window {
        hwnd: HWND::default(),
        app,
        gfx: None,
        pressed: None,
        pointer: (0.0, 0.0),
        high_surrogate: None,
        ime_live: true,
    }));

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name,
            w!("Rusk"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            1240,
            860,
            None,
            None,
            Some(instance),
            Some(state as *const c_void),
        )?
    };
    unsafe {
        (*state).hwnd = hwnd;
    }

    // The taskbar and Alt-Tab read the big icon, the title bar the small one.
    let icon = window_icon(instance);
    unsafe {
        let _ = SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(icon.0 as isize)),
        );
        let _ = SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(icon.0 as isize)),
        );
    }

    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = dpi as f32 / 96.0;
    let width = (1240.0 * scale) as i32;
    let height = (860.0 * scale) as i32;
    let mut frame = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    let _ = unsafe {
        AdjustWindowRectExForDpi(&mut frame, WS_OVERLAPPEDWINDOW, false, WS_EX_APPWINDOW, dpi)
    };
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let x = ((screen_w - width) / 2).max(0);
    let y = ((screen_h - height) / 2).max(0);
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };

    unsafe {
        DragAcceptFiles(hwnd, true);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
    }
    sync_title(unsafe { &*state });

    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

/// The window icon: the group resource `rusk.rc` compiled into the
/// executable first, then the source-tree `.ico` while developing.
fn window_icon(instance: HINSTANCE) -> HICON {
    // `rusk.rc` gives the icon group the resource id 1. MAKEINTRESOURCE(1) is
    // the integer 1 carried in a pointer-sized value, not an address.
    #[allow(clippy::manual_dangling_ptr)]
    let name = PCWSTR(1 as *const u16);
    if let Ok(icon) = unsafe { LoadIconW(Some(instance), name) } {
        return icon;
    }
    let path = wide(&format!(
        "{}/../app/assets/rusk.ico",
        env!("CARGO_MANIFEST_DIR")
    ));
    unsafe {
        LoadImageW(
            None,
            PCWSTR(path.as_ptr()),
            IMAGE_ICON,
            0,
            0,
            LR_LOADFROMFILE,
        )
    }
    .map(|handle| HICON(handle.0))
    .unwrap_or_default()
}

/// The Theme Studio in a window of its own: its own state, window procedure
/// and paint loop, so the workbench never blocks the editor window.
struct StudioWindow {
    hwnd: HWND,
    gfx: Option<gfx::Gfx>,
    studio: studio::Studio,
    theme: theme::Theme,
    pal: theme_ui::Palette,
}

/// Run the Theme Studio as a standalone top-level window, the way the iced
/// shell spawns `--theme-studio` as a separate process.
unsafe fn run_studio(
    theme: theme::Theme,
    theme_request: Option<String>,
) -> windows::core::Result<()> {
    let module = unsafe { GetModuleHandleW(None)? };
    let instance = HINSTANCE(module.0);
    let class_name = w!("RuskStudioWindow");

    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(studio_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: window_icon(instance),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: class_name,
    };
    let _ = unsafe { RegisterClassW(&class) };

    let pal = theme_ui::resolve(&theme);
    // A theme *file* pins the draft to that file; the project root, found
    // from the working directory, answers "save to project".
    let path = theme_request
        .as_deref()
        .filter(|request| PathBuf::from(request).is_file())
        .map(PathBuf::from);
    let root = std::env::current_dir()
        .ok()
        .and_then(|dir| theme::project_root(&dir));
    let studio = studio::Studio::new(&theme, path, root);

    let state = Box::into_raw(Box::new(StudioWindow {
        hwnd: HWND::default(),
        gfx: None,
        studio,
        theme,
        pal,
    }));

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name,
            w!("Rusk Theme Studio"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            1320,
            900,
            None,
            None,
            Some(instance),
            Some(state as *const c_void),
        )?
    };
    unsafe {
        (*state).hwnd = hwnd;
    }

    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = dpi as f32 / 96.0;
    let width = (1320.0 * scale) as i32;
    let height = (900.0 * scale) as i32;
    let mut frame = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    let _ = unsafe {
        AdjustWindowRectExForDpi(&mut frame, WS_OVERLAPPEDWINDOW, false, WS_EX_APPWINDOW, dpi)
    };
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let x = ((screen_w - width) / 2).max(0);
    let y = ((screen_h - height) / 2).max(0);
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
    }

    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

/// A window position in client coordinates, converted to DIPs.
fn studio_dip(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let dpi = unsafe { GetDpiForWindow(hwnd) } as f32;
    let scale = 96.0 / dpi;
    (low(lparam.0) as f32 * scale, high(lparam.0) as f32 * scale)
}

/// Keep the native title bar in step with the draft's dirty state.
fn sync_studio_title(state: &StudioWindow) {
    let title = if state.studio.dirty(&state.theme) {
        "Rusk Theme Studio •"
    } else {
        "Rusk Theme Studio"
    };
    unsafe {
        let _ = SetWindowTextW(state.hwnd, PCWSTR(wide(title).as_ptr()));
    }
}

/// A studio action that left the workbench open: the palette may have to
/// follow a saved theme, and the title always follows the draft.
fn studio_refresh(state: &mut StudioWindow) {
    state.pal = theme_ui::resolve(&state.theme);
    sync_studio_title(state);
}

fn paint_studio(state: &mut StudioWindow) {
    let mut paintstruct = PAINTSTRUCT::default();
    unsafe {
        let _ = BeginPaint(state.hwnd, &mut paintstruct);
    }
    let mut client = RECT::default();
    unsafe {
        let _ = GetClientRect(state.hwnd, &mut client);
    }
    let dpi = unsafe { GetDpiForWindow(state.hwnd) } as f32;
    let scale = 96.0 / dpi;
    let w = client.right as f32 * scale;
    let h = client.bottom as f32 * scale;

    if state.gfx.is_none() {
        let theme = state.theme.clone();
        state.gfx = gfx::Gfx::new(state.hwnd, &theme).ok();
    }
    if let Some(g) = state.gfx.as_mut() {
        g.resize(
            state.hwnd,
            client.right.max(1) as u32,
            client.bottom.max(1) as u32,
            dpi,
        );
        g.sync_theme(&state.theme);
        if g.begin(state.hwnd) {
            // The studio veils whatever sits behind it; on its own window the
            // veil falls on the plain shell colour.
            g.clear(state.pal.window_bg);
            state.studio.draw(g, w, h, &state.theme, &state.pal);
            g.end();
        }
    }
    unsafe {
        let _ = EndPaint(state.hwnd, &paintstruct);
    }
}

unsafe extern "system" fn studio_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut StudioWindow;
    if msg == WM_NCCREATE && !pointer.is_null() {
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
        }
        return LRESULT(1);
    }
    let state = unsafe { &mut *pointer };

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint_studio(state);
            LRESULT(0)
        }
        WM_SIZE => unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        },
        WM_DPICHANGED => {
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                let rect = unsafe { *suggested };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = studio_dip(hwnd, lparam);
            if state.studio.update_hover(x, y) {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = studio_dip(hwnd, lparam);
            unsafe {
                SetCapture(hwnd);
            }
            let action = state.studio.mouse_down(x, y, &mut state.theme, hwnd);
            match action {
                studio::Action::None => {}
                studio::Action::Close => {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    return LRESULT(0);
                }
                studio::Action::Changed | studio::Action::Saved(_) => studio_refresh(state),
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => unsafe {
            let _ = ReleaseCapture();
            LRESULT(0)
        },
        WM_RBUTTONUP => {
            let (x, y) = studio_dip(hwnd, lparam);
            if state.studio.right_click(x, y, &mut state.theme) {
                studio_refresh(state);
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let mut point = POINT {
                x: low(lparam.0),
                y: high(lparam.0),
            };
            let _ = unsafe { ScreenToClient(hwnd, &mut point) };
            let dpi = unsafe { GetDpiForWindow(hwnd) } as f32;
            let scale = 96.0 / dpi;
            let x = point.x as f32 * scale;
            let y = point.y as f32 * scale;
            let delta = ((wparam.0 >> 16) & 0xffff) as i16;
            let notches = f32::from(delta) / 120.0;
            state.studio.wheel(x, y, notches);
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 as u16) as u32 == HTCLIENT {
                let (x, y) = studio_dip(hwnd, lparam);
                let id = if state.studio.over_field(x, y) {
                    IDC_IBEAM
                } else {
                    IDC_ARROW
                };
                if let Ok(cursor) = unsafe { LoadCursorW(None, id) } {
                    unsafe {
                        SetCursor(Some(cursor));
                    }
                    return LRESULT(1);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
            // Alt with no chord belongs to the window menu, not the studio.
            if (lparam.0 & (1 << 29)) != 0 && !ctrl {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            let vk = wparam.0 as u16;
            let action = state.studio.key(vk, ctrl, &mut state.theme);
            match action {
                studio::Action::None => {}
                studio::Action::Close => {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    return LRESULT(0);
                }
                studio::Action::Changed | studio::Action::Saved(_) => studio_refresh(state),
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_CHAR => {
            // The editor shell merges surrogate pairs before this point; the
            // studio only edits names and search terms, so a lone half is
            // dropped rather than tracked.
            if let Some(c) = char::from_u32(wparam.0 as u32) {
                state.studio.on_char(c);
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            if !pointer.is_null() {
                unsafe {
                    drop(Box::from_raw(pointer));
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn sync_title(state: &Window) {
    let title = wide(&state.app.title());
    unsafe {
        let _ = SetWindowTextW(state.hwnd, PCWSTR(title.as_ptr()));
    }
}

fn dip(state: &Window, lparam: LPARAM) -> (f32, f32) {
    let dpi = unsafe { GetDpiForWindow(state.hwnd) } as f32;
    let scale = 96.0 / dpi;
    (low(lparam.0) as f32 * scale, high(lparam.0) as f32 * scale)
}

/// Ask the input method to show its candidate window where the keyboard is.
///
/// That is the caret in the document, or the end of whichever field holds the
/// keyboard; with no target the IME is left where it is.
fn ime_position(state: &mut Window) {
    let Window { hwnd, app, gfx, .. } = state;
    let Some(g) = gfx.as_mut() else {
        return;
    };
    let Some((x, y)) = app.ime_point(g) else {
        return;
    };
    let dpi = unsafe { GetDpiForWindow(*hwnd) } as f32;
    let scale = dpi / 96.0;
    let himc = unsafe { ImmGetContext(*hwnd) };
    if himc.is_invalid() {
        return;
    }

    let form = COMPOSITIONFORM {
        dwStyle: CFS_POINT,
        ptCurrentPos: POINT {
            x: (x * scale) as i32,
            y: (y * scale) as i32,
        },
        rcArea: RECT::default(),
    };

    // Only the anchor is ours to set. The font stays the IME's own: forcing
    // the editor's mono face onto it renders CJK candidates in a Latin font.
    unsafe {
        let _ = ImmSetCompositionWindow(himc, &form);
        let _ = ImmReleaseContext(*hwnd, himc);
    }
}

/// Read a composition or result string out of the IME context.
unsafe fn composition_string(himc: HIMC, flag: IME_COMPOSITION_STRING) -> Option<String> {
    let bytes = unsafe { ImmGetCompositionStringW(himc, flag, None, 0) };
    if bytes <= 0 {
        return None;
    }
    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
    let written = unsafe {
        ImmGetCompositionStringW(
            himc,
            flag,
            Some(buffer.as_mut_ptr() as *mut c_void),
            bytes as u32,
        )
    };
    if written <= 0 {
        return None;
    }
    buffer.truncate(written as usize / 2);
    Some(String::from_utf16_lossy(&buffer))
}

/// Drop the IME's in-flight composition.
///
/// Clearing only the inline preview is not enough: the pinyin typed while no
/// field held the keyboard stays inside the IME context and would be committed
/// together with the next text once focus returns. Cancelling discards it.
fn cancel_composition(hwnd: HWND) {
    let himc = unsafe { ImmGetContext(hwnd) };
    if !himc.is_invalid() {
        unsafe {
            let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
            let _ = ImmReleaseContext(hwnd, himc);
        }
    }
}

/// Commit the IME's in-flight composition where it stands.
///
/// A click moves the caret. Cancelling the composition there would make the
/// text the user just saw vanish, and keeping it alive would commit it later
/// at the new caret; completing turns it into real text first, the way any
/// ordinary text control reacts to a click.
fn complete_composition(hwnd: HWND) {
    let himc = unsafe { ImmGetContext(hwnd) };
    if !himc.is_invalid() {
        unsafe {
            let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_COMPLETE, 0);
            let _ = ImmReleaseContext(hwnd, himc);
        }
    }
}

/// Keep the IME live only while a field holds the keyboard.
///
/// The UI flags a window passes in WM_IME_SETCONTEXT are snapshotted when the
/// IME context attaches, so an editor blurred at attach time would keep its
/// candidate window hidden forever. Detaching the context while there is no
/// target also stops compositions (and their candidate lists) from running
/// over a document the user is not typing into.
fn sync_ime(state: &mut Window) {
    let want = state.app.input_focus().is_some();
    if want == state.ime_live {
        return;
    }
    let flags = if want { IACE_DEFAULT } else { IACE_CHILDREN };
    unsafe {
        let _ = ImmAssociateContextEx(state.hwnd, HIMC::default(), flags);
    }
    state.ime_live = want;
    if !want {
        state.app.clear_composition();
    }
}

/// Turn a WM_CHAR/WM_SYSCHAR code unit into document input.
fn type_unit(state: &mut Window, unit: u16) {
    let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
    if (0xD800..0xDC00).contains(&unit) {
        state.high_surrogate = Some(unit);
        return;
    }
    let ch = if (0xDC00..0xE000).contains(&unit) {
        match state.high_surrogate.take() {
            Some(high) => {
                let code = 0x10000 + (((high as u32 - 0xD800) << 10) | (unit as u32 - 0xDC00));
                char::from_u32(code)
            }
            None => None,
        }
    } else {
        state.high_surrogate = None;
        char::from_u32(u32::from(unit))
    };
    let Some(ch) = ch else {
        return;
    };
    let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
    if ctrl && matches!(ch, '\u{8}' | '\u{7f}') && state.app.editor_focused() {
        state.app.delete_word_backward();
    } else if !state.app.composition_active() {
        // Tab indents only while the document holds the keyboard: inside a
        // field it is a control key, so `on_char` gets to switch fields
        // instead. Consuming VK_TAB in the key handler would still leave this
        // WM_CHAR behind.
        if ch == '\t' && state.app.editor_focused() {
            state.app.indent_lines(shift);
        } else {
            state.app.on_char(ch);
        }
    }
    sync_title(state);
    unsafe {
        let _ = InvalidateRect(Some(state.hwnd), None, false);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_GETMINMAXINFO {
        let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
        let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
        info.ptMinTrackSize.x = (760.0 * scale) as i32;
        info.ptMinTrackSize.y = (480.0 * scale) as i32;
        return LRESULT(0);
    }

    if msg == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        if !create.is_null() {
            let fresh = unsafe { (*create).lpCreateParams } as *mut Window;
            if !fresh.is_null() {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, fresh as isize);
                    (*fresh).hwnd = hwnd;
                }
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Window;
    if pointer.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *pointer };

    match msg {
        WM_PAINT => {
            paint(state);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                let rect = unsafe { *suggested };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_NCCALCSIZE => {
            if wparam.0 != 0 && unsafe { IsZoomed(hwnd) }.as_bool() {
                let params = lparam.0 as *mut NCCALCSIZE_PARAMS;
                let frame_x = unsafe { GetSystemMetrics(SM_CXSIZEFRAME) }
                    + unsafe { GetSystemMetrics(SM_CXPADDEDBORDER) };
                let frame_y = unsafe { GetSystemMetrics(SM_CYSIZEFRAME) }
                    + unsafe { GetSystemMetrics(SM_CXPADDEDBORDER) };
                let rect = unsafe { &mut (*params).rgrc[0] };
                rect.left += frame_x;
                rect.top += frame_y;
                rect.right -= frame_x;
                rect.bottom -= frame_y;
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let mut point = POINT {
                x: low(lparam.0),
                y: high(lparam.0),
            };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut point);
            }
            let dpi = unsafe { GetDpiForWindow(hwnd) } as f32;
            let scale = 96.0 / dpi;
            let x = point.x as f32 * scale;
            let y = point.y as f32 * scale;
            let l = state.app.layout();
            if !unsafe { IsZoomed(hwnd) }.as_bool() {
                let border = app::RESIZE_BORDER;
                let left = x < border;
                let right = x >= l.w - border;
                let top = y < border;
                let bottom = y >= l.h - border;
                let hit = match (left, right, top, bottom) {
                    (true, _, true, _) => Some(HTTOPLEFT),
                    (_, true, true, _) => Some(HTTOPRIGHT),
                    (true, _, _, true) => Some(HTBOTTOMLEFT),
                    (_, true, _, true) => Some(HTBOTTOMRIGHT),
                    (true, _, _, _) => Some(HTLEFT),
                    (_, true, _, _) => Some(HTRIGHT),
                    (_, _, true, _) => Some(HTTOP),
                    (_, _, _, true) => Some(HTBOTTOM),
                    _ => None,
                };
                if let Some(code) = hit {
                    return LRESULT(code as isize);
                }
            }
            if y < TITLE_H {
                let on_button = l.close.contains(x, y)
                    || l.maximize.contains(x, y)
                    || l.minimize.contains(x, y)
                    // The menu cells share the caption row: without this the
                    // drag to move the window swallows every menu click.
                    || l.menus.iter().any(|(_, rect)| rect.contains(x, y));
                return LRESULT(if on_button {
                    HTCLIENT as isize
                } else {
                    HTCAPTION as isize
                });
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_NCMOUSEMOVE => {
            if state.app.hover != app::Hover::None {
                state.app.hover = app::Hover::None;
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            // Ask for one WM_MOUSELEAVE so the hover state clears when the
            // pointer exits the window instead of sticking to the last row.
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut track);
            }
            let (x, y) = dip(state, lparam);
            state.pointer = (x, y);
            let Window { app, gfx, .. } = state;
            let mut repaint = false;
            if let Some(g) = gfx.as_mut() {
                repaint = app.mouse_move(g, x, y);
            }
            if repaint {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.app.pointer_left();
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = dip(state, lparam);
            let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
            let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
            let focus_before = state.app.input_focus();
            // The press is about to move the caret: whatever the IME is
            // composing becomes real text at that very spot, rather than text
            // that vanishes and gets replayed at the next keystroke. With no
            // composition in flight the notification is a no-op.
            complete_composition(hwnd);
            state.app.clear_composition();
            let l = state.app.layout();
            if state.app.settings_open() {
                let Window { app, gfx, .. } = state;
                if let Some(g) = gfx.as_mut() {
                    app.mouse_down(g, x, y, shift, ctrl, hwnd);
                }
                if state.app.input_focus() != focus_before {
                    cancel_composition(hwnd);
                    state.app.clear_composition();
                }
                sync_ime(state);
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            state.pressed = if l.close.contains(x, y) {
                Some(Pressed::Close)
            } else if l.maximize.contains(x, y) {
                Some(Pressed::Maximize)
            } else if l.minimize.contains(x, y) {
                Some(Pressed::Minimize)
            } else {
                None
            };
            if state.pressed.is_none() {
                unsafe {
                    SetCapture(hwnd);
                }
                let Window { app, gfx, .. } = state;
                if let Some(g) = gfx.as_mut() {
                    app.mouse_down(g, x, y, shift, ctrl, hwnd);
                }
                sync_title(state);
            }
            if let Some(command) = state.app.take_pending_command() {
                dispatch(state, command);
            }
            if state.app.input_focus() != focus_before {
                cancel_composition(hwnd);
                state.app.clear_composition();
            }
            sync_ime(state);
            close_if_requested(state, hwnd);
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = dip(state, lparam);
            if state.app.studio_right_click(x, y) {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            // The tree's menu is the app's own card so it follows the theme.
            // It takes the keyboard from the editor, so any half-typed IME
            // composition is cancelled rather than committed later.
            cancel_composition(hwnd);
            state.app.clear_composition();
            state.app.right_click(x, y);
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = dip(state, lparam);
            unsafe {
                let _ = ReleaseCapture();
            }
            if let Some(pressed) = state.pressed.take() {
                let l = state.app.layout();
                match pressed {
                    // The caption's close is the window's close: it must ask
                    // the document first, or a dirty buffer would be thrown
                    // away without the unsaved-changes card ever appearing.
                    Pressed::Close if l.close.contains(x, y) => unsafe {
                        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    },
                    Pressed::Maximize if l.maximize.contains(x, y) => {
                        let command = if unsafe { IsZoomed(hwnd) }.as_bool() {
                            SW_RESTORE
                        } else {
                            SW_MAXIMIZE
                        };
                        unsafe {
                            let _ = ShowWindow(hwnd, command);
                        }
                    }
                    Pressed::Minimize if l.minimize.contains(x, y) => unsafe {
                        let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    },
                    _ => {}
                }
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }

            if state.app.settings_open() {
                state.app.mouse_up();
                return LRESULT(0);
            }
            state.app.mouse_up();
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = i32::from(((wparam.0 >> 16) as u16) as i16);
            let mut point = POINT {
                x: low(lparam.0),
                y: high(lparam.0),
            };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut point);
            }
            let dpi = unsafe { GetDpiForWindow(hwnd) } as f32;
            let scale = 96.0 / dpi;
            let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
            state
                .app
                .wheel(delta, point.x as f32 * scale, point.y as f32 * scale, ctrl);
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            let drop = HDROP(wparam.0 as *mut c_void);
            let mut buffer = [0u16; 1024];
            let length = unsafe { DragQueryFileW(drop, 0, Some(&mut buffer)) };
            unsafe {
                DragFinish(drop);
            }
            if length > 0 {
                let path = PathBuf::from(String::from_utf16_lossy(&buffer[..length as usize]));
                state.app.drop_path(path, hwnd);
                sync_title(state);
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 as u16) as u32 == HTCLIENT {
                let l = state.app.layout();
                let (x, y) = state.pointer;
                let id = if state.app.settings_open() {
                    IDC_ARROW
                } else if state.app.sidebar_edge_at(x, y) {
                    IDC_SIZEWE
                } else if state.app.over_link(x, y) {
                    IDC_HAND
                } else if l.content.contains(x, y) {
                    IDC_IBEAM
                } else {
                    IDC_ARROW
                };
                if let Ok(cursor) = unsafe { LoadCursorW(None, id) } {
                    unsafe {
                        SetCursor(Some(cursor));
                    }
                    return LRESULT(1);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // While the IME composes, the input method owns the keyboard.
            if state.app.composition_active() {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            let alt = unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0;
            let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
            let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
            let vk = wparam.0 as u16;
            if alt && !ctrl && vk != VK_C.0 {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            let focus_before = state.app.input_focus();
            let command = state.app.key(vk, ctrl, shift, alt, hwnd);
            if let Some(command) = command {
                dispatch(state, command);
            } else {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            if state.app.input_focus() != focus_before {
                cancel_composition(hwnd);
                state.app.clear_composition();
            }
            sync_ime(state);
            close_if_requested(state, hwnd);
            LRESULT(0)
        }
        WM_CHAR => {
            if !state.app.confirm_open() {
                type_unit(state, wparam.0 as u16);
            }
            LRESULT(0)
        }
        WM_SYSCHAR => {
            // AltGr arrives as Ctrl+Alt; treat it as text instead of a menu key.
            let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
            if ctrl {
                type_unit(state, wparam.0 as u16);
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_IME_SETCONTEXT => {
            // The composition string is drawn inline, so the system's copy is
            // hidden. The candidate list and guide line belong to the IME:
            // hiding them would leave Chinese input with no way to choose a
            // character, and the flags are only read when the context attaches,
            // so a stale blur must never mask them.
            let masked = lparam.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize);
            unsafe { DefWindowProcW(hwnd, msg, wparam, LPARAM(masked)) }
        }
        WM_IME_STARTCOMPOSITION => {
            // With no field holding the keyboard the composition has nowhere
            // to land; skip positioning the candidate window for it. The
            // refocusing press cancels whatever it accumulated.
            if state.app.input_focus().is_none() {
                return LRESULT(0);
            }
            ime_position(state);
            LRESULT(0)
        }
        WM_IME_COMPOSITION => {
            if state.app.input_focus().is_none() {
                // The IME keeps composing behind a blurred caret; ignoring its
                // strings keeps that text out of the document, and the press
                // that restores focus cancels the composition itself.
                state.app.clear_composition();
                return LRESULT(0);
            }
            let flags = lparam.0 as u32;
            let himc = unsafe { ImmGetContext(hwnd) };
            if !himc.is_invalid() {
                if flags & GCS_RESULTSTR.0 != 0
                    && let Some(text) = unsafe { composition_string(himc, GCS_RESULTSTR) }
                {
                    state.app.commit_composition(&text);
                    sync_title(state);
                }
                if flags & GCS_COMPSTR.0 != 0 {
                    let text = unsafe { composition_string(himc, GCS_COMPSTR) };
                    let cursor = unsafe { ImmGetCompositionStringW(himc, GCS_CURSORPOS, None, 0) };
                    state.app.set_composition(text, cursor.max(0) as u32);
                } else if flags & GCS_RESULTSTR.0 != 0 {
                    state.app.clear_composition();
                }
                unsafe {
                    let _ = ImmReleaseContext(hwnd, himc);
                }
            }
            ime_position(state);
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_IME_ENDCOMPOSITION => {
            state.app.clear_composition();
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_IME_CHAR => {
            // Committed text already arrived through GCS_RESULTSTR.
            LRESULT(0)
        }
        WM_SETFOCUS => {
            state.app.set_focus(true);
            // Nothing typed while the window was away may surface now.
            cancel_composition(hwnd);
            state.app.clear_composition();
            // A document opens unfocused; the IME stays out until a field is
            // actually clicked.
            sync_ime(state);
            unsafe {
                // 530 ms per half-cycle gives the iced widget's 1.06 s caret
                // blink (`subsec_millis() % 1060 < 530`), not a flat second.
                SetTimer(Some(hwnd), 1, 530, None);
                SetTimer(
                    Some(hwnd),
                    2,
                    theme_lab::POLL_INTERVAL.as_millis() as u32,
                    None,
                );
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            state.app.set_focus(false);
            state.app.clear_composition();
            cancel_composition(hwnd);
            unsafe {
                let _ = KillTimer(Some(hwnd), 1);
                let _ = KillTimer(Some(hwnd), 2);
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == 1 {
                let blonk = state.app.blink();
                let themed = state.app.poll_theme();
                if blonk || themed {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            } else if wparam.0 == 2 && state.app.poll_lab() {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if !state.app.request_close() {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            if let Some(path) = session::Session::path() {
                state.app.session().save(&path);
            }
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            if let Some(command) = command_for(id) {
                dispatch(state, command);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(pointer));
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn dispatch(state: &mut Window, command: Command) {
    let quit = state.app.command(command, state.hwnd);
    sync_title(state);
    unsafe {
        let _ = InvalidateRect(Some(state.hwnd), None, false);
    }
    if quit {
        unsafe {
            let _ = PostMessageW(Some(state.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// The unsaved-changes card resolved to closing. Close directly: posting
/// `WM_CLOSE` would re-check the still-dirty document and raise the card again
/// after the user already chose to discard.
fn close_if_requested(state: &mut Window, hwnd: HWND) {
    if state.app.close_requested {
        state.app.close_requested = false;
        if let Some(path) = session::Session::path() {
            state.app.session().save(&path);
        }
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
fn paint(state: &mut Window) {
    let mut paintstruct = PAINTSTRUCT::default();
    unsafe {
        let _ = BeginPaint(state.hwnd, &mut paintstruct);
    }
    let mut client = RECT::default();
    unsafe {
        let _ = GetClientRect(state.hwnd, &mut client);
    }
    let dpi = unsafe { GetDpiForWindow(state.hwnd) } as f32;
    let scale = 96.0 / dpi;
    state.app.on_size(
        client.right as f32 * scale,
        client.bottom as f32 * scale,
        dpi,
    );

    if state.gfx.is_none() {
        let theme = state.app.theme.clone();
        state.gfx = gfx::Gfx::new(state.hwnd, &theme).ok();
    }
    if let Some(g) = state.gfx.as_mut() {
        g.resize(
            state.hwnd,
            client.right.max(1) as u32,
            client.bottom.max(1) as u32,
            dpi,
        );
        // A theme edit can swap the font families between frames; adopt them
        // before any cached face or cell metric is read this frame.
        g.sync_theme(&state.app.theme);
        if g.begin(state.hwnd) {
            state.app.zoomed = unsafe { IsZoomed(state.hwnd) }.as_bool();
            state.app.draw(g);
            g.end();
        }
    }
    unsafe {
        let _ = EndPaint(state.hwnd, &paintstruct);
    }
}

#[allow(dead_code)]
unsafe fn show_menu(hwnd: HWND, index: usize) -> Option<Command> {
    let menu = match unsafe { CreatePopupMenu() } {
        Ok(menu) => menu,
        Err(_) => return None,
    };
    let item = |id: usize, label: PCWSTR| unsafe {
        let _ = AppendMenuW(menu, MF_STRING, id, label);
    };
    let separator = || unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    };

    match index {
        0 => {
            item(MENU_FILE_NEW, w!("New\tCtrl+N"));
            item(MENU_FILE_OPEN, w!("Open…\tCtrl+O"));
            item(MENU_FILE_OPEN_FOLDER, w!("Open Folder…\tCtrl+Shift+O"));
            item(MENU_FILE_RENAME, w!("Rename…\tF2"));
            separator();
            item(MENU_FILE_SAVE, w!("Save\tCtrl+S"));
            item(MENU_FILE_SAVE_AS, w!("Save As…\tCtrl+Shift+S"));
            separator();
            item(MENU_FILE_SETTINGS, w!("Settings…\tCtrl+,"));
            separator();
            item(MENU_FILE_EXIT, w!("Exit"));
        }
        1 => {
            item(MENU_EDIT_UNDO, w!("Undo\tCtrl+Z"));
            item(MENU_EDIT_REDO, w!("Redo\tCtrl+Y"));
            separator();
            item(MENU_EDIT_CUT, w!("Cut\tCtrl+X"));
            item(MENU_EDIT_COPY, w!("Copy\tCtrl+C"));
            item(MENU_EDIT_PASTE, w!("Paste\tCtrl+V"));
            separator();
            item(MENU_EDIT_SELECT_ALL, w!("Select All\tCtrl+A"));
            separator();
            item(MENU_EDIT_FIND, w!("Find\tCtrl+F"));
            item(MENU_EDIT_REPLACE, w!("Replace\tCtrl+H"));
        }
        2 => {
            item(MENU_EDIT_BOLD, w!("Bold\tCtrl+B"));
            item(MENU_EDIT_ITALIC, w!("Italic\tCtrl+I"));
            item(MENU_EDIT_LINK, w!("Link\tCtrl+K"));
        }
        3 => {
            item(MENU_VIEW_SIDEBAR, w!("Toggle Sidebar"));
            item(MENU_VIEW_MODE, w!("Toggle Source / Projection\tCtrl+M"));
            separator();
            item(MENU_VIEW_MEASURE, w!("Toggle Reading Width\tCtrl+Shift+M"));
            item(MENU_VIEW_ZOOM_IN, w!("Zoom In\tCtrl++"));
            item(MENU_VIEW_ZOOM_OUT, w!("Zoom Out\tCtrl+-"));
            item(MENU_VIEW_ZOOM_RESET, w!("Reset Zoom\tCtrl+0"));
            separator();
            item(MENU_VIEW_SORT_NAME, w!("Sort Files by Name"));
            item(MENU_VIEW_SORT_MODIFIED, w!("Sort Files by Modified"));
            item(MENU_VIEW_SORT_SIZE, w!("Sort Files by Size"));
            item(MENU_VIEW_REFRESH, w!("Refresh Files\tF5"));
        }
        4 => {
            item(MENU_THEME_STUDIO, w!("Theme Studio…"));
            item(MENU_THEME_LAB, w!("Theme Lab (Browser)…"));
        }
        _ => {
            item(MENU_HELP_SHORTCUTS, w!("Keyboard Shortcuts"));
            item(MENU_HELP_ABOUT, w!("About Rusk"));
        }
    }

    let mut point = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut point);
    }
    let result = unsafe {
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        )
    };
    unsafe {
        let _ = DestroyMenu(menu);
    }
    command_for(result.0 as usize)
}

fn command_for(id: usize) -> Option<Command> {
    match id {
        MENU_FILE_NEW => Some(Command::New),
        MENU_FILE_OPEN => Some(Command::Open),
        MENU_FILE_OPEN_FOLDER => Some(Command::OpenFolder),
        MENU_FILE_RENAME => Some(Command::Rename),
        MENU_FILE_SAVE => Some(Command::Save),
        MENU_FILE_SAVE_AS => Some(Command::SaveAs),
        MENU_FILE_EXIT => Some(Command::Quit),
        MENU_FILE_SETTINGS => Some(Command::Settings),
        MENU_THEME_STUDIO => Some(Command::OpenStudio),
        MENU_THEME_LAB => Some(Command::OpenThemeLab),
        MENU_VIEW_SORT_NAME => Some(Command::SortName),
        MENU_VIEW_SORT_MODIFIED => Some(Command::SortModified),
        MENU_VIEW_SORT_SIZE => Some(Command::SortSize),
        MENU_VIEW_REFRESH => Some(Command::RefreshFiles),
        MENU_EDIT_UNDO => Some(Command::Undo),
        MENU_EDIT_REDO => Some(Command::Redo),
        MENU_EDIT_CUT => Some(Command::Cut),
        MENU_EDIT_COPY => Some(Command::Copy),
        MENU_EDIT_PASTE => Some(Command::Paste),
        MENU_EDIT_SELECT_ALL => Some(Command::SelectAll),
        MENU_EDIT_FIND => Some(Command::Find),
        MENU_EDIT_REPLACE => Some(Command::Replace),
        MENU_EDIT_BOLD => Some(Command::Bold),
        MENU_EDIT_ITALIC => Some(Command::Italic),
        MENU_EDIT_LINK => Some(Command::Link),
        MENU_VIEW_SIDEBAR => Some(Command::ToggleSidebar),
        MENU_VIEW_MODE => Some(Command::ToggleMode),
        MENU_VIEW_MEASURE => Some(Command::ToggleMeasure),
        MENU_VIEW_ZOOM_IN => Some(Command::ZoomIn),
        MENU_VIEW_ZOOM_OUT => Some(Command::ZoomOut),
        MENU_VIEW_ZOOM_RESET => Some(Command::ZoomReset),
        MENU_HELP_SHORTCUTS => Some(Command::Shortcuts),
        MENU_HELP_ABOUT => Some(Command::About),
        _ => None,
    }
}
