//! Inline event collection.
//!
//! Inline runs are taken directly from pulldown-cmark's event stream, so their
//! ranges are exact even inside block quotes, where continuation lines carry
//! `> ` prefixes that are not part of the paragraph text.

use std::ops::Range;

use pulldown_cmark::{Event, Tag, TagEnd};

use super::blocks::{InlineMarker, InlineStyle, InlineToken, MarkerKind, TokenKind};

#[derive(Clone, Debug)]
struct Frame {
    kind: MarkerKind,
    range: Range<usize>,
    first: Option<usize>,
    last: Option<usize>,
    url: Option<String>,
}

#[derive(Default, Debug)]
pub struct InlineCollector {
    frames: Vec<Frame>,
    pub tokens: Vec<InlineToken>,
    pub markers: Vec<InlineMarker>,
    pub plain_text: String,
    pub image: Option<(Range<usize>, String, String)>,
}

impl InlineCollector {
    #[must_use]
    pub fn style(&self) -> InlineStyle {
        let mut style = InlineStyle::default();
        for frame in &self.frames {
            match frame.kind {
                MarkerKind::Strong => style.bold = true,
                MarkerKind::Emphasis => style.italic = true,
                MarkerKind::Strikethrough => style.strikethrough = true,
                MarkerKind::Highlight => style.highlight = true,
                MarkerKind::Link => style.link = true,
                MarkerKind::Image => style.image = true,
                MarkerKind::Code => style.code = true,
                MarkerKind::Math => style.math = true,
            }
        }
        style
    }

    fn url(&self) -> Option<String> {
        self.frames.iter().rev().find_map(|frame| frame.url.clone())
    }

    fn note_token(&mut self, range: &Range<usize>) {
        for frame in &mut self.frames {
            frame.first.get_or_insert(range.start);
            frame.last = Some(range.end);
        }
    }

    fn push_token(&mut self, token: InlineToken) {
        self.note_token(&token.source);
        self.plain_text.push_str(&token.text);
        self.tokens.push(token);
    }

    pub fn start(&mut self, tag: &Tag<'_>, range: Range<usize>) {
        let (kind, url) = match tag {
            Tag::Strong => (MarkerKind::Strong, None),
            Tag::Emphasis => (MarkerKind::Emphasis, None),
            Tag::Strikethrough => (MarkerKind::Strikethrough, None),
            Tag::Link { dest_url, .. } => (MarkerKind::Link, Some(dest_url.to_string())),
            Tag::Image { dest_url, .. } => (MarkerKind::Image, Some(dest_url.to_string())),
            _ => return,
        };
        if kind == MarkerKind::Image {
            self.image = Some((
                range.clone(),
                String::new(),
                url.clone().unwrap_or_default(),
            ));
        }
        self.frames.push(Frame {
            kind,
            range,
            first: None,
            last: None,
            url,
        });
    }

    pub fn end(&mut self, end: TagEnd) {
        let kind = match end {
            TagEnd::Strong => MarkerKind::Strong,
            TagEnd::Emphasis => MarkerKind::Emphasis,
            TagEnd::Strikethrough => MarkerKind::Strikethrough,
            TagEnd::Link => MarkerKind::Link,
            TagEnd::Image => MarkerKind::Image,
            _ => return,
        };
        let Some(index) = self.frames.iter().rposition(|frame| frame.kind == kind) else {
            return;
        };
        let frame = self.frames.remove(index);
        if let (Some(first), Some(last)) = (frame.first, frame.last) {
            if frame.range.start < first {
                self.markers.push(InlineMarker {
                    range: frame.range.start..first,
                    outer: frame.range.clone(),
                    kind,
                });
            }
            if last < frame.range.end {
                self.markers.push(InlineMarker {
                    range: last..frame.range.end,
                    outer: frame.range.clone(),
                    kind,
                });
            }
            if kind == MarkerKind::Image
                && let Some((range, alt, url)) = self.image.take()
            {
                let alt_text = self
                    .tokens
                    .iter()
                    .filter(|t| range.start <= t.source.start && t.source.end <= range.end)
                    .map(|t| t.text.as_str())
                    .collect::<String>();
                self.image = Some((range, alt_text, url));
                let _ = alt;
            }
        }
    }

