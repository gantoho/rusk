//! A backend-neutral display list for the editing surface.
//!
//! The shell no longer decides *what* the editor looks like: this module walks
//! the rendered lines, wraps, block spans, selection and find matches and emits
//! plain shapes (rectangles, lines, styled text, images) plus the hit boxes for
//! tasks, fence badges and links. Any renderer — Direct2D, iced, a test canvas —
//! only has to replay [`Frame::shapes`] in order.
//!
//! Coordinates are window DIPs, exactly as the caller's viewport.

use std::path::PathBuf;

use core::markdown::InlineStyle;
use core::{Selection, ViewMode};

use crate::geometry::{Face, TextMeasure, face_for, font_for, line_x, row_x};
use crate::palette::Palette;
use crate::render::{
    CodeTone, Kind, Line, Rows, Tone, Visual, VisualKind, line_index, table_cell_starts, text_width,
};

/// An axis-aligned rectangle in DIPs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[must_use]
    pub fn right(self) -> f32 {
        self.x + self.w
    }

    #[must_use]
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    #[must_use]
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

/// One drawable primitive. The list is ordered back to front.
#[derive(Clone, Debug)]
pub enum Shape {
    /// A (optionally rounded) filled rectangle. `radius == 0` is a plain fill.
    Fill {
        rect: Rect,
        radius: f32,
        color: theme::Color,
    },
    /// A hairline border around a rounded rectangle.
    Stroke {
        rect: Rect,
        radius: f32,
        width: f32,
        color: theme::Color,
    },
    /// A straight segment.
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width: f32,
        color: theme::Color,
    },
    /// Text drawn inside `rect`; `max_w` bounds layout, `h` bounds the face box.
    Text {
        text: String,
        rect: Rect,
        size: f32,
        bold: bool,
        italic: bool,
        face: Face,
        color: theme::Color,
    },
    /// A decoded image drawn into `rect`.
    Image { path: PathBuf, rect: Rect },
}

/// Clickable boxes discovered while painting.
#[derive(Clone, Debug, Default)]
pub struct Hits {
    /// Task checkbox boxes and the source offset of their marker.
    pub tasks: Vec<(Rect, usize)>,
    /// Fence-language badges and the source range of the language, so a click
    /// can select the name for retyping without scrolling.
    pub langs: Vec<(Rect, std::ops::Range<usize>)>,
    /// Link underline boxes.
    pub links: Vec<Rect>,
}

/// The complete content drawing for one frame.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub shapes: Vec<Shape>,
    pub hits: Hits,
}

/// Everything the frame builder reads.
pub struct Editor<'a> {
    pub lines: &'a [Line],
    pub rows: &'a Rows,
    pub visuals: &'a [Visual],
    pub card_fences: &'a [usize],
    pub palette: &'a Palette,
    pub content: Rect,
    pub editor: Rect,
    /// Window Y of the first content row (already includes padding and scroll).
    pub top: f32,
    pub base: f32,
    pub line_height: f32,
    /// The card corner radius; quote bands derive theirs from it the way the
    /// iced widget does: `(card_radius * 0.5).max(2.0)`.
    pub card_radius: f32,
    pub mode: ViewMode,
    pub selection: Selection,
    pub focus: bool,
    pub pointer: (f32, f32),
    pub matches: &'a [(usize, usize)],
    /// Index into `matches` of the current hit, or `usize::MAX`.
    pub current_match: usize,
    pub measure: &'a mut dyn TextMeasure,
}

