//! Screen geometry over the rendered lines.
//!
//! Text is drawn by the shell, so measuring it stays the shell's job. The
//! [`TextMeasure`] trait is the only bridge: everything else — where a byte
//! column sits, which byte is under the pointer, how a heading shrinks to fit,
//! how far to scroll to keep the caret visible — is decided here and therefore
//! identical in every shell.

use std::ops::Range;

use core::ViewMode;

use crate::render::{Kind, Line, Rows, Run, Tone, line_index, table_cell_starts, text_width};

/// The face a run is drawn with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    /// The editor face (Consolas).
    Mono,
    /// The chrome face (Microsoft YaHei UI).
    Ui,
    /// The symbol face (Segoe UI Symbol).
    Symbol,
}

/// The face a run is drawn with.
///
/// A task checkbox is a symbol glyph: the editor face advances `☐` and `☑` by
/// different amounts (23 vs 31 DIP), so toggling an item shifted the text after
/// the box. The reference shell pins the whole run to a face where both boxes share
/// one advance; the other shells follow so the drawn glyphs, the caret and the
/// hit boxes all agree.
#[must_use]
pub fn face_for(line: &Line, run: &Run) -> Face {
    match &line.task_range {
        Some(range) if run.start >= range.start && run.start < range.end => Face::Symbol,
        _ => Face::Mono,
    }
}

/// Font measurement supplied by the platform.
pub trait TextMeasure {
    /// Width in DIPs of `text` at `size`.
    fn width(&mut self, text: &str, size: f32, bold: bool, italic: bool) -> f32;
    /// Width in the shell's UI face, for badges and small chrome.
    fn width_ui(&mut self, text: &str, size: f32, bold: bool, italic: bool) -> f32 {
        self.width(text, size, bold, italic)
    }
    /// Width in the requested face.
    fn width_face(&mut self, text: &str, size: f32, bold: bool, italic: bool, face: Face) -> f32 {
        match face {
            Face::Ui => self.width_ui(text, size, bold, italic),
            Face::Mono | Face::Symbol => self.width(text, size, bold, italic),
        }
    }
    /// Distance between the top of a line box and the glyph box, when the
    /// shell centres the face's ascent and descent inside `line_h`.
    ///
    /// The reference shell's engine (`cosmic-text`) centres the glyph box in the
    /// line, while top-aligned DirectWrite text sits the half-leading higher.
    /// Faces taller than the line (headings) yield zero, so scaled text keeps
    /// its existing placement.
    fn baseline_shift(&mut self, _size: f32, _line_h: f32) -> f32 {
        0.0
    }
    /// Distance from the row top to the glyph box, for the requested face.
    fn baseline_shift_face(&mut self, size: f32, line_h: f32, _face: Face) -> f32 {
        self.baseline_shift(size, line_h)
    }
    /// [`TextMeasure::baseline_shift`] for a row carrying `text`.
    ///
    /// The reference engine centres the box of the fonts the row actually
    /// uses: a pure-ASCII row only covers the mono face, while a mixed row also
    /// covers the fallback faces, and those faces do not share an ascent.
    fn baseline_shift_for(&mut self, text: &str, size: f32, line_h: f32) -> f32 {
        let _ = text;
        self.baseline_shift(size, line_h)
    }
    /// Extra top offset for one segment of a row that also carries
    /// non-ASCII glyphs, so every segment of the row shares the tallest
    /// baseline.
    ///
    /// `row` is the whole row's text, `segment` the piece being drawn. The
    /// reference engine shapes the row once, so the shared baseline follows
    /// the fonts the row actually uses: a segment drawn entirely on the
    /// editor face (ASCII, a `•` bullet) sits at the plain mono ascent and
    /// must drop to that shared baseline, while a segment that really
    /// reaches a taller fallback face (CJK) already carries the row's
    /// ascent and needs no move.
    fn row_run_shift(
        &mut self,
        _row: &str,
        _segment: &str,
        _size: f32,
        _bold: bool,
        _italic: bool,
    ) -> f32 {
        0.0
    }
    /// Distance from the row top to the glyph box for a heading.
    ///
    /// The reference widget paints headings as a centred overlay: it draws the
    /// whole line with `fill_text`, centring the typographic box of the fonts
    /// the text uses inside the row. A shell that draws each run top-aligned at
    /// the layout ascent needs that difference, which depends on the text (its
    /// fallback faces) as well as the line height.
    ///
    /// `top` is the window Y of the row itself: the reference rasteriser snaps
    /// the centred run to whole pixels, and reproducing that snap needs the
    /// row's absolute position, not just its height.
    fn heading_shift(&mut self, text: &str, size: f32, line_h: f32, top: f32) -> f32 {
        let _ = (text, top);
        self.baseline_shift(size, line_h)
    }
    /// The byte offset inside `text` closest to `x`, as `(offset, trailing)`
    /// where `trailing` means the pointer is on the right half of the glyph.
    fn hit(
        &mut self,
        text: &str,
        size: f32,
        bold: bool,
        italic: bool,
        width: f32,
        x: f32,
    ) -> (usize, bool);
    /// [`TextMeasure::hit`] in the requested face.
    #[allow(clippy::too_many_arguments)]
    fn hit_face(
        &mut self,
        text: &str,
        size: f32,
        bold: bool,
        italic: bool,
        width: f32,
        x: f32,
        _face: Face,
    ) -> (usize, bool) {
        self.hit(text, size, bold, italic, width, x)
    }
}

