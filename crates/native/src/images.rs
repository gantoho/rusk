//! Image sizing and WIC decoding for Markdown previews.
//!
//! Local files decode in place. `http(s)` images arrive as
//! [`view::render::REMOTE_PREFIX`] pseudo paths: a background WinInet job
//! downloads them into a per-user cache and posts a message so the window
//! repaints with the bitmap. Until then the preview stays unresolved and the
//! view keeps its text fallback. Decoded sizes are cached so typing never
//! re-opens the same file.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// WIC-backed image sizing handed to the GUI-free view core.
pub struct Sizing;

impl view::render::ImageSizing for Sizing {
    fn size(&self, path: &Path) -> Option<(u32, u32)> {
        size(path)
    }
}

/// The shared sizing adapter; decoding still lives in this shell.
pub const SIZING: Sizing = Sizing;

/// Posted to the window when a remote image finishes downloading.
pub const REMOTE_IMAGE_READY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;

/// How long a stalled connection may take before the download is abandoned.
const TIMEOUT_MS: u32 = 5_000;

/// A guard rail against a runaway response filling memory.
const MAX_BYTES: usize = 32 * 1024 * 1024;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapFrameDecode,
    IWICFormatConverter, IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::Networking::WinInet::{
    INTERNET_FLAG_NO_CACHE_WRITE, INTERNET_FLAG_RELOAD, INTERNET_OPEN_TYPE_PRECONFIG,
    INTERNET_OPTION_CONNECT_TIMEOUT, INTERNET_OPTION_RECEIVE_TIMEOUT, INTERNET_OPTION_SEND_TIMEOUT,
    InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetReadFile, InternetSetOptionW,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{IUnknown, PCWSTR};

/// The intrinsic pixel size of an image file, cached by path. A remote image
/// that is still downloading reports no size and is retried after the shell's
/// repaint message.
pub fn size(path: &Path) -> Option<(u32, u32)> {
    type Cache = OnceLock<Mutex<HashMap<PathBuf, Option<(u32, u32)>>>>;
    static CACHE: Cache = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(sizes) = cache.lock()
        && let Some(size) = sizes.get(path)
    {
        return *size;
    }
    let remote = remote_url(path);
    let (measured, settled) = match &remote {
        Some(url) => {
            let file = remote_file(url);
            if file.is_file() {
                (decode_size(&file), true)
            } else {
                request_download(url, &file);
                (None, false)
            }
        }
        None => (decode_size(path), true),
    };
    if settled && let Ok(mut sizes) = cache.lock() {
        sizes.insert(path.to_path_buf(), measured);
    }
    measured
}

fn decode_size(path: &Path) -> Option<(u32, u32)> {
    let frame = frame(path)?;
    let mut width = 0u32;
    let mut height = 0u32;
    unsafe {
        frame.GetSize(&mut width, &mut height).ok()?;
    }
    Some((width, height))
}

/// Open an image as a premultiplied BGRA source the renderer can blit. A
/// remote image maps to its downloaded cache file.
pub fn converter(path: &Path) -> Option<IWICFormatConverter> {
    let file = match remote_url(path) {
        Some(url) => {
            let file = remote_file(&url);
            if !file.is_file() {
                return None;
            }
            file
        }
        None => path.to_path_buf(),
    };
    let frame = frame(&file)?;
    let factory = factory()?;
    unsafe {
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        Some(converter)
    }
}

fn factory() -> Option<IWICImagingFactory> {
    unsafe {
        CoCreateInstance(
            &CLSID_WICImagingFactory,
            None::<&IUnknown>,
            CLSCTX_INPROC_SERVER,
        )
        .ok()
    }
}

fn frame(path: &Path) -> Option<IWICBitmapFrameDecode> {
    let factory = factory()?;
    let name: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(name.as_ptr()),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        decoder.GetFrame(0).ok()
    }
}

/// Attach the window that remote downloads should repaint.
pub fn attach_window(hwnd: HWND) {
    if let Ok(mut window) = window().lock() {
        *window = Some(hwnd.0 as usize);
    }
}

fn window() -> &'static Mutex<Option<usize>> {
    static WINDOW: OnceLock<Mutex<Option<usize>>> = OnceLock::new();
    WINDOW.get_or_init(|| Mutex::new(None))
}