/// Build the display list and hit boxes for the editor content.
pub fn editor(input: Editor<'_>) -> Frame {
    let Editor {
        lines,
        rows,
        visuals,
        card_fences,
        palette,
        content,
        editor: view,
        top,
        base,
        line_height,
        card_radius,
        mode,
        selection,
        focus,
        pointer,
        matches,
        current_match,
        measure,
    } = input;
    let mut frame = Frame {
        shapes: visuals_of(
            palette,
            lines,
            rows,
            visuals,
            card_fences,
            content,
            top,
            view,
            line_height,
            card_radius,
            &mut *measure,
        ),
        hits: Hits::default(),
    };

    // A subtle tint behind the caret's own visual row, like the iced editor.
    // Unlike the block decorations, it spans the whole editor row: it marks the
    // active line rather than an object, so it runs past the prose column.
    if focus && selection.is_caret() && !lines.is_empty() {
        let head = selection.head;
        let index = line_index(lines, head);
        if let Some(line) = lines.get(index) {
            let display = line.source_to_display(head);
            let row = rows.row_of(index, display);
            if let Some(row) = rows.rows.get(row) {
                let y = top + row.top + row.text_top;
                if y + line.text_h >= view.y && y <= view.bottom() {
                    let mut color = palette.selection;
                    color.a *= 0.3;
                    frame.shapes.push(Shape::Fill {
                        rect: Rect::new(view.x, y, view.w, line.text_h),
                        radius: 0.0,
                        color,
                    });
                }
            }
        }
    }

    // Inline-code and math chips sit under the selection highlight. A card's
    // own rows are already tinted as code, so the iced editor skips runs that
    // fall inside a code/front-matter/math card; otherwise a revealed fence
    // row paints an inline-code chip over its backticks. The card lines are
    // folded into one bitmap up front: testing every run against every visual
    // would be rows × visuals per frame.
    let mut in_card = vec![false; lines.len()];
    for visual in visuals {
        if matches!(
            visual.kind,
            VisualKind::Code | VisualKind::FrontMatter | VisualKind::Math
        ) {
            for index in visual.from..=visual.to {
                if let Some(flag) = in_card.get_mut(index) {
                    *flag = true;
                }
            }
        }
    }
    for row in &rows.rows {
        let line = &lines[row.line];
        if line.runs.is_empty() || (line.kind == Kind::ImageTag && line.image.is_some()) {
            continue;
        }
        let y = top + row.top + row.text_top;
        if y + line.text_h < view.y - 4.0 || y > view.bottom() + 4.0 {
            continue;
        }
        let (size, _, bold) = font_for(mode, line, content.w, base);
        let inset = crate::geometry::row_inset(measure, mode, line, row.indent, content.w, base);
        let from = row.display.start.min(line.text.len());
        let to = row.display.end.min(line.text.len());
        let mut x = content.x + inset;
        let mut cursor = from;
        for run in &line.runs {
            let run_start = run.start.max(from);
            let run_end = run.end.min(to);
            if run_end <= cursor || run_start >= to {
                continue;
            }
            if run_start > cursor {
                x += measure.width(&line.text[cursor..run_start], size, bold, false);
                cursor = run_start;
            }
            let text = &line.text[cursor..run_end];
            let run_bold =
                bold || run.style.bold || matches!(run.tone, Tone::TableHeader { wide: false });
            let width = measure.width(text, size, run_bold, run.italic_face());
            if mode == ViewMode::Projection && run.style.highlight && !in_card[row.line] {
                frame.shapes.push(Shape::Fill {
                    rect: Rect::new(x - 1.0, y + 1.0, width + 2.0, (line.text_h - 2.0).max(1.0)),
                    radius: 2.0,
                    color: palette.highlight,
                });
            }
            if (run.style.code || run.style.math) && !in_card[row.line] {
                frame.shapes.push(Shape::Fill {
                    rect: Rect::new(x - 2.0, y + 1.0, width + 4.0, (line.text_h - 2.0).max(1.0)),
                    radius: 3.0,
                    color: palette.inline_code_bg,
                });
            }
            x += width;
            cursor = run_end;
        }
    }

    // Find matches sit under the selection highlight, like the code chips;
    // the iced widget draws them before the selection so an active selection
    // covers its own matches. The current hit also gets a caret-coloured
    // outline so it stands out beyond opacity.
    for (match_index, &(start, end)) in matches.iter().enumerate() {
        let first = line_index(lines, start);
        let last = line_index(lines, end.saturating_sub(1).max(start));
        for (index, line) in lines
            .iter()
            .enumerate()
            .take(last.min(lines.len().saturating_sub(1)) + 1)
            .skip(first)
        {
            if line.text.is_empty() || (line.kind == Kind::ImageTag && line.image.is_some()) {
                continue;
            }
            let a = start.max(line.start);
            let b = end.min(line.end);
            if a >= b {
                continue;
            }
            let display = line.source_range_to_display(&(a..b));
            let color = if match_index == current_match {
                palette.find_current
            } else {
                palette.find_match
            };
            for row in rows.of(index) {
                let y = top + row.top + row.text_top;
                if y + line.text_h < view.y - 4.0 || y > view.bottom() + 4.0 {
                    continue;
                }
                let from = display.start.max(row.display.start).min(row.display.end);
                let to = display.end.min(row.display.end).max(from);
                if to <= from {
                    continue;
                }
                let inset =
                    crate::geometry::row_inset(measure, mode, line, row.indent, content.w, base);
                let x1 = content.x
                    + inset
                    + row_x(
                        measure,
                        mode,
                        line,
                        row.display.start,
                        from,
                        content.w,
                        base,
                    );
                let x2 = content.x
                    + inset
                    + row_x(measure, mode, line, row.display.start, to, content.w, base);
                if x2 > x1 {
                    // The text engine's highlight rects span the full line
                    // height, with no vertical inset.
                    let rect = Rect::new(x1, y, x2 - x1, line.text_h);
                    frame.shapes.push(Shape::Fill {
                        rect,
                        radius: 2.0,
                        color,
                    });
                    if match_index == current_match {
                        frame.shapes.push(Shape::Stroke {
                            rect,
                            radius: 2.0,
                            width: 1.0,
                            color: palette.caret,
                        });
                    }
                }
            }
        }
    }

    // Selection rectangles.
    if !selection.is_empty() {
        let first = line_index(lines, selection.start());
        let last = line_index(lines, selection.end().saturating_sub(1));
        for (index, line) in lines.iter().enumerate().take(last + 1).skip(first) {
            if line.kind == Kind::ImageTag && line.image.is_some() {
                continue;
            }
            let start = selection.start().max(line.start).min(line.end);
            let end = selection.end().min(line.end).max(start);
            if line.text.is_empty() {
                if selection.start() <= line.start
                    && selection.end() >= line.end
                    && let Some(row) = rows.of(index).first()
                {
                    let y = top + row.top + row.text_top;
                    frame.shapes.push(Shape::Fill {
                        rect: Rect::new(content.x, y, 4.0, line.text_h),
                        radius: 2.0,
                        color: palette.selection,
                    });
                }
                continue;
            }
            let display = line.source_range_to_display(&(start..end));
            for row in rows.of(index) {
                let y = top + row.top + row.text_top;
                if y + line.text_h < view.y - 4.0 || y > view.bottom() + 4.0 {
                    continue;
                }
                let from = display.start.max(row.display.start).min(row.display.end);
                let to = display.end.min(row.display.end).max(from);
                if to <= from {
                    continue;
                }
                let inset =
                    crate::geometry::row_inset(measure, mode, line, row.indent, content.w, base);
                let x1 = content.x
                    + inset
                    + row_x(
                        measure,
                        mode,
                        line,
                        row.display.start,
                        from,
                        content.w,
                        base,
                    );
                let x2 = content.x
                    + inset
                    + row_x(measure, mode, line, row.display.start, to, content.w, base);
                if x2 > x1 {
                    // The engine's selection rects are as tall as the line
                    // itself; the previous 3 px inset shrank every highlight
                    // below what the iced renderer draws.
                    frame.shapes.push(Shape::Fill {
                        rect: Rect::new(x1, y, x2 - x1, line.text_h),
                        radius: 2.0,
                        color: palette.selection,
                    });
                }
            }
        }
    }

    // Text rows and the extras painted on top.
    for (row_index, row) in rows.rows.iter().enumerate() {
        let y = top + row.top;
        if y + row.height < view.y - 4.0 || y > view.bottom() + 4.0 {
            continue;
        }
        let line = &lines[row.line];
        let first = rows
            .spans
            .get(row.line)
            .is_some_and(|span| span.0 == row_index);
        let (size, _, bold) = font_for(mode, line, content.w, base);
        let inset = crate::geometry::row_inset(measure, mode, line, row.indent, content.w, base);
        let base_color = if mode == ViewMode::Source {
            palette.text
        } else {
            line_color(palette, line.kind, line.kind.level())
        };
        // An idle setext underline is a thin rule hugging the heading text
        // above, the way the marks read once the line has become a heading.
        if mode == ViewMode::Projection
            && line.underline.is_some()
            && line.text.is_empty()
            && let Some(above) = row_index.checked_sub(1).map(|index| &rows.rows[index])
            && above.line < row.line
        {
            let heading = &lines[above.line];
            let level = line.underline.unwrap_or(1);
            let (heading_size, _, heading_bold) = font_for(mode, heading, content.w, base);
            let heading_inset =
                crate::geometry::row_inset(measure, mode, heading, above.indent, content.w, base);
            let width = measure
                .width(heading.text.trim_end(), heading_size, heading_bold, false)
                .min(content.w - heading_inset)
                .max(1.0);
            let mut color = palette.heading[(level.clamp(1, 6) as usize) - 1];
            color.a *= 0.55;
            frame.shapes.push(Shape::Fill {
                rect: Rect::new(content.x + heading_inset, y + 1.5, width, 1.5),
                radius: 0.0,
                color,
            });
        }
        let ty = y + row.text_top;
        let (gy, gh) = crate::geometry::glyph_box(ty, line.text_h, size);
        // Body text is centred inside the line box, and the glyph box only
        // inflates for faces taller than the line. The reference engine lays a
        // row out once around its tallest run, so one baseline is shared.
        //
        // Headings are the exception: the iced shell paints them with a
        // centred text overlay instead of the engine, so they keep the plain
        // face-based shift.
        let shift = if line.kind.level().is_some() {
            // Headings are drawn over the row rather than inside its line
            // box, so the inflated glyph box must not lift them: the shift is
            // measured from the row's own top, and it follows the fonts the
            // line's text actually uses.
            measure.heading_shift(&line.text, size, line.text_h, ty) + (ty - gy)
        } else {
            measure.baseline_shift_for(&line.text, size, line.text_h)
        };
        let mut gy = gy + shift;
        // A task box is drawn on a taller face, and the iced engine puts every
        // run of a line on the tallest run's baseline. Without this the whole
        // row (box and text alike) sat one DIP above the reference.
        if mode == ViewMode::Projection
            && line.task_range.as_ref().is_some_and(|range| {
                row.display.start <= range.start && range.start < row.display.end
            })
        {
            let mono = measure.baseline_shift_face(size, line.text_h, Face::Mono);
            let symbol = measure.baseline_shift_face(size, line.text_h, Face::Symbol);
            gy += (symbol - mono).max(0.0);
        }
        let from = row.display.start.min(line.text.len());
        // A rendered HTML image shows only its bitmap: the tag itself is the
        // fallback caption and must stay hidden until it fails to load.
        let to = if line.kind == Kind::ImageTag && line.image.is_some() {
            from
        } else {
            row.display.end.min(line.text.len())
        };
        // An image caption sits centred under its bitmap, unless the item
        // carries a bullet that must stay on the left margin.
        let caption_shift = if mode == ViewMode::Projection
            && line.kind == Kind::Image
            && !line.runs.iter().any(|run| run.tone == Tone::Bullet)
        {
            let width = measure.width(&line.text[from..to], size, bold, false);
            ((content.w - inset - width) * 0.5).max(0.0)
        } else {
            0.0
        };
        // A table's columns sit on a character grid: each cell's text starts at
        // the slot its padding reserved, so a CJK glyph advancing a hair
        // narrower than two cells can never drift the column rules apart.
        let grid =
            (mode == ViewMode::Projection && line.kind == Kind::Table && !line.runs.is_empty())
                .then(|| {
                    let cells = table_cell_starts(line);
                    let origin = text_width(&line.text[..row.indent.min(line.text.len())]) as f32;
                    let cell = crate::geometry::cell_px(measure, size);
                    (cells, origin, cell)
                });
        if mode == ViewMode::Source || line.runs.is_empty() {
            // An idle setext underline row holds no text: the rule above is the
            // whole rendering, so nothing is drawn for the empty display.
            if !(line.underline.is_some() && line.text.is_empty()) {
                frame.shapes.push(Shape::Text {
                    text: line.text[from..to].to_owned(),
                    rect: Rect::new(
                        content.x + inset + caption_shift,
                        gy,
                        (content.w - inset - caption_shift).max(1.0),
                        gh,
                    ),
                    size,
                    bold,
                    italic: false,
                    face: Face::Mono,
                    color: base_color,
                });
            }
        } else {
            // Runs are drawn one `DrawText` call each, and the fallback faces
            // of a mixed row have a taller ascent than the mono face. The
            // reference engine shapes the row once, so its runs all sit on
            // the tallest run's baseline; move each one there.
            let mixed = !line.text.is_ascii();
            let mut x = content.x + inset + caption_shift;
            let mut cursor = from;
            let snap = |at: usize, x: &mut f32| {
                if let Some((cells, origin, cell)) = &grid
                    && cells.contains(&at)
                {
                    *x = content.x + inset + (text_width(&line.text[..at]) as f32 - origin) * cell;
                }
            };
            snap(cursor, &mut x);
            for run in &line.runs {
                let run_start = run.start.max(from);
                let run_end = run.end.min(to);
                if run_end <= cursor || run_start >= to {
                    continue;
                }
                // A styled run (bold, code, a header cell) can start exactly at
                // a cell boundary with no plain gap before it; anchor it to the
                // grid as well, or a preceding wide cell drifts it left.
                snap(cursor, &mut x);
                if run_start > cursor {
                    let text = &line.text[cursor..run_start];
                    let width = measure.width(text, size, bold, false);
                    let dy = if mixed {
                        measure.row_run_shift(&line.text, text, size, bold, false)
                    } else {
                        0.0
                    };
                    frame.shapes.push(Shape::Text {
                        text: text.to_owned(),
                        rect: Rect::new(x, gy + dy, width + 2.0, gh),
                        size,
                        bold,
                        italic: false,
                        face: Face::Mono,
                        color: base_color,
                    });
                    x += width;
                    cursor = run_start;
                    snap(cursor, &mut x);
                }
                let text = &line.text[cursor..run_end];
                let header = matches!(run.tone, Tone::TableHeader { wide: false });
                let run_bold = bold || run.style.bold || header;
                let italic = run.italic_face();
                let face = face_for(line, run);
                // A task marker draws on the symbol face, whose own
                // compensation already owns its vertical spot; only runs on
                // the row's own face take the shared-baseline move.
                let dy = if mixed && (text.is_ascii() || face == Face::Mono) {
                    measure.row_run_shift(&line.text, text, size, run_bold, italic)
                } else {
                    0.0
                };
                let run_gy = gy + dy;
                let width = measure.width_face(text, size, run_bold, italic, face);
                // Table column separators are vector rules (`table_grid`); the
                // glyphs remain in the display text only for caret mapping.
                if line.kind == Kind::Table && run.style.syntax && text.contains('│') {
                    x += width;
                    cursor = run_end;
                    continue;
                }
                let color = if mode == ViewMode::Projection && line.kind.level().is_some() {
                    // The iced renderer paints a heading as one scaled run in a
                    // single colour: the `#` markers and any inline emphasis are
                    // covered by that overlay, so they must not tint separately.
                    base_color
                } else {
                    match run.code {
                        Some(tone) => code_color(palette, tone),
                        None => match run.tone {
                            Tone::Bullet => palette.bullet,
                            Tone::Heading(level) => {
                                palette.heading[(level.clamp(1, 6) as usize) - 1]
                            }
                            // A double-width header keeps the regular face (its
                            // bold fallback would drift the grid), so it borrows
                            // the bold colour instead: the band alone is too weak
                            // an accent.
                            Tone::TableHeader { wide: true } => palette.bold,
                            _ => run_color(palette, run.style, base_color, header),
                        },
                    }
                };
                frame.shapes.push(Shape::Text {
                    text: text.to_owned(),
                    rect: Rect::new(x, run_gy, width + 2.0, gh),
                    size,
                    bold: run_bold,
                    italic,
                    face,
                    color,
                });
                if run.style.link && !run.style.code && !run.style.image {
                    // The iced engine measures its run boxes as 1.4 em tall and
                    // draws the link rule 2 DIP above their bottom, so the rule
                    // sits clear of the descenders. The row box is far taller
                    // than the run, so derive the same spot from the face.
                    let rect = Rect::new(x, run_gy + size * 1.4, width.max(1.0), 1.0);
                    // Hover and clicks belong to the label itself, not the thin
                    // rule: a 1 DIP target would be almost impossible to hit.
                    let hit = Rect::new(x, run_gy, width.max(1.0), gh);
                    let hovered = hit.contains(pointer.0, pointer.1);
                    let mut link = palette.link;
                    if !hovered {
                        link.a *= 0.7;
                    }
                    let height = if hovered { 2.0 } else { 1.0 };
                    frame.shapes.push(Shape::Fill {
                        rect: Rect::new(rect.x, rect.y, rect.w, height),
                        radius: 0.0,
                        color: link,
                    });
                    frame.hits.links.push(hit);
                }
                if run.style.strikethrough {
                    // Cross the x-height, not the baseline: 0.55 of the row
                    // box lands on the baseline and reads as an underline.
                    let mid = run_gy + size * 0.7 - 0.5;
                    frame.shapes.push(Shape::Fill {
                        rect: Rect::new(x, mid, width.max(1.0), 1.0),
                        radius: 0.0,
                        color: palette.strike,
                    });
                }
                x += width;
                cursor = run_end;
            }
            if cursor < to {
                snap(cursor, &mut x);
                let text = &line.text[cursor..to];
                let dy = if mixed {
                    measure.row_run_shift(&line.text, text, size, bold, false)
                } else {
                    0.0
                };
                // Every decoration and run stays inside the prose column; the
                // heading accent is the only mark allowed to spill past it.
                let right = content.right();
                frame.shapes.push(Shape::Text {
                    text: text.to_owned(),
                    rect: Rect::new(x, gy + dy, (right - x).max(1.0), gh),
                    size,
                    bold,
                    italic: false,
                    face: Face::Mono,
                    color: base_color,
                });
            }
        }
        if first {
            line_extras(&mut frame, measure, palette, line, ty, content.x);
        }
    }
    frame
}