/// Monospace cells that fit inside `width` DIPs at the body size.
///
/// `narrow` is the advance of one narrow cell in em, measured from the face the
/// shell actually resolves. `width` is already the text column with the
/// scrollbar gutter subtracted, so it spends the whole budget: the reference engine
/// wraps against exactly this width.
#[must_use]
pub fn cell_columns(width: f32, base: f32, narrow: f32) -> f32 {
    let cell = (base * narrow).max(1.0);
    (width.max(32.0) / cell).max(8.0)
}

/// The size at which a heading fits its column, or `None` when even a readable
/// size would not fit. A heading that does not fit falls back to body size
/// instead of clipping or overlapping its neighbours.
#[must_use]
pub fn heading_draw_size(text: &str, level: u8, available: f32, base: f32) -> Option<f32> {
    let units = label_width(text, 1.0);
    if units <= 0.0 || available <= 0.0 {
        return None;
    }
    let size = (base * heading_scale(level)).min(available / units);
    (size >= base * 0.85).then_some(size)
}

/// The vertical box one line's glyphs are drawn into. A heading face is larger
/// than the body-height row, so the box grows around the row instead of
/// clipping the glyphs.
#[must_use]
pub fn glyph_box(y: f32, row_h: f32, size: f32) -> (f32, f32) {
    let needed = size * 1.25;
    if needed <= row_h {
        return (y, row_h);
    }
    let pad = (needed - row_h) * 0.5;
    (y - pad, row_h + pad * 2.0)
}

pub(crate) fn heading_scale(level: u8) -> f32 {
    match level {
        1 => 1.38,
        2 => 1.28,
        3 => 1.18,
        4 => 1.10,
        5 => 1.05,
        _ => 1.0,
    }
}

/// Approximate width of a label in the editor's monospace face. ASCII takes
/// roughly 0.62 em, CJK and other wide glyphs a full em.
pub(crate) fn label_width(text: &str, size: f32) -> f32 {
    text.chars()
        .map(|c| if c.is_ascii() { size * 0.62 } else { size })
        .sum()
}

/// The face and weight one line is drawn with.
#[must_use]
pub fn font_for(mode: ViewMode, line: &Line, available: f32, base: f32) -> (f32, bool, bool) {
    match mode {
        ViewMode::Source => (base, false, false),
        ViewMode::Projection => {
            let bold = line.kind.is_bold();
            if let Kind::Heading(level) = line.kind
                && let Some(size) = heading_draw_size(&line.text, level, available, base)
            {
                return (size, false, bold);
            }
            if bold {
                // A heading too wide for its column drops back to body size
                // instead of clipping or overlapping its neighbours.
                return (base, false, true);
            }
            (line.size, false, bold)
        }
    }
}

