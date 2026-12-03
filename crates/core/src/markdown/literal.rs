//! Reading rules for constructs that are still being typed.
//!
//! The renderer is a pure function of the source, so it cannot ask "did the
//! author finish this yet?". Rusk answers that question from the syntax alone:
//!
//! - a block marker only counts as a construct once its declaration key — a
//!   space or tab after `#`, `-`, `+`, `*`, `1.`, `1)` — is present;
//! - a fenced code block only counts once its closing fence exists.
//!
//! Everything else stays literal text, so half-typed syntax can never restyle
//! a line or swallow the document below it. This is the whole "render timing"
//! model: no editor state, no draft mode, no temporarily inserted closers to
//! make the parser behave. `parse` decides from bytes alone, which also means a
//! file that was saved mid-edit opens exactly as it looked while typing.

use std::ops::Range;

use super::blocks::{Block, BlockKind, InlineStyle, InlineToken, PrefixKind, TokenKind};

/// The byte range of a fenced block's opening run (` ``` ` / `~~~`), when the
/// block has no closing fence and must therefore be read as literal text.
///
/// `source` must be the text this block was parsed from; the range is expressed
/// in that text. Callers mask the range (keeping its length) and parse again, so
/// the lines below the opener are no longer swallowed by it.
pub(crate) fn unclosed_fence_run(block: &Block, source: &str) -> Option<Range<usize>> {
    let BlockKind::CodeBlock(info) = &block.kind else {
        return None;
    };
    if !info.fenced {
        return None;
    }
    let closing_fences = block
        .prefix
        .iter()
        .filter(|prefix| prefix.kind == PrefixKind::Fence)
        .count();
    if closing_fences >= 2 {
        return None;
    }
    let line_start = block.range.start;
    let rest = source.get(line_start..)?;
    let indent = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    if indent > 3 {
        return None;
    }
    let rest = &rest[indent..];
    let fence = rest.chars().next().filter(|ch| *ch == '`' || *ch == '~')?;
    let run = rest.chars().take_while(|ch| *ch == fence).count();
    if run < 3 {
        return None;
    }
    Some(line_start + indent..line_start + indent + run)
}

/// Restore the display text of tokens that were parsed from masked bytes.
///
/// Masking keeps every byte offset intact, so a token that covers masked bytes
/// still points at the real source. Its text, though, came from the mask (`xxx`)
/// and has to be read back from `source`. Because the mask is the same length as
/// the run it hides, the restored text maps linearly onto its source range, so
/// caret movement inside the token stays exact.
pub(crate) fn repair_literal_tokens(blocks: &mut [Block], source: &str, runs: &[Range<usize>]) {
    if runs.is_empty() {
        return;
    }
    for block in blocks {
        for token in &mut block.tokens {
            let masked = runs
                .iter()
                .any(|run| run.start < token.source.end && token.source.start < run.end);
            if masked
                && let Some(raw) = source.get(token.source.clone())
                && raw != token.text
            {
                token.text = raw.to_owned();
            }
        }
    }
}

/// Demote block markers that have no declaration key to literal paragraphs.
///
/// `#` on its own is an empty ATX heading to CommonMark, and `-` on its own is
/// an empty list item. Rendering those means the line restyles itself the moment
/// the first marker byte is typed, then restyles again as soon as the next
/// character turns it back into a paragraph. Rusk waits for the space instead,
/// so the line keeps the shape the author is actually building.
pub(crate) fn demote_uncommitted(blocks: &mut [Block], source: &str) {
    for block in blocks.iter_mut() {
        let uncommitted = match &block.kind {
            BlockKind::Heading(_) => {
                block.content.is_empty() && !any_prefix_has_space(block, source)
            }
            BlockKind::Paragraph => {
                block.content.is_empty()
                    && block
                        .list_marker
                        .as_ref()
                        .is_some_and(|marker| !has_space(source, &marker.source))
            }
            _ => false,
        };
        if uncommitted {
            *block = literal_line_block(block, source);
        }
    }
}

fn any_prefix_has_space(block: &Block, source: &str) -> bool {
    block
        .prefix
        .iter()
        .any(|prefix| has_space(source, &prefix.range))
}

fn has_space(source: &str, range: &Range<usize>) -> bool {
    source
        .get(range.clone())
        .is_some_and(|raw| raw.contains(' ') || raw.contains('\t'))
}

