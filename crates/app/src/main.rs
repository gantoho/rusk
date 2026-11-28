#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod editor;
mod menu;
mod sidebar;
mod theme;

use std::path::PathBuf;

fn main() -> iced::Result {
    app::run(file_argument(std::env::args().skip(1)))
}

/// The first bare (non-option) argument is a file to open.
fn file_argument(args: impl Iterator<Item = String>) -> Option<PathBuf> {
    args.filter(|arg| !arg.starts_with('-'))
        .map(PathBuf::from)
        .next()
}

#[cfg(test)]
mod tests {
    use super::file_argument;
    use std::path::PathBuf;

    #[test]
    fn first_bare_argument_is_the_file() {
        let file = |args: &[&str]| file_argument(args.iter().map(|arg| (*arg).to_owned()));

        assert_eq!(
            file(&["samples/tour.md", "ignored.md"]),
            Some(PathBuf::from("samples/tour.md"))
        );
        assert_eq!(
            file(&["--some-flag", "notes.md"]),
            Some(PathBuf::from("notes.md"))
        );
        assert_eq!(file(&[]), None);
        assert_eq!(file(&["--flag"]), None);
    }
}
