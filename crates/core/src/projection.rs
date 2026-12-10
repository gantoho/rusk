//! Projection: turn source ranges into a display string plus a segment map.
//!
//! This is the heart of the source-first WYSIWYG model. The document is never
//! changed by projection; hidden syntax bytes are simply omitted from the
//! display string, and every displayed character points back into the source.

use std::ops::Range;

use crate::markdown::{Block, InlineMarker, InlineStyle, MarkerKind, PrefixKind, TokenKind};
use crate::selection::Selection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentKind {
    Text,
    Syntax,
    Code,
    Math,
    Image,
}

#[derive(Clone, Debug)]
pub struct Segment {
    /// Character range in [`Projection::text`].
    pub display: Range<usize>,
    /// Byte range in [`Projection::text`].
    pub display_bytes: Range<usize>,
    /// Byte range in the canonical source.
    pub source: Range<usize>,
    pub style: InlineStyle,
    pub kind: SegmentKind,
    /// The displayed text is not a byte-for-byte copy of the source range.
    pub atomic: bool,
    /// The segment ends at a construct's inner tail: the hidden closing
    /// delimiter starts right after it. A display position on that boundary
    /// belongs inside the construct, so mapping it back to `source.end` (not
    /// past the hidden marker) lets the caret echo the delimiters.
    pub echo_tail: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Projection {
    pub text: String,
    pub segments: Vec<Segment>,
    /// Fallback source offset for an empty projection.
    pub empty_source: usize,
}

impl Projection {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Convert a source byte offset to a character offset in the projection.
    ///
    /// `prefer_next` controls which side of a hidden run a caret lands on.
    #[must_use]
    pub fn source_to_display(&self, source_byte: usize, prefer_next: bool) -> usize {
        if self.segments.is_empty() {
            return 0;
        }
        for seg in &self.segments {
            if seg.source.start <= source_byte && source_byte <= seg.source.end {
                if seg.atomic {
                    return if source_byte <= seg.source.start {
                        seg.display.start
                    } else {
                        seg.display.end
                    };
                }
                let delta = source_byte.saturating_sub(seg.source.start);
                let display_byte = seg.display_bytes.start + delta.min(seg.display_bytes.len());
                return self.text[..display_byte].chars().count();
            }
        }
        // Hidden gap or outside the block: pick the closest visible boundary.
        if let Some(next) = self.segments.iter().find(|s| source_byte < s.source.start) {
            if prefer_next {
                return next.display.start;
            }
            let previous = self
                .segments
                .iter()
                .take_while(|s| s.source.start < next.source.start)
                .last();
            return previous.map_or(next.display.start, |s| s.display.end);
        }
        self.segments.last().map_or(0, |s| s.display.end)
    }

    /// Convert a character offset in the projection back to a source byte.
    #[must_use]
    pub fn display_to_source(&self, display_char: usize) -> usize {
        if self.segments.is_empty() {
            return self.empty_source;
        }
        let display_char = display_char.min(self.text.chars().count());
        for (index, seg) in self.segments.iter().enumerate() {
            let is_last = index + 1 == self.segments.len();
            let contains = if is_last {
                seg.display.start <= display_char && display_char <= seg.display.end
            } else {
                seg.display.start <= display_char && display_char < seg.display.end
            };
            if contains {
                if seg.atomic {
                    return if display_char <= seg.display.start {
                        seg.source.start
                    } else {
                        seg.source.end
                    };
                }
                let display_byte = char_to_byte(&self.text, display_char);
                let delta = display_byte.saturating_sub(seg.display_bytes.start);
                return (seg.source.start + delta).min(seg.source.end);
            }
        }
        self.segments
            .last()
            .map_or(self.empty_source, |s| s.source.end)
    }

    /// Map a source range to a display character range.
    #[must_use]
    pub fn source_range_to_display(&self, range: &Range<usize>) -> Range<usize> {
        let start = self.source_to_display(range.start, true);
        let end = self.source_to_display(range.end, false);
        start.min(end)..start.max(end)
    }

