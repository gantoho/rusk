//! Per-user session record.
//!
//! A few bytes in the user config directory remembering which file and folder
//! were open last, so the next launch can pick up where this one left off.
//! It must never get in the way: a missing, unreadable or malformed file just
//! means a fresh session.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What was open when the app last closed.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// The file shown in the editor.
    #[serde(default)]
    pub file: Option<PathBuf>,
    /// The folder shown in the sidebar.
    #[serde(default)]
    pub folder: Option<PathBuf>,
}

impl Session {
    /// The per-user session file, under the same config root as the themes.
    pub fn path() -> Option<PathBuf> {
        config_dir().map(|dir| dir.join("session.json"))
    }

    /// Read a session, ignoring a missing or malformed file.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str(&text) {
            Ok(session) => session,
            Err(error) => {
                eprintln!("rusk: session: {error}");
                Self::default()
            }
        }
    }

    /// Write the session. Failures are logged only: remembering where the
    /// user was must not interrupt the editor.
    pub fn save(&self, path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match serde_json::to_string_pretty(self) {
            Ok(text) => {
                if let Err(error) = std::fs::write(path, text) {
                    eprintln!("rusk: session: {error}");
                }
            }
            Err(error) => eprintln!("rusk: session: {error}"),
        }
    }

    /// Drop entries whose targets disappeared since the last run.
    pub fn prune(&mut self) {
        if let Some(file) = &self.file
            && !file.is_file()
        {
            self.file = None;
        }
        if let Some(folder) = &self.folder
            && !folder.is_dir()
        {
            self.folder = None;
        }
    }
}

/// The per-user config directory for this platform.
fn config_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("rusk"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("rusk")
        })
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|base| base.join("rusk"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_round_trips_through_json() {
        let session = Session {
            file: Some(PathBuf::from("docs/note.md")),
            folder: Some(PathBuf::from("docs")),
        };

        let text = serde_json::to_string(&session).expect("serialize");
        let parsed: Session = serde_json::from_str(&text).expect("deserialize");

        assert_eq!(parsed, session);
    }

    #[test]
    fn pruning_drops_paths_that_are_gone() {
        let mut session = Session {
            file: Some(PathBuf::from("rusk-missing-file-for-tests")),
            folder: Some(PathBuf::from("rusk-missing-folder-for-tests")),
        };

        session.prune();

        assert!(session.file.is_none());
        assert!(session.folder.is_none());
    }
}
