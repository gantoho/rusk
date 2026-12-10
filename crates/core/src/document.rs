//! The document: canonical text, selection, view mode, undo history, and a
//! cached concrete parse. Nothing here knows about a GUI toolkit.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::buffer::TextBuffer;
use crate::markdown::{ParsedDocument, parse, parse_provisional};
use crate::selection::Selection;
use crate::transaction::{AppliedTransaction, Edit, EditKind, Transaction, apply};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    #[default]
    Projection,
    Source,
}

impl ViewMode {
    #[must_use]
    pub fn toggled(self) -> Self {
        match self {
            Self::Projection => Self::Source,
            Self::Source => Self::Projection,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Projection => "Projection",
            Self::Source => "Source",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentStats {
    pub words: usize,
    pub chars: usize,
    pub lines: usize,
    pub reading_minutes: usize,
}

#[derive(Clone, Debug)]
struct HistoryEntry {
    before: String,
    after: String,
    selection_before: Selection,
    selection_after: Selection,
    kind: EditKind,
    at: Instant,
}

#[derive(Clone, Debug)]
pub struct Document {
    buffer: TextBuffer,
    selection: Selection,
    mode: ViewMode,
    path: Option<PathBuf>,
    revision: u64,
    saved_text: String,
    dirty: bool,
    /// Whether the file on disk carried a UTF-8 BOM. The BOM stays out of the
    /// buffer and goes back in front of the bytes when the file is saved.
    bom: bool,
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    parsed: ParsedDocument,
    parsed_revision: u64,
    /// The line that is not allowed to act as structure while it is typed.
    typing_line: Option<usize>,
    parsed_typing: Option<usize>,
    last_edit_at: Instant,
    history_limit: usize,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    /// A blank untitled document. Opening the editor starts empty rather than
    /// on a built-in sample page; `welcome_document` is still available for
    /// demos and tests.
    #[must_use]
    pub fn new() -> Self {
        Self::empty()
    }

    #[must_use]
    pub fn empty() -> Self {
        let (parsed, _) = (parse(""), 0);
        Self {
            buffer: TextBuffer::new(""),
            selection: Selection::caret(0),
            mode: ViewMode::Projection,
            path: None,
            revision: 0,
            saved_text: String::new(),
            dirty: false,
            bom: false,
            undo: Vec::new(),
            redo: Vec::new(),
            parsed,
            parsed_revision: 0,
            typing_line: None,
            parsed_typing: None,
            last_edit_at: Instant::now() - Duration::from_secs(10),
            history_limit: 200,
        }
    }

    #[must_use]
    pub fn from_text(text: &str) -> Self {
        let parsed = parse(text);
        let initial = parsed.blocks.first().map_or(0, |block| block.content.start);
        Self {
            buffer: TextBuffer::new(text),
            selection: Selection::caret(initial),
            mode: ViewMode::Projection,
            path: None,
            revision: 0,
            saved_text: text.to_owned(),
            dirty: false,
            bom: false,
            undo: Vec::new(),
            redo: Vec::new(),
            parsed,
            parsed_revision: 0,
            typing_line: None,
            parsed_typing: None,
            last_edit_at: Instant::now() - Duration::from_secs(10),
            history_limit: 200,
        }
    }

    /// Open a Markdown file. UTF-8 with an optional BOM is accepted.
    pub fn open(path: impl Into<PathBuf>) -> std::io::Result<Self> {
        let path = path.into();
        let text = std::fs::read_to_string(&path)?;
        let bom = text.starts_with('\u{feff}');
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned();
        let mut doc = Self::from_text(&text);
        doc.path = Some(path);
        doc.bom = bom;
        Ok(doc)
    }

    /// Save to the current path, or return `false` when this is untitled.
    pub fn save(&mut self) -> std::io::Result<bool> {
        let Some(path) = self.path.clone() else {
            return Ok(false);
        };
        self.save_to(&path)?;
        Ok(true)
    }

    pub fn save_to(&mut self, path: impl Into<PathBuf>) -> std::io::Result<()> {
        let path = path.into();
        let text = self.buffer.as_str();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut bytes = Vec::with_capacity(text.len() + 3);
        if self.bom {
            bytes.extend_from_slice(b"\xef\xbb\xbf");
        }
        bytes.extend_from_slice(text.as_bytes());
        write_atomic(&path, &bytes)?;
        self.path = Some(path);
        self.saved_text = text.to_owned();
        self.dirty = false;
        // Saving closes the current typing run: the next keystroke has to
        // open a new undo entry, or Ctrl+Z would reach back across the save
        // and revert text that is already on disk.
        if let Some(last) = self.undo.last_mut() {
            last.at = Instant::now()
                .checked_sub(Duration::from_millis(701))
                .unwrap_or_else(Instant::now);
        }
        Ok(())
    }

    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Point the document at a new location without touching its contents.
    /// Used after the backing file was renamed on disk.
    pub fn relocate(&mut self, path: impl Into<PathBuf>) {
        self.path = Some(path.into());
    }

    #[must_use]
    pub fn file_name(&self) -> Option<String> {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
    }

    #[must_use]
    pub fn title(&self) -> String {
        self.file_name().unwrap_or_else(|| "Untitled".to_owned())
    }

    #[must_use]
    pub fn text(&self) -> &str {
        self.buffer.as_str()
    }

    #[must_use]
    pub fn buffer(&self) -> &TextBuffer {
        &self.buffer
    }

    #[must_use]
    pub fn len_bytes(&self) -> usize {
        self.buffer.len_bytes()
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    #[must_use]
    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn set_selection(&mut self, selection: Selection) {
        let text = self.buffer.as_str();
        self.selection = selection.clamped(text);
    }

    #[must_use]
    pub fn mode(&self) -> ViewMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: ViewMode) {
        self.mode = mode;
        self.typing_line = None;
    }

    pub fn toggle_mode(&mut self) {
        self.mode = self.mode.toggled();
        self.typing_line = None;
    }

    #[must_use]
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    /// The line that is read as literal text while it is being typed.
    #[must_use]
    pub fn typing_line(&self) -> Option<usize> {
        self.typing_line
    }

    /// Keep `line` (a line start) out of the block structure until the caller
    /// commits it. Pass `None` to commit.
    ///
    /// The offset is normalised to a line start inside the document; anything
    /// else is treated as `None`.
    pub fn set_typing_line(&mut self, line: Option<usize>) {
        let text = self.buffer.as_str();
        self.typing_line = line.filter(|&at| {
            at < text.len().max(1)
                && at <= text.len()
                && text.is_char_boundary(at)
                && (at == 0 || text[..at].ends_with('\n'))
        });
    }

    #[must_use]
    pub fn parsed(&mut self) -> &ParsedDocument {
        let typing = self.typing_line.filter(|&at| {
            let text = self.buffer.as_str();
            at <= text.len() && text.is_char_boundary(at) && (at == 0 || text[..at].ends_with('\n'))
        });
        if self.parsed_revision != self.revision || self.parsed_typing != typing {
            let text = self.buffer.as_str();
            self.parsed = match typing {
                Some(line) => parse_provisional(text, line),
                None => parse(text),
            };
            self.parsed_revision = self.revision;
            self.parsed_typing = typing;
        }
        &self.parsed
    }

    /// The current text together with its fresh parse, borrowable in one go.
    #[must_use]
    pub fn text_and_parsed(&mut self) -> (&str, &ParsedDocument) {
        let _ = self.parsed();
        (self.buffer.as_str(), &self.parsed)
    }

    #[must_use]
    pub fn outline(&mut self) -> Vec<crate::markdown::OutlineItem> {
        self.parsed().outline.clone()
    }

    #[must_use]
    pub fn stats(&self) -> DocumentStats {
        let text = self.buffer.as_str();
        let mut words = 0usize;
        let mut in_word = false;
        for ch in text.chars() {
            if ch.is_whitespace() {
                in_word = false;
            } else if is_cjk(ch) {
                words += 1;
                in_word = false;
            } else if !in_word {
                words += 1;
                in_word = true;
            }
        }
        let chars = text.chars().count();
        DocumentStats {
            words,
            chars,
            lines: self.buffer.len_lines().max(1),
            reading_minutes: words.div_ceil(220).max(1),
        }
    }

    #[must_use]
    pub fn line_col(&self) -> (usize, usize) {
        let (line, col) = self.buffer.line_col(self.selection.head);
        (line + 1, col + 1)
    }

    #[must_use]
    pub fn selection_text(&self) -> String {
        self.buffer.slice(self.selection.range())
    }

    /// Apply a transaction, recording one undo step.
    pub fn apply_transaction(&mut self, transaction: Transaction) -> bool {
        if transaction.is_empty() {
            let text = self.buffer.as_str();
            self.selection = transaction.selection_after.clamped(text);
            return false;
        }
        let before = self.buffer.as_str().to_owned();
        let selection_before = self.selection;
        let applied = match apply(&mut self.buffer, &transaction) {
            Ok(applied) => applied,
            Err(err) => {
                eprintln!("rusk: transaction rejected: {err}");
                return false;
            }
        };
        let _: AppliedTransaction = applied;
        let after = self.buffer.as_str().to_owned();
        self.selection = transaction.selection_after.clamped(&after);
        self.revision += 1;
        self.dirty = after != self.saved_text;

        let now = Instant::now();
        let can_coalesce = self.undo.last().is_some_and(|last| {
            last.kind == transaction.kind
                && transaction.kind.is_typing()
                && selection_before == last.selection_after
                && now.duration_since(last.at) <= Duration::from_millis(700)
        });
        if can_coalesce {
            if let Some(last) = self.undo.last_mut() {
                last.after = after;
                last.selection_after = self.selection;
                last.at = now;
            }
        } else {
            self.undo.push(HistoryEntry {
                before,
                after,
                selection_before,
                selection_after: self.selection,
                kind: transaction.kind,
                at: now,
            });
            if self.undo.len() > self.history_limit {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_edit_at = now;
        true
    }

    /// Insert text over the current selection.
    pub fn insert_text(&mut self, text: &str, kind: EditKind) -> bool {
        let range = self.selection.range();
        let after = range.start + text.len();
        let transaction = Transaction::new(
            vec![Edit::replace(range, text)],
            Selection::caret(after),
            kind,
        );
        self.apply_transaction(transaction)
    }

    /// Replace an explicit source range and place the caret after it.
    pub fn replace_range(
        &mut self,
        range: std::ops::Range<usize>,
        text: &str,
        kind: EditKind,
    ) -> bool {
        let after = range.start + text.len();
        self.apply_transaction(Transaction::new(
            vec![Edit::replace(range, text)],
            Selection::caret(after),
            kind,
        ))
    }

    /// Delete the current selection, or one grapheme to the left.
    pub fn backspace(&mut self) -> bool {
        if !self.selection.is_caret() {
            return self.delete_selection(EditKind::Delete);
        }
        let head = self.selection.head;
        if head == 0 {
            return false;
        }
        let target = self.buffer.prev_grapheme(head);
        self.apply_transaction(Transaction {
            edits: vec![Edit::delete(target..head)],
            selection_after: Selection::caret(target),
            kind: EditKind::Delete,
            label: None,
        })
    }

    /// Delete the current selection, or one grapheme to the right.
    pub fn delete_forward(&mut self) -> bool {
        if !self.selection.is_caret() {
            return self.delete_selection(EditKind::Delete);
        }
        let head = self.selection.head;
        if head >= self.buffer.len_bytes() {
            return false;
        }
        let target = self.buffer.next_grapheme(head);
        self.apply_transaction(Transaction {
            edits: vec![Edit::delete(head..target)],
            selection_after: Selection::caret(head),
            kind: EditKind::Delete,
            label: None,
        })
    }

    pub fn delete_selection(&mut self, kind: EditKind) -> bool {
        if self.selection.is_caret() {
            return false;
        }
        let range = self.selection.range();
        self.apply_transaction(Transaction {
            edits: vec![Edit::delete(range.clone())],
            selection_after: Selection::caret(range.start),
            kind,
            label: None,
        })
    }

    pub fn undo(&mut self) -> bool {
        let Some(entry) = self.undo.pop() else {
            return false;
        };
        self.typing_line = None;
        self.buffer.reset(&entry.before);
        let text = self.buffer.as_str();
        self.selection = entry.selection_before.clamped(text);
        self.revision += 1;
        self.dirty = text != self.saved_text;
        self.redo.push(entry);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(entry) = self.redo.pop() else {
            return false;
        };
        self.typing_line = None;
        self.buffer.reset(&entry.after);
        let text = self.buffer.as_str();
        self.selection = entry.selection_after.clamped(text);
        self.revision += 1;
        self.dirty = text != self.saved_text;
        self.undo.push(entry);
        true
    }

    /// Replace the entire document, e.g. after a reload. This is one undo step.
    pub fn reset_text(&mut self, text: &str, selection: Selection) {
        self.typing_line = None;
        let before = self.buffer.as_str().to_owned();
        let selection_before = self.selection;
        if before == text {
            self.selection = selection.clamped(text);
            return;
        }
        self.buffer.reset(text);
        self.selection = selection.clamped(text);
        self.revision += 1;
        self.dirty = text != self.saved_text;
        self.undo.push(HistoryEntry {
            before,
            after: text.to_owned(),
            selection_before,
            selection_after: self.selection,
            kind: EditKind::Replace,
            at: Instant::now(),
        });
        self.redo.clear();
    }

    /// Find the next occurrence of `needle` after the caret, wrapping.
    #[must_use]
    pub fn find(&self, needle: &str) -> Option<std::ops::Range<usize>> {
        if needle.is_empty() {
            return None;
        }
        let text = self.buffer.as_str();
        let start = self.selection.end().min(text.len());
        if let Some(pos) = text[start..].find(needle) {
            let at = start + pos;
            return Some(at..at + needle.len());
        }
        text.find(needle).map(|at| at..at + needle.len())
    }

    /// All non-overlapping occurrences of `needle`, in document order. With
    /// `case_sensitive` off the search folds case and maps matches back onto
    /// the source: folding can change byte lengths (`'İ'` folds to two
    /// characters), so a folded offset is not a source offset.
    #[must_use]
    pub fn find_all(&self, needle: &str, case_sensitive: bool) -> Vec<std::ops::Range<usize>> {
        crate::search::find_all(self.buffer.as_str(), needle, case_sensitive)
    }

    /// Replace every occurrence of `needle` in one undoable transaction.
    /// Returns the number of replacements.
    pub fn replace_all(&mut self, needle: &str, replacement: &str, case_sensitive: bool) -> usize {
        let matches = self.find_all(needle, case_sensitive);
        let Some(last) = matches.last() else {
            return 0;
        };
        // Folded matches can span a different number of source bytes than the
        // needle, so the caret shift is summed from the actual match lengths.
        let mut shift = 0isize;
        for range in &matches[..matches.len() - 1] {
            shift += replacement.len() as isize - (range.end - range.start) as isize;
        }
        let final_start = (last.start as isize + shift).max(0) as usize;
        let selection_after = Selection::caret(final_start + replacement.len());
        let edits: Vec<Edit> = matches
            .into_iter()
            .map(|range| Edit::replace(range, replacement.to_owned()))
            .collect();
        let count = edits.len();
        if self.apply_transaction(Transaction::new(edits, selection_after, EditKind::Replace)) {
            count
        } else {
            0
        }
    }

    #[must_use]
    pub fn block_index_at_selection(&mut self) -> Option<usize> {
        let head = self.selection.head;
        self.parsed()
            .block_at(head)
            .or_else(|| self.parsed().blocks.len().checked_sub(1))
    }
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xAC00..=0xD7AF
    )
}

#[must_use]
pub fn welcome_document() -> String {
    r#"# Welcome to Rusk

Rusk is a native Markdown editor built around one rule: **the Markdown source is the document**.

There is no rich-text shadow model and no lossy export step. Styling is a *projection* of the source, so switching to source mode is instant and always faithful.

## Try it

- **Bold**, *italic*, ~~strikethrough~~, and `inline code` render in place.
- Links like [the CommonMark spec](https://commonmark.org) hide their destination until you edit them.
- Type `/` shortcuts below, or press **Ctrl+/** to switch between Write and Source.
- Press **Ctrl+S** to save, **Ctrl+O** to open a file.

> A quiet page, a canonical source, and nothing in between.
> Move the caret into formatted text to reveal its syntax.

### A small code block

```rust
fn main() {
    println!("Markdown in, Markdown out.");
}
```

### A table

| Feature | Status |
| :--- | :---: |
| Source-first | Yes |
| Native GPU | Yes |
| Round-trip loss | None |

---

Start writing. Everything you type is Markdown, byte for byte.
"#
    .to_owned()
}

/// Replace `path` with `bytes` without ever leaving a half-written file
/// behind: the bytes go to a sibling temporary file first, which then
/// replaces the target in one rename. `std::fs::rename` cannot replace an
/// existing file on Windows, so the swap goes through `MoveFileExW`.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;

    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let temp = dir.join(format!(".{name}.{}.{serial}.rusk-tmp", std::process::id()));

    let result = (|| {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        replace_file(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    let ok = unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typing_line_is_read_as_text_until_committed() {
        let md = "```\na\n```\n\n```\n\n```js\nb\n```\n";
        let line = md.find("\n\n```\n\n").expect("typed fence") + 2;
        let mut doc = Document::from_text(md);
        assert_eq!(doc.parsed().blocks.len(), 2);

        doc.set_typing_line(Some(line));
        assert_eq!(doc.typing_line(), Some(line));
        assert_eq!(doc.parsed().blocks.len(), 3);
        assert_eq!(doc.parsed().blocks[1].plain_text(), "```");

        doc.set_typing_line(None);
        assert_eq!(doc.parsed().blocks.len(), 2);
    }

    #[test]
    fn a_typing_line_that_is_not_a_line_start_is_ignored() {
        let mut doc = Document::from_text("```\na\n```\n");
        doc.set_typing_line(Some(1));
        assert_eq!(doc.typing_line(), None);
        doc.set_typing_line(Some(999));
        assert_eq!(doc.typing_line(), None);
    }

    #[test]
    fn typing_coalesces_and_undoes_as_a_group() {
        let mut doc = Document::from_text("ab");
        doc.set_selection(Selection::caret(2));
        doc.insert_text("c", EditKind::Insert);
        doc.insert_text("d", EditKind::Insert);
        assert_eq!(doc.text(), "abcd");
        assert!(doc.undo());
        assert_eq!(doc.text(), "ab");
        assert!(doc.redo());
        assert_eq!(doc.text(), "abcd");
    }

    #[test]
    fn undo_returns_to_saved_state() {
        let mut doc = Document::from_text("hello");
        doc.set_selection(Selection::caret(5));
        doc.insert_text("!", EditKind::Insert);
        assert!(doc.dirty());
        assert!(doc.undo());
        assert!(!doc.dirty());
    }

    #[test]
    fn stats_are_cjk_aware() {
        let doc = Document::from_text("hello 世界");
        let stats = doc.stats();
        assert_eq!(stats.words, 3);
        assert_eq!(stats.chars, 8);
    }

    #[test]
    fn parsing_cache_follows_revision() {
        let mut doc = Document::from_text("# a");
        assert_eq!(doc.parsed().outline.len(), 1);
        doc.set_selection(Selection::caret(3));
        doc.insert_text("\n\npara", EditKind::Insert);
        assert_eq!(doc.parsed().blocks.len(), 2);
    }

    #[test]
    fn initial_caret_is_inside_the_first_block_not_the_marker() {
        let doc = Document::from_text("# Title");
        assert_eq!(doc.selection().head, 2);
    }

    #[test]
    fn find_all_is_non_overlapping() {
        let doc = Document::from_text("aaaa aa");
        let matches = doc.find_all("aa", true);
        assert_eq!(matches.len(), 3);
        assert_eq!(&"aaaa aa"[matches[0].clone()], "aa");
    }

    #[test]
    fn find_all_can_ignore_case() {
        let doc = Document::from_text("Fish fish FISH");
        // Case-sensitive finds exactly what it is given.
        let exact = doc.find_all("fish", true);
        assert_eq!(exact.len(), 1);
        assert_eq!(&"Fish fish FISH"[exact[0].clone()], "fish");
        // Case-insensitive finds all three, each on its own source span.
        let any = doc.find_all("FISH", false);
        assert_eq!(any.len(), 3);
        assert_eq!(&"Fish fish FISH"[any[0].clone()], "Fish");
        assert_eq!(&"Fish fish FISH"[any[1].clone()], "fish");
        assert_eq!(&"Fish fish FISH"[any[2].clone()], "FISH");
    }

    #[test]
    fn case_insensitive_offsets_survive_a_fold_that_grows() {
        // 'İ' lowercases to two characters, so folded offsets are not source
        // offsets. A match through it must cover the whole source character,
        // and matches after it must still land on their own boundaries.
        let doc = Document::from_text("İa i");
        assert_eq!(doc.find_all("i", false), vec![0..2, 4..5]);
        // Case-sensitive finds only the plain 'i', byte for byte.
        assert_eq!(doc.find_all("i", true), vec![4..5]);
    }

    #[test]
    fn replace_all_is_one_undoable_transaction() {
        let mut doc = Document::from_text("one fish two fish");
        assert_eq!(doc.replace_all("fish", "cat", true), 2);
        assert_eq!(doc.text(), "one cat two cat");
        assert_eq!(doc.selection().head, 15);
        assert!(doc.undo());
        assert_eq!(doc.text(), "one fish two fish");
    }

    #[test]
    fn replace_all_can_ignore_case() {
        let mut doc = Document::from_text("Fish fish FISH");
        assert_eq!(doc.replace_all("FISH", "bird", false), 3);
        assert_eq!(doc.text(), "bird bird bird");
        assert!(doc.undo());
        assert_eq!(doc.text(), "Fish fish FISH");
    }

    fn temp_dir(name: &str) -> PathBuf {
        // The system temp directory can be locked down in sandboxes; the
        // workspace target directory is always writable here.
        let base = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
            || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"),
            PathBuf::from,
        );
        let dir = base.join(format!("test-tmp/rusk-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_bom_survives_open_and_save() {
        let dir = temp_dir("bom");
        let path = dir.join("doc.md");
        std::fs::write(&path, b"\xef\xbb\xbf# Title\n").unwrap();
        let mut doc = Document::open(&path).unwrap();
        assert_eq!(doc.text(), "# Title\n");
        doc.save().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"\xef\xbb\xbf"));
        assert_eq!(&bytes[3..], b"# Title\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn saving_closes_the_undo_run() {
        // A keystroke right after Save must open its own undo entry, so one
        // Ctrl+Z cannot revert text that is already on disk.
        let dir = temp_dir("save-run");
        let path = dir.join("doc.md");
        let mut doc = Document::from_text("");
        assert!(doc.apply_transaction(Transaction::insert(0, "a", EditKind::Insert)));
        doc.save_to(&path).unwrap();
        assert!(doc.apply_transaction(Transaction::insert(1, "b", EditKind::Insert)));
        assert_eq!(doc.text(), "ab");
        assert!(doc.undo());
        assert_eq!(doc.text(), "a");
        assert!(!doc.dirty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