/// Horizontal offset of a byte column inside one line, including inline
/// bold/italic runs in projection mode.
pub fn line_x<M: TextMeasure + ?Sized>(
    measure: &mut M,
    mode: ViewMode,
    line: &Line,
    column: usize,
    available: f32,
    base: f32,
) -> f32 {
    let column = column.min(line.text.len());
    let (size, _, bold) = font_for(mode, line, available, base);
    if mode == ViewMode::Source || line.runs.is_empty() {
        return measure.width(&line.text[..column], size, bold, false);
    }
    if mode == ViewMode::Projection && line.kind == Kind::Table {
        return table_x(measure, line, 0, column, size, bold);
    }
    measured_width(measure, line, 0, column, size, bold)
}

/// Width in DIPs of one narrow monospace cell at `size`.
///
/// Table padding reserves cells, but a CJK glyph advances a hair less than the
/// two cells it was given, so the same column lands a few DIP further left in a
/// row that holds CJK. Snapping every cell's text to this grid keeps the
/// column rules straight without changing the display text.
pub(crate) fn cell_px<M: TextMeasure + ?Sized>(measure: &mut M, size: f32) -> f32 {
    let probe = "0000000000";
    (measure.width(probe, size, false, false) / 10.0).max(1.0)
}

/// Start of the table cell that holds `column`.
fn table_cell_start(starts: &[usize], column: usize) -> usize {
    starts
        .iter()
        .copied()
        .take_while(|&start| start <= column)
        .last()
        .unwrap_or(0)
}

/// Width of `line.text[from..to]`, honoring run styling.
fn measured_width<M: TextMeasure + ?Sized>(
    measure: &mut M,
    line: &Line,
    from: usize,
    to: usize,
    size: f32,
    bold: bool,
) -> f32 {
    let to = to.min(line.text.len());
    let mut x = 0.0;
    let mut cursor = from.min(to);
    for run in &line.runs {
        if cursor >= to {
            break;
        }
        if run.end <= cursor {
            continue;
        }
        if run.start > cursor {
            let end = run.start.min(to);
            x += measure.width(&line.text[cursor..end], size, bold, false);
            cursor = end;
        }
        if cursor >= to {
            break;
        }
        if run.end <= cursor {
            continue;
        }
        let end = run.end.min(to);
        let run_bold =
            bold || run.style.bold || matches!(run.tone, Tone::TableHeader { wide: false });
        x += measure.width_face(
            &line.text[cursor..end],
            size,
            run_bold,
            run.italic_face(),
            face_for(line, run),
        );
        cursor = end;
    }
    if cursor < to {
        x += measure.width(&line.text[cursor..to], size, bold, false);
    }
    x
}

/// Horizontal offset of `column` from `from` on a table's character grid.
///
/// A cell starts on the grid cell its padding assigned it; the text inside the
/// cell is measured naturally from there. A row that starts inside a cell
/// measures from that byte, which gives a wrapped cell its hanging indent.
fn table_x<M: TextMeasure + ?Sized>(
    measure: &mut M,
    line: &Line,
    from: usize,
    column: usize,
    size: f32,
    bold: bool,
) -> f32 {
    let from = from.min(line.text.len());
    let column = column.max(from).min(line.text.len());
    if from == column {
        return 0.0;
    }
    let starts = table_cell_starts(line);
    let origin = table_cell_start(&starts, from);
    let cell = table_cell_start(&starts, column);
    if cell <= origin {
        return measured_width(measure, line, from, column, size, bold);
    }
    let cells = text_width(&line.text[..cell]) as f32 - text_width(&line.text[..origin]) as f32;
    cells * cell_px(measure, size) + measured_width(measure, line, cell, column, size, bold)
}