/// Block decorations: code cards, quote bands, table grids, rules and images.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn visuals_of(
    palette: &Palette,
    lines: &[Line],
    rows: &Rows,
    visuals: &[Visual],
    card_fences: &[usize],
    content: Rect,
    top: f32,
    view: Rect,
    lh: f32,
    card_radius: f32,
    measure: &mut dyn TextMeasure,
) -> Vec<Shape> {
    let mut shapes = Vec::new();
    if visuals.is_empty() || lines.is_empty() {
        return shapes;
    }
    // Decorations live inside the prose column; only a heading's accent bar
    // may spill past it.
    let base_x = content.x;
    let base_w = content.w.max(0.0);
    let row_top = |index: usize| top + rows.rows.get(index).map_or(0.0, |row| row.top);
    let row_bottom =
        |index: usize| row_top(index) + rows.rows.get(index).map_or(0.0, |row| row.height);
    let span = |line: usize| rows.spans.get(line).copied().unwrap_or((0, 0));
    let line_top = |line: usize| row_top(span(line).0);
    let line_bottom = |line: usize| row_bottom(span(line).1);

    for visual in visuals {
        let from = visual.from.min(lines.len() - 1);
        let mut to = visual.to.min(lines.len() - 1).max(from);
        let y = line_top(from);
        // The closing fence row of a code block is blank; stop the card at the
        // last content line so the block does not end with a dead row.
        let mut footer = 0.0;
        if visual.kind == VisualKind::Code && to > from && card_fences.contains(&to) {
            to -= 1;
            footer = lh * 0.55;
        }
        let height = (line_bottom(to) - y + footer).max(lh);
        if height <= 0.0 || y + height < view.y || y > view.bottom() {
            continue;
        }
        // A code card with no language badge spends its whole opener row on
        // blank padding. Trim that row down to the footer height so an
        // unlabelled block has equal space above and below its code, exactly
        // like the iced editor.
        let mut y = y;
        let mut height = height;
        if visual.kind == VisualKind::Code
            && footer > 0.0
            && lines.get(from).is_some_and(|line| line.fence_headerless)
        {
            let trim = (lh - footer).max(0.0);
            y += trim;
            height -= trim;
        }

        // A card or rule nested in a quote is inset past the quote's rules.
        let quote_depth = if matches!(visual.kind, VisualKind::Quote(_)) {
            0
        } else {
            visuals
                .iter()
                .filter_map(|other| match other.kind {
                    VisualKind::Quote(depth)
                        if line_top(other.from) <= y + 0.5 && y < line_bottom(other.to) =>
                    {
                        Some(depth)
                    }
                    _ => None,
                })
                .max()
                .unwrap_or(0)
        };
        let inset = (quote_depth as f32 * 6.0).min(8.0);
        let card_x = base_x + inset;
        let mut card_w = (base_w - inset).max(0.0);
        if visual.kind == VisualKind::Table && (from..=to).all(|index| rows.of(index).len() <= 1) {
            // An unwrapped table may spend the card's side padding instead of
            // wrapping; widen the card so the rules and header band follow the
            // text out to its real end.
            for line in lines.iter().take(to + 1).skip(from) {
                if line.text.is_empty() {
                    continue;
                }
                // A table spans whole character cells, not the glyph advances,
                // so its card has to reach the grid's last column. It still
                // stops at the prose column's right edge.
                let width = if line.kind == Kind::Table {
                    text_width(&line.text) as f32 * crate::geometry::cell_px(measure, line.size)
                } else {
                    line_x(
                        measure,
                        ViewMode::Projection,
                        line,
                        line.text.len(),
                        content.w,
                        line.size,
                    )
                };
                card_w = card_w.max((content.x + width).min(content.right()) - card_x);
            }
        }

        match visual.kind {
            VisualKind::Code => {
                fill_card(
                    &mut shapes,
                    card_x,
                    y,
                    card_w,
                    height,
                    palette.card_bg,
                    palette,
                );
            }
            VisualKind::FrontMatter => {
                fill_card(
                    &mut shapes,
                    card_x,
                    y,
                    card_w,
                    height,
                    palette.card_bg,
                    palette,
                );
                // Metadata is not code: a short accent stripe marks the card.
                shapes.push(Shape::Fill {
                    rect: Rect::new(card_x + 1.0, y + 6.0, 2.5, (height - 12.0).max(1.0)),
                    radius: 1.5,
                    color: palette.accent,
                });
            }
            VisualKind::Table => {
                fill_card(
                    &mut shapes,
                    card_x,
                    y,
                    card_w,
                    height,
                    palette.card_bg,
                    palette,
                );

                // The band also covers the delimiter row below the header: that
                // row has to keep a display line of its own (one line per source
                // line), so without it the table shows a blank strip between the
                // header and the first row. The iced widget caps the band at two
                // rows, which is what a single-row header plus its delimiter is.
                let band = (height - 2.0).min(lh * 2.0).clamp(0.0, height);
                if band > 0.0 {
                    shapes.push(Shape::Fill {
                        rect: Rect::new(card_x + 1.0, y + 1.0, (card_w - 2.0).max(0.0), band),
                        radius: 7.0,
                        color: palette.table_header_bg,
                    });
                    // Square off the band's lower edge: only its top corners
                    // follow the card's radius.
                    if band > 8.0 {
                        shapes.push(Shape::Fill {
                            rect: Rect::new(
                                card_x + 1.0,
                                y + 1.0 + band - 8.0,
                                (card_w - 2.0).max(0.0),
                                8.0,
                            ),
                            radius: 0.0,
                            color: palette.table_header_bg,
                        });
                    }
                }

                // The `│` runs stay in the display text so the caret maps back
                // to the source, but they are drawn as vector rules instead:
                // glyph ink drifts with the fallback faces and stops short of
                // the row box, while these lines span the card and share one x.
                table_grid(
                    &mut shapes,
                    measure,
                    lines,
                    rows,
                    palette,
                    content,
                    from,
                    to,
                    card_x,
                    card_w,
                    y,
                    height,
                    top,
                );
            }
            VisualKind::TableRule => {
                shapes.push(Shape::Fill {
                    rect: Rect::new(
                        card_x + 14.0,
                        y + height * 0.5 - 0.5,
                        (card_w - 28.0).max(0.0),
                        1.0,
                    ),
                    radius: 0.0,
                    color: palette.table_rule,
                });
            }
            VisualKind::Quote(depth) => {
                // The iced widget rounds the band with half the card radius,
                // floored at 2: `(card_radius * 0.5).max(2.0)`.
                let radius = (card_radius * 0.5).max(2.0);
                shapes.push(Shape::Fill {
                    rect: Rect::new(card_x, y, card_w, height),
                    radius,
                    color: palette.quote_bg,
                });
                // One thin rule per nesting level; deeper rules fade a little.
                for level in 0..depth.max(1) {
                    let x = card_x + 2.0 + level as f32 * 6.5;
                    let mut color = palette.quote_bar;
                    color.a *= 0.82_f32.powi(level as i32);
                    shapes.push(Shape::Fill {
                        rect: Rect::new(x, y + radius * 0.5, 2.0, (height - radius).max(1.0)),
                        radius: 1.0,
                        color,
                    });
                }
            }
            VisualKind::Heading(level) => {
                // The accent bar is the one decoration allowed to sit outside
                // the prose column, flush with the margin.
                let index = (level.saturating_sub(1) as usize).min(5);
                let width = (5.0 - index as f32 * 0.6).max(2.0);
                shapes.push(Shape::Fill {
                    rect: Rect::new(
                        content.x - 12.0 + inset,
                        y + 3.0,
                        width,
                        (height - 6.0).max(1.0),
                    ),
                    radius: width * 0.5,
                    color: palette.heading[index],
                });
            }
            VisualKind::Math => {
                fill_card(
                    &mut shapes,
                    card_x,
                    y,
                    card_w,
                    height,
                    palette.code_bg,
                    palette,
                );
            }
            VisualKind::Image => {
                // Pictures sit directly in the prose column: no card, just a
                // centred bitmap with its caption row beneath.
                let Some(preview) = lines[from].image.as_ref() else {
                    continue;
                };
                if preview.width <= 0.0 || preview.height <= 0.0 {
                    continue;
                }
                let area_x = content.x;
                let area_y = y;
                let area_w = content.w.max(1.0);
                let area_h = (height - lh).max(1.0);
                if area_h <= 1.0 {
                    continue;
                }
                let scale = (area_w / preview.width).min(area_h / preview.height);
                let draw_w = preview.width * scale;
                let draw_h = preview.height * scale;
                shapes.push(Shape::Image {
                    path: preview.path.clone(),
                    rect: Rect::new(
                        area_x + (area_w - draw_w) * 0.5,
                        area_y + (area_h - draw_h) * 0.5,
                        draw_w,
                        draw_h,
                    ),
                });
            }
            VisualKind::Rule => {
                shapes.push(Shape::Fill {
                    rect: Rect::new(card_x, y + height * 0.5 - 0.5, card_w, 1.0),
                    radius: 0.0,
                    color: palette.rule,
                });
            }
        }
    }
    shapes
}

