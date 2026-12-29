//! The reading column inside an editor rectangle.
//!
//! Chrome placement belongs to the shell, but the text column does not: it
//! centres a reading measure, reserves the scrollbar gutter and folds the find
//! strip in. Every shell must compute it the same way or the same document
//! wraps and scrolls differently, so the rule lives here.

use crate::paint::Rect;

/// Measure of the comfortable (narrow) reading column, in DIPs.
pub const MEASURE: f32 = 780.0;
/// Measure of the wide reading column, in DIPs.
pub const MEASURE_WIDE: f32 = 1100.0;

/// The text column inside `editor`, below a `find_h`-tall find strip.
///
/// The padding grows until the measure fits, then holds the column at the
/// measure in the middle, like the reference shell.
#[must_use]
pub fn column(editor: Rect, find_h: f32, metrics: &crate::theme::Metrics, wide: bool) -> Rect {
    let base = metrics.content_padding_x;
    let gutter = metrics.scrollbar_gutter;
    let target = if wide { MEASURE_WIDE } else { MEASURE };
    let available = (editor.w - base * 2.0 - gutter).max(1.0);
    let pad = if available <= target {
        base
    } else {
        base + (available - target) * 0.5
    }
    .round();
    Rect::new(
        editor.x + pad,
        editor.y + find_h + metrics.content_padding_top,
        (editor.w - pad * 2.0 - gutter).max(1.0),
        (editor.h - find_h - metrics.content_padding_top - metrics.content_padding_bottom)
            .max(16.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> crate::theme::Metrics {
        crate::theme::Theme::default().metrics
    }

    #[test]
    fn a_wide_editor_holds_the_column_at_the_measure() {
        let editor = Rect::new(0.0, 28.0, 2000.0, 800.0);
        let column = column(editor, 0.0, &metrics(), false);
        assert!(column.w <= MEASURE + 0.5);
        // The column centres with the scrollbar gutter reserved on the right.
        let center = column.x + column.w * 0.5;
        let editor_center = editor.x + editor.w * 0.5;
        assert!(
            (center - (editor_center - metrics().scrollbar_gutter * 0.5)).abs() <= 1.0,
            "the gutter is the only asymmetry"
        );
    }

    #[test]
    fn a_wide_measure_gets_a_wider_column() {
        let editor = Rect::new(0.0, 28.0, 1600.0, 800.0);
        let narrow = column(editor, 0.0, &metrics(), false);
        let wide = column(editor, 0.0, &metrics(), true);
        assert!(wide.w > narrow.w);
    }

    #[test]
    fn the_find_strip_and_gutter_are_reserved() {
        // Narrower than the measure, so the padding stays at its minimum.
        let editor = Rect::new(0.0, 28.0, 700.0, 800.0);
        let metrics = metrics();
        let column = column(editor, 44.0, &metrics, false);
        assert_eq!(column.y, editor.y + 44.0 + metrics.content_padding_top);
        assert_eq!(
            column.w,
            700.0 - metrics.content_padding_x * 2.0 - metrics.scrollbar_gutter
        );
    }
}