/// Horizontal offset of a byte column **inside one visual row**.
///
/// A wrapped line restarts at the content's left edge, so everything before the
/// row's first byte has to be dropped. Measuring from the line start instead
/// puts the caret and the selection of every row after the first far to the
/// right of the text they belong to.
pub fn row_x<M: TextMeasure + ?Sized>(
    measure: &mut M,
    mode: ViewMode,
    line: &Line,
    row_start: usize,
    column: usize,
    available: f32,
    base: f32,
) -> f32 {
    let row_start = row_start.min(line.text.len());
    let column = column.max(row_start).min(line.text.len());
    let (size, _, bold) = font_for(mode, line, available, base);
    if mode == ViewMode::Projection && line.kind == Kind::Table && !line.runs.is_empty() {
        return table_x(measure, line, row_start, column, size, bold);
    }
    let origin = line_x(measure, mode, line, row_start, available, base);
    line_x(measure, mode, line, column, available, base) - origin
}

/// Horizontal offset a wrapped table row needs to stay inside its cell.
#[must_use]
pub fn row_inset<M: TextMeasure + ?Sized>(
    measure: &mut M,
    mode: ViewMode,
    line: &Line,
    indent: usize,
    available: f32,
    base: f32,
) -> f32 {
    if indent == 0 {
        0.0
    } else {
        line_x(measure, mode, line, indent, available, base)
    }
}

/// Byte column in one visual row closest to the horizontal point `x`.
pub fn column_at<M: TextMeasure + ?Sized>(
    measure: &mut M,
    mode: ViewMode,
    line: &Line,
    display: &Range<usize>,
    x: f32,
    available: f32,
    base: f32,
) -> usize {
    let from = display.start.min(line.text.len());
    let to = display.end.min(line.text.len());
    let (size, _, bold) = font_for(mode, line, available, base);
    if x <= 0.0 {
        return from;
    }
    if mode == ViewMode::Source || line.runs.is_empty() {
        let text = &line.text[from..to];
        let (offset, trailing) = measure.hit(text, size, bold, false, 1.0e6, x);
        return from + advance(text, offset, trailing);
    }
    if mode == ViewMode::Projection && line.kind == Kind::Table {
        return table_column_at(measure, line, from, to, x, size, bold);
    }
    hit_in(measure, line, from, to, x, size, bold).unwrap_or(to)
}

/// Byte column inside `[from, to)` closest to `x`, measured from `from`.
fn hit_in<M: TextMeasure + ?Sized>(
    measure: &mut M,
    line: &Line,
    from: usize,
    to: usize,
    x: f32,
    size: f32,
    bold: bool,
) -> Option<usize> {
    let mut cursor = from;
    let mut left = 0.0f32;
    for run in &line.runs {
        let run_start = run.start.max(from);
        let run_end = run.end.min(to);
        if run_end <= cursor || run_start >= to {
            continue;
        }
        if run_start > cursor {
            let text = &line.text[cursor..run_start];
            let width = measure.width(text, size, bold, false);
            if x < left + width {
                let (offset, trailing) =
                    measure.hit(text, size, bold, false, width.max(1.0), x - left);
                return Some(cursor + advance(text, offset, trailing));
            }
            left += width;
            cursor = run_start;
        }
        let text = &line.text[cursor..run_end];
        let run_bold =
            bold || run.style.bold || matches!(run.tone, Tone::TableHeader { wide: false });
        let face = face_for(line, run);
        let width = measure.width_face(text, size, run_bold, run.italic_face(), face);
        if x < left + width {
            let (offset, trailing) = measure.hit_face(
                text,
                size,
                run_bold,
                run.italic_face(),
                width.max(1.0),
                x - left,
                face,
            );
            return Some(cursor + advance(text, offset, trailing));
        }
        left += width;
        cursor = run_end;
    }
    if cursor < to {
        let text = &line.text[cursor..to];
        let width = measure.width(text, size, bold, false);
        if x < left + width {
            let (offset, trailing) = measure.hit(text, size, bold, false, width.max(1.0), x - left);
            return Some(cursor + advance(text, offset, trailing));
        }
    }
    None
}

