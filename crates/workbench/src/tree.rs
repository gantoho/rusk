//! The Files tree: which rows exist, in what order, and which match a filter.
//!
//! [`build`] reads the folders on disk; an entry list is rebuilt whenever the
//! document, the expanded set or the order changes. The shells own the
//! cursor, selection and scrolling; they only need the flat row list.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// One visible row of the Files tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
}

/// How the tree orders the files inside every folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortMode {
    #[default]
    Name,
    Modified,
    Size,
}

impl SortMode {
    /// The next order in the cycle used by the sort command.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            SortMode::Name => SortMode::Modified,
            SortMode::Modified => SortMode::Size,
            SortMode::Size => SortMode::Name,
        }
    }
}

/// A Markdown file plus the metadata the tree can sort it by.
struct FileEntry {
    name: String,
    path: PathBuf,
    modified: Option<std::time::SystemTime>,
    size: u64,
}

/// Build the visible rows for `root`.
///
/// A directory root shows its contents with the folders in `expanded`
/// unfolded; a file root shows that one file as a single row. An absent root
/// yields no rows.
#[must_use]
pub fn build(
    root: Option<&Path>,
    expanded: &HashSet<PathBuf>,
    sort: SortMode,
    reverse: bool,
) -> Vec<TreeEntry> {
    let mut rows = Vec::new();
    let Some(root) = root else {
        return rows;
    };
    if root.is_dir() {
        push_dir(&mut rows, root, 0, expanded, sort, reverse);
    } else if let Some(name) = root.file_name().and_then(|name| name.to_str()) {
        // A single opened file is its own one-row tree.
        rows.push(TreeEntry {
            path: root.to_path_buf(),
            name: name.to_owned(),
            depth: 0,
            is_dir: false,
        });
    }
    rows
}

/// Row indices whose names contain every whitespace-separated filter term.
#[must_use]
pub fn visible(entries: &[TreeEntry], filter: &str) -> Vec<usize> {
    let query = filter.trim().to_lowercase();
    if query.is_empty() {
        return (0..entries.len()).collect();
    }
    let terms: Vec<&str> = query.split_whitespace().collect();
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            let name = entry.name.to_lowercase();
            terms.iter().all(|term| name.contains(term))
        })
        .map(|(index, _)| index)
        .collect()
}

fn push_dir(
    rows: &mut Vec<TreeEntry>,
    dir: &Path,
    depth: usize,
    expanded: &HashSet<PathBuf>,
    sort: SortMode,
    reverse: bool,
) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if name != ".git" {
                folders.push((name, path));
            }
        } else if kind.is_file() && is_markdown(&name) {
            let metadata = entry.metadata().ok();
            files.push(FileEntry {
                name,
                path,
                modified: metadata.as_ref().and_then(|meta| meta.modified().ok()),
                size: metadata.map_or(0, |meta| meta.len()),
            });
        }
    }
    folders.sort_by(|a, b| {
        let order = by_name(&a.0, &b.0);
        if reverse { order.reverse() } else { order }
    });
    sort_files(&mut files, sort, reverse);

    for (name, path) in folders {
        let is_open = expanded.contains(&path);
        rows.push(TreeEntry {
            path: path.clone(),
            name,
            depth,
            is_dir: true,
        });
        if is_open {
            push_dir(rows, &path, depth + 1, expanded, sort, reverse);
        }
    }
    for file in files {
        rows.push(TreeEntry {
            path: file.path,
            name: file.name,
            depth,
            is_dir: false,
        });
    }
}

/// Order one folder's files. The metadata orders put the newest/largest first
/// and fall back to the name, so equal keys keep a predictable order.
fn sort_files(files: &mut [FileEntry], mode: SortMode, reverse: bool) {
    files.sort_by(|a, b| {
        let by_name = || by_name(&a.name, &b.name);
        let order = match mode {
            SortMode::Name => by_name(),
            SortMode::Modified => b.modified.cmp(&a.modified).then_with(by_name),
            SortMode::Size => b.size.cmp(&a.size).then_with(by_name),
        };
        if reverse { order.reverse() } else { order }
    });
}

/// Case-insensitive natural order of two names, with the exact spelling as
/// the tie-breaker.
fn by_name(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// Whether a file name is one the editor shows in the tree.
#[must_use]
pub fn is_markdown(name: &str) -> bool {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    ["md", "markdown", "txt"]
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, depth: usize, is_dir: bool) -> TreeEntry {
        TreeEntry {
            path: PathBuf::from(name),
            name: name.to_owned(),
            depth,
            is_dir,
        }
    }

    #[test]
    fn markdown_extensions_are_case_insensitive() {
        assert!(is_markdown("notes.md"));
        assert!(is_markdown("README.MARKDOWN"));
        assert!(is_markdown("todo.txt"));
        assert!(!is_markdown("image.png"));
        assert!(!is_markdown("Makefile"));
    }

    #[test]
    fn filters_match_every_term_case_insensitively() {
        let rows = [
            entry("Roadmap.md", 0, false),
            entry("Notes", 0, true),
            entry("notes-2026.md", 1, false),
        ];
        assert_eq!(visible(&rows, ""), vec![0, 1, 2]);
        assert_eq!(visible(&rows, "notes"), vec![1, 2]);
        assert_eq!(visible(&rows, "NOTES md"), vec![2]);
        assert!(visible(&rows, "missing").is_empty());
    }

    #[test]
    fn a_missing_or_file_root_yields_rows_without_scanning() {
        assert!(build(None, &HashSet::new(), SortMode::Name, false).is_empty());

        // Write under the crate's target dir: sandboxes often deny temp dirs.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("tree-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.md"), "b").unwrap();
        std::fs::write(dir.join("a.md"), "a").unwrap();
        std::fs::write(dir.join("skip.png"), "x").unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("deep.md"), "d").unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();

        let rows = build(Some(&dir), &HashSet::new(), SortMode::Name, false);
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["sub", "a.md", "b.md"]);
        assert_eq!(rows[0].depth, 0);
        assert!(rows[0].is_dir);

        let expanded = HashSet::from([dir.join("sub")]);
        let rows = build(Some(&dir), &expanded, SortMode::Name, false);
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["sub", "deep.md", "a.md", "b.md"]);
        assert_eq!(rows[1].depth, 1);

        let rows = build(Some(&dir), &HashSet::new(), SortMode::Name, true);
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["sub", "b.md", "a.md"]);

        let single = build(
            Some(&dir.join("a.md")),
            &HashSet::new(),
            SortMode::Name,
            false,
        );
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].name, "a.md");
        assert!(!single[0].is_dir);

        // Size order puts the largest file first.
        std::fs::write(dir.join("b.md"), "longer").unwrap();
        let rows = build(Some(&dir), &HashSet::new(), SortMode::Size, false);
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["sub", "b.md", "a.md"]);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sort_mode_cycles() {
        assert_eq!(SortMode::Name.next(), SortMode::Modified);
        assert_eq!(SortMode::Modified.next(), SortMode::Size);
        assert_eq!(SortMode::Size.next(), SortMode::Name);
    }
}