    /// The visual span for a selection, restricted to this projection.
    #[must_use]
    pub fn selection_display(&self, selection: Selection) -> Option<Range<usize>> {
        let range = selection.range();
        if self.segments.is_empty() {
            return None;
        }
        let first = self.segments.first()?;
        let last = self.segments.last()?;
        if range.end < first.source.start || range.start > last.source.end {
            return None;
        }
        let start = self.source_to_display(range.start, true);
        let end = self.source_to_display(range.end, false);
        Some(start.min(end)..start.max(end))
    }
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    if char_index == 0 {
        return 0;
    }
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

/// Whether the selection reveals a construct's delimiters.
///
/// Only a caret *strictly* inside the construct shows the delimiters. The
/// construct's two outer edges are rendered-side positions: a hidden marker
/// has no visual width, so the caret sitting just before or just after a
/// construct is outside it. A range selection keeps the rendered view, because
/// revealing every overlapped construct would flip the whole line back to
/// source the moment a drag passes over it.
#[must_use]
pub fn reveals(selection: Selection, outer: &Range<usize>) -> bool {
    selection.is_caret() && outer.start < selection.head && selection.head < outer.end
}

/// Reveal syntax when the caret/selection is inside the construct, including a
/// caret placed inside one of the delimiter runs itself.
fn construct_revealed(reveal: Selection, outer: &Range<usize>, marker: &Range<usize>) -> bool {
    if reveal.is_caret() && marker.start < reveal.head && reveal.head < marker.end {
        return true;
    }
    reveals(reveal, outer)
}

#[derive(Clone, Debug)]
struct Piece {
    source: Range<usize>,
    text: String,
    style: InlineStyle,
    kind: SegmentKind,
    atomic: bool,
}

/// Whitespace the inline parser dropped, kept in the display so the caret can
/// travel through it.
fn gap_piece(source: Range<usize>, text: &str) -> Piece {
    Piece {
        source,
        text: text.to_owned(),
        style: InlineStyle::default(),
        kind: SegmentKind::Text,
        atomic: false,
    }
}

/// Build the display projection for a block.
///
/// `reveal` is the current selection. Syntax markers whose construct contains
/// the caret/selection are shown in a dim syntax style; otherwise they are
/// omitted entirely. This is a pure function of `(block, selection)`: there is
/// no "the user is typing" state, because a freshly typed closing delimiter
/// leaves the caret outside the construct and therefore renders immediately.
#[must_use]
pub fn project(block: &Block, source: &str, reveal: Selection) -> Projection {
    let mut pieces: Vec<Piece> = Vec::new();

    // A revealed construct shows its delimiters, so the text there reads as
    // literal source: painting the bold face too would count the emphasis
    // twice. Tokens outside a revealed construct keep their emphasis.
    let revealed: Vec<&InlineMarker> = block
        .markers
        .iter()
        .filter(|marker| construct_revealed(reveal, &marker.outer, &marker.range))
        .collect();

    // Inner tails of hidden constructs, indexed by the source byte right after
    // their content. A display boundary there is the position *between* the
    // content and the closing delimiter; mapping it to the content edge (not
    // to the next visible byte) is what makes `inline code|` echo as
    // `` `inline code|` `` instead of stepping the caret past the construct.
    // Trailing markers end at their construct's outer edge; leading markers
    // start at it, so the test also skips a marker whose run is the whole
    // construct.
    let echo_tails: Vec<usize> = block
        .markers
        .iter()
        .filter(|marker| {
            marker.range.end == marker.outer.end
                && marker.outer.start < marker.range.start
                && !revealed.iter().any(|shown| std::ptr::eq(*shown, *marker))
        })
        .map(|marker| marker.range.start)
        .collect();

    for token in &block.tokens {
        if token.text.is_empty() {
            continue;
        }
        let kind = match token.kind {
            TokenKind::Code => SegmentKind::Code,
            TokenKind::Math => SegmentKind::Math,
            TokenKind::Image => SegmentKind::Image,
            TokenKind::Html => SegmentKind::Code,
            TokenKind::Footnote => SegmentKind::Text,
            TokenKind::Text => SegmentKind::Text,
        };
        let mut style = token.style;
        if revealed.iter().any(|marker| {
            marker.kind == MarkerKind::Strong
                && marker.outer.start <= token.source.start
                && token.source.end <= marker.outer.end
        }) {
            style.bold = false;
        }
        pieces.push(Piece {
            source: token.source.clone(),
            text: token.text.clone(),
            style,
            kind,
            atomic: token.atomic,
        });
    }

    for marker in revealed {
        let raw = &source[marker.range.clone()];
        if raw.is_empty() {
            continue;
        }
        pieces.push(Piece {
            source: marker.range.clone(),
            text: raw.to_owned(),
            style: InlineStyle {
                syntax: true,
                ..InlineStyle::default()
            },
            kind: SegmentKind::Syntax,
            atomic: false,
        });
    }

    // A heading reveals its hashes while the caret is inside the heading's own
    // text. The block range ends after the line's newline, so it cannot be used
    // as the bound: a caret at the start of the next paragraph would otherwise
    // reveal the heading above it. A range selection keeps the rendered view,
    // like inline markers do.
    let heading_touched = block.heading_level().is_some()
        && reveal.is_caret()
        && block.range.start < reveal.head
        && reveal.head <= block.content.end;
    if heading_touched {
        for prefix in &block.prefix {
            if !matches!(prefix.kind, PrefixKind::Heading) {
                continue;
            }
            let raw = &source[prefix.range.clone()];
            if raw.is_empty() {
                continue;
            }
            pieces.push(Piece {
                source: prefix.range.clone(),
                text: raw.to_owned(),
                style: InlineStyle {
                    syntax: true,
                    ..InlineStyle::default()
                },
                kind: SegmentKind::Syntax,
                atomic: false,
            });
        }
    }

    // pulldown drops whitespace at the end of a line (and at the end of the
    // block). The bytes are still in the document, and the caret has to move
    // through them while typing, so paint them as ordinary spaces: otherwise a
    // space typed at the end of a line only appears once the next character
    // makes it interior to the line.
    let mut gaps: Vec<Piece> = Vec::new();
    let mut cursor = block.content.start;
    for piece in &pieces {
        let start = piece
            .source
            .start
            .clamp(block.content.start, block.content.end);
        if start > cursor {
            let raw = &source[cursor..start];
            let before_break = piece.text.starts_with('\n');
            if before_break && raw.bytes().all(|byte| byte == b' ' || byte == b'\t') {
                gaps.push(gap_piece(cursor..start, raw));
            }
        }
        cursor = cursor.max(piece.source.end.min(block.content.end));
    }
    if cursor < block.content.end {
        let raw = &source[cursor..block.content.end];
        if raw.bytes().all(|byte| byte == b' ' || byte == b'\t') {
            gaps.push(gap_piece(cursor..block.content.end, raw));
        }
    }
    pieces.extend(gaps);

    pieces.sort_by_key(|p| {
        (
            p.source.start,
            p.source.end,
            if p.kind == SegmentKind::Syntax { 0 } else { 1 },
        )
    });

    let mut projection = Projection {
        empty_source: block.content.start,
        ..Projection::default()
    };
    let mut display_chars = 0usize;
    let mut display_bytes = 0usize;

    for piece in pieces {
        if piece.text.is_empty() {
            continue;
        }
        let char_count = piece.text.chars().count();
        let byte_count = piece.text.len();
        projection.text.push_str(&piece.text);
        projection.segments.push(Segment {
            display: display_chars..display_chars + char_count,
            display_bytes: display_bytes..display_bytes + byte_count,
            source: piece.source.clone(),
            style: piece.style,
            kind: piece.kind,
            atomic: piece.atomic,
            echo_tail: piece.kind != SegmentKind::Syntax
                && piece.source.start < piece.source.end
                && echo_tails.contains(&piece.source.end),
        });
        display_chars += char_count;
        display_bytes += byte_count;
    }

    projection
}

/// The display text for a marker, useful for source-mode overlays.
#[must_use]
pub fn marker_text<'a>(source: &'a str, marker: &crate::markdown::InlineMarker) -> &'a str {
    &source[marker.range.clone()]
}