/// Byte column of a table row closest to `x`, honoring the cell grid.
fn table_column_at<M: TextMeasure + ?Sized>(
    measure: &mut M,
    line: &Line,
    from: usize,
    to: usize,
    x: f32,
    size: f32,
    bold: bool,
) -> usize {
    let starts = table_cell_starts(line);
    let origin = table_cell_start(&starts, from);
    let origin_cells = text_width(&line.text[..origin]) as f32;
    let cw = cell_px(measure, size);
    let mut cells: Vec<(f32, usize, usize)> = Vec::new();
    for (index, &start) in starts.iter().enumerate() {
        if start < origin {
            continue;
        }
        let end = starts.get(index + 1).copied().unwrap_or(line.text.len());
        let visible_from = from.max(start);
        let visible_to = to.min(end);
        if visible_to <= visible_from {
            continue;
        }
        let cell_x = if start <= origin {
            0.0
        } else {
            (text_width(&line.text[..start]) as f32 - origin_cells) * cw
        };
        cells.push((cell_x, visible_from, visible_to));
    }
    for (index, &(cell_x, visible_from, visible_to)) in cells.iter().enumerate() {
        if x < cell_x {
            return visible_from;
        }
        if let Some(at) = hit_in(
            measure,
            line,
            visible_from,
            visible_to,
            x - cell_x,
            size,
            bold,
        ) {
            return at;
        }
        // A cell's glyphs may end a hair before its grid slot: a click in that
        // invisible tail maps to the cell's content end.
        let next_x = cells
            .get(index + 1)
            .map_or(f32::INFINITY, |(next, _, _)| *next);
        if x < next_x {
            return visible_to;
        }
    }
    to
}

/// Step past the clicked character when the pointer sits on its right half.
///
/// The byte offset returned by [`TextMeasure::hit`] is a character boundary;
/// adding one byte would land inside a multi-byte character (or overshoot an
/// ASCII one), so the run is advanced by the character's UTF-8 length.
fn advance(text: &str, offset: usize, trailing: bool) -> usize {
    if !trailing {
        return offset;
    }
    text.get(offset..)
        .and_then(|rest| rest.chars().next())
        .map_or(offset, |ch| offset + ch.len_utf8())
}

/// The source byte under a point in the editor's content column.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn source_at<M: TextMeasure + ?Sized>(
    measure: &mut M,
    mode: ViewMode,
    lines: &[Line],
    rows: &Rows,
    x: f32,
    y: f32,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    content_h: f32,
    pad_top: f32,
    scroll: f32,
    base: f32,
) -> Option<usize> {
    if rows.rows.is_empty() {
        return None;
    }
    // `content_y` already includes the padding above the first line; `pad_top`
    // only widens the click bound so a press in that padding lands on the
    // nearest line, like the reference engine's click.
    if y < content_y - pad_top - 8.0 || y > content_y + content_h + 8.0 {
        return None;
    }
    let top = content_y - scroll;
    // Clamp above the first row and below the last one: a click in the padding
    // still has to land on the nearest line, like the reference engine's click.
    let mut index = rows.rows.len() - 1;
    for (i, row) in rows.rows.iter().enumerate() {
        if y < top + row.top + row.height {
            index = i;
            break;
        }
    }
    let row = &rows.rows[index];
    let line = lines.get(row.line)?;
    let inset = row_inset(measure, mode, line, row.indent, content_w, base);
    let column = column_at(
        measure,
        mode,
        line,
        &row.display,
        (x - content_x - inset).max(0.0),
        content_w,
        base,
    );
    Some(line.display_to_source(column))
}

