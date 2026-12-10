//! The theme lab: an HTML/CSS editor served from a loopback HTTP server.
//!
//! Unlike the native studio, the lab is a web page: it renders a mock of the
//! application shell, lets the user edit the theme as CSS custom properties and
//! sends the stylesheet back. The server parses it with [`css`], pushes the
//! resolved theme to the running app for live preview and can write the result
//! to the active theme file.
//!
//! The server only binds `127.0.0.1` and requires a one-time token in the URL,
//! so no other process on the machine can drive the editor by accident.

mod css;
mod server;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use theme::Theme;

/// Something the server thread reports back to the UI thread.
#[derive(Debug)]
pub enum LabEvent {
    /// A stylesheet was parsed into a theme to preview live.
    Theme(Box<Theme>),
    /// The stylesheet was written to this file.
    Saved(PathBuf),
}

/// A running lab server plus its event stream.
pub struct Lab {
    pub url: String,
    stop: Arc<AtomicBool>,
    events: Receiver<LabEvent>,
}

impl Lab {
    /// Start the server for `base`, the theme the page starts editing from.
    pub fn start(
        base: Theme,
        path: Option<PathBuf>,
        project_root: Option<PathBuf>,
    ) -> Result<Self, String> {
        let (sender, events) = mpsc::channel();
        let running = server::start(base, path, project_root, sender)?;
        eprintln!("rusk: theme lab: {}", running.url);
        Ok(Self {
            url: running.url,
            stop: running.stop,
            events,
        })
    }

    /// Open the page in the platform browser.
    pub fn open_browser(&self) -> Result<(), String> {
        open_url(&self.url)
    }

    /// Take every event reported since the last poll.
    pub fn drain(&self) -> Vec<LabEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            events.push(event);
        }
        events
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        // The server wakes at most every 250 ms, so the thread exits on its own.
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The interval at which the UI drains lab events; the server pushes immediately,
/// so this only bounds perceived latency.
pub const POLL_INTERVAL: Duration = Duration::from_millis(120);

#[cfg(target_os = "windows")]
fn open_url(url: &str) -> Result<(), String> {
    // `cmd /C start` silently opens nothing when the app was launched without a
    // console, so the shell's URL handler is tried first and `start` stays as a
    // fallback for systems where `rundll32` is unavailable.
    let mut last = String::new();
    let attempts = [
        ("rundll32.exe", vec!["url.dll,FileProtocolHandler", url]),
        ("cmd", vec!["/C", "start", "", url]),
        ("explorer.exe", vec![url]),
    ];
    for (program, arguments) in attempts {
        match std::process::Command::new(program).args(&arguments).spawn() {
            Ok(_) => return Ok(()),
            Err(error) => last = format!("{program}: {error}"),
        }
    }
    Err(last)
}

#[cfg(target_os = "macos")]
fn open_url(url: &str) -> Result<(), String> {
    std::process::Command::new("open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn open_url(url: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}
