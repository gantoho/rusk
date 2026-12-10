//! Read an image from the system clipboard.
//!
//! Pasting an image means copying the bytes to a file next to the document and
//! inserting a Markdown link; the clipboard itself only offers raw pixels.
//! PNG payloads are written as-is and DIB payloads are wrapped in a BMP file
//! header, so the preview decoder handles both without extra pixel work.

use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::core::PCWSTR;

const CF_DIB: u32 = 8;

/// The bytes of the image on the clipboard, with the extension to save them as.
pub enum Data {
    Png(Vec<u8>),
    /// A `CF_DIB` payload already wrapped in a BMP file header.
    Bmp(Vec<u8>),
}

/// Take the image on the clipboard, if there is one.
pub fn read() -> Option<Data> {
    unsafe {
        OpenClipboard(None).ok()?;
        let data = read_clipboard();
        let _ = CloseClipboard();
        data
    }
}

fn read_clipboard() -> Option<Data> {
    let png = png_format();
    if png != 0
        && let Some(bytes) = bytes(png)
    {
        return Some(Data::Png(bytes));
    }
    bytes(CF_DIB).and_then(|dib| dib_to_bmp(&dib).map(Data::Bmp))
}

/// The registered `PNG` format, which browsers and screenshot tools provide.
fn png_format() -> u32 {
    unsafe { RegisterClipboardFormatW(PCWSTR(wide("PNG").as_ptr())) }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copy the bytes behind one clipboard format.
fn bytes(format: u32) -> Option<Vec<u8>> {
    unsafe {
        if IsClipboardFormatAvailable(format).is_err() {
            return None;
        }
        let handle = GetClipboardData(format).ok()?;
        let global = HGLOBAL(handle.0);
        let pointer = GlobalLock(global);
        if pointer.is_null() {
            return None;
        }
        let size = GlobalSize(global);
        let bytes = if size == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(pointer.cast::<u8>(), size).to_vec()
        };
        let _ = GlobalUnlock(global);
        Some(bytes)
    }
}

/// Wrap a `BITMAPINFOHEADER` payload in the 14-byte BMP file header.
fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let header = u32::from_le_bytes(dib.get(0..4)?.try_into().ok()?) as usize;
    if header < 40 || dib.len() <= header {
        return None;
    }
    let offset = 14 + header;
    let size = offset + (dib.len() - header);
    let mut bmp = Vec::with_capacity(size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&u32::try_from(size).ok()?.to_le_bytes());
    bmp.extend_from_slice(&[0, 0, 0, 0]);
    bmp.extend_from_slice(&u32::try_from(offset).ok()?.to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dib_gets_a_bmp_file_header() {
        let mut dib = vec![0u8; 48];
        dib[..4].copy_from_slice(&40u32.to_le_bytes());
        let bmp = dib_to_bmp(&dib).expect("wrapped");
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()), 62);
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        assert_eq!(bmp.len(), 62);
        assert_eq!(&bmp[14..], &dib[..]);
    }

    #[test]
    fn a_short_payload_is_rejected() {
        assert!(dib_to_bmp(&[0, 0, 0, 0]).is_none());
    }
}
