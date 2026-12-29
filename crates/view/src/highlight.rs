//! Lightweight syntax highlighting for fenced code blocks.
//!
//! The editor draws Markdown itself, so code blocks need their own colouring.
//! A full highlighter would pull in a large dependency and a second theme
//! model; instead every supported language is described by a small scanner
//! configuration: comment markers, string delimiters and a keyword list. The
//! scanner is line-based and reports byte ranges with a [`Kind`], which the
//! editor maps onto the fixed `editor.code_*` colours.

use std::ops::Range;

/// The colour classes the editor can paint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Comment,
    Keyword,
    String,
    Number,
}

/// One language's lexical rules.
struct Syntax {
    keywords: &'static [&'static str],
    /// Markers that start a comment which runs to the end of the line.
    line_comments: &'static [&'static str],
    /// A block comment's opening and closing delimiters.
    block_comment: Option<(&'static str, &'static str)>,
    /// Quote characters that open a string closed on the same line.
    quotes: &'static [u8],
    /// Python's `"""` / `'''` strings may span lines.
    triple_quotes: bool,
    /// SQL keywords are written in any case.
    case_insensitive: bool,
}

/// Scanner state carried from one line to the next.
#[derive(Default)]
pub struct Highlighter {
    syntax: Option<&'static Syntax>,
    /// Closing delimiter of a block comment opened on an earlier line.
    block: Option<&'static str>,
    /// Closing delimiter of a triple-quoted string opened earlier.
    triple: Option<&'static str>,
}

impl Highlighter {
    /// Build a highlighter for a fence's info string. Unknown or missing
    /// languages produce no spans at all.
    #[must_use]
    pub fn new(language: Option<&str>) -> Self {
        Self {
            syntax: language.and_then(syntax_for),
            block: None,
            triple: None,
        }
    }

    /// Highlight one line, returning line-relative byte ranges.
    pub fn line(&mut self, text: &str) -> Vec<(Range<usize>, Kind)> {
        let mut out = Vec::new();
        let Some(syntax) = self.syntax else {
            return out;
        };
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if let Some(close) = self.block {
                let end = close_after(text, i, close);
                match end {
                    Some(end) => {
                        out.push((i..end, Kind::Comment));
                        self.block = None;
                        i = end;
                    }
                    None => {
                        out.push((i..text.len(), Kind::Comment));
                        i = text.len();
                    }
                }
                continue;
            }
            if let Some(close) = self.triple {
                match close_after(text, i, close) {
                    Some(end) => {
                        out.push((i..end, Kind::String));
                        self.triple = None;
                        i = end;
                    }
                    None => {
                        out.push((i..text.len(), Kind::String));
                        i = text.len();
                    }
                }
                continue;
            }

            let rest = &text[i..];
            if syntax
                .line_comments
                .iter()
                .any(|marker| rest.starts_with(marker))
            {
                out.push((i..text.len(), Kind::Comment));
                break;
            }
            if let Some((open, close)) = syntax.block_comment
                && rest.starts_with(open)
            {
                let from = i + open.len();
                match close_after(text, from, close) {
                    Some(end) => {
                        out.push((i..end, Kind::Comment));
                        i = end;
                    }
                    None => {
                        out.push((i..text.len(), Kind::Comment));
                        self.block = Some(close);
                        i = text.len();
                    }
                }
                continue;
            }
            if syntax.triple_quotes && (rest.starts_with("\"\"\"") || rest.starts_with("'''")) {
                let (open, close) = if rest.starts_with("\"\"\"") {
                    ("\"\"\"", "\"\"\"")
                } else {
                    ("'''", "'''")
                };
                let from = i + open.len();
                match close_after(text, from, close) {
                    Some(end) => {
                        out.push((i..end, Kind::String));
                        i = end;
                    }
                    None => {
                        out.push((i..text.len(), Kind::String));
                        self.triple = Some(close);
                        i = text.len();
                    }
                }
                continue;
            }

            let byte = bytes[i];
            if syntax.quotes.contains(&byte) {
                let end = string_end(text, i, byte);
                out.push((i..end, Kind::String));
                i = end;
                continue;
            }
            if byte.is_ascii_digit() {
                let end = number_end(text, i);
                out.push((i..end, Kind::Number));
                i = end;
                continue;
            }
            if byte.is_ascii_alphabetic() || byte == b'_' {
                let end = word_end(text, i);
                let word = &text[i..end];
                let keyword = if syntax.case_insensitive {
                    syntax
                        .keywords
                        .iter()
                        .any(|candidate| candidate.eq_ignore_ascii_case(word))
                } else {
                    syntax.keywords.contains(&word)
                };
                if keyword {
                    out.push((i..end, Kind::Keyword));
                }
                i = end;
                continue;
            }
            i += char_len(text, i);
        }
        out
    }
}