/// Draw a table's column and body-row rules as vector lines.
///
/// The separator runs stay in the display text so the caret maps back to the
/// source, but their glyphs are skipped. A column keeps one continuous line
/// while every visual row puts its separator at the same x; when a wrapped row
/// lands the separator elsewhere, the rule steps to that row's x instead of
/// cutting through the shifted text.
#[allow(clippy::too_many_arguments)]
fn table_grid(
    shapes: &mut Vec<Shape>,
    measure: &mut dyn TextMeasure,
    lines: &[Line],
    rows: &Rows,
    palette: &Palette,
    content: Rect,
    from: usize,
    to: usize,
    card_x: f32,
    card_w: f32,
    y: f32,
    height: f32,
    top: f32,
) {
    let last = to.min(lines.len().saturating_sub(1));
    if from > last {
        return;
    }
    // One open rule per column. Rows arrive in order, so an unchanged x
    // extends the rule downwards. A few DIP of drift (CJK headers advance a
    // hair narrower than the mono cells the padding used) averages out into one
    // straight line; a real jump — a wrapped row putting the separator in a new
    // place — closes the rule and starts a step at that row.
    const MERGE: f32 = 4.0;
    #[derive(Clone)]
    struct Rule {
        x: f32,
        top: f32,
        bottom: f32,
        weight: f32,
    }
    let mut open: Vec<Option<Rule>> = Vec::new();
    let mut segments: Vec<(f32, f32, f32)> = Vec::new();
    for row in &rows.rows {
        if row.line < from || row.line > last {
            continue;
        }
        let line = &lines[row.line];
        if line.kind != Kind::Table {
            continue;
        }
        let row_top = top + row.top;
        let row_bottom = row_top + row.height;
        if line.text.is_empty() {
            // The delimiter row has no separators of its own, but the rules
            // must run straight through it.
            for rule in open.iter_mut().flatten() {
                rule.bottom = row_bottom;
            }
            continue;
        }
        // Number the separators across the whole display line: a wrapped row
        // only holds a later slice of them, so a per-row counter would fold
        // several columns into one.
        let inset = crate::geometry::row_inset(
            measure,
            ViewMode::Projection,
            line,
            row.indent,
            content.w,
            line.size,
        );
        let mut present: Vec<(usize, f32)> = Vec::new();
        let mut column = 0usize;
        // The separator run is `" │ "`: its rule sits one and a half cells into
        // the run. Anchoring to the *grid* start of the next cell instead of
        // measuring back from the previous cell's text keeps every row on one
        // straight line even when a CJK glyph advances narrower than its cells.
        let cell = crate::geometry::cell_px(measure, line.size);
        for run in &line.runs {
            let text = &line.text[run.start..run.end];
            if !(run.style.syntax && text.contains('│')) {
                continue;
            }
            let index = column;
            column += 1;
            if run.start < row.display.start || run.end > row.display.end {
                continue;
            }
            let end = row_x(
                measure,
                ViewMode::Projection,
                line,
                row.display.start,
                run.end,
                content.w,
                line.size,
            );
            present.push((index, (content.x + inset + end - cell * 1.5).floor()));
        }
        if open.len() < column {
            open.resize(column, None);
        }
        // Columns missing from this row let their rule run on through it.
        for (index, rule) in open.iter_mut().enumerate() {
            if rule.is_none() || present.iter().any(|(present, _)| *present == index) {
                continue;
            }
            if let Some(rule) = rule {
                rule.bottom = row_bottom;
            }
        }
        for (index, x) in present {
            let aligned = matches!(&open[index], Some(rule) if (rule.x - x).abs() <= MERGE);
            if aligned {
                if let Some(rule) = &mut open[index] {
                    rule.x = (rule.x * rule.weight + x) / (rule.weight + 1.0);
                    rule.weight += 1.0;
                    rule.bottom = row_bottom;
                }
            } else {
                if let Some(rule) = open[index].take() {
                    segments.push((rule.x, rule.top, rule.bottom));
                }
                open[index] = Some(Rule {
                    x,
                    top: row_top,
                    bottom: row_bottom,
                    weight: 1.0,
                });
            }
        }
    }
    segments.extend(
        open.into_iter()
            .flatten()
            .map(|rule| (rule.x, rule.top, rule.bottom)),
    );

    let rule = palette.table_rule;
    let grid_top = y + 2.0;
    let grid_bottom = y + height - 2.0;
    // A wrapped row's separators may land outside the card; a rule floating in
    // the page margin is worse than a clipped grid, so keep them inside the
    // card, which itself stops at the prose column.
    let left = card_x;
    let right = (card_x + card_w).min(content.right());
    for (x, top, bottom) in segments {
        if x < left || x > right {
            continue;
        }
        let top = top.max(grid_top);
        let bottom = bottom.min(grid_bottom);
        if bottom - top < 1.0 {
            continue;
        }
        shapes.push(Shape::Fill {
            rect: Rect::new(x, top, 1.0, bottom - top),
            radius: 0.0,
            color: rule,
        });
    }
}

