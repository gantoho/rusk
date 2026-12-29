//! Direct2D + DirectWrite rendering.
//!
//! Everything is drawn in DIPs: the render target is told the window's DPI, so
//! layout code never thinks in physical pixels.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F,
};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{Interface, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::images;
use view::theme::{Color, Theme};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The fallback family the reference shell's shaper resolves CJK punctuation to.
///
/// `cosmic-text` (which backed the previous editor) falls back to DengXian for the
/// CJK punctuation blocks, where each mark advances a full em. DirectWrite's
/// default fallback picks a narrower face for those same characters, so every
/// mixed line renders a little short and the row breaks drift away from the
/// reference shell. Pinning the two punctuation blocks to the same family keeps the
/// measured width — and therefore the caret, hits and wrapping — identical.
const FALLBACK_CJK: &str = "DengXian";

/// The face the reference shell resolves CJK ideographs to.
///
/// It is a different family from the punctuation fallback: `cosmic-text` picks
/// Microsoft YaHei UI for the ideograph blocks. DirectWrite's system fallback
/// instead lands on SimSun, whose bold strokes are thinner and whose ink box is
/// shorter, so every bold heading looked smaller than the reference shell's. Pinning
/// the ideograph blocks to the same family equalises the glyphs *and* the hhea
/// metrics the baseline maths reads.
const FALLBACK_IDEO: &str = "Microsoft YaHei UI";

fn fallback(dwrite: &IDWriteFactory) -> Option<IDWriteFontFallback> {
    unsafe {
        let factory: IDWriteFactory5 = dwrite.cast().ok()?;
        let builder = factory.CreateFontFallbackBuilder().ok()?;
        // The explicit mappings must be added before the system chain: the
        // builder checks mappings in insertion order, so chaining the system
        // map ahead of them would let the system fallback claim the glyphs.
        let punctuation = [
            DWRITE_UNICODE_RANGE {
                first: 0x3000,
                last: 0x303F,
            },
            DWRITE_UNICODE_RANGE {
                first: 0xFF00,
                last: 0xFFEF,
            },
        ];
        let name = wide(FALLBACK_CJK);
        let names = [name.as_ptr()];
        builder
            .AddMapping(
                &punctuation,
                &names,
                None::<&IDWriteFontCollection>,
                PCWSTR::null(),
                PCWSTR::null(),
                1.0,
            )
            .ok()?;
        let ideographs = [
            DWRITE_UNICODE_RANGE {
                first: 0x3400,
                last: 0x4DBF,
            },
            DWRITE_UNICODE_RANGE {
                first: 0x4E00,
                last: 0x9FFF,
            },
        ];
        let ideo = wide(FALLBACK_IDEO);
        let ideo_names = [ideo.as_ptr()];
        builder
            .AddMapping(
                &ideographs,
                &ideo_names,
                None::<&IDWriteFontCollection>,
                PCWSTR::null(),
                PCWSTR::null(),
                1.0,
            )
            .ok()?;
        // Keep the system chain for everything else: scripts YaHei does not
        // cover still need their own fallback family.
        let factory2: IDWriteFactory2 = dwrite.cast().ok()?;
        if let Ok(system) = factory2.GetSystemFontFallback() {
            let _ = builder.AddMappings(&system);
        }
        builder.CreateFontFallback().ok()
    }
}

fn d2d_color(color: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a,
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

/// The monospace face used when the theme names none.
pub const DEFAULT_MONO: &str = "Consolas";
/// The UI face used when the theme names none.
pub const DEFAULT_UI: &str = "Microsoft YaHei UI";
/// The face the reference shell pins task checkboxes to, where `☐` and `☑` share one
/// advance width.
pub const DEFAULT_SYMBOL: &str = "Segoe UI Symbol";
/// The icon face Windows ships for chrome glyphs. The reference shell draws its
/// tree chevrons, file marks and refresh button from this same family, so the
/// native shell has to resolve it too or every icon lands as tofu.
pub const DEFAULT_ICON: &str = "Segoe MDL2 Assets";

/// Monospace cell metrics of the editor's face, in em.
///
/// The line breaker used to assume a cell of `0.62` em. That is a guess, and a
/// wrong one puts the wrap point one column off from where the glyphs actually
/// end, so the tail of a wrapped line collides with the caret. The real value
/// is measured from the face DirectWrite resolves, once per family change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cells {
    /// Width of a narrow cell, in em.
    pub narrow: f32,
    /// Width of a wide (CJK) cell, in em.
    pub wide: f32,
}

impl Default for Cells {
    fn default() -> Self {
        Self {
            narrow: 0.62,
            wide: 1.24,
        }
    }
}

/// The first family of a comma-separated CSS font list.
fn family(list: &str, fallback: &str) -> String {
    list.split(',').next().unwrap_or(fallback).trim().to_owned()
}

/// The hhea ascent and descent of `family`, in em fractions.
///
/// This is the box the reference engine centres: its shaper (cosmic-text,
/// through swash) reads the font's hhea header, which GDI reports as the
/// outline metrics' mac pair. The OS/2 typo pair differs — Microsoft YaHei UI
/// carries a typo ascent of 1663 against an hhea ascent of 2080 — so the typo
/// fields would place CJK text two pixels high.
fn typo_metrics(family: &str) -> Option<(f32, f32)> {
    use windows::Win32::Graphics::Gdi::{
        CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateFontW, DEFAULT_CHARSET, DEFAULT_QUALITY,
        DeleteDC, DeleteObject, GetOutlineTextMetricsW, OUT_DEFAULT_PRECIS, OUTLINETEXTMETRICW,
        SelectObject,
    };
    // Requesting the design em as the cell height makes GDI report the metrics
    // in font design units, so dividing by it yields em fractions.
    const EM: i32 = 2048;
    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return None;
        }
        let name = wide(family);
        let font = CreateFontW(
            -EM,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            0,
            PCWSTR(name.as_ptr()),
        );
        if font.is_invalid() {
            let _ = DeleteDC(hdc);
            return None;
        }
        let old = SelectObject(hdc, font.into());
        let mut size = GetOutlineTextMetricsW(hdc, 0, None);
        let mut typo = None;
        if size as usize >= std::mem::size_of::<OUTLINETEXTMETRICW>() {
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            let otm = buf.as_mut_ptr().cast::<OUTLINETEXTMETRICW>();
            size = GetOutlineTextMetricsW(hdc, size, Some(otm));
            if size > 0 {
                let otm = &*otm;
                if otm.otmMacAscent > 0 && otm.otmMacDescent < 0 {
                    let em = EM as f32;
                    typo = Some((otm.otmMacAscent as f32 / em, -otm.otmMacDescent as f32 / em));
                }
            }
        }
        let _ = SelectObject(hdc, old);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(hdc);
        typo
    }
}

