//! Local image resolution and WIC decoding for Markdown previews.
//!
//! Only plain local paths are supported: remote and `data:` URLs are skipped,
//! exactly like the iced editor did. Decoded sizes are cached so typing never
//! re-opens the same file; bitmaps are cached by the renderer.

use std::collections::HashMap;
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

use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapFrameDecode,
    IWICFormatConverter, IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{IUnknown, PCWSTR};

/// The intrinsic pixel size of an image file, cached by path.
pub fn size(path: &Path) -> Option<(u32, u32)> {
    type Cache = OnceLock<Mutex<HashMap<PathBuf, Option<(u32, u32)>>>>;
    static CACHE: Cache = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(sizes) = cache.lock()
        && let Some(size) = sizes.get(path)
    {
        return *size;
    }
    let measured = decode_size(path);
    if let Ok(mut sizes) = cache.lock() {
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

/// Open an image as a premultiplied BGRA source the renderer can blit.
pub fn converter(path: &Path) -> Option<IWICFormatConverter> {
    let frame = frame(path)?;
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
                GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        decoder.GetFrame(0).ok()
    }
}