/// The fence-language badge that sits on top of text, plus the task checkbox's
/// clickable box (the box glyph itself is drawn by the run pass).
fn line_extras(
    frame: &mut Frame,
    measure: &mut dyn TextMeasure,
    palette: &Palette,
    line: &Line,
    y: f32,
    x0: f32,
) {
    if let Some(language) = &line.fence_lang {
        // The badge sits just inside the card's top-left, in the blank fence
        // row. The card starts at the prose column's left edge.
        let inset = (line.quote_depth as f32 * 6.0).min(8.0);
        let card_x = x0 + inset;
        let label = language.as_str();
        let font_size = (line.size * 0.78).round();
        // The iced widget sizes the chip from the 0.62 em label estimate and
        // only measures the face to centre the glyphs inside it, and it draws
        // the label on the monospace face (`ui.font`), not the UI face.
        let text_w = measure.width(label, font_size, false, false);
        let chip_h = (line.text_h - 8.0).max(15.0);
        let chip_w = crate::geometry::label_width(label, font_size) + 12.0;
        let bx = card_x + 7.0;
        let by = y + 4.0;
        frame.shapes.push(Shape::Fill {
            rect: Rect::new(bx, by, chip_w, chip_h),
            radius: 4.0,
            color: palette.code_bg,
        });
        frame.shapes.push(Shape::Stroke {
            rect: Rect::new(bx, by, chip_w, chip_h),
            radius: 4.0,
            width: 1.0,
            color: palette.card_border,
        });
        // The iced widget centres the label's typographic box in the chip, so
        // start from a box `font_size` tall around the chip's middle and let
        // the backend move the baseline.
        let dy = measure.baseline_shift_for(label, font_size, font_size);
        frame.shapes.push(Shape::Text {
            text: label.to_owned(),
            rect: Rect::new(
                bx + (chip_w - text_w) * 0.5,
                by + (chip_h - font_size) * 0.5 + dy,
                text_w + 2.0,
                font_size * 1.4,
            ),
            size: font_size,
            bold: false,
            italic: false,
            face: Face::Mono,
            color: palette.code_text,
        });
        if let Some(range) = &line.fence_range {
            frame
                .hits
                .langs
                .push((Rect::new(bx, by, chip_w, chip_h), range.clone()));
        }
    }
    let (Some(_), Some(range)) = (line.task, line.task_range.clone()) else {
        return;
    };
    let bold = line.kind.is_bold();
    let start = range.start.min(line.text.len());
    let prefix = &line.text[..start];
    let prefix_width = measure.width(prefix, line.size, bold, false);
    let marker = &line.text[start..range.end.min(line.text.len())];
    // The box glyph itself is drawn by the run pass in the symbol face, so its
    // advance has to be measured there too: `☐` and `☑` share a width in that
    // face, which keeps the rest of the line from shifting when an item is
    // toggled.
    let marker_width = measure.width_face(
        marker,
        line.size,
        bold,
        false,
        crate::geometry::Face::Symbol,
    );
    let bx = x0 + prefix_width;
    // The checkbox glyph is a structural prefix, and `display_to_source`
    // deliberately snaps prefixes to their end so the caret cannot sit inside.
    // A click still has to name the marker's first byte, which the line
    // carries separately from its display range.
    let at = line
        .task_source
        .as_ref()
        .map_or_else(|| line.display_to_source(start), |source| source.start);
    frame
        .hits
        .tasks
        .push((Rect::new(bx, y, marker_width, line.text_h), at));
}