/// Snap a rectangle's edges to whole device pixels, keeping at least one pixel
/// of thickness on each axis.
fn snap(x: f32, y: f32, w: f32, h: f32, scale: f32) -> (f32, f32, f32, f32) {
    let left = (x * scale).round();
    let top = (y * scale).round();
    let right = (((x + w) * scale).round()).max(left + 1.0);
    let bottom = (((y + h) * scale).round()).max(top + 1.0);
    (
        left / scale,
        top / scale,
        (right - left) / scale,
        (bottom - top) / scale,
    )
}

/// Cache key for one measured string: its bytes plus the style that picks
/// the face, weight and slant.
fn width_key(text: &str, size: f32, ui: bool, symbol: bool, bold: bool, italic: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    (
        size.to_bits(),
        ui as u8,
        symbol as u8,
        bold as u8,
        italic as u8,
    )
        .hash(&mut hasher);
    hasher.finish()
}

/// The device resources shared by every frame.
pub struct Gfx {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    formats: HashMap<(u32, u8, bool, bool), IDWriteTextFormat>,
    /// Decoded image bitmaps, keyed by resolved path. They belong to the
    /// current render target and are dropped when it is recreated.
    images: HashMap<PathBuf, Option<ID2D1Bitmap>>,
    mono: String,
    ui: String,
    /// Text formats for the icon face, keyed by size.
    icon_formats: HashMap<u32, IDWriteTextFormat>,
    /// Measured cell metrics of `mono`, cleared whenever the face changes.
    cells: Option<Cells>,
    /// Half-leading per text size and line height, keyed by size in sixteenths
    /// of a DIP, the face and the line height in sixteenths of a DIP. The reference
    /// engine centres the glyph box in the line; this is the extra top space
    /// that recovers when the face or theme changes.
    leading: HashMap<(u32, u8, u32), f32>,
    /// Extra top offset for a mono row drawn from ASCII only, keyed by size in
    /// sixteenths of a DIP and the weight/slant.
    ///
    /// `line_extent` probes a mixed `M中` line, so its ascent covers the CJK
    /// fallback face. A row that draws only ASCII uses the shorter mono ascent,
    /// so DirectWrite starts its baseline a little higher than the probe
    /// predicts; this is that difference, added back when drawing.
    ascii_shift: HashMap<(u32, bool, bool), f32>,
    /// Layout ascent of an ASCII-only mono probe, keyed by size in sixteenths
    /// of a DIP.
    ascii_ascent: HashMap<u32, f32>,
    /// Layout ascent of a whole row's text, keyed by size in sixteenths of a
    /// DIP and a hash of the row text.
    ///
    /// The mixed `M中` probe is taller than rows whose non-ASCII glyphs stay
    /// inside the editor face (a `•` bullet resolves in Consolas), so aiming
    /// an ASCII run at the probe dropped it below the row's real baseline.
    /// The row's own layout carries exactly the fonts the reference engine
    /// shapes it with, which keeps both runs on one baseline.
    row_ascent: HashMap<(u32, u64), f32>,
    /// Row shift for an ASCII-only mono row, keyed by size and line height in
    /// sixteenths of a DIP.
    ascii_row: HashMap<(u32, u32), f32>,
    /// Measured text widths, keyed by a hash of the text and its style.
    ///
    /// One frame measures the same strings many times — the x walk over runs,
    /// the selection ends, the chip widths — and every miss would build a
    /// fresh `IDWriteTextLayout`, a COM allocation plus shaping. The key
    /// carries the face through the `ui`/`symbol` flags, so a family swap
    /// clears this map along with the formats.
    widths: HashMap<u64, f32>,
    /// Typographic ascent and descent of a family, in em fractions.
    typo: HashMap<String, Option<(f32, f32)>>,
    /// The fallback map pinned to the reference shell's CJK punctuation family.
    fallback: Option<IDWriteFontFallback>,
    dpi: f32,
    size_px: (u32, u32),
}