    pub fn text(&mut self, text: &str, range: Range<usize>, atomic: bool) {
        let style = self.style();
        let url = self.url();
        self.push_token(InlineToken {
            text: text.to_owned(),
            source: range,
            style,
            kind: TokenKind::Text,
            url,
            atomic,
        });
    }

    pub fn code(&mut self, text: &str, range: Range<usize>, source: &str) {
        let raw = &source[range.clone()];
        let leading = raw.chars().take_while(|c| *c == '`').count();
        let trailing = raw.chars().rev().take_while(|c| *c == '`').count();
        if leading == 0 || trailing == 0 || leading + trailing > raw.len() {
            return;
        }
        let inner_start = range.start + leading;
        let inner_end = range.end.saturating_sub(trailing);
        if inner_start > inner_end {
            return;
        }
        let inner = &source[inner_start..inner_end];
        let display = text.to_owned();
        let marker_style = self.style();
        let _ = marker_style;
        self.push_token(InlineToken {
            text: display.clone(),
            source: inner_start..inner_end,
            style: InlineStyle {
                code: true,
                ..self.style()
            },
            kind: TokenKind::Code,
            url: self.url(),
            atomic: inner.trim() != display || inner != display,
        });
        if range.start < inner_start {
            self.markers.push(InlineMarker {
                range: range.start..inner_start,
                outer: range.clone(),
                kind: MarkerKind::Code,
            });
        }
        if inner_end < range.end {
            self.markers.push(InlineMarker {
                range: inner_end..range.end,
                outer: range.clone(),
                kind: MarkerKind::Code,
            });
        }
    }

    pub fn soft_break(&mut self, range: Range<usize>) {
        let style = self.style();
        self.push_token(InlineToken {
            // A soft break is still a line break in the source, so the
            // projection shows it as one instead of folding it to a space.
            text: "\n".to_owned(),
            source: range,
            style,
            kind: TokenKind::Text,
            url: self.url(),
            atomic: true,
        });
    }

    pub fn hard_break(&mut self, range: Range<usize>) {
        let style = self.style();
        self.push_token(InlineToken {
            text: "\n".to_owned(),
            source: range,
            style,
            kind: TokenKind::Text,
            url: self.url(),
            atomic: true,
        });
    }

    pub fn math(&mut self, text: &str, range: Range<usize>, source: &str, display_block: bool) {
        let raw = &source[range.clone()];
        let delimiter = if display_block { 2 } else { 1 };
        let inner_start = range.start + delimiter;
        let inner_end = range.end.saturating_sub(delimiter);
        if inner_start > inner_end || !raw.starts_with('$') {
            return;
        }
        let inner = &source[inner_start..inner_end];
        self.push_token(InlineToken {
            text: text.to_owned(),
            source: inner_start..inner_end,
            style: InlineStyle {
                math: true,
                ..self.style()
            },
            kind: TokenKind::Math,
            // Math bodies are literal LaTeX: when the event text matches the
            // source bytes the caret can map into them and edit in place.
            atomic: text != inner,
            url: None,
        });
        if range.start < inner_start {
            self.markers.push(InlineMarker {
                range: range.start..inner_start,
                outer: range.clone(),
                kind: MarkerKind::Math,
            });
        }
        if inner_end < range.end {
            self.markers.push(InlineMarker {
                range: inner_end..range.end,
                outer: range.clone(),
                kind: MarkerKind::Math,
            });
        }
    }

    pub fn footnote(&mut self, label: &str, range: Range<usize>) {
        self.push_token(InlineToken {
            text: footnote_label(label),
            source: range,
            style: InlineStyle {
                footnote: true,
                ..self.style()
            },
            kind: TokenKind::Footnote,
            url: None,
            atomic: true,
        });
    }

    pub fn html(&mut self, text: &str, range: Range<usize>) {
        self.push_token(InlineToken {
            text: text.to_owned(),
            source: range,
            style: InlineStyle {
                code: true,
                ..self.style()
            },
            kind: TokenKind::Html,
            url: None,
            atomic: true,
        });
    }