fn fill_card(
    shapes: &mut Vec<Shape>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    bg: theme::Color,
    palette: &Palette,
) {
    shapes.push(Shape::Fill {
        rect: Rect::new(x, y, w, h),
        radius: 8.0,
        color: bg,
    });
    shapes.push(Shape::Stroke {
        rect: Rect::new(x, y, w, h),
        radius: 8.0,
        width: 1.0,
        color: palette.card_border,
    });
}

fn line_color(palette: &Palette, kind: Kind, level: Option<u8>) -> theme::Color {
    match kind {
        Kind::Heading(_) => {
            let index = level.unwrap_or(1).clamp(1, 6) as usize - 1;
            palette.heading[index]
        }
        // Code, metadata and quote bodies use the editor's default text
        // colour, like the iced engine; only highlighted tokens tint.
        Kind::Code | Kind::Meta | Kind::Quote => palette.text,
        Kind::Rule => palette.rule,
        Kind::Table | Kind::List | Kind::Body => palette.text,
        Kind::Image => palette.image,
        Kind::ImageTag => palette.text,
    }
}

fn run_color(
    palette: &Palette,
    style: InlineStyle,
    base: theme::Color,
    header: bool,
) -> theme::Color {
    if style.syntax {
        palette.syntax
    } else if style.image {
        // An image (and its `[image] ` placeholder) borrows the editor's own
        // image colour; the iced `format_style` checks `style.image` before
        // every other inline class.
        palette.image
    } else if style.code {
        palette.inline_code
    } else if style.link {
        palette.link
    } else if style.math {
        // Math keeps the italic face but is tinted like inline code — the iced
        // renderer returns `color: Some(ui.editor.code)` for it.
        palette.inline_code
    } else if style.footnote {
        // A footnote is a jump to its definition, so it borrows the link
        // colour; the superscript glyph already marks it.
        palette.link
    } else if !header && style.italic {
        // Slanted on the italic face and tinted so it stays visible next to
        // upright prose.
        palette.emphasis
    } else if !header && style.bold {
        // A monospace face often lacks a real bold weight, so brighten it too.
        palette.bold
    } else {
        base
    }
}

