//! Pure text-boundary algorithms over canonical source bytes.
//!
//! Nothing here knows about fonts, wrapping or themes; callers pass UTF-8 text
//! and byte offsets, exactly like [`crate::Document`]. Word and line ranges are
//! what double/triple click and word deletion need, so they live with the
//! document rather than with any particular UI.

/// The start of the word before `pos`.
///
/// Leading whitespace is skipped first, then the run of non-whitespace before
/// it; emoji and combining marks are stepped over as whole grapheme-like units
/// by the caller where that matters.
#[must_use]
pub fn word_left(text: &str, pos: usize) -> usize {
    let mut index = pos.min(text.len());
    while index > 0 {
        let prev = text[..index]
            .char_indices()
            .next_back()
            .map_or(0, |(byte, _)| byte);
        if !text[prev..index].chars().all(char::is_whitespace) {
            break;
        }
        index = prev;
    }
    while index > 0 {
        let prev = text[..index]
            .char_indices()
            .next_back()
            .map_or(0, |(byte, _)| byte);
        if text[prev..index].chars().all(char::is_whitespace) {
            break;
        }
        index = prev;
    }
    index
}

/// The end of the word after `pos`.
#[must_use]
pub fn word_right(text: &str, pos: usize) -> usize {
    let mut index = pos.min(text.len());
    while index < text.len() {
        let ch = text[index..].chars().next().expect("valid boundary");
        if !ch.is_whitespace() {
            break;
        }
        index += ch.len_utf8();
    }
    while index < text.len() {
        let ch = text[index..].chars().next().expect("valid boundary");
        if ch.is_whitespace() {
            break;
        }
        index += ch.len_utf8();
    }
    index
}

/// The word around `at`, for a double click. Letters, digits, underscores and
/// non-ASCII word characters form a word; a press on a separator run selects
/// that run instead of leaving a collapsed caret.
#[must_use]
pub fn word_range(text: &str, at: usize) -> std::ops::Range<usize> {
    let at = at.min(text.len());
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';

    let mut start = at;
    for (index, ch) in text[..at].char_indices().rev() {
        if !is_word(ch) {
            break;
        }
        start = index;
    }
    let mut end = at;
    for (offset, ch) in text[at..].char_indices() {
        if !is_word(ch) {
            break;
        }
        end = at + offset + ch.len_utf8();
    }

    if start == end {
        for (offset, ch) in text[at..].char_indices() {
            if is_word(ch) || ch == '\n' {
                break;
            }
            end = at + offset + ch.len_utf8();
        }
        for (index, ch) in text[..at].char_indices().rev() {
            if is_word(ch) || ch == '\n' {
                break;
            }
            start = index;
        }
    }

    start..end
}

/// The whole line around `at`, for a triple click. The newline stays out, so
/// typing over the selection cannot merge two lines.
#[must_use]
pub fn line_range(text: &str, at: usize) -> std::ops::Range<usize> {
    let at = at.min(text.len());
    let start = text[..at].rfind('\n').map_or(0, |index| index + 1);
    let end = text[at..]
        .find('\n')
        .map_or(text.len(), |offset| at + offset);
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_motion_crosses_whitespace() {
        let text = "one two three";
        assert_eq!(word_left(text, 7), 4);
        assert_eq!(word_right(text, 7), 13);
    }

    #[test]
    fn a_double_click_selects_the_word_or_separator_run() {
        let text = "alpha beta_gamma delta";
        assert_eq!(word_range(text, 7), 6..16);
        assert_eq!(word_range(text, 17), 17..22);
        assert_eq!(word_range(text, 5), 0..5);
    }

    #[test]
    fn a_triple_click_selects_one_line_without_the_newline() {
        let text = "first line\nsecond line";
        assert_eq!(line_range(text, 3), 0..10);
        assert_eq!(line_range(text, 14), 11..22);
    }
}
