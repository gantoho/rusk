//! Read an image from the system clipboard.
//!
//! Pasting an image means copying the pixels to a file next to the document
//! and inserting a Markdown link; the clipboard itself only offers raw pixels.
//! Only Windows is wired up. Elsewhere [`has_image`] reports `false` and the
//! paste falls back to plain text.

/// Whether the clipboard currently holds an image.
#[cfg(windows)]
#[must_use]
pub fn has_image() -> bool {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, IsClipboardFormatAvailable, OpenClipboard,
    };

    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        let png = png_format();
        let available = (png != 0 && IsClipboardFormatAvailable(png) != 0)
            || IsClipboardFormatAvailable(CF_DIB) != 0;
        CloseClipboard();
        available
    }
}

/// The image on the clipboard, decoded into RGBA pixels.
#[cfg(windows)]
#[must_use]
pub fn read() -> Option<image::RgbaImage> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, OpenClipboard};

    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let image = read_png().or_else(|| {
            let bytes = clipboard_bytes(CF_DIB)?;
            dib_to_rgba(&bytes)
        });
        CloseClipboard();
        image
    }
}

/// Without a platform reader, paste falls back to text.
#[cfg(not(windows))]
#[must_use]
pub fn has_image() -> bool {
    false
}

#[cfg(not(windows))]
#[must_use]
pub fn read() -> Option<image::RgbaImage> {
    None
}

#[cfg(windows)]
const CF_DIB: u32 = 8;

/// The registered `PNG` format, which browsers and screenshot tools provide.
#[cfg(windows)]
fn png_format() -> u32 {
    use windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW;

    let name: Vec<u16> = "PNG\0".encode_utf16().collect();
    unsafe { RegisterClipboardFormatW(name.as_ptr()) }
}

/// Copy the bytes behind one clipboard format.
#[cfg(windows)]
fn clipboard_bytes(format: u32) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::DataExchange::{GetClipboardData, IsClipboardFormatAvailable};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    unsafe {
        if IsClipboardFormatAvailable(format) == 0 {
            return None;
        }
        let handle = GetClipboardData(format);
        if handle.is_null() {
            return None;
        }
        let pointer = GlobalLock(handle);
        if pointer.is_null() {
            return None;
        }
        let size = GlobalSize(handle);
        let bytes = if size == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(pointer.cast::<u8>(), size).to_vec()
        };
        GlobalUnlock(handle);
        Some(bytes)
    }
}

/// Decode a PNG payload on the clipboard.
#[cfg(windows)]
fn read_png() -> Option<image::RgbaImage> {
    let format = png_format();
    if format == 0 {
        return None;
    }
    let bytes = clipboard_bytes(format)?;
    image::load_from_memory(&bytes)
        .ok()
        .map(|image| image.to_rgba8())
}

/// Decode a `CF_DIB` payload: a `BITMAPINFOHEADER` followed by the pixels.
///
/// Screenshots and browser image copies use either 24-bit BGR or 32-bit BGRA,
/// bottom-up unless the height is negative. `CF_DIBV5` (a larger header with
/// explicit masks) is expressed as the same header, so the extra bytes in
/// front of the pixels are skipped by `biSize`.
#[cfg(windows)]
fn dib_to_rgba(bytes: &[u8]) -> Option<image::RgbaImage> {
    let field = |offset: usize, len: usize| -> Option<&[u8]> { bytes.get(offset..offset + len) };
    let header = u32::from_le_bytes(field(0, 4)?.try_into().ok()?);
    let width = i32::from_le_bytes(field(4, 4)?.try_into().ok()?);
    let height = i32::from_le_bytes(field(8, 4)?.try_into().ok()?);
    let bit_count = u16::from_le_bytes(field(14, 2)?.try_into().ok()?);
    let compression = u32::from_le_bytes(field(16, 4)?.try_into().ok()?);

    // BI_RGB (0) and BI_BITFIELDS (3) are what image copies produce.
    if header < 40
        || width <= 0
        || height == 0
        || !matches!(bit_count, 24 | 32)
        || !matches!(compression, 0 | 3)
    {
        return None;
    }

    let top_down = height < 0;
    let width = width as usize;
    let height = height.unsigned_abs() as usize;
    let bytes_per_pixel = bit_count as usize / 8;
    let stride = (width * bytes_per_pixel).div_ceil(4) * 4;
    let start = header as usize;
    if bytes.len() < start + stride * height {
        return None;
    }

    let mut pixels = Vec::with_capacity(width * height * 4);
    for row in 0..height {
        let source = if top_down { row } else { height - 1 - row };
        let row_bytes =
            &bytes[start + source * stride..start + source * stride + width * bytes_per_pixel];
        for pixel in row_bytes.chunks_exact(bytes_per_pixel) {
            let alpha = if bytes_per_pixel == 4 { pixel[3] } else { 255 };
            pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0], alpha]);
        }
    }

    // A 32-bit BI_RGB bitmap often leaves the alpha byte at zero while the
    // image is opaque; treat an all-zero alpha channel as fully opaque.
    if bytes_per_pixel == 4 && pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }

    image::RgbaImage::from_raw(width as u32, height as u32, pixels)
}
