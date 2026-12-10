//! Markdown parsing into a *concrete* view: every block and every inline run
//! keeps its byte range in the canonical source.
//!
//! The parser never builds an alternate document that would need to be
//! serialized back. It only labels source ranges with meaning.

mod blocks;
mod inline;
mod literal;

pub use blocks::{
    Block, BlockKind, CodeBlockInfo, ImageInfo, InlineMarker, InlineStyle, InlineToken, ListKind,
    ListMarker, MarkerKind, OutlineItem, ParsedDocument, Prefix, PrefixKind, TableCell, TableData,
    TableRowData, TokenKind, parse, parse_provisional,
};

/// Column alignment of a GFM table, re-exported for renderers.
pub use pulldown_cmark::Alignment;

fn options() -> pulldown_cmark::Options {
    use pulldown_cmark::Options;
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM
        | Options::ENABLE_HEADING_ATTRIBUTES
}

/// The destination of the link whose visible label covers `byte`.
///
/// Used by the shell to open a link under the pointer; the destination only
/// exists in the parse, so the source has to be walked again rather than read
/// from the rendered runs.
#[must_use]
pub fn link_at(source: &str, byte: usize) -> Option<String> {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};

    let mut stack: Vec<(String, Option<(usize, usize)>)> = Vec::new();
    let mut found = None;
    for (event, range) in Parser::new_ext(source, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                stack.push((dest_url.to_string(), None));
            }
            Event::End(TagEnd::Link) => {
                if let Some((url, Some((start, end)))) = stack.pop()
                    && start <= byte
                    && byte <= end
                {
                    found = Some(url);
                }
            }
            Event::Text(_) | Event::Code(_) | Event::InlineMath(_) if !stack.is_empty() => {
                if let Some((_, span)) = stack.last_mut() {
                    let (start, end) = span.get_or_insert((range.start, range.end));
                    *start = (*start).min(range.start);
                    *end = (*end).max(range.end);
                }
            }
            _ => {}
        }
    }
    found
}

/// Render canonical Markdown to HTML for export. Inline HTML is passed through
/// by pulldown-cmark, matching the editor's source-first philosophy.
#[must_use]
pub fn to_html(source: &str) -> String {
    use pulldown_cmark::{Parser, html};
    let parser = Parser::new_ext(source, options());
    let mut output = String::with_capacity(source.len() * 2);
    html::push_html(&mut output, parser);
    output
}

#[cfg(test)]
mod tests {
    use super::link_at;

    #[test]
    fn a_byte_inside_the_label_finds_its_destination() {
        let source = "see [the docs](https://example.com/a) now";
        let byte = source.find("docs").expect("label");
        assert_eq!(
            link_at(source, byte).as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(link_at(source, 0), None, "plain text has no link");
    }

    #[test]
    fn an_automatic_link_is_its_own_destination() {
        let source = "go to <https://example.com>";
        let byte = source.find("example").expect("label");
        assert_eq!(
            link_at(source, byte).as_deref(),
            Some("https://example.com")
        );
    }
}