/// The index just past `needle` found at or after `from`, if any.
fn close_after(text: &str, from: usize, needle: &str) -> Option<usize> {
    if from > text.len() {
        return None;
    }
    text[from..].find(needle).map(|at| from + at + needle.len())
}

/// The end of a same-line string opened by `quote` at `start`, honouring
/// backslash escapes. An unterminated string runs to the end of the line.
fn string_end(text: &str, start: usize, quote: u8) -> usize {
    let bytes = text.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                // Skip the escaped character, not two bytes: the escaped
                // character may be multi-byte and must stay on a char boundary.
                i += 1;
                if i < bytes.len() {
                    i += char_len(text, i);
                }
            }
            byte if byte == quote => return i + 1,
            _ => i += 1,
        }
    }
    text.len()
}

/// The end of a numeric literal starting at `start`.
fn number_end(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start;
    if bytes.len() >= start + 2 && bytes[i] == b'0' && matches!(bytes[i + 1], b'x' | b'X') {
        i += 2;
        while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
            i += 1;
        }
        return i;
    }
    while i < bytes.len() && (bytes[i].is_ascii_digit() || matches!(bytes[i], b'_' | b'.')) {
        i += 1;
    }
    i
}

/// The end of an identifier starting at `start`.
fn word_end(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    i
}

/// The UTF-8 length of the character at `index`.
fn char_len(text: &str, index: usize) -> usize {
    text[index..].chars().next().map_or(1, char::len_utf8)
}

/// Pick the rules for a fence info string such as `rust` or `sh title`.
fn syntax_for(language: &str) -> Option<&'static Syntax> {
    let language = language.trim().trim_start_matches('.');
    let language = language.split([' ', ',']).next().unwrap_or_default();
    let language = language.to_ascii_lowercase();
    Some(match language.as_str() {
        "rust" | "rs" => &RUST,
        "javascript" | "js" | "jsx" | "mjs" | "cjs" | "typescript" | "ts" | "tsx" => &JS,
        "python" | "py" | "python3" => &PYTHON,
        "json" | "jsonc" => &JSON,
        "toml" => &TOML,
        "yaml" | "yml" => &YAML,
        "shell" | "sh" | "bash" | "zsh" | "fish" | "console" => &SHELL,
        "sql" => &SQL,
        "c" | "h" | "cpp" | "c++" | "cc" | "cxx" | "hpp" | "cs" | "csharp" | "java" | "go"
        | "kotlin" | "kt" | "swift" | "scala" | "dart" | "php" => &C_LIKE,
        _ => return None,
    })
}

const RUST_KEYWORDS: &[&str] = &[
    "fn", "let", "mut", "pub", "use", "mod", "impl", "struct", "enum", "trait", "match", "if",
    "else", "while", "for", "loop", "return", "self", "Self", "super", "crate", "as", "where",
    "const", "static", "ref", "move", "async", "await", "dyn", "break", "continue", "unsafe",
    "extern", "type", "in", "true", "false",
];

const JS_KEYWORDS: &[&str] = &[
    "function",
    "const",
    "let",
    "var",
    "if",
    "else",
    "for",
    "while",
    "do",
    "return",
    "class",
    "new",
    "this",
    "super",
    "import",
    "export",
    "from",
    "default",
    "async",
    "await",
    "try",
    "catch",
    "finally",
    "throw",
    "typeof",
    "instanceof",
    "of",
    "in",
    "null",
    "undefined",
    "true",
    "false",
    "interface",
    "type",
    "extends",
    "implements",
    "static",
    "delete",
    "void",
];

const PYTHON_KEYWORDS: &[&str] = &[
    "def", "class", "import", "from", "as", "if", "elif", "else", "for", "while", "return", "with",
    "try", "except", "finally", "raise", "pass", "break", "continue", "lambda", "yield", "global",
    "nonlocal", "assert", "del", "in", "is", "not", "and", "or", "None", "True", "False", "async",
    "await", "match", "case",
];

const C_LIKE_KEYWORDS: &[&str] = &[
    "int",
    "char",
    "float",
    "double",
    "void",
    "short",
    "long",
    "unsigned",
    "signed",
    "bool",
    "struct",
    "union",
    "enum",
    "typedef",
    "sizeof",
    "if",
    "else",
    "for",
    "while",
    "do",
    "switch",
    "case",
    "default",
    "break",
    "continue",
    "return",
    "const",
    "static",
    "volatile",
    "extern",
    "inline",
    "class",
    "public",
    "private",
    "protected",
    "virtual",
    "override",
    "new",
    "delete",
    "namespace",
    "using",
    "template",
    "typename",
    "auto",
    "this",
    "nullptr",
    "NULL",
    "true",
    "false",
    "func",
    "go",
    "defer",
    "chan",
    "select",
    "range",
    "map",
    "package",
    "interface",
    "var",
    "fn",
];