/// Top-left corner of the caret in window coordinates.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn caret_point<M: TextMeasure + ?Sized>(
    measure: &mut M,
    mode: ViewMode,
    lines: &[Line],
    rows: &Rows,
    head: usize,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    scroll: f32,
    base: f32,
) -> (f32, f32) {
    let index = line_index(lines, head);
    let Some(line) = lines.get(index) else {
        return (content_x, content_y);
    };
    let column = line.source_to_display(head);
    let row = rows.row_of(index, column);
    let row_start = rows.rows.get(row).map_or(0, |row| row.display.start);
    let indent = rows.rows.get(row).map_or(0, |row| row.indent);
    let inset = row_inset(measure, mode, line, indent, content_w, base);
    let x = content_x + inset + row_x(measure, mode, line, row_start, column, content_w, base);
    // `content_y` already sits `pad_top` below the viewport, so rows start
    // there without adding the padding again.
    let top = content_y - scroll;
    let y = top + rows.rows.get(row).map_or(0.0, |row| row.top + row.text_top);
    (x, y)
}

/// The display column of the caret and the row that holds it.
#[must_use]
pub fn caret_cell(lines: &[Line], rows: &Rows, head: usize) -> Option<(usize, usize)> {
    let index = line_index(lines, head);
    let line = lines.get(index)?;
    let display = line.source_to_display(head);
    Some((display, rows.row_of(index, display)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{NoImages, build};
    use core::Document;
    use core::transaction::EditKind;

    /// A fixed ten-DIP cell, so hit testing is exact.
    struct Mono;

    impl TextMeasure for Mono {
        fn width(&mut self, text: &str, _size: f32, _bold: bool, _italic: bool) -> f32 {
            text.chars().count() as f32 * 10.0
        }

        fn hit(
            &mut self,
            text: &str,
            _size: f32,
            _bold: bool,
            _italic: bool,
            _width: f32,
            x: f32,
        ) -> (usize, bool) {
            let count = text.chars().count();
            let column = (x / 10.0).floor().max(0.0) as usize;
            let trailing = column < count && x - column as f32 * 10.0 > 5.0;
            let offset = text
                .char_indices()
                .nth(column.min(count))
                .map_or(text.len(), |(byte, _)| byte);
            (offset, trailing)
        }
    }

    #[test]
    fn a_trailing_space_advances_the_caret_at_the_end_of_a_line() {
        for mode in [ViewMode::Projection, ViewMode::Source] {
            let mut doc = Document::default();
            doc.insert_text("abc ", EditKind::Insert);
            doc.set_mode(mode);
            doc.set_selection(core::Selection::caret(4));
            let theme = theme::LoadedTheme::builtin().theme;
            let rendered = build(&mut doc, &theme, &NoImages);
            let line = &rendered.lines[0];
            let lay = crate::render::rows(&rendered.lines, crate::render::Wrap::none());
            let (x, _) = caret_point(
                &mut Mono,
                mode,
                &rendered.lines,
                &lay,
                4,
                0.0,
                0.0,
                100.0,
                0.0,
                16.0,
            );
            assert_eq!(line.text, "abc ", "{mode:?} display text");
            assert_eq!(x, 40.0, "{mode:?} caret x");
        }
    }

    #[test]
    fn a_click_on_the_right_half_steps_over_the_whole_character() {
        let mut doc = Document::default();
        doc.insert_text("éé", EditKind::Insert);
        doc.set_mode(ViewMode::Source);
        let theme = theme::LoadedTheme::builtin().theme;
        let rendered = build(&mut doc, &theme, &NoImages);
        let line = &rendered.lines[0];
        let at = column_at(
            &mut Mono,
            ViewMode::Source,
            line,
            &(0..line.text.len()),
            8.0,
            100.0,
            16.0,
        );
        assert_eq!(at, 2, "a two-byte character advances by two bytes");
        let at = column_at(
            &mut Mono,
            ViewMode::Source,
            line,
            &(0..line.text.len()),
            2.0,
            100.0,
            16.0,
        );
        assert_eq!(at, 0);
    }
}