    /// Images are represented by their alt text but keep the complete image
    /// syntax as markers, so the image can be revealed and edited.
    pub fn finish_image_alt(&mut self) {
        if let Some((range, _alt, _url)) = &self.image {
            let alt = self
                .tokens
                .iter()
                .filter(|t| range.start <= t.source.start && t.source.end <= range.end)
                .map(|t| t.text.as_str())
                .collect::<String>();
            if let Some((_, existing, _)) = &mut self.image {
                *existing = alt;
            }
        }
    }

    /// Recover `==highlight==` spans from the source.
    ///
    /// pulldown has no extension for this syntax: it emits the delimiters as
    /// ordinary text, so the pairs are found here. Delimiters must be exactly
    /// two `=`, unescaped, and outside code/math/marker ranges; the span
    /// between them is split out of the text tokens and marked so it can carry
    /// a background.
    fn highlight(&mut self, source: &str, scan: Range<usize>) {
        let scan = scan.start.min(source.len())..scan.end.min(source.len());
        if scan.is_empty()
            || !source
                .get(scan.clone())
                .is_some_and(|text| text.contains("=="))
        {
            return;
        }
        let mut blocked: Vec<Range<usize>> = self
            .markers
            .iter()
            .map(|marker| marker.range.clone())
            .collect();
        for token in &self.tokens {
            if !highlightable(token) {
                blocked.push(token.source.clone());
            }
        }
        blocked.sort_by_key(|range| range.start);

        let mut pairs: Vec<(Range<usize>, Range<usize>)> = Vec::new();
        let mut from = scan.start;
        while let Some(open) = next_delimiter(source, from, scan.end, &blocked) {
            let Some(close) = next_delimiter(source, open.end, scan.end, &blocked) else {
                break;
            };
            let has_text = source[open.end..close.start]
                .chars()
                .any(|c| !c.is_whitespace())
                && self.tokens.iter().any(|token| {
                    highlightable(token)
                        && token.source.start < close.start
                        && open.end < token.source.end
                });
            if has_text {
                pairs.push((open.clone(), close.clone()));
            }
            from = close.end;
        }
        if pairs.is_empty() {
            return;
        }

        let mut delimiters: Vec<Range<usize>> = pairs
            .iter()
            .flat_map(|(open, close)| [open.clone(), close.clone()])
            .collect();
        delimiters.sort_by_key(|range| range.start);
        let mut boundaries: Vec<usize> = delimiters.iter().flat_map(|d| [d.start, d.end]).collect();
        boundaries.sort_unstable();
        boundaries.dedup();

        let mut split = Vec::with_capacity(self.tokens.len());
        for token in std::mem::take(&mut self.tokens) {
            if !highlightable(&token) {
                split.push(token);
                continue;
            }
            let inside: Vec<usize> = boundaries
                .iter()
                .copied()
                .filter(|boundary| token.source.start < *boundary && *boundary < token.source.end)
                .collect();
            let mut piece_start = token.source.start;
            let mut offset = 0;
            let mut pieces = Vec::new();
            for boundary in inside {
                let relative = boundary - token.source.start;
                if !token.text.is_char_boundary(relative) {
                    continue;
                }
                let mut piece = token.clone();
                piece.source = piece_start..boundary;
                piece.text = token.text[offset..relative].to_owned();
                pieces.push(piece);
                piece_start = boundary;
                offset = relative;
            }
            let mut tail = token;
            tail.source = piece_start..tail.source.end;
            tail.text = tail.text[offset..].to_owned();
            pieces.push(tail);
            split.extend(
                pieces
                    .into_iter()
                    .filter(|piece| !delimiters.contains(&piece.source)),
            );
        }

        for (open, close) in &pairs {
            for token in &mut split {
                if highlightable(token)
                    && open.end <= token.source.start
                    && token.source.end <= close.start
                {
                    token.style.highlight = true;
                }
            }
            let outer = open.start..close.end;
            self.markers.push(InlineMarker {
                range: open.clone(),
                outer: outer.clone(),
                kind: MarkerKind::Highlight,
            });
            self.markers.push(InlineMarker {
                range: close.clone(),
                outer,
                kind: MarkerKind::Highlight,
            });
        }
        self.tokens = split;
    }