const SHELL_KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until", "case",
    "esac", "function", "return", "local", "export", "source", "readonly", "declare", "unset",
];

const JSON_KEYWORDS: &[&str] = &["true", "false", "null"];

const TOML_KEYWORDS: &[&str] = &["true", "false"];

const YAML_KEYWORDS: &[&str] = &["true", "false", "null", "yes", "no", "on", "off"];

const SQL_KEYWORDS: &[&str] = &[
    "select",
    "from",
    "where",
    "insert",
    "into",
    "values",
    "update",
    "set",
    "delete",
    "create",
    "table",
    "drop",
    "alter",
    "add",
    "column",
    "join",
    "left",
    "right",
    "inner",
    "outer",
    "full",
    "cross",
    "on",
    "group",
    "by",
    "order",
    "having",
    "limit",
    "offset",
    "as",
    "and",
    "or",
    "not",
    "null",
    "is",
    "distinct",
    "union",
    "all",
    "case",
    "when",
    "then",
    "else",
    "end",
    "primary",
    "key",
    "foreign",
    "references",
    "index",
    "view",
    "begin",
    "commit",
    "rollback",
];

static RUST: Syntax = Syntax {
    keywords: RUST_KEYWORDS,
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    // Lifetimes share the `'` sigil with character literals, so only
    // double-quoted strings are coloured.
    quotes: b"\"",
    triple_quotes: false,
    case_insensitive: false,
};

static JS: Syntax = Syntax {
    keywords: JS_KEYWORDS,
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: b"\"'`",
    triple_quotes: false,
    case_insensitive: false,
};

static PYTHON: Syntax = Syntax {
    keywords: PYTHON_KEYWORDS,
    line_comments: &["#"],
    block_comment: None,
    quotes: b"\"'",
    triple_quotes: true,
    case_insensitive: false,
};

static JSON: Syntax = Syntax {
    keywords: JSON_KEYWORDS,
    line_comments: &[],
    block_comment: None,
    quotes: b"\"",
    triple_quotes: false,
    case_insensitive: false,
};

static TOML: Syntax = Syntax {
    keywords: TOML_KEYWORDS,
    line_comments: &["#"],
    block_comment: None,
    quotes: b"\"'",
    triple_quotes: false,
    case_insensitive: false,
};

static YAML: Syntax = Syntax {
    keywords: YAML_KEYWORDS,
    line_comments: &["#"],
    block_comment: None,
    quotes: b"\"'",
    triple_quotes: false,
    case_insensitive: false,
};

static SHELL: Syntax = Syntax {
    keywords: SHELL_KEYWORDS,
    line_comments: &["#"],
    block_comment: None,
    quotes: b"\"'`",
    triple_quotes: false,
    case_insensitive: false,
};

static SQL: Syntax = Syntax {
    keywords: SQL_KEYWORDS,
    line_comments: &["--"],
    block_comment: Some(("/*", "*/")),
    quotes: b"'\"",
    triple_quotes: false,
    case_insensitive: true,
};

static C_LIKE: Syntax = Syntax {
    keywords: C_LIKE_KEYWORDS,
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: b"\"'",
    triple_quotes: false,
    case_insensitive: false,
};

#[cfg(test)]
mod tests {
    use super::{Highlighter, Kind};

    fn spans(language: &str, lines: &[&str]) -> Vec<Vec<(std::ops::Range<usize>, Kind)>> {
        let mut highlighter = Highlighter::new(Some(language));
        lines
            .iter()
            .map(|line| highlighter.line(line))
            .collect::<Vec<_>>()
    }

    fn kinds(line: &[(std::ops::Range<usize>, Kind)]) -> Vec<(String, Kind)> {
        line.iter()
            .map(|(range, kind)| (format!("{range:?}"), *kind))
            .collect()
    }

    #[test]
    fn rust_marks_comments_strings_numbers_and_keywords() {
        let line = spans("rust", &["fn main() { let x = 1; // hi"]);
        assert_eq!(line.len(), 1);
        let got = kinds(&line[0]);
        assert!(got.contains(&("0..2".to_owned(), Kind::Keyword)), "{got:?}");
        assert!(
            got.contains(&("12..15".to_owned(), Kind::Keyword)),
            "{got:?}"
        );
        assert!(
            got.contains(&("20..21".to_owned(), Kind::Number)),
            "{got:?}"
        );
        assert!(
            got.contains(&("23..28".to_owned(), Kind::Comment)),
            "{got:?}"
        );

        let line = spans("rust", &["let s = \"a b\";"]);
        assert!(kinds(&line[0]).contains(&("8..13".to_owned(), Kind::String)));
    }

