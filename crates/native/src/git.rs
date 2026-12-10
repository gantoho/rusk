//! A lightweight view of the Git repository around the open document.
//!
//! The editor shells out to `git` instead of linking a library: the status bar
//! only needs the current branch and the changed paths used to mark the tree.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The repository state shown by the editor.
#[derive(Debug, Clone, Default)]
pub struct Status {
    /// The current branch, or `HEAD` when detached.
    pub branch: String,
    /// The repository root.
    pub root: PathBuf,
    /// Absolute paths of the files with uncommitted changes.
    pub modified: HashSet<PathBuf>,
    /// The porcelain status letter for every changed path.
    pub codes: HashMap<PathBuf, char>,
}

impl Status {
    /// The status letter shown beside a path: `M`, `A`, `D`, `R`, `U` or `?`.
    #[must_use]
    pub fn code(&self, path: &Path) -> Option<char> {
        self.codes.get(path).copied()
    }
}

/// Read the repository state for a file or folder, if it is inside one.
#[must_use]
pub fn status(path: &Path) -> Option<Status> {
    let directory = if path.is_dir() { path } else { path.parent()? };
    let root = run(directory, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(String::from_utf8(root).ok()?.trim());

    let branch = run(directory, &["rev-parse", "--abbrev-ref", "HEAD"])
        .and_then(|output| String::from_utf8(output).ok())
        .map_or_else(|| "HEAD".to_owned(), |branch| branch.trim().to_owned());

    let changed = run(directory, &["status", "--porcelain", "-z"])?;
    let (modified, codes) = parse_status(&changed, &root);
    Some(Status {
        branch,
        root: root.clone(),
        modified,
        codes,
    })
}

/// Stage every change below `root` without committing it.
pub fn stage_all(root: &Path) -> Result<(), String> {
    let output = command(root, &["add", "-A"])
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

/// Stage every change below `root` and commit it with `message`.
pub fn commit(root: &Path, message: &str) -> Result<(), String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("Commit message is empty".to_owned());
    }
    stage_all(root)?;
    let committed = command(root, &["commit", "-m", message])
        .output()
        .map_err(|e| e.to_string())?;
    if committed.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&committed.stderr).trim().to_owned())
    }
}

/// Run `git` in `directory`; `None` when the command fails (not a repository,
/// `git` missing, ...). A failure just means "no repository state to show".
fn run(directory: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = command(directory, args).output().ok()?;
    output.status.success().then_some(output.stdout)
}

/// Build a `git` command with the console window hidden.
fn command(directory: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command.current_dir(directory).args(args);
    // `git` is a console program; a console window would flash on every call.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

/// The changed paths and status letters from `git status --porcelain -z`.
fn parse_status(output: &[u8], root: &Path) -> (HashSet<PathBuf>, HashMap<PathBuf, char>) {
    let mut modified = HashSet::new();
    let mut codes = HashMap::new();
    let mut chunks = output.split(|byte| *byte == 0);
    while let Some(chunk) = chunks.next() {
        // Each entry reads `XY<space>path`; shorter chunks are padding.
        if chunk.len() < 4 {
            continue;
        }
        if let Ok(relative) = std::str::from_utf8(&chunk[3..]) {
            // `git` always reports forward slashes; rebuild the path with the
            // platform separators so it matches the entries from `read_dir`.
            let normalized: PathBuf = Path::new(relative).components().collect();
            let path = root.join(normalized);
            codes.insert(path.clone(), code_of(chunk[0], chunk[1]));
            modified.insert(path);
        }
        // A rename/copy entry is followed by the original path as its own
        // chunk, which is not a second changed file.
        if matches!(chunk[0], b'R' | b'C') {
            chunks.next();
        }
    }
    (modified, codes)
}

fn code_of(index: u8, worktree: u8) -> char {
    match (index, worktree) {
        (b'?', _) => '?',
        (b'A', _) | (_, b'A') => 'A',
        (b'D', _) | (_, b'D') => 'D',
        (b'R', _) | (_, b'R') => 'R',
        (b'U', _) | (_, b'U') => 'U',
        _ => 'M',
    }
}

#[cfg(test)]
fn parse_modified(output: &[u8], root: &Path) -> HashSet<PathBuf> {
    parse_status(output, root).0
}

#[cfg(test)]
mod tests {
    use super::parse_modified;
    use std::path::Path;

    #[test]
    fn porcelain_paths_become_absolute() {
        let root = Path::new("C:\\repo");
        let output = b" M notes/a.md\0?? b.md\0R  new.md\0old.md\0";
        let modified = parse_modified(output, root);

        assert!(modified.contains(&root.join(Path::new("notes").join("a.md"))));
        assert!(modified.contains(&root.join("b.md")));
        // Only the rename target is reported, not its source.
        assert!(modified.contains(&root.join("new.md")));
        assert!(!modified.contains(&root.join("old.md")));
        assert_eq!(modified.len(), 3);
    }

    #[test]
    fn a_clean_tree_has_no_paths() {
        assert!(parse_modified(b"", Path::new("C:\\repo")).is_empty());
    }

    #[test]
    fn porcelain_letters_describe_each_change() {
        let root = Path::new("C:\\repo");
        let output = b" M a.md\0?? b.md\0A  c.md\0D  d.md\0R  e.md\0old.md\0";
        let (_, codes) = super::parse_status(output, root);
        assert_eq!(codes.get(&root.join("a.md")), Some(&'M'));
        assert_eq!(codes.get(&root.join("b.md")), Some(&'?'));
        assert_eq!(codes.get(&root.join("c.md")), Some(&'A'));
        assert_eq!(codes.get(&root.join("d.md")), Some(&'D'));
        assert_eq!(codes.get(&root.join("e.md")), Some(&'R'));
        assert_eq!(codes.get(&root.join("old.md")), None);
    }
}
