//! Golden display-list snapshots for the editor surface.
//!
//! The frame is a pure function of the document, the theme and the viewport,
//! so its shape list can be pinned exactly. A mismatch means the projection
//! changed: inspect the diff, and if the change is intended, regenerate with
//! `UPDATE_GOLDEN=1 cargo test -p view --test frame_golden`.

use std::fmt::Write as _;
use std::path::PathBuf;

use core::{Document, Selection, ViewMode};
use view::TextMeasure;
use view::geometry::Face;
use view::paint::{Editor, Frame, Rect, Shape};
use view::render::{NoImages, Wrap, build, rows};

const SOURCE: &str = "# Title\n\nA paragraph with **bold**, `code` and a [link](https://example.com).\n\n\
> quoted\n\n- [x] done\n- [ ] todo\n\n```rust\nfn main() {}\n```\n\n\
| a | b |\n|---|---|\n| 1 | 2 |\n";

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

/// Paint the fixture document with the caret at `caret`.
fn frame(caret: usize) -> Frame {
    let mut doc = Document::from_text(SOURCE);
    doc.set_selection(Selection::caret(caret));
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
    let palette = view::palette::resolve(&theme);
    view::paint::editor(Editor {
        lines: &rendered.lines,
        rows: &rows,
        visuals: &rendered.visuals,
        card_fences: &rendered.card_fences,
        palette: &palette,
        content: Rect::new(40.0, 80.0, 600.0, 900.0),
        editor: Rect::new(0.0, 60.0, 800.0, 940.0),
        gutter: 14.0,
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
    })
}

/// Serialize the frame into a stable, human-readable transcript.
fn describe(frame: &Frame) -> String {
    let mut out = String::new();
    out.push_str("shapes:\n");
    for shape in &frame.shapes {
        match shape {
            Shape::Fill {
                rect,
                radius,
                color,
            } => {
                let _ = writeln!(
                    out,
                    "fill {} r={} {}",
                    rect_of(*rect),
                    num(*radius),
                    color_of(*color)
                );
            }
            Shape::Stroke {
                rect,
                radius,
                width,
                color,
            } => {
                let _ = writeln!(
                    out,
                    "stroke {} r={} w={} {}",
                    rect_of(*rect),
                    num(*radius),
                    num(*width),
                    color_of(*color)
                );
            }
            Shape::Line {
                x1,
                y1,
                x2,
                y2,
                width,
                color,
            } => {
                let _ = writeln!(
                    out,
                    "line ({},{}) ({},{}) w={} {}",
                    num(*x1),
                    num(*y1),
                    num(*x2),
                    num(*y2),
                    num(*width),
                    color_of(*color)
                );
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
                let _ = writeln!(
                    out,
                    "text {} size={} bold={bold} italic={italic} face={} {} {:?}",
                    rect_of(*rect),
                    num(*size),
                    face_of(*face),
                    color_of(*color),
                    text
                );
            }
            Shape::Image { path, rect } => {
                let _ = writeln!(out, "image {} {}", rect_of(*rect), path.display());
            }
        }
    }
    out.push_str("hits:\n");
    for (rect, at) in &frame.hits.tasks {
        let _ = writeln!(out, "task {} @{at}", rect_of(*rect));
    }
    for (rect, range) in &frame.hits.langs {
        let _ = writeln!(
            out,
            "lang {} {}..{}",
            rect_of(*rect),
            range.start,
            range.end
        );
    }
    for rect in &frame.hits.links {
        let _ = writeln!(out, "link {}", rect_of(*rect));
    }
    out
}

fn num(value: f32) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded == 0.0 {
        "0".to_owned()
    } else {
        format!("{rounded}")
    }
}

fn rect_of(rect: Rect) -> String {
    format!(
        "({},{},{},{})",
        num(rect.x),
        num(rect.y),
        num(rect.w),
        num(rect.h)
    )
}

fn color_of(color: theme::Color) -> String {
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}{:02x}",
        byte(color.r),
        byte(color.g),
        byte(color.b),
        byte(color.a)
    )
}

fn face_of(face: Face) -> &'static str {
    match face {
        Face::Mono => "mono",
        Face::Ui => "ui",
        Face::Symbol => "symbol",
    }
}

/// Compare against the golden file, or rewrite it when `UPDATE_GOLDEN` is set.
fn check_golden(name: &str, actual: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
        .join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "missing golden {} ({error}); regenerate with UPDATE_GOLDEN=1",
            path.display()
        )
    });
    if expected == actual {
        return;
    }
    let diff = expected
        .lines()
        .zip(actual.lines())
        .position(|(want, got)| want != got);
    match diff {
        Some(line) => {
            let expected_line = expected.lines().nth(line).unwrap_or("<end>");
            let actual_line = actual.lines().nth(line).unwrap_or("<end>");
            panic!(
                "golden {name} differs at line {}:\n  want: {expected_line}\n  got:  {actual_line}\n\
                 ({} vs {} lines; regenerate with UPDATE_GOLDEN=1)",
                line + 1,
                expected.lines().count(),
                actual.lines().count()
            );
        }
        None => panic!(
            "golden {name} differs in length: {} vs {} lines",
            expected.lines().count(),
            actual.lines().count()
        ),
    }
}

#[test]
fn projection_frame_matches_golden() {
    let frame = frame(0);
    check_golden("frame_projection.txt", &describe(&frame));
}

#[test]
fn revealed_inline_frame_matches_golden() {
    // A caret inside `**bold**` reveals the delimiter runs in place.
    let caret = SOURCE.find("bold").unwrap() + 2;
    let frame = frame(caret);
    check_golden("frame_reveal.txt", &describe(&frame));
}
