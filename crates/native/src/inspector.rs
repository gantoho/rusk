//! The Theme Inspector: a live token browser shown beside the editor.
//!
//! Every row can be clicked to copy the token name, and the bottom lists the
//! contrast warnings reported by the theme crate.

use theme::{Color, Theme};

use crate::app::Rect;
use crate::gfx::Gfx;
use crate::platform;
use crate::theme_ui::Palette;

const WIDTH: f32 = 300.0;
const ROW_H: f32 = 22.0;
const HEADER_H: f32 = 24.0;
const HEADINGS: [&str; 6] = [
    "heading.1",
    "heading.2",
    "heading.3",
    "heading.4",
    "heading.5",
    "heading.6",
];

struct Row {
    rect: Rect,
    key: String,
    value: String,
}

pub struct Inspector {
    pub open: bool,
    scroll: f32,
    hover: Option<Rect>,
    rows: Vec<Row>,
    area: Rect,
    max_scroll: f32,
}

impl Inspector {
    pub fn new() -> Self {
        Self {
            open: false,
            scroll: 0.0,
            hover: None,
            rows: Vec::new(),
            area: Rect::default(),
            max_scroll: 0.0,
        }
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.open && self.area.contains(x, y)
    }

    pub fn area(&self, full: Rect) -> Rect {
        Rect::new(full.right() - WIDTH, full.y, WIDTH, full.h)
    }

    pub fn draw(&mut self, g: &mut Gfx, full: Rect, theme: &Theme, pal: &Palette) {
        if !self.open {
            self.rows.clear();
            return;
        }
        self.rows.clear();
        let area = self.area(full);
        self.area = area;
        g.fill(area.x, area.y, area.w, area.h, pal.sidebar_bg);
        g.line(area.x, area.y, area.x, area.bottom(), pal.border, 1.0);
        g.push_clip(area.x, area.y, area.w, area.h);

        let mut y = area.y + 10.0 - self.scroll;
        y = self.header(g, pal, area, y, "THEME INSPECTOR");
        y = self.value(g, pal, area, y, theme.meta.name.clone(), Some(pal.accent));
        y = self.header(g, pal, area, y, "SHELL");
        for (key, color) in shell_tokens(&theme.colors.shell) {
            y = self.token(g, pal, area, y, key, color);
        }
        y = self.header(g, pal, area, y, "EDITOR");
        for (key, color) in editor_tokens(&theme.colors.editor) {
            y = self.token(g, pal, area, y, key, color);
        }
        y = self.header(g, pal, area, y, "HEADING");
        for (key, color) in HEADINGS.iter().zip(theme.colors.heading) {
            y = self.token(g, pal, area, y, key, color);
        }
        y = self.header(g, pal, area, y, "FONTS");
        y = self.value(
            g,
            pal,
            area,
            y,
            format!(
                "ui_family  {}",
                theme.fonts.ui_family.as_deref().unwrap_or("(default)")
            ),
            None,
        );
        y = self.value(
            g,
            pal,
            area,
            y,
            format!(
                "mono_family  {}",
                theme.fonts.mono_family.as_deref().unwrap_or("(default)")
            ),
            None,
        );
        y = self.value(
            g,
            pal,
            area,
            y,
            format!("size  {:.1}", theme.fonts.size),
            None,
        );
        y = self.value(
            g,
            pal,
            area,
            y,
            format!("line_height  {:.2}", theme.fonts.line_height),
            None,
        );
        y = self.header(g, pal, area, y, "METRICS");
        let metrics = &theme.metrics;
        for (key, value) in [
            ("radius", metrics.radius),
            ("card_radius", metrics.card_radius),
            ("sidebar_width", metrics.sidebar_width),
            ("content_padding_x", metrics.content_padding_x),
            ("content_padding_top", metrics.content_padding_top),
            ("content_padding_bottom", metrics.content_padding_bottom),
            ("scrollbar_width", metrics.scrollbar_width),
            ("scrollbar_gutter", metrics.scrollbar_gutter),
            ("scrollbar_min_thumb", metrics.scrollbar_min_thumb),
        ] {
            y = self.value(g, pal, area, y, format!("metrics.{key}  {value:.1}"), None);
        }
        y = self.header(g, pal, area, y, "DIAGNOSTICS");
        let warnings = theme::contrast_warnings(theme);
        if warnings.is_empty() {
            y = self.value(
                g,
                pal,
                area,
                y,
                "No contrast warnings".to_owned(),
                Some(pal.subtle),
            );
        } else {
            for warning in warnings {
                y = self.value(g, pal, area, y, warning, Some(pal.code_text));
            }
        }
        g.pop_clip();
        self.max_scroll = (y + self.scroll - area.bottom() + 12.0).max(0.0);
        self.scroll = self.scroll.clamp(0.0, self.max_scroll);
    }

    fn header(&mut self, g: &mut Gfx, pal: &Palette, area: Rect, mut y: f32, label: &str) -> f32 {
        y += 6.0;
        if y + HEADER_H >= area.y && y <= area.bottom() {
            g.text(
                label,
                9.5,
                pal.subtle,
                area.x + 12.0,
                y + 4.0,
                area.w - 20.0,
                15.0,
                true,
                true,
            );
        }
        y + HEADER_H
    }