fn notify() {
    let hwnd = window().lock().ok().and_then(|window| *window);
    if let Some(hwnd) = hwnd {
        let hwnd = HWND(hwnd as *mut std::ffi::c_void);
        unsafe {
            let _ = PostMessageW(Some(hwnd), REMOTE_IMAGE_READY, WPARAM(0), LPARAM(0));
        }
    }
}

#[derive(Default)]
struct RemoteJobs {
    active: HashSet<String>,
    failed: HashSet<String>,
}

fn jobs() -> &'static Mutex<RemoteJobs> {
    static JOBS: OnceLock<Mutex<RemoteJobs>> = OnceLock::new();
    JOBS.get_or_init(|| Mutex::new(RemoteJobs::default()))
}

fn remote_url(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    text.strip_prefix(view::render::REMOTE_PREFIX)
        .map(str::to_owned)
}

fn remote_file(url: &str) -> PathBuf {
    cache_dir().join(format!("{:016x}.img", url_hash(url)))
}

/// Where a URL's download lands. Exposed to tests so they can stand in for a
/// finished download without touching the network.
#[cfg(test)]
pub(crate) fn cached_file(url: &str) -> PathBuf {
    remote_file(url)
}

fn cache_dir() -> PathBuf {
    // Tests point the cache at a writable folder; the app always uses the
    // per-user location.
    #[cfg(test)]
    if let Some(dir) = std::env::var_os("RUSK_REMOTE_CACHE") {
        return PathBuf::from(dir);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Rusk").join("remote-images")
}

fn url_hash(url: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in url.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Fetch a remote image once per URL. Failures are remembered for the session
/// so a dead link does not re-download on every keystroke.
fn request_download(url: &str, file: &Path) {
    let Ok(mut state) = jobs().lock() else {
        return;
    };
    if state.active.contains(url) || state.failed.contains(url) {
        return;
    }
    state.active.insert(url.to_owned());
    drop(state);
    let url = url.to_owned();
    let file = file.to_path_buf();
    std::thread::spawn(move || {
        let ok = fetch(&url, &file).is_ok();
        if let Ok(mut state) = jobs().lock() {
            state.active.remove(&url);
            if !ok {
                state.failed.insert(url);
            }
        }
        if ok {
            notify();
        }
    });
}

/// A WinInet session or request handle, closed on drop.
struct Handle(*mut std::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = InternetCloseHandle(self.0);
            }
        }
    }
}

fn fetch(url: &str, dest: &Path) -> io::Result<()> {
    let agent = wide("Rusk");
    let target = wide(url);
    let session = Handle(unsafe {
        InternetOpenW(
            PCWSTR(agent.as_ptr()),
            INTERNET_OPEN_TYPE_PRECONFIG.0,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    });
    if session.0.is_null() {
        return Err(io::Error::other("cannot open a network session"));
    }
    unsafe { timeout(session.0, INTERNET_OPTION_CONNECT_TIMEOUT) };
    let request = Handle(unsafe {
        InternetOpenUrlW(
            session.0,
            PCWSTR(target.as_ptr()),
            None,
            INTERNET_FLAG_RELOAD | INTERNET_FLAG_NO_CACHE_WRITE,
            None,
        )
    });
    if request.0.is_null() {
        return Err(io::Error::other("cannot open the image URL"));
    }
    unsafe {
        timeout(request.0, INTERNET_OPTION_RECEIVE_TIMEOUT);
        timeout(request.0, INTERNET_OPTION_SEND_TIMEOUT);
    }
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let mut read = 0u32;
        unsafe {
            InternetReadFile(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
        }
        .map_err(|_| io::Error::other("cannot read the image body"))?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..read as usize]);
        if bytes.len() > MAX_BYTES {
            return Err(io::Error::other("the image is too large"));
        }
    }
    if bytes.is_empty() {
        return Err(io::Error::other("the image is empty"));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = dest.with_extension("part");
    fs::write(&temp, &bytes)?;
    fs::rename(&temp, dest)?;
    Ok(())
}

unsafe fn timeout(handle: *const std::ffi::c_void, option: u32) {
    unsafe {
        let _ = InternetSetOptionW(
            Some(handle),
            option,
            Some((&TIMEOUT_MS as *const u32).cast()),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
