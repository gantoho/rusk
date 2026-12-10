//! Source-level search. UI shells keep only the current index and highlights;
//! what matches is a property of the document text.

use std::ops::Range;

use crate::Selection;

/// Non-overlapping matches of `query`, in order, as source byte ranges.
///
/// Case-insensitive matching folds Unicode (`'İ'` lowercases to two
/// characters), so folded offsets are mapped back onto the source span that
/// produced them.
#[must_use]
pub fn find_all(text: &str, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    if case_sensitive {
        let mut matches = Vec::new();
        let mut cursor = 0usize;
        while cursor <= text.len() {
            let Some(offset) = text[cursor..].find(query) else {
                break;
            };
            let start = cursor + offset;
            let end = start + query.len();
            matches.push(start..end);
            cursor = end.max(start + 1);
        }
        return matches;
    }
    let (haystack, spans) = fold(text);
    let (folded, _) = fold(query);
    let mut matches = Vec::new();
    let mut cursor = 0usize;
    while cursor <= haystack.len() {
        let Some(offset) = haystack[cursor..].find(&folded) else {
            break;
        };
        let start = cursor + offset;
        let end = start + folded.len();
        // Map the folded range back to the source span that produced it, so
        // every match still starts and ends on a source character.
        matches.push(spans[start].0..spans[end].1);
        cursor = end.max(start + 1);
    }
    matches
}

/// Case-fold `text`, returning the folded string plus a span table: for every
/// byte offset in the folded output, the source range that produced it. The
/// opening boundary of a character's fold holds its position (a match may
/// start there); offsets inside the fold hold the whole character, so a match
/// ending mid-fold still lands on the character's end. Folding can grow text
/// (`'İ'` folds to two characters), which is why folded offsets must never be
/// used as source offsets directly.
fn fold(text: &str) -> (String, Vec<(usize, usize)>) {
    let mut folded = String::with_capacity(text.len());
    let mut spans: Vec<(usize, usize)> = Vec::with_capacity(text.len() + 1);
    for (offset, ch) in text.char_indices() {
        let len = ch.len_utf8();
        let start = folded.len();
        for lower in ch.to_lowercase() {
            folded.push(lower);
        }
        while spans.len() < start + 1 {
            spans.push((offset, offset));
        }
        spans[start] = (offset, offset);
        while spans.len() <= folded.len() {
            spans.push((offset, offset + len));
        }
    }
    spans.resize_with(folded.len() + 1, || (text.len(), text.len()));
    (folded, spans)
}

/// The match the selection points at: an exact selection first, then a match
/// the caret touches, then the first match at or after the caret, then the
/// last one ending before the anchor. `None` only when there are no matches.
#[must_use]
pub fn find_current(matches: &[Range<usize>], selection: Selection) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    let range = selection.range();
    if let Some(index) = matches.iter().position(|found| *found == range) {
        return Some(index);
    }
    let head = selection.head;
    if let Some(index) = matches
        .iter()
        .position(|found| found.start <= head && head <= found.end)
    {
        return Some(index);
    }
    if let Some(index) = matches.iter().position(|found| found.start >= head) {
        return Some(index);
    }
    matches
        .iter()
        .rposition(|found| found.end <= selection.anchor)
        .or(Some(matches.len() - 1))
}

/// The match after `current`, wrapping to the first.
#[must_use]
pub fn step_forward(current: Option<usize>, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        current.map_or(0, |index| (index + 1) % len)
    }
}

/// The match before `current`, wrapping to the last.
#[must_use]
pub fn step_backward(current: Option<usize>, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        current.map_or(len - 1, |index| (index + len - 1) % len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(pairs: &[(usize, usize)]) -> Vec<Range<usize>> {
        pairs.iter().map(|(start, end)| *start..*end).collect()
    }

    #[test]
    fn matches_are_non_overlapping_and_case_insensitive_by_default() {
        assert_eq!(find_all("aaaa", "aa", false), vec![0..2, 2..4]);
        assert_eq!(find_all("Alpha alpha", "ALPHA", false), vec![0..5, 6..11]);
        assert_eq!(find_all("你好世界你好", "你好", false), vec![0..6, 12..18]);
        assert!(find_all("abc", "", false).is_empty());
        assert!(find_all("abc", "zz", false).is_empty());
    }

    #[test]
    fn case_sensitive_search_keeps_the_exact_case() {
        assert_eq!(find_all("Alpha alpha", "Alpha", true), vec![0..5]);
        assert!(find_all("Alpha alpha", "ALPHA", true).is_empty());
    }

    #[test]
    fn case_insensitive_offsets_survive_a_fold_that_grows() {
        // 'İ' lowercases to two characters, so folded offsets are not source
        // offsets. A match through it must cover the whole source character,
        // and matches after it must still land on their own boundaries.
        assert_eq!(find_all("İa i", "i", false), vec![0..2, 4..5]);
        assert_eq!(find_all("İa i", "i", true), vec![4..5]);
    }

    #[test]
    fn the_current_match_prefers_an_exact_selection() {
        let found = ranges(&[(0, 3), (8, 11), (16, 19)]);
        // A selection exactly on a match wins, whatever its direction.
        assert_eq!(find_current(&found, Selection::new(8, 11)), Some(1));
        assert_eq!(find_current(&found, Selection::new(11, 8)), Some(1));
        // The caret inside a match counts as that match.
        assert_eq!(find_current(&found, Selection::caret(1)), Some(0));
        // A caret in the gap between matches points at the next one.
        assert_eq!(find_current(&found, Selection::caret(5)), Some(1));
        // A caret past the last match points back at it.
        assert_eq!(find_current(&found, Selection::caret(30)), Some(2));
        // No matches at all.
        assert_eq!(find_current(&[], Selection::caret(0)), None);
    }

    #[test]
    fn stepping_wraps_in_both_directions() {
        assert_eq!(step_forward(Some(2), 3), 0);
        assert_eq!(step_backward(Some(0), 3), 2);
        // With no current match: forward starts at the first, back at the last.
        assert_eq!(step_forward(None, 3), 0);
        assert_eq!(step_backward(None, 3), 2);
        // A single match steps onto itself.
        assert_eq!(step_forward(Some(0), 1), 0);
        assert_eq!(step_backward(Some(0), 1), 0);
    }
}