fn code_color(palette: &Palette, tone: CodeTone) -> theme::Color {
    match tone {
        CodeTone::Comment => palette.code_comment,
        CodeTone::Keyword => palette.code_keyword,
        CodeTone::String => palette.code_string,
        CodeTone::Number => palette.code_number,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{ImageSizing, NoImages, Wrap, build, rows};
    use core::Document;
    use std::path::Path;

    /// A deterministic monospace stand-in; no font stack involved.
    struct Mono;

    impl TextMeasure for Mono {
        fn width(&mut self, text: &str, size: f32, _bold: bool, _italic: bool) -> f32 {
            text.chars()
                .map(|ch| if ch.is_ascii() { size * 0.62 } else { size })
                .sum()
        }

        fn hit(
            &mut self,
            text: &str,
            size: f32,
            _bold: bool,
            _italic: bool,
            _width: f32,
            x: f32,
        ) -> (usize, bool) {
            let mut left = 0.0;
            for (byte, ch) in text.char_indices() {
                let w = if ch.is_ascii() { size * 0.62 } else { size };
                if x < left + w * 0.5 {
                    return (byte, false);
                }
                if x < left + w {
                    return (byte, true);
                }
                left += w;
            }
            (text.len(), false)
        }
    }

    fn rich_frame() -> (Frame, &'static str) {
        let source = "# Title\n\n> quoted\n\n- [x] done\n\n```rust\nfn main() {}\n```\n\n\
                      | a | b |\n|---|---|\n| 1 | 2 |\n";
        let mut doc = Document::from_text(source);
        doc.set_selection(Selection::caret(0));
        let theme = theme::LoadedTheme::builtin().theme;
        let rendered = build(&mut doc, &theme, &NoImages);
        let rows = rows(
            &rendered.lines,
            Wrap {
                cols: 60.0,
                wide: 2.0,
                table_cols: 0.0,
            },
        );
        let palette = crate::palette::resolve(&theme);
        let frame = editor(Editor {
            lines: &rendered.lines,
            rows: &rows,
            visuals: &rendered.visuals,
            card_fences: &rendered.card_fences,
            palette: &palette,
            content: Rect::new(40.0, 80.0, 600.0, 900.0),
            editor: Rect::new(0.0, 60.0, 800.0, 940.0),
            top: 92.0,
            base: 15.0,
            line_height: 24.0,
            card_radius: 12.0,
            mode: ViewMode::Projection,
            selection: doc.selection(),
            focus: true,
            pointer: (0.0, 0.0),
            matches: &[],
            current_match: usize::MAX,
            measure: &mut Mono,
        });
        (frame, source)
    }

    #[test]
    fn a_rich_document_paints_cards_text_and_hits() {
        let (frame, _) = rich_frame();
        assert!(!frame.shapes.is_empty());
        assert!(
            frame
                .shapes
                .iter()
                .any(|shape| matches!(shape, Shape::Text { .. }))
        );
        assert!(!frame.hits.tasks.is_empty());
        assert!(!frame.hits.langs.is_empty());
    }

    /// Reports one fixed size for any path, so a real asset can supply the
    /// preview without any decoder.
    struct FixedImages;

    impl ImageSizing for FixedImages {
        fn size(&self, _path: &Path) -> Option<(u32, u32)> {
            Some((600, 300))
        }
    }

    fn image_frame(source: &str, images: &dyn ImageSizing) -> (Frame, crate::render::Rendered) {
        frame_at(source, source.len(), images)
    }

    fn frame_at(
        source: &str,
        caret: usize,
        images: &dyn ImageSizing,
    ) -> (Frame, crate::render::Rendered) {
        let mut doc = Document::from_text(source);
        doc.set_selection(Selection::caret(caret));
        let theme = theme::LoadedTheme::builtin().theme;
        let rendered = build(&mut doc, &theme, images);
        let rows = rows(
            &rendered.lines,
            Wrap {
                cols: 60.0,
                wide: 2.0,
                table_cols: 0.0,
            },
        );
        let palette = crate::palette::resolve(&theme);
        let frame = editor(Editor {
            lines: &rendered.lines,
            rows: &rows,
            visuals: &rendered.visuals,
            card_fences: &rendered.card_fences,
            palette: &palette,
            content: Rect::new(40.0, 80.0, 600.0, 900.0),
            editor: Rect::new(0.0, 60.0, 800.0, 940.0),
            top: 92.0,
            base: 15.0,
            line_height: 24.0,
            card_radius: 12.0,
            mode: ViewMode::Projection,
            selection: doc.selection(),
            focus: true,
            pointer: (0.0, 0.0),
            matches: &[],
            current_match: usize::MAX,
            measure: &mut Mono,
        });
        (frame, rendered)
    }

    #[test]
    fn a_live_html_image_hides_its_tag_and_a_dead_one_shows_it() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../samples/assets/cover.png"
        );
        let source = format!("<img src=\"{path}\" />\n");

        let (frame, _) = image_frame(&source, &FixedImages);
        assert!(frame.shapes.iter().any(|shape| matches!(
            shape,
            Shape::Image { path, .. } if path.to_string_lossy().contains("cover.png")
        )));
        assert!(
            !frame.shapes.iter().any(|shape| matches!(
                shape,
                Shape::Text { text, .. } if text.contains("<img")
            )),
            "a rendered tag must not draw its own text"
        );

        let (frame, _) = image_frame(&source, &NoImages);
        assert!(
            frame.shapes.iter().any(|shape| matches!(
                shape,
                Shape::Text { text, .. } if text.contains("<img")
            )),
            "an unresolved tag falls back to its source text"
        );
    }

    #[test]
    fn a_highlight_span_paints_its_background_under_the_text() {
        let source = "a ==b== c\n";
        let (frame, rendered) = image_frame(source, &NoImages);
        let palette = crate::palette::resolve(&theme::LoadedTheme::builtin().theme);
        assert!(
            rendered.lines[0].runs.iter().any(|run| run.style.highlight),
            "the projected run carries the highlight style"
        );
        assert!(
            frame.shapes.iter().any(
                |shape| matches!(shape, Shape::Fill { color, .. } if *color == palette.highlight)
            ),
            "the highlight background is painted"
        );
    }

    #[test]
    fn a_setext_heading_draws_a_thin_rule_until_it_is_edited() {
        let source = "Title\n=====\n\nbody\n";
        let (idle, _) = image_frame(source, &NoImages);
        let heading = idle
            .shapes
            .iter()
            .find_map(|shape| match shape {
                Shape::Text { text, size, .. } if text == "Title" => Some(*size),
                _ => None,
            })
            .expect("the heading text is painted");
        assert!(heading > 15.0, "the heading keeps its face: {heading}");
        // Idle, the marks are hidden and a thin rule hugs the heading text.
        assert!(
            !idle
                .shapes
                .iter()
                .any(|shape| matches!(shape, Shape::Text { text, .. } if text.contains('='))),
            "no marks while idle"
        );
        let rule = idle
            .shapes
            .iter()
            .find_map(|shape| match shape {
                Shape::Fill { rect, .. } if rect.h <= 2.0 && (10.0..600.0).contains(&rect.w) => {
                    Some(*rect)
                }
                _ => None,
            })
            .expect("a thin rule under the heading");
        assert!(
            rule.w < 600.0,
            "the rule hugs the text instead of the column: {}",
            rule.w
        );

        // While the block is edited the marks take over and the rule yields.
        let (active, _) = frame_at(source, 2, &NoImages);
        let marks = active
            .shapes
            .iter()
            .find_map(|shape| match shape {
                Shape::Text { text, size, .. } if text == "=====" => Some(*size),
                _ => None,
            })
            .expect("the underline marks are painted while edited");
        assert!(marks < 15.0, "marks stay small: {marks}");
        assert!(
            !active.shapes.iter().any(
                |shape| matches!(shape, Shape::Fill { rect, .. } if rect.h <= 2.0 && (10.0..600.0).contains(&rect.w))
            ),
            "the rule yields to the marks"
        );
    }

    #[test]
    fn an_image_is_centred_without_a_card_and_its_caption_follows() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../samples/assets/cover.png"
        );
        let source = format!("![cap]({path})\n");
        let mut doc = Document::from_text(&source);
        doc.set_selection(Selection::caret(source.len()));
        let theme = theme::LoadedTheme::builtin().theme;
        let rendered = build(&mut doc, &theme, &FixedImages);
        let rows = rows(
            &rendered.lines,
            Wrap {
                cols: 60.0,
                wide: 2.0,
                table_cols: 0.0,
            },
        );
        let content = Rect::new(40.0, 80.0, 600.0, 900.0);
        let palette = crate::palette::resolve(&theme);
        let frame = editor(Editor {
            lines: &rendered.lines,
            rows: &rows,
            visuals: &rendered.visuals,
            card_fences: &rendered.card_fences,
            palette: &palette,
            content,
            editor: Rect::new(0.0, 60.0, 800.0, 940.0),
            top: 92.0,
            base: 15.0,
            line_height: 24.0,
            card_radius: 12.0,
            mode: ViewMode::Projection,
            selection: doc.selection(),
            focus: true,
            pointer: (0.0, 0.0),
            matches: &[],
            current_match: usize::MAX,
            measure: &mut Mono,
        });
        let (image, rect) = frame
            .shapes
            .iter()
            .find_map(|shape| match shape {
                Shape::Image { path, rect } => Some((path, rect)),
                _ => None,
            })
            .expect("image shape");
        assert!(image.exists());
        assert!((rect.x + rect.w * 0.5 - (content.x + content.w * 0.5)).abs() < 1.0);
        assert!(rect.w <= content.w + 0.5);
        assert!(
            !frame.shapes.iter().any(|shape| matches!(
                shape,
                Shape::Fill { rect, .. } if rect.w >= content.w && rect.h >= 72.0
            )),
            "the picture must not sit on a card fill: {:?}",
            frame
                .shapes
                .iter()
                .filter(|shape| matches!(shape, Shape::Fill { rect, .. } if rect.w >= content.w))
                .collect::<Vec<_>>()
        );

        let caption = frame
            .shapes
            .iter()
            .find_map(|shape| match shape {
                Shape::Text { text, rect, .. } if text == "cap" => Some(rect),
                _ => None,
            })
            .expect("caption text");
        assert!((caption.x + 27.9 * 0.5 - (content.x + content.w * 0.5)).abs() < 1.0);
    }

    #[test]
    fn a_wrapped_row_restarts_its_columns_at_the_left_edge() {
        let mut doc = Document::from_text("alpha beta gamma delta epsilon\n");
        doc.set_selection(Selection::caret(0));
        let theme = theme::LoadedTheme::builtin().theme;
        let rendered = build(&mut doc, &theme, &NoImages);
        // Twelve columns force the paragraph onto several visual rows.
        let rows = rows(
            &rendered.lines,
            Wrap {
                cols: 12.0,
                wide: 2.0,
                table_cols: 0.0,
            },
        );
        assert!(rows.rows.len() > 1);
        let line = &rendered.lines[0];
        let second = &rows.rows[1];
        let mut measure = Mono;
        let x = row_x(
            &mut measure,
            ViewMode::Projection,
            line,
            second.display.start,
            second.display.start + 3,
            line.text.len() as f32 * line.size,
            line.size,
        );
        // Three cells into the row, not three cells into the whole paragraph.
        assert!(x < line.size * 3.0, "{x}");
    }

    #[test]
    fn a_task_hit_toggles_the_marker_from_the_item_prefix() {
        let (frame, source) = rich_frame();
        let (_, at) = frame.hits.tasks[0];
        let mut doc = Document::from_text(source);
        assert!(core::edit::toggle_task(&mut doc, at));
        assert!(doc.text().contains("- [ ] done"), "{}", doc.text());
    }

    #[test]
    fn selection_and_matches_paint_rectangles() {
        let source = "alpha beta gamma\n";
        let mut doc = Document::from_text(source);
        doc.set_selection(Selection::new(0, 5));
        let theme = theme::LoadedTheme::builtin().theme;
        let rendered = build(&mut doc, &theme, &NoImages);
        let rows = rows(
            &rendered.lines,
            Wrap {
                cols: 60.0,
                wide: 2.0,
                table_cols: 0.0,
            },
        );
        let palette = crate::palette::resolve(&theme);
        let frame = editor(Editor {
            lines: &rendered.lines,
            rows: &rows,
            visuals: &rendered.visuals,
            card_fences: &rendered.card_fences,
            palette: &palette,
            content: Rect::new(0.0, 0.0, 600.0, 400.0),
            editor: Rect::new(0.0, 0.0, 800.0, 400.0),
            top: 0.0,
            base: 15.0,
            line_height: 24.0,
            card_radius: 12.0,
            mode: ViewMode::Source,
            selection: doc.selection(),
            focus: true,
            pointer: (0.0, 0.0),
            matches: &[(6, 10)],
            current_match: 0,
            measure: &mut Mono,
        });
        assert!(
            frame
                .shapes
                .iter()
                .filter(|shape| matches!(shape, Shape::Fill { .. }))
                .count()
                >= 2
        );
    }
}