#[must_use]
pub fn marker_kind_name(kind: MarkerKind) -> &'static str {
    match kind {
        MarkerKind::Strong => "strong",
        MarkerKind::Emphasis => "emphasis",
        MarkerKind::Strikethrough => "strikethrough",
        MarkerKind::Highlight => "highlight",
        MarkerKind::Code => "code",
        MarkerKind::Link => "link",
        MarkerKind::Image => "image",
        MarkerKind::Math => "math",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parse;

    #[test]
    fn hidden_markers_are_omitted() {
        let md = "A **bold** word";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(0));
        assert_eq!(p.text, "A bold word");
        assert_eq!(p.display_to_source(2), 4);
        assert_eq!(p.display_to_source(6), 10);
        assert_eq!(p.source_to_display(2, true), 2);
    }

    #[test]
    fn highlight_markers_hide_until_the_caret_enters() {
        let md = "a ==b== c";
        let doc = parse(md);
        let idle = project(&doc.blocks[0], md, Selection::caret(0));
        assert_eq!(idle.text, "a b c");
        assert_eq!(idle.display_to_source(2), 4);
        let editing = project(&doc.blocks[0], md, Selection::caret(5));
        assert_eq!(editing.text, "a ==b== c");
    }

    #[test]
    fn trailing_space_stays_in_the_display() {
        let md = "abc ";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(md.len()));
        assert_eq!(p.text, "abc ");
        assert_eq!(p.source_to_display(4, true), 4);
    }

    #[test]
    fn trailing_spaces_before_a_line_break_stay_in_the_display() {
        let md = "abc \ndef";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(3));
        assert_eq!(p.text, "abc \ndef");
    }

    #[test]
    fn trailing_space_in_a_heading_stays_in_the_display() {
        let md = "## abc ";
        let doc = parse(md);
        // A caret on the heading line reveals its hashes, so the whole source
        // line is shown; the trailing space has to survive as well.
        let p = project(&doc.blocks[0], md, Selection::caret(md.len()));
        assert_eq!(p.text, "## abc ");
    }

    #[test]
    fn trailing_space_in_a_list_item_stays_in_the_display() {
        // A tight item's implicit paragraph starts at its first inline event,
        // so the trailing blanks it ends before have to be added back.
        for md in ["- abc ", "* [ ] abc "] {
            let doc = parse(md);
            let p = project(&doc.blocks[0], md, Selection::caret(md.len()));
            assert_eq!(p.text, "abc ", "{md:?}");
            assert_eq!(p.source_to_display(md.len(), true), 4, "{md:?}");
        }
    }

    #[test]
    fn completed_inline_renders_when_the_caret_is_just_past_it() {
        let md = "A **bold** word";
        let doc = parse(md);
        // Typing the closing `**` leaves the caret at the construct's outer
        // edge; that is outside, so the construct renders immediately.
        let p = project(&doc.blocks[0], md, Selection::caret(10));
        assert_eq!(p.text, "A bold word");
        assert_eq!(p.source_to_display(10, true), 6);
    }

    #[test]
    fn markers_reveal_near_caret() {
        let md = "A **bold** word";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(5));
        assert_eq!(p.text, "A **bold** word");
    }

    #[test]
    fn construct_edges_stay_rendered() {
        let md = "A **bold** word";
        let doc = parse(md);
        for head in [2, 10] {
            let p = project(&doc.blocks[0], md, Selection::caret(head));
            assert_eq!(p.text, "A bold word", "outer edge {head} keeps it rendered");
        }
        for head in [4, 8] {
            let p = project(&doc.blocks[0], md, Selection::caret(head));
            assert_eq!(p.text, "A **bold** word", "content edge {head} reveals");
        }
    }

    #[test]
    fn hidden_closing_markers_mark_the_content_tail_for_echo() {
        // The segment that ends at a construct's inner tail tells the shell the
        // display edge there belongs inside the construct, so a caret arriving
        // on it reveals the delimiters (`` `code|` ``).
        let md = "A **bold** word";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(0));
        let bold = p
            .segments
            .iter()
            .find(|segment| segment.source == (4..8))
            .expect("bold content segment");
        assert!(bold.echo_tail);
        assert!(
            !p.segments
                .iter()
                .any(|segment| segment.echo_tail && segment.source.end != 8),
            "only the content tail echoes, not the following text"
        );

        // With the markers on screen there is no hidden gap to bridge.
        let revealed = project(&doc.blocks[0], md, Selection::caret(8));
        assert!(
            revealed.segments.iter().all(|segment| !segment.echo_tail),
            "revealed markers need no echo tail"
        );

        let md = "[Rusk](https://example.com) is here";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(0));
        let text = p
            .segments
            .iter()
            .find(|segment| segment.source == (1..5))
            .expect("link text segment");
        assert!(text.echo_tail);
    }

    #[test]
    fn revealed_strong_markers_drop_bold() {
        // The markers are on screen, so the text is literal source and must not
        // also carry the bold face.
        let md = "A **bold** word";
        let doc = parse(md);
        let revealed = project(&doc.blocks[0], md, Selection::caret(6));
        assert!(revealed.text.contains("**"));
        assert!(
            revealed.segments.iter().all(|segment| !segment.style.bold),
            "bold leaked into echoed source"
        );

        // With the markers hidden the emphasis returns.
        let rendered = project(&doc.blocks[0], md, Selection::caret(0));
        assert!(
            rendered.segments.iter().any(|segment| segment.style.bold),
            "rendered bold is missing"
        );
    }

    #[test]
    fn links_hide_destination_when_the_caret_is_outside() {
        let md = "[Rusk](https://example.com) is here";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(30));
        assert_eq!(p.text, "Rusk is here");
        assert_eq!(p.display_to_source(4), 27);
    }

    #[test]
    fn link_reveals_inside_its_text_but_not_at_its_outer_edges() {
        let md = "[Rusk](https://example.com) is here";
        let doc = parse(md);
        for head in [0, 27] {
            let p = project(&doc.blocks[0], md, Selection::caret(head));
            assert_eq!(p.text, "Rusk is here", "outer edge {head}");
        }
        let p = project(&doc.blocks[0], md, Selection::caret(3));
        assert_eq!(p.text, md);
    }

    #[test]
    fn italic_marker_reveals_inside_its_content() {
        let md = "A *italic* word";
        let doc = parse(md);
        for head in [3, 9] {
            let p = project(&doc.blocks[0], md, Selection::caret(head));
            assert_eq!(p.text, "A *italic* word", "content edge {head}");
        }
        for head in [2, 10] {
            let p = project(&doc.blocks[0], md, Selection::caret(head));
            assert_eq!(p.text, "A italic word", "outer edge {head}");
        }
    }

    #[test]
    fn italic_marker_reveals_inside_a_list_item() {
        let md = "- **Bold**, *italic*, ~~strikethrough~~, and `inline code` render in place.";
        let doc = parse(md);
        let head = md.find("italic").expect("italic") + 2;
        let p = project(&doc.blocks[0], md, Selection::caret(head));
        assert!(p.text.contains("*italic*"), "projection was {}", p.text);
    }

    #[test]
    fn heading_marker_reveals_at_content_start() {
        let md = "# Title";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(2));
        assert_eq!(p.text, "# Title");
    }

    #[test]
    fn heading_is_rendered_from_its_block_start() {
        let md = "# Title";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(0));
        assert_eq!(p.text, "Title");
        let p = project(&doc.blocks[0], md, Selection::caret(7));
        assert_eq!(p.text, "# Title");
    }

    #[test]
    fn heading_does_not_reveal_from_the_line_below() {
        let md = "# Title\nbody\n";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(8));
        assert_eq!(p.text, "Title", "the next paragraph must not reveal it");
    }

    #[test]
    fn heading_marker_reveals_at_content_end() {
        let md = "# Title";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(7));
        assert_eq!(p.text, "# Title");
    }

    #[test]
    fn heading_marker_is_revealed_inside_heading() {
        let md = "# Title";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(4));
        assert_eq!(p.text, "# Title");
    }

    #[test]
    fn footnote_is_not_styled_as_code() {
        let md = "Text[^1]\n\n[^1]: note";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(0));
        let footnote = p
            .segments
            .iter()
            .find(|s| s.style.footnote)
            .expect("footnote segment");
        assert_eq!(footnote.kind, SegmentKind::Text);
    }

    #[test]
    fn soft_break_stays_a_line_break_in_the_projection() {
        let md = "one\ntwo";
        let doc = parse(md);
        let p = project(&doc.blocks[0], md, Selection::caret(0));
        assert_eq!(p.text, "one\ntwo");
        assert_eq!(p.display_to_source(3), 3);
        assert_eq!(p.display_to_source(4), 4);
        assert_eq!(p.source_to_display(4, true), 4);
    }
}
