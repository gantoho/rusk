//! System-native colour and font pickers.
//!
//! The settings page still lives in the app window, but choosing a colour or a
//! font opens the operating system's own dialog. Non-Windows platforms return
//! `None`, leaving the hex and numeric controls as the portable fallback.

use theme::Color;

/// Whether the platform has native colour/font dialogs.
pub fn supported() -> bool {
    cfg!(windows)
}

#[cfg(windows)]
pub fn pick_color(initial: Color) -> Option<Color> {
    // Run the common dialog on its own thread. Calling it inside iced's update
    // would nest a Win32 modal loop inside winit's event loop and leave the
    // window unable to receive input afterwards. The dialog is unowned so the
    // blocked UI thread can never be asked to answer a cross-thread message.
    std::thread::spawn(move || pick_color_blocking(initial))
        .join()
        .ok()
        .flatten()
}

#[cfg(windows)]
fn pick_color_blocking(initial: Color) -> Option<Color> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CC_ENABLEHOOK, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW,
    };

    let mut custom = [0u32; 16];
    let mut dialog = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: std::ptr::null_mut(),
        rgbResult: to_colorref(initial),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN | CC_ENABLEHOOK,
        lpfnHook: Some(focus_hook),
        ..Default::default()
    };

    let picked = unsafe { ChooseColorW(&mut dialog) };
    if picked == 0 {
        None
    } else {
        Some(from_colorref(dialog.rgbResult))
    }
}

#[cfg(not(windows))]
pub fn pick_color(_initial: Color) -> Option<Color> {
    None
}

/// Hook shared by both common dialogs: the dialogs run on a worker thread with
/// no owner, so raise them explicitly when they are initialised.
#[cfg(windows)]
unsafe extern "system" fn focus_hook(
    window: windows_sys::Win32::Foundation::HWND,
    message: u32,
    _wparam: windows_sys::Win32::Foundation::WPARAM,
    _lparam: windows_sys::Win32::Foundation::LPARAM,
) -> usize {
    if message == windows_sys::Win32::UI::WindowsAndMessaging::WM_INITDIALOG {
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(window) };
    }
    0
}

#[cfg(windows)]
pub fn pick_font(family: Option<&str>, size: f32) -> Option<(String, f32)> {
    let family = family.map(str::to_owned);
    std::thread::spawn(move || pick_font_blocking(family.as_deref(), size))
        .join()
        .ok()
        .flatten()
}

#[cfg(windows)]
fn pick_font_blocking(family: Option<&str>, size: f32) -> Option<(String, f32)> {
    use windows_sys::Win32::Graphics::Gdi::{DEFAULT_CHARSET, FW_NORMAL, LOGFONTW};
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CF_ENABLEHOOK, CF_INITTOLOGFONTSTRUCT, CF_NOVERTFONTS, CF_SCREENFONTS, CHOOSEFONTW,
        ChooseFontW,
    };

    let mut log_font = LOGFONTW {
        lfHeight: -(size.round() as i32).max(1),
        lfWeight: FW_NORMAL as i32,
        lfCharSet: DEFAULT_CHARSET,
        ..Default::default()
    };
    if let Some(family) = family {
        fill_face_name(&mut log_font.lfFaceName, family);
    }

    let mut dialog = CHOOSEFONTW {
        lStructSize: std::mem::size_of::<CHOOSEFONTW>() as u32,
        hwndOwner: std::ptr::null_mut(),
        lpLogFont: &mut log_font,
        Flags: CF_SCREENFONTS | CF_INITTOLOGFONTSTRUCT | CF_NOVERTFONTS | CF_ENABLEHOOK,
        lpfnHook: Some(focus_hook),
        ..Default::default()
    };

    let picked = unsafe { ChooseFontW(&mut dialog) };
    if picked == 0 {
        return None;
    }

    let family = read_face_name(&log_font.lfFaceName);
    if family.is_empty() {
        return None;
    }

    let point_size = dialog.iPointSize as f32 / 10.0;
    let pixels = if point_size > 0.0 {
        point_size * 96.0 / 72.0
    } else {
        log_font.lfHeight.unsigned_abs() as f32
    };
    let size = if pixels >= 4.0 { pixels } else { size };
    Some((family, (size * 2.0).round() / 2.0))
}

#[cfg(not(windows))]
pub fn pick_font(_family: Option<&str>, _size: f32) -> Option<(String, f32)> {
    None
}

#[cfg(windows)]
fn to_colorref(color: Color) -> u32 {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    channel(color.r) | (channel(color.g) << 8) | (channel(color.b) << 16)
}

#[cfg(windows)]
fn from_colorref(value: u32) -> Color {
    let channel = |shift: u32| ((value >> shift) & 0xff) as f32 / 255.0;
    Color::rgb(channel(0), channel(8), channel(16))
}

#[cfg(windows)]
fn fill_face_name(buffer: &mut [u16; 32], family: &str) {
    let encoded: Vec<u16> = family.encode_utf16().take(31).collect();
    buffer[..encoded.len()].copy_from_slice(&encoded);
    for slot in &mut buffer[encoded.len()..] {
        *slot = 0;
    }
}

#[cfg(windows)]
fn read_face_name(buffer: &[u16; 32]) -> String {
    let len = buffer
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };

    struct Search {
        pid: u32,
        found: HWND,
    }

    unsafe extern "system" fn find_dialog(window: HWND, lparam: LPARAM) -> i32 {
        let search = unsafe { &mut *(lparam as *mut Search) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        if pid != search.pid {
            return 1;
        }
        let mut buffer = [0u16; 64];
        let len = unsafe { GetClassNameW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
        if len > 0 {
            let class = String::from_utf16_lossy(&buffer[..len as usize]);
            if class == "#32770" {
                search.found = window;
                return 0;
            }
        }
        1
    }

    /// Opens the real colour dialog, closes it, and checks that the picker no
    /// longer freezes the caller. Ignored by default (needs a desktop).
    #[test]
    #[ignore = "需要交互式桌面；手动运行以验证原生颜色对话框"]
    fn color_dialog_closes_without_hanging() {
        let closer = std::thread::spawn(|| {
            let pid = std::process::id();
            for _ in 0..50 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                let mut search = Search {
                    pid,
                    found: std::ptr::null_mut(),
                };
                unsafe {
                    EnumWindows(Some(find_dialog), &mut search as *mut Search as LPARAM);
                }
                if !search.found.is_null() {
                    unsafe { PostMessageW(search.found, WM_CLOSE, 0, 0) };
                    return true;
                }
            }
            false
        });

        let picked = super::pick_color(Color::rgb(0.2, 0.4, 0.6));
        assert!(picked.is_none());
        assert!(closer.join().unwrap_or(false), "颜色对话框没有出现");
    }
}