    #[allow(clippy::type_complexity)]
    #[must_use]
    pub fn into_parts(
        mut self,
        source: &str,
        scan: Range<usize>,
    ) -> (
        Vec<InlineToken>,
        Vec<InlineMarker>,
        Option<(Range<usize>, String, String)>,
    ) {
        self.finish_image_alt();
        self.highlight(source, scan);
        (self.tokens, self.markers, self.image)
    }
}

/// Whether the token is ordinary text whose bytes can be split around a
/// highlight delimiter. Code, math, images and atomic runs stay untouched.
fn highlightable(token: &InlineToken) -> bool {
    token.kind == TokenKind::Text
        && !token.atomic
        && !token.style.code
        && !token.style.math
        && !token.style.footnote
        && !token.style.image
}

/// The next exact `==` run inside `from..end`, skipping escaped pairs and any
/// pair that touches a blocked range.
pub(super) fn next_delimiter(
    source: &str,
    from: usize,
    end: usize,
    blocked: &[Range<usize>],
) -> Option<Range<usize>> {
    let bytes = source.as_bytes();
    let mut at = from;
    while at + 1 < end {
        if bytes[at] == b'=' && bytes[at + 1] == b'=' {
            let exact = (at == 0 || bytes[at - 1] != b'=')
                && (at + 2 >= bytes.len() || bytes[at + 2] != b'=');
            let escaped = {
                let mut backslashes = 0;
                let mut index = at;
                while index > 0 && bytes[index - 1] == b'\\' {
                    backslashes += 1;
                    index -= 1;
                }
                backslashes % 2 == 1
            };
            let blocked = blocked
                .iter()
                .any(|range| range.start < at + 2 && at < range.end);
            if exact && !escaped && !blocked {
                return Some(at..at + 2);
            }
        }
        at += 1;
    }
    None
}

/// Render a footnote label without its source marker: numbers become
/// superscript digits, anything else is shown in brackets.
fn footnote_label(label: &str) -> String {
    const SUPERSCRIPT: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    if !label.is_empty() && label.bytes().all(|byte| byte.is_ascii_digit()) {
        label
            .bytes()
            .map(|byte| SUPERSCRIPT[(byte - b'0') as usize])
            .collect()
    } else {
        format!("[{label}]")
    }
}

/// Translate a pulldown event into collector calls. Returns true when the event
/// was an inline event (and the caller should not treat it as block-level).
pub fn handle_inline(
    collector: &mut InlineCollector,
    event: &Event<'_>,
    range: Range<usize>,
    source: &str,
) -> bool {
    match event {
        Event::Start(
            tag @ (Tag::Strong
            | Tag::Emphasis
            | Tag::Strikethrough
            | Tag::Link { .. }
            | Tag::Image { .. }),
        ) => {
            collector.start(tag, range);
            true
        }
        Event::End(
            end @ (TagEnd::Strong
            | TagEnd::Emphasis
            | TagEnd::Strikethrough
            | TagEnd::Link
            | TagEnd::Image),
        ) => {
            collector.end(*end);
            true
        }
        Event::Text(text) => {
            let atomic = &source[range.clone()] != text.as_ref();
            collector.text(text, range, atomic);
            true
        }
        Event::Code(text) => {
            collector.code(text, range, source);
            true
        }
        Event::SoftBreak => {
            collector.soft_break(range);
            true
        }
        Event::HardBreak => {
            collector.hard_break(range);
            true
        }
        Event::InlineMath(text) => {
            collector.math(text, range, source, false);
            true
        }
        Event::DisplayMath(text) => {
            collector.math(text, range, source, true);
            true
        }
        Event::FootnoteReference(label) => {
            collector.footnote(label, range);
            true
        }
        Event::InlineHtml(text) => {
            collector.html(text, range);
            true
        }
        _ => false,
    }
}