/// The paragraph a block becomes when its syntax is not committed: one text run
/// covering the rest of the construct's own line, marker bytes included.
///
/// The line starts at the block's range, not at the physical line start: a list
/// item or heading inside a blockquote begins after the `> ` prefixes, and those
/// bytes stay structural (the quote bar draws them). Only the construct's own
/// bytes become text.
fn literal_line_block(block: &Block, source: &str) -> Block {
    let content_start = block.range.start.min(source.len());
    let line_end = source[content_start..]
        .find('\n')
        .map_or(source.len(), |offset| content_start + offset);
    let content_end = content_start + source[content_start..line_end].trim_end_matches('\r').len();
    let content = content_start..content_end;
    Block {
        kind: BlockKind::Paragraph,
        range: content.clone(),
        content: content.clone(),
        prefix: Vec::new(),
        quote_depth: block.quote_depth,
        list_depth: block.list_depth,
        list_marker: None,
        line: block.line,
        tokens: vec![InlineToken {
            text: source[content.clone()].to_owned(),
            source: content,
            style: InlineStyle::default(),
            kind: TokenKind::Text,
            url: None,
            atomic: false,
        }],
        markers: Vec::new(),
        table: None,
        image: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parse;

    fn kinds(source: &str) -> Vec<(String, String)> {
        parse(source)
            .blocks
            .iter()
            .map(|block| (format!("{:?}", block.kind), block.plain_text()))
            .collect()
    }

    #[test]
    fn bare_atx_markers_stay_literal_until_the_space_arrives() {
        for source in ["#", "##", "######"] {
            let blocks = kinds(source);
            assert_eq!(blocks.len(), 1, "{source:?}");
            assert!(blocks[0].0.starts_with("Paragraph"), "{source:?}");
            assert_eq!(blocks[0].1, source);
        }
        let blocks = kinds("# ");
        assert!(blocks[0].0.starts_with("Heading(1)"), "# + space commits");
    }

    #[test]
    fn bare_list_markers_stay_literal_until_the_space_arrives() {
        for source in ["-", "+", "*", "1.", "1)"] {
            let blocks = kinds(source);
            assert_eq!(blocks.len(), 1, "{source:?}");
            assert!(blocks[0].0.starts_with("Paragraph"), "{source:?}");
            assert_eq!(blocks[0].1, source);
        }
        for source in ["- ", "1. ", "- [ ]"] {
            let doc = parse(source);
            assert!(doc.blocks[0].list_marker.is_some(), "{source:?} commits");
        }
    }

    #[test]
    fn unclosed_fence_stays_literal_and_does_not_swallow_the_document() {
        let source = "```\n# still a heading\n";
        let blocks = kinds(source);
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        assert!(blocks[0].0.starts_with("Paragraph"));
        assert_eq!(blocks[0].1, "```");
        assert!(blocks[1].0.starts_with("Heading(1)"));
    }

    #[test]
    fn unclosed_fence_with_an_info_string_keeps_its_text() {
        let blocks = kinds("```rust\n");
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].1, "```rust");
    }

    #[test]
    fn a_closed_fence_is_still_a_code_block() {
        let doc = parse("```rust\nfn main() {}\n```\n");
        assert!(matches!(doc.blocks[0].kind, BlockKind::CodeBlock(_)));
        assert_eq!(doc.blocks[0].content.len(), "fn main() {}".len());
    }

    #[test]
    fn a_fenced_code_block_inside_a_quote_stays_code() {
        // Every continuation line carries `> `, including the closing fence.
        // Fence detection must strip exactly those markers, or the block looks
        // unclosed and is demoted to literal paragraph text.
        let doc = parse("> ```js\n> one()\n> ```\n");
        assert!(matches!(doc.blocks[0].kind, BlockKind::CodeBlock(_)));
        assert_eq!(
            doc.blocks[0]
                .prefix
                .iter()
                .filter(|prefix| prefix.kind == PrefixKind::Fence)
                .count(),
            2,
            "both fences hidden"
        );
    }

    #[test]
    fn several_unclosed_fences_all_stay_literal() {
        let source = "```\na\n```\n```\nb\n";
        let doc = parse(source);
        let code_blocks = doc
            .blocks
            .iter()
            .filter(|block| matches!(block.kind, BlockKind::CodeBlock(_)))
            .count();
        assert_eq!(code_blocks, 1, "only the closed fence is code");
        assert!(
            doc.blocks
                .iter()
                .any(|block| block.plain_text().starts_with("```"))
        );
    }

    #[test]
    fn demoted_markers_keep_their_line_and_list_depth() {
        let doc = parse("- a\n-\n");
        let literal = doc.blocks.last().expect("literal item");
        assert_eq!(literal.plain_text(), "-");
        assert_eq!(literal.content, 4..5);
        assert!(literal.list_marker.is_none());
    }

    #[test]
    fn demoted_markers_inside_a_quote_leave_the_quote_prefix_structural() {
        let doc = parse("> #\n> -\n");
        let texts: Vec<String> = doc.blocks.iter().map(Block::plain_text).collect();
        assert_eq!(texts, ["#", "-"]);
        assert!(doc.blocks.iter().all(|block| block.quote_depth == 1));
        assert_eq!(doc.blocks[0].content, 2..3);
    }

    #[test]
    fn demotion_happens_after_token_repair() {
        let doc = parse("```\n");
        assert_eq!(doc.blocks[0].tokens[0].text, "```");
        assert_eq!(doc.blocks[0].tokens[0].source, 0..3);
        assert!(!doc.blocks[0].tokens[0].atomic);
    }
}