    #[test]
    fn block_comments_continue_across_lines() {
        let lines = spans("rust", &["/* one", "two */ let x = 3;", "// end"]);
        assert_eq!(kinds(&lines[0]), vec![("0..6".to_owned(), Kind::Comment)]);
        let second = kinds(&lines[1]);
        assert!(
            second.contains(&("0..6".to_owned(), Kind::Comment)),
            "{second:?}"
        );
        assert!(
            second.contains(&("7..10".to_owned(), Kind::Keyword)),
            "{second:?}"
        );
        assert_eq!(kinds(&lines[2]), vec![("0..6".to_owned(), Kind::Comment)]);
    }

    #[test]
    fn python_triple_quotes_continue_across_lines() {
        let lines = spans("python", &["x = \"\"\"one", "two\"\"\" # tail"]);
        assert_eq!(kinds(&lines[0]), vec![("4..10".to_owned(), Kind::String)]);
        let second = kinds(&lines[1]);
        assert!(
            second.contains(&("0..6".to_owned(), Kind::String)),
            "{second:?}"
        );
        assert!(
            second.contains(&("7..13".to_owned(), Kind::Comment)),
            "{second:?}"
        );
        // `def` stays a keyword and `#` starts a comment.
        let line = spans("python", &["def f():  # note"]);
        let got = kinds(&line[0]);
        assert!(got.contains(&("0..3".to_owned(), Kind::Keyword)), "{got:?}");
        assert!(
            got.contains(&("10..16".to_owned(), Kind::Comment)),
            "{got:?}"
        );
    }

    #[test]
    fn escaped_characters_keep_utf8_boundaries() {
        // The escaped character is multi-byte; skipping a fixed two bytes would
        // land inside it and panic on the next slice.
        let line = spans("rust", &["let s = \"a\\中 b\"; let n = 1;"]);
        let got = kinds(&line[0]);
        assert!(
            got.iter()
                .any(|(range, kind)| { *kind == Kind::String && range.starts_with("8..") }),
            "{got:?}"
        );
        assert!(
            got.contains(&("27..28".to_owned(), Kind::Number)),
            "{got:?}"
        );
    }

    #[test]
    fn unknown_language_stays_plain() {
        let lines = spans("nonsense", &["let x = 1;"]);
        assert!(lines[0].is_empty());
        assert!(Highlighter::new(None).line("let x = 1;").is_empty());
    }

    #[test]
    fn json_and_toml_only_light_strings_numbers_literals() {
        let line = spans("json", &["{\"a\": true, \"n\": 12}"]);
        let got = kinds(&line[0]);
        assert!(got.contains(&("1..4".to_owned(), Kind::String)), "{got:?}");
        assert!(
            got.contains(&("6..10".to_owned(), Kind::Keyword)),
            "{got:?}"
        );
        assert!(
            got.contains(&("17..19".to_owned(), Kind::Number)),
            "{got:?}"
        );

        let line = spans("toml", &["key = \"value\" # note"]);
        let got = kinds(&line[0]);
        assert!(got.contains(&("6..13".to_owned(), Kind::String)), "{got:?}");
        assert!(
            got.contains(&("14..20".to_owned(), Kind::Comment)),
            "{got:?}"
        );
    }

    #[test]
    fn shell_and_sql_follow_their_own_markers() {
        let line = spans("bash", &["if [ -f x ]; then echo \"y\"; fi # done"]);
        let got = kinds(&line[0]);
        assert!(got.contains(&("0..2".to_owned(), Kind::Keyword)), "{got:?}");
        assert!(
            got.contains(&("13..17".to_owned(), Kind::Keyword)),
            "{got:?}"
        );
        assert!(
            got.contains(&("23..26".to_owned(), Kind::String)),
            "{got:?}"
        );
        assert!(
            got.contains(&("28..30".to_owned(), Kind::Keyword)),
            "{got:?}"
        );
        assert!(
            got.contains(&("31..37".to_owned(), Kind::Comment)),
            "{got:?}"
        );

        let line = spans("sql", &["SELECT id FROM t -- note"]);
        let second = kinds(&line[0]);
        assert!(
            second.contains(&("0..6".to_owned(), Kind::Keyword)),
            "{second:?}"
        );
        assert!(
            second.contains(&("10..14".to_owned(), Kind::Keyword)),
            "{second:?}"
        );
        assert!(
            second.contains(&("17..24".to_owned(), Kind::Comment)),
            "{second:?}"
        );
    }

    #[test]
    fn info_strings_are_normalised() {
        for language in ["Rust", " rust ", ".rs", "rust,ignore", "rs no_run"] {
            let line = spans(language, &["fn x() {}"]);
            assert!(
                kinds(&line[0]).contains(&("0..2".to_owned(), Kind::Keyword)),
                "{language:?} not recognised: {:?}",
                line
            );
        }
    }
}
