//! Thin Win32 wrappers: file dialogs, the clipboard and message boxes.

use std::ffi::c_void;
use std::path::PathBuf;

use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW,
    SHGetPathFromIDListW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_YESNO, MessageBoxW, SW_SHOWNORMAL,
};
use windows::core::{PCWSTR, PWSTR, w};

/// `CF_UNICODETEXT`: the clipboard format for UTF-16 text.
const CF_UNICODETEXT: u32 = 13;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn buffer_to_path(buffer: &[u16]) -> Option<PathBuf> {
    let len = buffer.iter().position(|&unit| unit == 0)?;
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
}

pub fn open_dialog(hwnd: HWND) -> Option<PathBuf> {
    let filter: Vec<u16> = "Markdown (*.md;*.markdown)\0*.md;*.markdown\0所有文件 (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let mut buffer = vec![0u16; 2048];
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = PCWSTR(filter.as_ptr());
    ofn.lpstrFile = PWSTR(buffer.as_mut_ptr());
    ofn.nMaxFile = buffer.len() as u32;
    ofn.lpstrTitle = w!("打开 Markdown");
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        buffer_to_path(&buffer)
    } else {
        None
    }
}

fn save_dialog_with(
    hwnd: HWND,
    title: PCWSTR,
    filter_text: &str,
    extension: PCWSTR,
    suggested: &str,
) -> Option<PathBuf> {
    let filter: Vec<u16> = filter_text.encode_utf16().collect();
    let mut buffer = vec![0u16; 2048];
    let name: Vec<u16> = suggested
        .chars()
        .map(|c| if c == '/' || c == '\\' { '-' } else { c })
        .collect::<String>()
        .encode_utf16()
        .collect();
    let count = name.len().min(buffer.len() - 1);
    buffer[..count].copy_from_slice(&name[..count]);

    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = PCWSTR(filter.as_ptr());
    ofn.lpstrFile = PWSTR(buffer.as_mut_ptr());
    ofn.nMaxFile = buffer.len() as u32;
    ofn.lpstrTitle = title;
    ofn.lpstrDefExt = extension;
    ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if unsafe { GetSaveFileNameW(&mut ofn) }.as_bool() {
        buffer_to_path(&buffer)
    } else {
        None
    }
}

pub fn save_dialog(hwnd: HWND, suggested: &str) -> Option<PathBuf> {
    save_dialog_with(
        hwnd,
        w!("保存 Markdown"),
        "Markdown (*.md)\0*.md\0所有文件 (*.*)\0*.*\0\0",
        w!("md"),
        suggested,
    )
}

pub fn save_html_dialog(hwnd: HWND, suggested: &str) -> Option<PathBuf> {
    save_dialog_with(
        hwnd,
        w!("导出 HTML"),
        "HTML (*.html)\0*.html\0所有文件 (*.*)\0*.*\0\0",
        w!("html"),
        suggested,
    )
}

/// Pick a folder for the sidebar tree.
pub fn folder_dialog(hwnd: HWND) -> Option<PathBuf> {
    let mut display = vec![0u16; 260];
    let browse = BROWSEINFOW {
        hwndOwner: hwnd,
        pszDisplayName: PWSTR(display.as_mut_ptr()),
        lpszTitle: w!("打开文件夹"),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        ..Default::default()
    };
    let pidl = unsafe { SHBrowseForFolderW(&browse) };
    if pidl.is_null() {
        return None;
    }
    let mut path = [0u16; 260];
    let ok = unsafe { SHGetPathFromIDListW(pidl, &mut path) };
    unsafe { CoTaskMemFree(Some(pidl as *const c_void)) };
    if !ok.as_bool() {
        return None;
    }
    let len = path
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(path.len());
    Some(PathBuf::from(String::from_utf16_lossy(&path[..len])))
}

/// Read Unicode text from the clipboard.
pub fn clipboard_get() -> String {
    unsafe {
        if OpenClipboard(None).is_err() {
            return String::new();
        }
        let mut text = String::new();
        if let Ok(handle) = GetClipboardData(CF_UNICODETEXT) {
            let global = HGLOBAL(handle.0);
            let pointer = GlobalLock(global);
            if !pointer.is_null() {
                let mut units = Vec::new();
                let mut index = 0usize;
                loop {
                    let unit = *(pointer as *const u16).add(index);
                    if unit == 0 {
                        break;
                    }
                    units.push(unit);
                    index += 1;
                }
                text = String::from_utf16_lossy(&units);
                let _ = GlobalUnlock(global);
            }
        }
        let _ = CloseClipboard();
        text
    }
}

pub fn clipboard_set(text: &str) {
    let units = wide(text);
    unsafe {
        let Ok(handle) = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) else {
            return;
        };
        let pointer = GlobalLock(handle);
        if pointer.is_null() {
            return;
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), pointer as *mut u16, units.len());
        let _ = GlobalUnlock(handle);
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(handle.0)));
        let _ = CloseClipboard();
    }
}

pub fn message(hwnd: HWND, title: &str, text: &str) {
    let title = wide(title);
    let text = wide(text);
    unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// Hand a URL to whatever the shell registered for its scheme.
pub fn open_url(url: &str) -> Result<(), String> {
    let target = wide(url);
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute's documented success range: anything above 32.
    if result.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW returned {}", result.0 as isize))
    }
}

/// A Yes/No confirmation; returns true only for Yes.
pub fn confirm(hwnd: HWND, title: &str, text: &str) -> bool {
    let title = wide(title);
    let text = wide(text);
    let result = unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNO | MB_ICONWARNING,
        )
    };
    result == IDYES
}
