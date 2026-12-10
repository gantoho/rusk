//! Replays the view core's display list with Direct2D.

use view::paint::{Frame, Shape};

use crate::gfx::Gfx;

/// Draw every shape in order. The frame is backend-neutral; this is the only
/// place the native shell interprets it.
pub fn replay(g: &mut Gfx, frame: &Frame) {
    for shape in &frame.shapes {
        match shape {
            Shape::Fill {
                rect,
                radius,
                color,
            } => {
                if *radius > 0.0 {
                    g.round_fill(rect.x, rect.y, rect.w, rect.h, *radius, *color);
                } else {
                    g.fill(rect.x, rect.y, rect.w, rect.h, *color);
                }
            }
            Shape::Stroke {
                rect,
                radius,
                width,
                color,
            } => {
                g.round_stroke(rect.x, rect.y, rect.w, rect.h, *radius, *color, *width);
            }
            Shape::Line {
                x1,
                y1,
                x2,
                y2,
                width,
                color,
            } => {
                g.line(*x1, *y1, *x2, *y2, *color, *width);
            }
            Shape::Text {
                text,
                rect,
                size,
                bold,
                italic,
                face,
                color,
            } => {
                g.text_face(
                    text, *size, *color, rect.x, rect.y, rect.w, rect.h, *face, *bold, *italic,
                );
            }
            Shape::Image { path, rect } => {
                g.draw_image(path, rect.x, rect.y, rect.w, rect.h);
            }
        }
    }
}
