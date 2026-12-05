#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cli;
mod clipboard_image;
mod command;
mod editor;
mod find;
mod git;
mod highlight;
mod inspector;
mod menu;
mod native_dialog;
mod session;
mod settings;
mod sidebar;
mod studio;
mod theme_lab;
mod theme_ui;

use std::path::PathBuf;

fn main() -> iced::Result {
    let argv: Vec<String> = std::env::args().skip(1).collect();

    // Theme tooling runs headless, before iced is initialised.
    if argv.first().map(String::as_str) == Some("theme") {
        std::process::exit(cli::run(&argv[1..]));
    }

    let args = parse_args(argv.into_iter());
    let theme = args.theme.or_else(|| std::env::var("RUSK_THEME").ok());
    if args.theme_studio {
        return studio::run(theme);
    }
    app::run(args.file, theme, args.theme_dev, args.theme_lab)
}

/// Command-line arguments understood by the binary.
#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    /// The first bare argument: a file to open.
    file: Option<PathBuf>,
    /// `--theme <name|path>`.
    theme: Option<String>,
    /// `--theme-dev <path>`: load that theme and open the inspector.
    theme_dev: Option<String>,
    /// Hidden mode: open the standalone theme studio window.
    theme_studio: bool,
    /// `--theme-lab`: start the local theme lab and open it in a browser.
    theme_lab: bool,
}

fn parse_args(args: impl Iterator<Item = String>) -> Args {
    let mut parsed = Args::default();
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        if arg == "--theme-studio" {
            parsed.theme_studio = true;
        } else if arg == "--theme-lab" {
            parsed.theme_lab = true;
        } else if let Some(value) = arg.strip_prefix("--theme-dev=") {
            parsed.theme_dev = Some(value.to_owned());
        } else if arg == "--theme-dev" {
            parsed.theme_dev = args.next();
        } else if let Some(value) = arg.strip_prefix("--theme=") {
            parsed.theme = Some(value.to_owned());
        } else if arg == "--theme" {
            parsed.theme = args.next();
        } else if arg.starts_with('-') {
            // Other flags are not consumed here.
        } else if parsed.file.is_none() {
            parsed.file = Some(PathBuf::from(arg));
        }
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::{Args, parse_args};
    use std::path::PathBuf;

    fn parse(args: &[&str]) -> Args {
        parse_args(args.iter().map(|arg| (*arg).to_owned()))
    }

    #[test]
    fn first_bare_argument_is_the_file() {
        assert_eq!(
            parse(&["samples/tour.md", "ignored.md"]).file,
            Some(PathBuf::from("samples/tour.md"))
        );
        assert_eq!(
            parse(&["--some-flag", "notes.md"]).file,
            Some(PathBuf::from("notes.md"))
        );
        assert_eq!(parse(&[]).file, None);
        assert_eq!(parse(&["--flag"]).file, None);
    }

    #[test]
    fn theme_accepts_a_separate_value() {
        let args = parse(&["--theme", "ocean-night", "samples/tour.md"]);
        assert_eq!(args.theme.as_deref(), Some("ocean-night"));
        assert_eq!(args.file, Some(PathBuf::from("samples/tour.md")));
    }

    #[test]
    fn theme_accepts_an_inline_value() {
        let args = parse(&["--theme=themes/ocean.toml"]);
        assert_eq!(args.theme.as_deref(), Some("themes/ocean.toml"));
        assert_eq!(args.file, None);
    }

    #[test]
    fn theme_dev_consumes_its_value() {
        let args = parse(&["--theme-dev", "themes/ocean.toml", "notes.md"]);
        assert_eq!(args.theme_dev.as_deref(), Some("themes/ocean.toml"));
        assert_eq!(args.theme, None);
        assert_eq!(args.file, Some(PathBuf::from("notes.md")));
    }

    #[test]
    fn a_theme_value_is_not_mistaken_for_the_file() {
        let args = parse(&["--theme", "ocean"]);
        assert_eq!(args.theme.as_deref(), Some("ocean"));
        assert_eq!(args.file, None);
    }

    #[test]
    fn theme_lab_is_a_flag_not_a_file() {
        let args = parse(&["--theme-lab", "notes.md"]);
        assert!(args.theme_lab);
        assert_eq!(args.file, Some(PathBuf::from("notes.md")));
    }

    #[test]
    fn theme_studio_is_a_flag_not_a_file() {
        let args = parse(&["--theme-studio", "--theme", "ocean"]);
        assert!(args.theme_studio);
        assert_eq!(args.theme.as_deref(), Some("ocean"));
        assert_eq!(args.file, None);
    }
}
