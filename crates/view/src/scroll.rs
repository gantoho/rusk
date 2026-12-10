//! Scroll limits over the rendered rows.
//!
//! The shell owns the pixels, the pointer and the platform wheel, but the rules
//! that turn them into a scroll offset are the same in every shell: how far the
//! content may move, how far the view jumps to reveal a row, where the
//! scrollbar thumb sits and what a thumb drag means. Those live here so the
//! reading experience does not drift between shells.

use crate::paint::Rect;
use crate::render::Rows;

/// Space kept above and below a row when the view scrolls it into sight.
const REVEAL_MARGIN: f32 = 12.0;

/// Height of a row when `row` is not known: a single line of body text.
const DEFAULT_ROW_H: f32 = 24.0;

/// The farthest the view can scroll: the content that does not fit.
#[must_use]
pub fn limit(viewport: f32, content: f32) -> f32 {
    (content - viewport).max(0.0)
}

/// `offset` held inside `[0, limit(viewport, content)]`.
#[must_use]
pub fn clamp(offset: f32, viewport: f32, content: f32) -> f32 {
    offset.clamp(0.0, limit(viewport, content))
}

/// The offset that brings `row` inside the viewport with a margin, moving as
/// little as possible.
#[must_use]
pub fn reveal(rows: &Rows, row: usize, viewport: f32, offset: f32) -> f32 {
    let top = rows.rows.get(row).map_or(0.0, |row| row.top);
    let height = rows.rows.get(row).map_or(DEFAULT_ROW_H, |row| row.height);
    if top - offset < 0.0 {
        // `top` is in content coordinates, so scrolling there puts it at the
        // top of the viewport and the margin lifts it into sight.
        top - REVEAL_MARGIN
    } else if top + height - offset > viewport {
        top + height - viewport + REVEAL_MARGIN
    } else {
        offset
    }
}

/// The offset that puts `row` in the middle of the viewport.
#[must_use]
pub fn center(rows: &Rows, row: usize, viewport: f32) -> f32 {
    let top = rows.rows.get(row).map_or(0.0, |row| row.top);
    let height = rows.rows.get(row).map_or(DEFAULT_ROW_H, |row| row.height);
    top + height * 0.5 - viewport * 0.5
}

/// A scrollbar's visible track, its thumb, and the offset range they map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scrollbar {
    pub track: Rect,
    pub thumb: Rect,
    /// The view's limit, which the thumb's travel maps onto.
    pub max: f32,
}

impl Scrollbar {
    /// The offset for a thumb dragged to pointer `y`, when the press landed
    /// `grab` DIPs below the thumb's top.
    #[must_use]
    pub fn drag(&self, grab: f32, y: f32) -> f32 {
        let travel = (self.track.h - self.thumb.h).max(1.0);
        ((y - self.track.y - grab) / travel).clamp(0.0, 1.0) * self.max
    }
}

/// The thumb for `offset` inside `track`, or `None` when the content fits.
///
/// `viewport` and `content` size the thumb, while `max` is the offset range the
/// track maps over. They are separate because the viewport may include padding
/// that the scroll limit does not.
#[must_use]
pub fn scrollbar(
    offset: f32,
    max: f32,
    viewport: f32,
    content: f32,
    track: Rect,
    min_thumb: f32,
) -> Option<Scrollbar> {
    if content <= viewport + 0.5 || viewport < 1.0 || track.h < 1.0 {
        return None;
    }
    let ratio = if max > 0.0 { offset / max } else { 0.0 };
    let thumb_h = (track.h * (viewport / content)).max(min_thumb).min(track.h);
    let y = track.y + (track.h - thumb_h) * ratio.clamp(0.0, 1.0);
    Some(Scrollbar {
        track,
        thumb: Rect::new(track.x, y, track.w, thumb_h),
        max,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Row;

    /// Rows of 20 DIP stacked from zero, one per line.
    fn rows(count: usize) -> Rows {
        let rows: Vec<Row> = (0..count)
            .map(|index| Row {
                line: index,
                display: 0..0,
                top: index as f32 * 20.0,
                height: 20.0,
                text_top: 0.0,
                indent: 0,
            })
            .collect();
        Rows {
            height: count as f32 * 20.0,
            spans: (0..count).map(|index| (index, index)).collect(),
            rows,
        }
    }

    #[test]
    fn the_limit_is_the_content_that_does_not_fit() {
        assert_eq!(limit(100.0, 250.0), 150.0);
        assert_eq!(limit(300.0, 100.0), 0.0);
        assert_eq!(clamp(-5.0, 100.0, 250.0), 0.0);
        assert_eq!(clamp(500.0, 100.0, 250.0), 150.0);
    }

    #[test]
    fn reveal_scrolls_a_row_into_sight_with_a_margin() {
        let rows = rows(8);
        assert_eq!(reveal(&rows, 6, 100.0, 0.0), 52.0, "below the fold");
        assert_eq!(reveal(&rows, 2, 100.0, 0.0), 0.0, "already visible");
        assert_eq!(reveal(&rows, 1, 100.0, 200.0), 8.0, "above the fold");
    }

    #[test]
    fn center_puts_the_row_middle() {
        let rows = rows(8);
        assert_eq!(center(&rows, 6, 100.0), 80.0);
    }

    #[test]
    fn the_thumb_sits_at_the_offset_ratio() {
        let track = Rect::new(10.0, 10.0, 6.0, 100.0);
        let bar = scrollbar(0.0, 300.0, 100.0, 400.0, track, 20.0).expect("overflows");
        assert_eq!(bar.thumb.h, 25.0);
        assert_eq!(bar.thumb.y, 10.0);
        let bar = scrollbar(150.0, 300.0, 100.0, 400.0, track, 20.0).expect("overflows");
        assert_eq!(bar.thumb.y, 47.5);
    }

    #[test]
    fn a_fitting_content_has_no_scrollbar() {
        let track = Rect::new(0.0, 0.0, 6.0, 100.0);
        assert!(scrollbar(0.0, 0.0, 100.0, 100.0, track, 20.0).is_none());
        assert!(scrollbar(0.0, 0.0, 0.0, 100.0, track, 20.0).is_none());
    }

    #[test]
    fn the_thumb_never_outgrows_the_track() {
        let track = Rect::new(0.0, 0.0, 6.0, 10.0);
        let bar = scrollbar(0.0, 10.0, 1.0, 100.0, track, 40.0).expect("overflows");
        assert_eq!(bar.thumb.h, 10.0);
    }

    #[test]
    fn a_drag_maps_the_pointer_onto_the_limit() {
        let track = Rect::new(0.0, 10.0, 6.0, 100.0);
        let bar = scrollbar(0.0, 300.0, 100.0, 400.0, track, 20.0).expect("overflows");
        // The thumb is 25 tall, so its travel is 75; half of it is 37.5.
        assert_eq!(bar.drag(5.0, 10.0 + 5.0 + 37.5), 150.0);
        assert_eq!(bar.drag(5.0, 0.0), 0.0);
        assert_eq!(bar.drag(5.0, 1000.0), 300.0);
    }
}
