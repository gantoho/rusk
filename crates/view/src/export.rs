//! Styled standalone HTML export.
//!
//! The editor stays source-first, but readers expect a portable document. The
//! export wraps the canonical Markdown in the current theme's editor palette
//! and typography so a saved page still looks like the document being edited.

use crate::theme::{Color, Theme};
use core::markdown::{InlineMarker, MarkerKind, parse};

/// Render `source` as a complete UTF-8 HTML document styled with `theme`.
#[must_use]
pub fn html_document(title: &str, source: &str, theme: &Theme) -> String {
    let editor = &theme.colors.editor;
    let shell = &theme.colors.shell;
    let background = editor.background;
    let text = editor.text;
    let title = escape_html(title);
    let ui_fonts = font_family(theme.fonts.ui_family.as_deref(), UI_FALLBACKS);
    let mono_fonts = font_family(theme.fonts.mono_family.as_deref(), MONO_FALLBACKS);
    let scheme = if luminance(background) < 0.5 {
        "dark"
    } else {
        "light"
    };
    let body = core::to_html(&expand_highlights(source));
    let heading = |index: usize| theme.colors.heading[index].to_hex();
    let radius = theme.metrics.card_radius.max(0.0);
    let font_size = theme.fonts.size.clamp(8.0, 48.0);
    let line_height = theme.fonts.line_height.clamp(1.0, 3.0);
    format!(
        r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="generator" content="Rusk">
<meta name="color-scheme" content="{scheme}">
<title>{title}</title>
<style>
:root {{
  color-scheme: {scheme};
  --bg: {background};
  --text: {text};
  --muted: {muted};
  --border: {border};
  --card: {card};
  --code: {code};
  --code-bg: {code_bg};
  --link: {link};
  --rule: {rule};
  --quote-bg: {quote_bg};
  --quote-bar: {quote_bar};
  --table-head: {table_head};
  --table-rule: {table_rule};
  --highlight: {highlight};
  --accent: {accent};
  --selection: {selection};
}}
* {{ box-sizing: border-box; }}
html {{ background: var(--bg); }}
body {{
  margin: 0;
  background: var(--bg);
  color: var(--text);
  font-family: {ui_fonts};
  font-size: {font_size:.0}px;
  line-height: {line_height:.2};
  -webkit-font-smoothing: antialiased;
  text-rendering: optimizeLegibility;
}}
main {{ max-width: 780px; margin: 0 auto; padding: 48px 28px 80px; }}
::selection {{ background: var(--selection); }}
h1, h2, h3, h4, h5, h6 {{ margin: 1.55em 0 .65em; line-height: 1.28; font-weight: 650; }}
h1 {{ color: {h1}; font-size: 2em; }}
h2 {{ color: {h2}; font-size: 1.65em; }}
h3 {{ color: {h3}; font-size: 1.4em; }}
h4 {{ color: {h4}; font-size: 1.22em; }}
h5 {{ color: {h5}; font-size: 1.1em; }}
h6 {{ color: {h6}; font-size: 1em; }}
p {{ margin: .9em 0; }}
a {{ color: var(--link); text-decoration-thickness: 1px; text-underline-offset: 3px; }}
strong {{ font-weight: 650; }}
em {{ font-style: italic; }}
del {{ color: var(--muted); }}
mark {{ background: var(--highlight); color: var(--text); padding: 0 .18em; border-radius: 3px; }}
code {{ font-family: {mono_fonts}; font-size: .92em; color: var(--code); background: var(--code-bg); padding: .14em .38em; border-radius: 4px; }}
pre {{ margin: 1.2em 0; padding: 16px 18px; overflow-x: auto; background: var(--code-bg); border: 1px solid var(--border); border-radius: {radius:.0}px; line-height: 1.55; }}
pre code {{ padding: 0; background: transparent; color: var(--text); font-size: .9em; }}
blockquote {{ margin: 1.3em 0; padding: .35em 1em; color: var(--muted); background: var(--quote-bg); border-left: 3px solid var(--quote-bar); border-radius: 0 6px 6px 0; }}
blockquote > :first-child {{ margin-top: .35em; }}
blockquote > :last-child {{ margin-bottom: .35em; }}
ul, ol {{ margin: .8em 0; padding-left: 1.7em; }}
li + li {{ margin-top: .25em; }}
li:has(> input[type="checkbox"]) {{ list-style: none; }}
input[type="checkbox"] {{ margin: 0 .45em 0 -1.4em; vertical-align: middle; accent-color: var(--accent); }}
table {{ width: 100%; margin: 1.4em 0; border-collapse: collapse; background: var(--card); border: 1px solid var(--border); }}
th, td {{ padding: 10px 14px; text-align: left; vertical-align: top; border-bottom: 1px solid var(--table-rule); }}
th {{ background: var(--table-head); font-weight: 650; }}
tr:last-child td {{ border-bottom: 0; }}
img {{ max-width: 100%; height: auto; border-radius: 6px; }}
hr {{ margin: 2em 0; border: 0; border-top: 1px solid var(--rule); }}
.footnote-definition {{ color: var(--muted); font-size: .92em; }}
@media (max-width: 600px) {{ main {{ padding: 28px 18px 56px; }} }}
@media print {{
  html, body {{ background: #fff; color: #111; }}
  main {{ max-width: none; padding: 0; }}
  pre, blockquote, table {{ break-inside: avoid; }}
}}
</style>
</head>
<body>
<main class="document">
{body}</main>
</body>
</html>
        "#,
        background = background.to_hex(),
        text = text.to_hex(),
        muted = shell.muted.to_hex(),
        border = shell.border.to_hex(),
        card = editor.card_bg.to_hex(),
        code = editor.code.to_hex(),
        code_bg = editor.code_bg.to_hex(),
        link = editor.link.to_hex(),
        rule = editor.rule.to_hex(),
        quote_bg = editor.quote_bg.to_hex(),
        quote_bar = editor.quote_bar.to_hex(),
        table_head = editor.table_header_bg.to_hex(),
        table_rule = editor.table_rule.to_hex(),
        highlight = editor.highlight.to_hex(),
        accent = shell.accent.to_hex(),
        selection = editor.selection.to_hex(),
        h1 = heading(0),
        h2 = heading(1),
        h3 = heading(2),
        h4 = heading(3),
        h5 = heading(4),
        h6 = heading(5),
    )
}

const UI_FALLBACKS: &str = r#""Microsoft YaHei UI", "Segoe UI", system-ui, sans-serif"#;
const MONO_FALLBACKS: &str = r#""Consolas", "Cascadia Mono", monospace"#;

fn font_family(custom: Option<&str>, fallback: &str) -> String {
    let Some(name) = custom.map(str::trim).filter(|name| !name.is_empty()) else {
        return fallback.to_owned();
    };
    let cleaned: String = name
        .chars()
        .filter(|ch| !matches!(ch, '"' | '\'' | '\\' | '\r' | '\n' | ';' | '{' | '}'))
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return fallback.to_owned();
    }
    format!("\"{cleaned}\", {fallback}")
}

fn luminance(color: Color) -> f32 {
    0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b
}

fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

/// `pulldown-cmark` has no `==highlight==` extension. Turn its delimiter pairs
/// into harmless inline HTML before rendering; the editor's own parser already
/// knows which pairs are real (not escaped, and never inside code or math).
fn expand_highlights(source: &str) -> String {
    let parsed = parse(source);
    let mut tags: Vec<(std::ops::Range<usize>, &'static str)> = Vec::new();
    let mut collect = |markers: &[InlineMarker], offset: usize| {
        for marker in markers.iter().filter(|m| m.kind == MarkerKind::Highlight) {
            let range = marker.range.start + offset..marker.range.end + offset;
            let outer_start = marker.outer.start + offset;
            let outer_end = marker.outer.end + offset;
            if range.start == outer_start {
                tags.push((range, "<mark>"));
            } else if range.end == outer_end {
                tags.push((range, "</mark>"));
            }
        }
    };
    for block in &parsed.blocks {
        collect(&block.markers, 0);
        let Some(table) = &block.table else {
            continue;
        };
        // Table cells are parsed apart by the editor and do not keep inline
        // markers on the table block. Re-run the same parser on a highlighted
        // cell and offset its markers back into the document.
        for row in &table.rows {
            for cell in &row.cells {
                if !cell.spans.iter().any(|span| span.style.highlight) {
                    continue;
                }
                let Some(cell_source) = source.get(cell.range.clone()) else {
                    continue;
                };
                for block in parse(cell_source).blocks {
                    collect(&block.markers, cell.range.start);
                }
            }
        }
    }
    tags.sort_by_key(|(range, _)| range.start);
    tags.dedup();
    if tags.is_empty() {
        return source.to_owned();
    }
    let mut expanded = String::with_capacity(source.len() + tags.len() * 7);
    let mut cursor = 0;
    for (range, tag) in tags {
        if range.start < cursor || range.end > source.len() {
            continue;
        }
        expanded.push_str(&source[cursor..range.start]);
        expanded.push_str(tag);
        cursor = range.end;
    }
    expanded.push_str(&source[cursor..]);
    expanded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme() -> Theme {
        crate::theme::Theme::default()
    }

    #[test]
    fn export_is_a_standalone_utf8_document() {
        let html = html_document("笔记 & 想法", "# Title\n\nBody\n", &theme());
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("<meta charset=\"utf-8\">"));
        assert!(html.contains("<title>笔记 &amp; 想法</title>"));
        assert!(html.contains("<h1>Title</h1>"));
        assert!(html.contains("<p>Body</p>"));
        assert!(html.trim_end().ends_with("</html>"));
    }

    #[test]
    fn export_uses_the_current_editor_theme() {
        let theme = theme();
        let html = html_document("t", "text", &theme);
        assert!(html.contains(&format!(
            "--bg: {}",
            theme.colors.editor.background.to_hex()
        )));
        assert!(html.contains(&format!(
            "--highlight: {}",
            theme.colors.editor.highlight.to_hex()
        )));
        assert!(html.contains(&format!(
            "h1 {{ color: {}",
            theme.colors.heading[0].to_hex()
        )));
        assert!(html.contains("font-family: \"Consolas\", \"Cascadia Mono\", monospace"));
    }

    #[test]
    fn export_preserves_rich_markdown_as_html() {
        let html = html_document(
            "t",
            "| A | B |\n| - | -: |\n| 1 | 2 |\n\n- [x] done\n\n> quote\n\n`code`\n",
            &theme(),
        );
        assert!(html.contains("<table>"));
        assert!(html.contains("<th"));
        assert!(html.contains("type=\"checkbox\""));
        assert!(html.contains("<blockquote>"));
        assert!(html.contains("<code>code</code>"));
        assert!(html.contains("text-align: right"));
    }

    #[test]
    fn highlight_extension_survives_html_export() {
        let html = html_document("t", "==hot== and `==cold==`\n", &theme());
        assert!(html.contains("<mark>hot</mark>"));
        assert!(html.contains("<code>==cold==</code>"));

        let rich = html_document(
            "t",
            "==a **bold** word==\n\n| H |\n| - |\n| ==cell== |\n",
            &theme(),
        );
        assert!(rich.contains("<mark>a <strong>bold</strong> word</mark>"));
        assert!(rich.contains("<mark>cell</mark>"));
    }

    #[test]
    fn export_falls_back_when_the_theme_font_is_empty_or_unsafe() {
        let mut theme = theme();
        theme.fonts.ui_family = Some("bad\"; color:red; {".to_owned());
        let html = html_document("t", "text", &theme);
        assert!(html.contains("font-family: \"bad color:red\", \"Microsoft YaHei UI\""));
        assert!(!html.contains("color:red;"));
    }
}