impl Gfx {
    pub fn new(hwnd: HWND, theme: &Theme) -> Result<Self> {
        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) } as f32;
        let fallback = fallback(&dwrite);
        let mut gfx = Self {
            d2d,
            dwrite,
            rt: None,
            brush: None,
            formats: HashMap::new(),
            icon_formats: HashMap::new(),
            images: HashMap::new(),
            mono: theme
                .fonts
                .mono_family
                .clone()
                .unwrap_or_else(|| DEFAULT_MONO.to_owned()),
            ui: theme
                .fonts
                .ui_family
                .clone()
                .unwrap_or_else(|| DEFAULT_UI.to_owned()),
            cells: None,
            leading: HashMap::new(),
            ascii_shift: HashMap::new(),
            ascii_ascent: HashMap::new(),
            row_ascent: HashMap::new(),
            ascii_row: HashMap::new(),
            widths: HashMap::new(),
            typo: HashMap::new(),
            fallback,
            dpi,
            size_px: (0, 0),
        };
        gfx.ensure_target(hwnd);
        Ok(gfx)
    }

    /// Adopt the theme's font families, dropping every cached face and metric
    /// that belonged to the previous ones.
    ///
    /// The formats cache is keyed by size/weight/slant only, so a family swap
    /// on its own would keep rendering the old font until the process restarts.
    pub fn sync_theme(&mut self, theme: &Theme) {
        let mono = theme.fonts.mono_family.as_deref().map_or_else(
            || DEFAULT_MONO.to_owned(),
            |list| family(list, DEFAULT_MONO),
        );
        let ui = theme
            .fonts
            .ui_family
            .as_deref()
            .map_or_else(|| DEFAULT_UI.to_owned(), |list| family(list, DEFAULT_UI));
        if mono != self.mono || ui != self.ui {
            self.mono = mono;
            self.ui = ui;
            self.formats.clear();
            self.cells = None;
            self.leading.clear();
            self.ascii_shift.clear();
            self.ascii_ascent.clear();
            self.row_ascent.clear();
            self.ascii_row.clear();
            self.widths.clear();
            self.typo.clear();
        }
    }

    /// The monospace cell metrics of the current face, measured once.
    ///
    /// A run of repeated glyphs divided by its em count gives the advance
    /// DirectWrite will actually use, so the line breaker and the painter read
    /// the same column grid.
    pub fn cells(&mut self) -> Cells {
        if let Some(cells) = self.cells {
            return cells;
        }
        let narrow = self.measure_styled(&"M".repeat(32), 96.0, false, false, false) / 3072.0;
        let wide = self.measure_styled(&"中".repeat(8), 96.0, false, false, false) / 768.0;
        let cells = if narrow > 0.05 && wide > 0.05 {
            Cells {
                narrow,
                wide: wide.max(narrow),
            }
        } else {
            Cells::default()
        };
        self.cells = Some(cells);
        cells
    }

    fn ensure_target(&mut self, hwnd: HWND) {
        if self.rt.is_some() {
            return;
        }
        let mut rc = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut rc) }.is_err() {
            return;
        }
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: windows::Win32::Graphics::Direct2D::Common::D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: self.dpi,
            dpiY: self.dpi,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: rc.right.max(1) as u32,
                height: rc.bottom.max(1) as u32,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let Ok(rt) = (unsafe { self.d2d.CreateHwndRenderTarget(&props, &hwnd_props) }) else {
            return;
        };
        self.size_px = (rc.right.max(1) as u32, rc.bottom.max(1) as u32);
        // Grayscale antialiasing, matching the reference shell: ClearType's
        // colour fringes make the same document look different per backend.
        unsafe {
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        let white = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        if let Ok(brush) = unsafe { rt.CreateSolidColorBrush(&white, None) } {
            self.brush = Some(brush);
        }
        self.images.clear();
        self.rt = Some(rt);
    }

    /// Keep the target in step with the client area and the monitor DPI.
    pub fn resize(&mut self, hwnd: HWND, width_px: u32, height_px: u32, dpi: f32) {
        let size = (width_px.max(1), height_px.max(1));
        let same_dpi = (self.dpi - dpi).abs() < 0.01;
        if self.rt.is_some() && self.size_px == size && same_dpi {
            return;
        }
        self.dpi = dpi;
        if self.rt.is_none() {
            self.ensure_target(hwnd);
        }
        self.size_px = size;
        if let Some(rt) = &self.rt {
            unsafe {
                rt.SetDpi(dpi, dpi);
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: size.0,
                    height: size.1,
                });
            }
        }
    }

    pub fn begin(&mut self, hwnd: HWND) -> bool {
        self.ensure_target(hwnd);
        let Some(rt) = &self.rt else {
            return false;
        };
        unsafe { rt.BeginDraw() };
        true
    }

    pub fn end(&mut self) {
        let Some(rt) = &self.rt else {
            return;
        };
        if unsafe { rt.EndDraw(None, None) }.is_err() {
            self.rt = None;
            self.brush = None;
            self.images.clear();
        }
    }

    pub fn clear(&mut self, color: Color) {
        let Some(rt) = &self.rt else {
            return;
        };
        let c = d2d_color(color);
        unsafe {
            rt.Clear(Some(&c));
        }
    }

    fn set_color(&mut self, color: Color) -> bool {
        let Some(brush) = &self.brush else {
            return false;
        };
        let c = d2d_color(color);
        unsafe { brush.SetColor(&c) };
        true
    }

    pub fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        if w <= 0.0 || h <= 0.0 || !self.set_color(color) {
            return;
        }
        let (Some(rt), Some(brush)) = (&self.rt, &self.brush) else {
            return;
        };
        // Rules, underlines and strikethroughs are one DIP tall. Left on a
        // fractional coordinate, antialiasing smears them over two device rows
        // and they read as a soft grey band. Snap hairlines to the device grid
        // and draw them aliased so they stay a single crisp line.
        if h <= 1.5 || w <= 1.5 {
            let scale = (self.dpi / 96.0).max(1.0);
            let snapped = snap(x, y, w, h, scale);
            unsafe {
                rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
                rt.FillRectangle(&rect(snapped.0, snapped.1, snapped.2, snapped.3), brush);
                rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            return;
        }
        let r = rect(x, y, w, h);
        unsafe {
            rt.FillRectangle(&r, brush);
        }
    }

    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, color: Color, width: f32) {
        if !self.set_color(color) {
            return;
        }
        let (Some(rt), Some(brush)) = (&self.rt, &self.brush) else {
            return;
        };
        unsafe {
            rt.DrawLine(
                Vector2::new(x1, y1),
                Vector2::new(x2, y2),
                brush,
                width,
                None::<&ID2D1StrokeStyle>,
            );
        }
    }

    pub fn round_fill(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color) {
        if w <= 0.0 || h <= 0.0 || !self.set_color(color) {
            return;
        }
        let (Some(rt), Some(brush)) = (&self.rt, &self.brush) else {
            return;
        };
        let r = D2D1_ROUNDED_RECT {
            rect: rect(x, y, w, h),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            rt.FillRoundedRectangle(&r, brush);
        }
    }

    /// Stroke a rounded rectangle outline, used for card borders.
    #[allow(clippy::too_many_arguments)]
    pub fn round_stroke(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        color: Color,
        width: f32,
    ) {
        if w <= 0.0 || h <= 0.0 || !self.set_color(color) {
            return;
        }
        let (Some(rt), Some(brush)) = (&self.rt, &self.brush) else {
            return;
        };
        let r = D2D1_ROUNDED_RECT {
            rect: rect(x, y, w, h),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            rt.DrawRoundedRectangle(&r, brush, width, None::<&ID2D1StrokeStyle>);
        }
    }

    /// Draw a decoded image file into `x, y, w, h`. Bitmaps are decoded once
    /// per render target; failures are cached so a broken path is not retried
    /// on every frame.
    pub fn draw_image(&mut self, path: &Path, x: f32, y: f32, w: f32, h: f32) -> bool {
        if w <= 0.0 || h <= 0.0 {
            return false;
        }
        let Some(rt) = &self.rt else {
            return false;
        };
        let key = path.to_path_buf();
        if !self.images.contains_key(&key) {
            let bitmap = images::converter(path).and_then(|converter| {
                unsafe { rt.CreateBitmapFromWicBitmap(&converter, None) }.ok()
            });
            self.images.insert(key.clone(), bitmap);
        }
        let Some(Some(bitmap)) = self.images.get(&key) else {
            return false;
        };
        let destination = rect(x, y, w, h);
        unsafe {
            rt.DrawBitmap(
                bitmap,
                Some(&destination),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        true
    }

    pub fn push_clip(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let Some(rt) = &self.rt else {
            return;
        };
        let r = rect(x, y, w, h);
        unsafe {
            rt.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    pub fn pop_clip(&mut self) {
        if let Some(rt) = &self.rt {
            unsafe {
                rt.PopAxisAlignedClip();
            }
        }
    }

    fn format(
        &mut self,
        size: f32,
        ui: bool,
        symbol: bool,
        bold: bool,
        italic: bool,
    ) -> Option<IDWriteTextFormat> {
        // 0 = editor face, 1 = UI face, 2 = symbol face.
        let kind = if symbol {
            2
        } else if ui {
            1
        } else {
            0
        };
        let key = ((size * 100.0).round() as u32, kind, bold, italic);
        if let Some(format) = self.formats.get(&key) {
            return Some(format.clone());
        }
        let family = match kind {
            2 => DEFAULT_SYMBOL,
            1 => self.ui.as_str(),
            _ => self.mono.as_str(),
        };
        let name = wide(family);
        let weight = if bold {
            DWRITE_FONT_WEIGHT_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let style = if italic {
            DWRITE_FONT_STYLE_ITALIC
        } else {
            DWRITE_FONT_STYLE_NORMAL
        };
        let format = unsafe {
            self.dwrite.CreateTextFormat(
                PCWSTR(name.as_ptr()),
                None,
                weight,
                style,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("en-us"),
            )
        }
        .ok()?;
        unsafe {
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if let Some(fallback) = &self.fallback
                && let Ok(format1) = format.cast::<IDWriteTextFormat1>()
            {
                let _ = format1.SetFontFallback(fallback);
            }
        }
        self.formats.insert(key, format.clone());
        Some(format)
    }

    /// A text format on the icon face, keyed by size.
    fn icon_format(&mut self, size: f32) -> Option<IDWriteTextFormat> {
        let key = (size * 100.0).round() as u32;
        if let Some(format) = self.icon_formats.get(&key) {
            return Some(format.clone());
        }
        let name = wide(DEFAULT_ICON);
        let format = unsafe {
            self.dwrite.CreateTextFormat(
                PCWSTR(name.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("en-us"),
            )
        }
        .ok()?;
        unsafe {
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        self.icon_formats.insert(key, format.clone());
        Some(format)
    }

    /// Draw a glyph from the icon face, left/top aligned in its box.
    #[allow(clippy::too_many_arguments)]
    pub fn icon(&mut self, text: &str, size: f32, color: Color, x: f32, y: f32, w: f32, h: f32) {
        if text.is_empty() || w <= 0.0 || h <= 0.0 {
            return;
        }
        let Some(format) = self.icon_format(size) else {
            return;
        };
        if !self.set_color(color) {
            return;
        }
        let (Some(rt), Some(brush)) = (&self.rt, &self.brush) else {
            return;
        };
        let utf16 = wide(text);
        let r = rect(x, y, w, h);
        unsafe {
            rt.DrawText(
                &utf16[..utf16.len() - 1],
                &format,
                &r,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    /// Width of a glyph from the icon face, for centring it in its cell.
    pub fn measure_icon(&mut self, text: &str, size: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let Some(format) = self.icon_format(size) else {
            return 0.0;
        };
        let utf16 = wide(text);
        let Ok(layout) = (unsafe {
            self.dwrite
                .CreateTextLayout(&utf16[..utf16.len() - 1], &format, 1.0e6, 1.0e6)
        }) else {
            return 0.0;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = layout.GetMetrics(&mut metrics);
        }
        metrics.widthIncludingTrailingWhitespace
    }

    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        text: &str,
        size: f32,
        color: Color,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        ui: bool,
        bold: bool,
    ) {
        self.text_styled(text, size, color, x, y, w, h, ui, bold, false);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn text_styled(
        &mut self,
        text: &str,
        size: f32,
        color: Color,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        ui: bool,
        bold: bool,
        italic: bool,
    ) {
        if text.is_empty() || w <= 0.0 || h <= 0.0 {
            return;
        }
        let Some(format) = self.format(size, ui, false, bold, italic) else {
            return;
        };
        if !self.set_color(color) {
            return;
        }
        let (Some(rt), Some(brush)) = (&self.rt, &self.brush) else {
            return;
        };
        let utf16 = wide(text);
        let r = rect(x, y, w, h);
        unsafe {
            rt.DrawText(
                &utf16[..utf16.len() - 1],
                &format,
                &r,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout(
        &mut self,
        text: &str,
        size: f32,
        ui: bool,
        symbol: bool,
        bold: bool,
        italic: bool,
        width: f32,
    ) -> Option<IDWriteTextLayout> {
        let format = self.format(size, ui, symbol, bold, italic)?;
        let utf16 = wide(text);
        unsafe {
            self.dwrite
                .CreateTextLayout(&utf16[..utf16.len() - 1], &format, width.max(1.0), 1.0e6)
                .ok()
        }
    }

    /// Horizontal offset of a UTF-16 position inside one line.
    pub fn caret_x(&mut self, text: &str, size: f32, ui: bool, bold: bool, pos: u32) -> f32 {
        self.caret_x_styled(text, size, ui, bold, false, pos)
    }

    pub fn caret_x_styled(
        &mut self,
        text: &str,
        size: f32,
        ui: bool,
        bold: bool,
        italic: bool,
        pos: u32,
    ) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let Some(layout) = self.layout(text, size, ui, false, bold, italic, 1.0e6) else {
            return 0.0;
        };
        let mut x = 0.0f32;
        let mut y = 0.0f32;
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            let _ = layout.HitTestTextPosition(pos, false, &mut x, &mut y, &mut metrics);
        }
        x
    }

    /// The text width of a whole string, used for status-bar alignment.
    pub fn measure(&mut self, text: &str, size: f32, ui: bool, bold: bool) -> f32 {
        self.measure_styled(text, size, ui, bold, false)
    }

    pub fn measure_styled(
        &mut self,
        text: &str,
        size: f32,
        ui: bool,
        bold: bool,
        italic: bool,
    ) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let key = width_key(text, size, ui, false, bold, italic);
        if let Some(width) = self.widths.get(&key) {
            return *width;
        }
        let Some(layout) = self.layout(text, size, ui, false, bold, italic, 1.0e6) else {
            return 0.0;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = layout.GetMetrics(&mut metrics);
        }
        let width = metrics.widthIncludingTrailingWhitespace;
        self.remember_width(key, width);
        width
    }

    /// Store a measured width, dropping the map once it grows past what a
    /// long session can churn through, so it cannot grow without bound.
    fn remember_width(&mut self, key: u64, width: f32) {
        if self.widths.len() >= 16_384 {
            self.widths.clear();
        }
        self.widths.insert(key, width);
    }

    /// The ascent and descent of `family` at `size`, in DIPs, taken from the
    /// font's own design metrics.
    ///
    /// The layout line metrics split the same total differently — DirectWrite
    /// folds the line gap into the ascent — while the reference engine lays text
    /// out with the face metrics and centres the rest. Reading the face keeps
    /// both shells on the same baseline.
    fn face_extent_of(&mut self, family: &str, size: f32) -> Option<(f32, f32)> {
        unsafe {
            let mut collection: Option<IDWriteFontCollection> = None;
            self.dwrite
                .GetSystemFontCollection(
                    &mut collection as *mut Option<IDWriteFontCollection>,
                    false,
                )
                .ok()?;
            let collection = collection?;
            let name = wide(family);
            let mut index = 0;
            let mut exists = windows::core::BOOL(0);
            collection
                .FindFamilyName(PCWSTR(name.as_ptr()), &mut index, &mut exists)
                .ok()?;
            if !exists.as_bool() {
                return None;
            }
            let family = collection.GetFontFamily(index).ok()?;
            let font = family
                .GetFirstMatchingFont(
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                )
                .ok()?;
            let face = font.CreateFontFace().ok()?;
            let mut metrics = DWRITE_FONT_METRICS::default();
            face.GetMetrics(&mut metrics);
            let em = metrics.designUnitsPerEm as f32;
            if em <= 0.0 {
                return None;
            }
            let scale = size / em;
            Some((
                metrics.ascent as f32 * scale,
                metrics.descent as f32 * scale,
            ))
        }
    }

    /// The ascent and descent DirectWrite reports for the editor face at
    /// `size`, in DIPs. Sampled with a mixed probe so the fallback faces
    /// (which carry the taller CJK metrics) are included.
    fn line_extent(&mut self, size: f32) -> (f32, f32) {
        let Some(layout) = self.layout("M中", size, false, false, false, false, 1.0e6) else {
            return (size, 0.0);
        };
        let mut metrics = [DWRITE_LINE_METRICS::default()];
        let mut count = 0u32;
        let _ = unsafe { layout.GetLineMetrics(Some(&mut metrics[..]), &mut count) };
        let line = &metrics[0];
        (line.baseline, line.height - line.baseline)
    }

    /// Layout ascent of an ASCII-only mono line in DIPs, measured once per
    /// size. It is shorter than the mixed probe: the fallback faces carry the
    /// taller CJK ascent, and DirectWrite lays an ASCII run out from the mono
    /// face alone.
    fn ascii_extent(&mut self, size: f32) -> Option<f32> {
        let key = (size * 16.0).round() as u32;
        if let Some(ascent) = self.ascii_ascent.get(&key) {
            return Some(*ascent);
        }
        let layout = self.layout("M", size, false, false, false, false, 1.0e6)?;
        let mut metrics = [DWRITE_LINE_METRICS::default()];
        let mut count = 0u32;
        unsafe { layout.GetLineMetrics(Some(&mut metrics[..]), &mut count) }.ok()?;
        let ascent = metrics[0].baseline;
        self.ascii_ascent.insert(key, ascent);
        Some(ascent)
    }

    /// The typographic (hhea) ascent and descent of the tallest face `text`
    /// resolves to, in DIPs.
    ///
    /// cosmic-text centres the box of the fonts a line actually uses, taking
    /// the tallest ascent and descent over its glyphs. Native pins the same
    /// fallback families, so that box can be rebuilt from the mono face plus
    /// the ideograph or CJK punctuation faces the text needs.
    fn engine_extent_of(&mut self, text: &str, size: f32) -> Option<(f32, f32)> {
        let family = self.mono.clone();
        let (mut ascent, mut descent) = self.typo_extent_for(&family, size)?;
        let mut ideographs = false;
        let mut punctuation = false;
        for ch in text.chars() {
            let code = ch as u32;
            if (0x3400..=0x4DBF).contains(&code) || (0x4E00..=0x9FFF).contains(&code) {
                ideographs = true;
            } else if (0x3000..=0x303F).contains(&code) || (0xFF00..=0xFFEF).contains(&code) {
                punctuation = true;
            }
        }
        for (present, fallback) in [(ideographs, FALLBACK_IDEO), (punctuation, FALLBACK_CJK)] {
            if !present {
                continue;
            }
            if let Some((face_ascent, face_descent)) = self.typo_extent_for(fallback, size) {
                ascent = ascent.max(face_ascent);
                descent = descent.max(face_descent);
            }
        }
        Some((ascent, descent))
    }

    /// The baseline DirectWrite lays `text` out from, in DIPs.
    ///
    /// The layout line metrics fold the line gap into the ascent, so this is
    /// the distance from the top of the drawn box to the glyphs' baseline —
    /// what a top-aligned draw actually uses.
    fn layout_ascent_of(&mut self, text: &str, size: f32) -> Option<f32> {
        let layout = self.layout(text, size, false, false, false, false, 1.0e6)?;
        let mut metrics = [DWRITE_LINE_METRICS::default()];
        let mut count = 0u32;
        unsafe { layout.GetLineMetrics(Some(&mut metrics[..]), &mut count) }.ok()?;
        Some(metrics[0].baseline)
    }

    /// Layout ascent of a whole row's text, measured once per size and text.
    ///
    /// Unlike the `M中` probe this carries only the fonts the row really
    /// reaches: a `•` bullet stays on the editor face and the row shares the
    /// plain ASCII baseline with it.
    fn row_layout_ascent(&mut self, row: &str, size: f32) -> Option<f32> {
        let size_key = (size * 16.0).round() as u32;
        use std::hash::Hasher;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&row, &mut hasher);
        let key = (size_key, hasher.finish());
        if let Some(ascent) = self.row_ascent.get(&key) {
            return Some(*ascent);
        }
        let ascent = self.layout_ascent_of(row, size)?;
        // Rows are measured per visible line, so the map grows as the
        // viewport travels; drop it before it can outlive a long session.
        if self.row_ascent.len() >= 16_384 {
            self.row_ascent.clear();
        }
        self.row_ascent.insert(key, ascent);
        Some(ascent)
    }

    /// How much higher DirectWrite places an ASCII-only mono line than the
    /// mixed probe [`Self::line_extent`] measures, in DIPs.
    fn ascii_shift_of(&mut self, size: f32, bold: bool, italic: bool) -> f32 {
        let key = ((size * 16.0).round() as u32, bold, italic);
        if let Some(shift) = self.ascii_shift.get(&key) {
            return *shift;
        }
        let shift = match self.ascii_extent(size) {
            Some(ascii) => self.line_extent(size).0 - ascii,
            None => 0.0,
        };
        self.ascii_shift.insert(key, shift);
        shift
    }

    /// The typographic (hhea) ascent and descent of the editor face at `size`,
    /// in DIPs. The reference engine centres this box inside the line; the
    /// win-ascent box that DirectWrite lays out from is taller on the top side.
    fn typo_extent_of(&mut self, size: f32) -> Option<(f32, f32)> {
        let family = self.mono.clone();
        self.typo_extent_for(&family, size)
    }

    /// [`Self::typo_extent_of`] for any family, in DIPs.
    ///
    /// DirectWrite's face metrics carry the win ascent (the line gap folded in
    /// on top), while the reference engine's box is the font's hhea pair, so
    /// the extent has to come from GDI instead.
    fn typo_extent_for(&mut self, family: &str, size: f32) -> Option<(f32, f32)> {
        if !self.typo.contains_key(family) {
            let metrics = typo_metrics(family);
            self.typo.insert(family.to_owned(), metrics);
        }
        let (ascent, descent) = (*self.typo.get(family)?)?;
        Some((ascent * size, descent * size))
    }

    /// Map a point inside one line to a UTF-16 position, honouring the trailing
    /// half of a glyph.
    #[allow(clippy::too_many_arguments)]
    pub fn hit(
        &mut self,
        text: &str,
        size: f32,
        ui: bool,
        bold: bool,
        width: f32,
        x: f32,
        y: f32,
    ) -> (u32, bool) {
        self.hit_styled(text, size, ui, bold, false, width, x, y)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn hit_styled(
        &mut self,
        text: &str,
        size: f32,
        ui: bool,
        bold: bool,
        italic: bool,
        width: f32,
        x: f32,
        y: f32,
    ) -> (u32, bool) {
        self.hit_impl(text, size, ui, bold, italic, width, x, y)
    }

    #[allow(clippy::too_many_arguments)]
    fn hit_impl(
        &mut self,
        text: &str,
        size: f32,
        ui: bool,
        bold: bool,
        italic: bool,
        width: f32,
        x: f32,
        y: f32,
    ) -> (u32, bool) {
        if text.is_empty() {
            return (0, false);
        }
        let Some(layout) = self.layout(text, size, ui, false, bold, italic, width) else {
            return (0, false);
        };
        let mut trailing = windows::core::BOOL(0);
        let mut inside = windows::core::BOOL(0);
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        let ok = unsafe {
            layout
                .HitTestPoint(x, y, &mut trailing, &mut inside, &mut metrics)
                .is_ok()
        };
        if ok {
            (metrics.textPosition, trailing.as_bool())
        } else {
            (0, false)
        }
    }
}

/// DirectWrite reports UTF-16 positions; the view core works in bytes.
fn utf16_to_byte(text: &str, pos: u32) -> usize {
    let mut units = 0u32;
    for (byte, ch) in text.char_indices() {
        if units >= pos {
            return byte;
        }
        units += ch.len_utf16() as u32;
    }
    text.len()
}

impl Gfx {
    /// Draw text through the shape's requested face.
    #[allow(clippy::too_many_arguments)]
    pub fn text_face(
        &mut self,
        text: &str,
        size: f32,
        color: Color,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        face: view::geometry::Face,
        bold: bool,
        italic: bool,
    ) {
        match face {
            view::geometry::Face::Mono => {
                self.text_styled(text, size, color, x, y, w, h, false, bold, italic);
            }
            view::geometry::Face::Ui => {
                self.text_styled(text, size, color, x, y, w, h, true, bold, italic);
            }
            view::geometry::Face::Symbol => {
                self.text_symbol(text, size, color, x, y, w, h, bold, italic);
            }
        }
    }

    /// Draw text on the symbol face, where the task checkboxes live.
    #[allow(clippy::too_many_arguments)]
    fn text_symbol(
        &mut self,
        text: &str,
        size: f32,
        color: Color,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        bold: bool,
        italic: bool,
    ) {
        if text.is_empty() || w <= 0.0 || h <= 0.0 {
            return;
        }
        let Some(format) = self.format(size, false, true, bold, italic) else {
            return;
        };
        if !self.set_color(color) {
            return;
        }
        let (Some(rt), Some(brush)) = (&self.rt, &self.brush) else {
            return;
        };
        let utf16 = wide(text);
        let r = rect(x, y, w, h);
        unsafe {
            rt.DrawText(
                &utf16[..utf16.len() - 1],
                &format,
                &r,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    /// The width of `text` on the symbol face.
    fn measure_symbol(&mut self, text: &str, size: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let key = width_key(text, size, false, true, false, false);
        if let Some(width) = self.widths.get(&key) {
            return *width;
        }
        let Some(layout) = self.layout(text, size, false, true, false, false, 1.0e6) else {
            return 0.0;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = layout.GetMetrics(&mut metrics);
        }
        let width = metrics.widthIncludingTrailingWhitespace;
        self.remember_width(key, width);
        width
    }

    /// The UTF-16 position under `x` on the symbol face.
    fn hit_symbol(&mut self, text: &str, size: f32, width: f32, x: f32) -> (u32, bool) {
        if text.is_empty() {
            return (0, false);
        }
        let Some(layout) = self.layout(text, size, false, true, false, false, width) else {
            return (0, false);
        };
        let mut trailing = windows::core::BOOL(0);
        let mut inside = windows::core::BOOL(0);
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        let ok = unsafe {
            layout
                .HitTestPoint(x, 0.0, &mut trailing, &mut inside, &mut metrics)
                .is_ok()
        };
        if ok {
            (metrics.textPosition, trailing.as_bool())
        } else {
            (0, false)
        }
    }
}

impl view::geometry::TextMeasure for Gfx {
    fn width(&mut self, text: &str, size: f32, bold: bool, italic: bool) -> f32 {
        self.measure_styled(text, size, false, bold, italic)
    }

    fn width_ui(&mut self, text: &str, size: f32, bold: bool, italic: bool) -> f32 {
        self.measure_styled(text, size, true, bold, italic)
    }

    fn width_face(
        &mut self,
        text: &str,
        size: f32,
        bold: bool,
        italic: bool,
        face: view::geometry::Face,
    ) -> f32 {
        match face {
            view::geometry::Face::Mono => self.measure_styled(text, size, false, bold, italic),
            view::geometry::Face::Ui => self.measure_styled(text, size, true, bold, italic),
            view::geometry::Face::Symbol => self.measure_symbol(text, size),
        }
    }

    fn baseline_shift(&mut self, size: f32, line_h: f32) -> f32 {
        self.baseline_shift_face(size, line_h, view::geometry::Face::Mono)
    }

    fn baseline_shift_face(&mut self, size: f32, line_h: f32, face: view::geometry::Face) -> f32 {
        let kind = match face {
            view::geometry::Face::Mono => 0u8,
            view::geometry::Face::Ui => 1,
            view::geometry::Face::Symbol => 2,
        };
        let key = (
            (size * 16.0).round() as u32,
            kind,
            (line_h * 16.0).round() as u32,
        );
        if let Some(shift) = self.leading.get(&key) {
            return *shift;
        }
        let (layout_ascent, layout_descent) = self.line_extent(size);
        let family = match kind {
            2 => DEFAULT_SYMBOL.to_owned(),
            1 => self.ui.clone(),
            _ => self.mono.clone(),
        };
        let shift = match self.face_extent_of(&family, size) {
            // Where the engine puts the baseline: the face ascent plus half
            // the remaining leading. DirectWrite draws at the layout
            // baseline, so only the difference has to move the glyphs. A
            // heading's face is taller than its line box, so the correction is
            // negative there and must not be clamped: the reference shell centres
            // those glyphs in the box, which lifts them above the row top.
            Some((ascent, descent)) => (line_h - (ascent + descent)) / 2.0 + ascent - layout_ascent,
            None => (line_h - (layout_ascent + layout_descent)) / 2.0,
        };
        self.leading.insert(key, shift);
        shift
    }

    fn baseline_shift_for(&mut self, text: &str, size: f32, line_h: f32) -> f32 {
        if !text.is_ascii() {
            return self.baseline_shift_face(size, line_h, view::geometry::Face::Mono);
        }
        let key = ((size * 16.0).round() as u32, (line_h * 16.0).round() as u32);
        if let Some(shift) = self.ascii_row.get(&key) {
            return *shift;
        }
        let shift = match (self.typo_extent_of(size), self.ascii_extent(size)) {
            // The engine centres the typographic box in the line; DirectWrite
            // centres the taller win-ascent box, which puts its baseline a
            // fraction of a DIP lower.
            (Some((ascent, descent)), Some(ascii_ascent)) => {
                (line_h - (ascent + descent)) / 2.0 + ascent - ascii_ascent
            }
            _ => self.baseline_shift_face(size, line_h, view::geometry::Face::Mono),
        };
        self.ascii_row.insert(key, shift);
        shift
    }

    fn row_run_shift(
        &mut self,
        row: &str,
        segment: &str,
        size: f32,
        bold: bool,
        italic: bool,
    ) -> f32 {
        // The row's own layout, not the `M中` probe: the shared baseline
        // follows the fonts the row actually uses, and a row whose non-ASCII
        // glyphs resolve back to the editor face (a `•` bullet) shares the
        // plain ASCII baseline.
        let Some(row_ascent) = self.row_layout_ascent(row, size) else {
            return self.ascii_shift_of(size, bold, italic);
        };
        // Where the segment's own glyphs land when drawn from the row's
        // glyph box: text on the editor face sits at the mono ascent, and a
        // segment reaching a taller fallback face carries that face's
        // ascent. The row baseline minus that is how far the segment must
        // move — zero for CJK, the full difference for a bullet marker.
        let ascent = if segment.is_ascii() {
            self.ascii_extent(size)
        } else {
            self.row_layout_ascent(segment, size)
        };
        match ascent {
            Some(ascent) => row_ascent - ascent,
            None => 0.0,
        }
    }

    fn heading_shift(&mut self, text: &str, size: f32, line_h: f32, top: f32) -> f32 {
        let (Some((ascent, descent)), Some(layout_ascent)) = (
            self.engine_extent_of(text, size),
            self.layout_ascent_of(text, size),
        ) else {
            return self.baseline_shift(size, line_h);
        };
        // The reference rasteriser snaps the centred run to whole pixels
        // before drawing: round(line_y) + trunc(area_top). Aiming at the
        // continuous centre lands up to a pixel below that — a whole
        // rasterised row off — so target the snapped baseline instead.
        let line_y = (size - (ascent + descent)) / 2.0 + ascent;
        let area_top = top + line_h / 2.0 - size / 2.0;
        line_y.round() + area_top.trunc() - layout_ascent - top
    }

    fn hit_face(
        &mut self,
        text: &str,
        size: f32,
        bold: bool,
        italic: bool,
        width: f32,
        x: f32,
        face: view::geometry::Face,
    ) -> (usize, bool) {
        match face {
            view::geometry::Face::Symbol => {
                let (position, trailing) = self.hit_symbol(text, size, width, x);
                (utf16_to_byte(text, position), trailing)
            }
            _ => view::geometry::TextMeasure::hit(self, text, size, bold, italic, width, x),
        }
    }

    fn hit(
        &mut self,
        text: &str,
        size: f32,
        bold: bool,
        italic: bool,
        width: f32,
        x: f32,
    ) -> (usize, bool) {
        let (pos, trailing) = self.hit_styled(text, size, false, bold, italic, width, x, 0.0);
        (utf16_to_byte(text, pos), trailing)
    }
}

#[cfg(test)]
mod tests {
    use super::snap;

    #[test]
    fn a_hairline_lands_on_one_device_row() {
        // 1x: 10.5..11.5 covers two half rows; snapping claims the whole row.
        let (x, y, w, h) = snap(10.0, 10.5, 100.0, 1.0, 1.0);
        assert_eq!((x, y), (10.0, 11.0));
        assert_eq!((w, h), (100.0, 1.0));

        // 1.5x: the same DIP thickness becomes two device pixels.
        let (_, y, _, h) = snap(10.0, 10.25, 100.0, 1.0, 1.5);
        assert!((y * 1.5 - 15.0).abs() < 0.01);
        assert!((h * 1.5 - 2.0).abs() < 0.01);
    }

    #[test]
    fn a_degenerate_rect_keeps_one_pixel() {
        let (_, _, w, h) = snap(4.0, 4.0, 0.2, 0.2, 1.0);
        assert_eq!((w, h), (1.0, 1.0));
    }
}