    fn token(
        &mut self,
        g: &mut Gfx,
        pal: &Palette,
        area: Rect,
        y: f32,
        key: &'static str,
        color: Color,
    ) -> f32 {
        self.row(
            g,
            pal,
            area,
            y,
            key.to_owned(),
            Some(color),
            color_hex(color),
            pal.text,
        )
    }

    fn value(
        &mut self,
        g: &mut Gfx,
        pal: &Palette,
        area: Rect,
        y: f32,
        key: String,
        tint: Option<Color>,
    ) -> f32 {
        let color = tint.unwrap_or(pal.text);
        self.row(g, pal, area, y, key, None, String::new(), color);
        y + ROW_H
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &mut self,
        g: &mut Gfx,
        pal: &Palette,
        area: Rect,
        y: f32,
        key: String,
        color: Option<Color>,
        value: String,
        text_color: Color,
    ) -> f32 {
        let rect = Rect::new(area.x + 8.0, y, area.w - 16.0, ROW_H);
        if y + ROW_H >= area.y && y <= area.bottom() {
            if self.hover == Some(rect) {
                g.round_fill(rect.x, rect.y, rect.w, rect.h, 4.0, pal.hover);
            }
            let mut text_x = rect.x + 6.0;
            if let Some(color) = color {
                let swatch = Rect::new(text_x, y + 5.0, 16.0, 12.0);
                g.round_fill(swatch.x, swatch.y, swatch.w, swatch.h, 3.0, color);
                text_x += 22.0;
            }
            g.text(
                &key,
                10.5,
                text_color,
                text_x,
                y + 3.5,
                (rect.right() - text_x - 48.0).max(8.0),
                16.0,
                true,
                false,
            );
            if !value.is_empty() {
                let width = g.measure(&value, 9.5, true, false);
                g.text(
                    &value,
                    9.5,
                    pal.subtle,
                    rect.right() - width - 4.0,
                    y + 4.5,
                    width + 2.0,
                    15.0,
                    true,
                    false,
                );
            }
            self.rows.push(Row { rect, key, value });
        }
        y + ROW_H
    }

    pub fn hover_at(&mut self, x: f32, y: f32) -> Option<usize> {
        let index = self.rows.iter().position(|row| row.rect.contains(x, y));
        self.hover = index.map(|index| self.rows[index].rect);
        index
    }

    pub fn wheel(&mut self, notches: f32) {
        self.scroll = (self.scroll - notches * 46.0).clamp(0.0, self.max_scroll);
    }

    /// Copy the token under the pointer. Returns the copied text.
    pub fn click(&mut self, x: f32, y: f32) -> Option<String> {
        let row = self.rows.iter().find(|row| row.rect.contains(x, y))?;
        let text = if row.value.is_empty() {
            row.key.clone()
        } else {
            format!("{}: {}", row.key, row.value)
        };
        platform::clipboard_set(&text);
        Some(text)
    }
}

impl Default for Inspector {
    fn default() -> Self {
        Self::new()
    }
}

fn color_hex(color: Color) -> String {
    format!(
        "#{:02X}{:02X}{:02X}",
        (color.r * 255.0).round() as u8,
        (color.g * 255.0).round() as u8,
        (color.b * 255.0).round() as u8
    )
}

fn shell_tokens(shell: &theme::Shell) -> Vec<(&'static str, Color)> {
    vec![
        ("shell.window_bg", shell.window_bg),
        ("shell.sidebar_bg", shell.sidebar_bg),
        ("shell.toolbar_bg", shell.toolbar_bg),
        ("shell.border", shell.border),
        ("shell.text", shell.text),
        ("shell.muted", shell.muted),
        ("shell.subtle", shell.subtle),
        ("shell.accent", shell.accent),
        ("shell.accent_soft", shell.accent_soft),
        ("shell.hover", shell.hover),
        ("shell.pressed", shell.pressed),
        ("shell.current", shell.current),
        ("shell.ink", shell.ink),
    ]
}

fn editor_tokens(editor: &theme::Editor) -> Vec<(&'static str, Color)> {
    vec![
        ("editor.background", editor.background),
        ("editor.text", editor.text),
        ("editor.bold", editor.bold),
        ("editor.emphasis", editor.emphasis),
        ("editor.caret", editor.caret),
        ("editor.selection", editor.selection),
        ("editor.syntax", editor.syntax),
        ("editor.code", editor.code),
        ("editor.code_bg", editor.code_bg),
        ("editor.code_comment", editor.code_comment),
        ("editor.code_keyword", editor.code_keyword),
        ("editor.code_string", editor.code_string),
        ("editor.code_number", editor.code_number),
        ("editor.link", editor.link),
        ("editor.card_bg", editor.card_bg),
        ("editor.card_border", editor.card_border),
        ("editor.rule", editor.rule),
        ("editor.image", editor.image),
        ("editor.bullet", editor.bullet),
        ("editor.quote_bar", editor.quote_bar),
        ("editor.quote_bg", editor.quote_bg),
        ("editor.table_header_bg", editor.table_header_bg),
        ("editor.table_rule", editor.table_rule),
        ("editor.strike", editor.strike),
        ("editor.scroll_track", editor.scroll_track),
        ("editor.scroll_thumb", editor.scroll_thumb),
        ("editor.scroll_thumb_active", editor.scroll_thumb_active),
    ]
}
