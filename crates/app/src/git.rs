//! A lightweight view of the Git repository around a file.
//!
//! The editor shells out to `git` instead of linking a library: it needs the
//! current branch (for the status bar), the changed paths (to mark the file
//! tree and list in the Git tab) and two write actions, staging everything and
//! committing what is staged.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// One uncommitted change reported by `git status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Absolute path of the file.
    pub path: PathBuf,
    /// The two-character porcelain code (`" M"`, `"??"`, `"R "`, ...).
    pub code: String,
}

/// The repository state shown by the editor.
#[derive(Debug, Clone, Default)]
pub struct Status {
    /// The work tree root; staging and committing run there.
    pub root: PathBuf,
    /// The current branch, or `HEAD` when detached.
    pub branch: String,
    /// The uncommitted changes, ordered by path.
    pub changes: Vec<Change>,
    /// Absolute paths of the files with uncommitted changes.
    pub modified: HashSet<PathBuf>,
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
    let changes = parse_changes(&changed, &root);
    Some(Status {
        root,
        branch,
        modified: changes.iter().map(|change| change.path.clone()).collect(),
        changes,
    })
}

/// Stage every change in the work tree, including untracked files.
pub fn stage_all(root: &Path) -> Result<(), String> {
    run_checked(root, &["add", "-A"]).map(|_| ())
}

/// Commit what is staged with `message`.
pub fn commit(root: &Path, message: &str) -> Result<(), String> {
    run_checked(root, &["commit", "-m", message]).map(|_| ())
}

/// Run `git` in `directory`; `None` when the command fails (not a repository,
/// `git` missing, ...). Used for the read-only queries, where a failure just
/// means "no repository state to show".
fn run(directory: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = command(directory, args).output().ok()?;
    output.status.success().then_some(output.stdout)
}

/// Run `git` in `directory`, keeping the last meaningful line of its output
/// as the error message so the status bar can explain a refusal.
fn run_checked(directory: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = command(directory, args)
        .output()
        .map_err(|error| format!("无法运行 git：{error}"))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    let line = text
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("git 命令失败");
    Err(line.chars().take(160).collect())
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

/// The changes from `git status --porcelain -z` output, ordered by path.
fn parse_changes(output: &[u8], root: &Path) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut chunks = output.split(|byte| *byte == 0);
    while let Some(chunk) = chunks.next() {
        // Each entry reads `XY<space>path`; shorter chunks are padding.
        if chunk.len() < 4 {
            continue;
        }
        let code = String::from_utf8_lossy(&chunk[..2]).into_owned();
        if let Ok(relative) = std::str::from_utf8(&chunk[3..]) {
            changes.push(Change {
                path: root.join(relative),
                code,
            });
        }
        // A rename/copy entry is followed by the original path as its own
        // chunk, which is not a second changed file.
        if matches!(chunk[0], b'R' | b'C') {
            chunks.next();
        }
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    changes
}

#[cfg(test)]
mod tests {
    use super::parse_changes;
    use std::collections::HashSet;
    use std::path::Path;

    #[test]
    fn porcelain_paths_become_absolute() {
        let root = Path::new("C:\\repo");
        let output = b" M notes/a.md\0?? b.md\0R  new.md\0old.md\0";
        let modified: HashSet<_> = parse_changes(output, root)
            .into_iter()
            .map(|change| change.path)
            .collect();

        assert!(modified.contains(&root.join("notes/a.md")));
        assert!(modified.contains(&root.join("b.md")));
        // Only the rename target is reported, not its source.
        assert!(modified.contains(&root.join("new.md")));
        assert!(!modified.contains(&root.join("old.md")));
        assert_eq!(modified.len(), 3);
    }

    #[test]
    fn changes_keep_their_porcelain_codes() {
        let root = Path::new("C:\\repo");
        let changes = parse_changes(b" M notes/a.md\0?? b.md\0", root);

        assert_eq!(changes.len(), 2);
        // Entries are ordered by path, so `b.md` comes before `notes/a.md`.
        assert_eq!(changes[0].code, "??");
        assert_eq!(changes[0].path, root.join("b.md"));
        assert_eq!(changes[1].code, " M");
        assert_eq!(changes[1].path, root.join("notes/a.md"));
    }

    #[test]
    fn a_clean_tree_has_no_paths() {
        assert!(parse_changes(b"", Path::new("C:\\repo")).is_empty());
    }
}
