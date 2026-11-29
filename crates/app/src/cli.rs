//! `rusk theme ...`: list, check, scaffold and describe themes.
//!
//! This runs before the GUI starts, so it works in headless environments and
//! never initialises iced. Exit codes: `0` success, `1` validation failure,
//! `2` usage or missing file.

use std::path::PathBuf;

use theme::Format;

const USAGE: &str = "\
usage:
  rusk theme list
  rusk theme check <path> [--strict] [--contrast]
  rusk theme new <name> [--format toml|json] [--extends <theme>] [--dir <path>]
  rusk theme schema [--format json]
";

/// Run a `theme` subcommand and return the process exit code.
pub fn run(args: &[String]) -> i32 {
    let Some(command) = args.first().map(String::as_str) else {
        eprint!("{USAGE}");
        return 2;
    };
    let rest = &args[1..];
    match command {
        "list" => list(rest),
        "check" => check(rest),
        "new" => new(rest),
        "schema" => schema(rest),
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            0
        }
        other => {
            eprintln!("rusk: unknown theme command `{other}`\n{USAGE}");
            2
        }
    }
}

fn usage_error(message: &str) -> i32 {
    eprintln!("rusk: {message}\n{USAGE}");
    2
}

fn project_root() -> Option<PathBuf> {
    std::env::current_dir()
        .ok()
        .and_then(|dir| theme::project_root(&dir))
}

fn list(args: &[String]) -> i32 {
    if !args.is_empty() {
        return usage_error("`theme list` takes no arguments");
    }

    println!("{:<28} {:<8} {:<6} PATH", "NAME", "SOURCE", "FORMAT");
    for builtin in [theme::Theme::builtin_dark(), theme::Theme::builtin_light()] {
        println!("{:<28} {:<8} {:<6} -", builtin.meta.name, "builtin", "toml");
    }
    for info in theme::list(project_root().as_deref()) {
        println!(
            "{:<28} {:<8} {:<6} {}",
            info.name,
            info.source.as_str(),
            format_label(info.format),
            info.path.display()
        );
    }
    0
}

fn format_label(format: Format) -> &'static str {
    match format {
        Format::Toml => "toml",
        Format::Json => "json",
    }
}

fn check(args: &[String]) -> i32 {
    let mut path: Option<PathBuf> = None;
    let mut strict = false;
    let mut contrast = false;

    for arg in args {
        match arg.as_str() {
            "--strict" => strict = true,
            "--contrast" => contrast = true,
            value if value.starts_with('-') => {
                return usage_error(&format!("unknown option `{value}`"));
            }
            value => {
                if path.is_some() {
                    return usage_error("`theme check` takes one path");
                }
                path = Some(PathBuf::from(value));
            }
        }
    }

    let Some(path) = path else {
        return usage_error("`theme check` needs a theme file");
    };

    match theme::load_file(&path) {
        Ok(theme) => {
            let warnings = if contrast {
                theme::contrast_warnings(&theme)
            } else {
                Vec::new()
            };
            for warning in &warnings {
                eprintln!("warning: {warning}");
            }
            println!("ok: {} ({})", theme.meta.name, path.display());
            if strict && !warnings.is_empty() { 1 } else { 0 }
        }
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}

fn schema(args: &[String]) -> i32 {
    match args {
        [] => {}
        [flag, value] if flag == "--format" && value == "json" => {}
        _ => return usage_error("`theme schema` only supports `--format json`"),
    }
    print!("{}", theme::JSON_SCHEMA);
    if !theme::JSON_SCHEMA.ends_with('\n') {
        println!();
    }
    0
}

struct NewOptions {
    name: String,
    format: Format,
    extends: String,
    dir: Option<PathBuf>,
}

fn new(args: &[String]) -> i32 {
    let Some(options) = parse_new(args) else {
        return 2;
    };
    let dir = match options.dir.clone().or_else(theme::global_dir) {
        Some(dir) => dir,
        None => {
            eprintln!("rusk: cannot determine the global theme directory; pass `--dir <path>`");
            return 2;
        }
    };
    let extension = match options.format {
        Format::Toml => "toml",
        Format::Json => "json",
    };
    let path = dir.join(format!("{}.{extension}", slug(&options.name)));

    if path.exists() {
        eprintln!("rusk: {} already exists", path.display());
        return 2;
    }
    if let Err(error) = std::fs::create_dir_all(&dir) {
        eprintln!("rusk: cannot create {}: {error}", dir.display());
        return 2;
    }

    let contents = template(&options);
    if let Err(error) = std::fs::write(&path, contents) {
        eprintln!("rusk: cannot write {}: {error}", path.display());
        return 2;
    }

    println!("created {}", path.display());
    0
}

fn parse_new(args: &[String]) -> Option<NewOptions> {
    let mut name = None;
    let mut format = Format::Toml;
    let mut extends = "builtin:dark".to_owned();
    let mut dir = None;
    let mut args = args.iter();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--format" => match args.next()?.as_str() {
                "toml" => format = Format::Toml,
                "json" => format = Format::Json,
                _ => {
                    usage_error("`--format` expects `toml` or `json`");
                    return None;
                }
            },
            "--extends" => extends = args.next()?.clone(),
            "--dir" => dir = Some(PathBuf::from(args.next()?)),
            value if value.starts_with('-') => {
                usage_error(&format!("unknown option `{value}`"));
                return None;
            }
            value => {
                if name.is_some() {
                    usage_error("`theme new` takes one name");
                    return None;
                }
                name = Some(value.to_owned());
            }
        }
    }

    let Some(name) = name else {
        usage_error("`theme new` needs a name");
        return None;
    };

    Some(NewOptions {
        name,
        format,
        extends,
        dir,
    })
}

/// A file-system friendly stem for a theme name.
fn slug(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "theme".to_owned()
    } else {
        slug.to_owned()
    }
}

fn escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn template(options: &NewOptions) -> String {
    let name = escape(&options.name);
    let extends = escape(&options.extends);
    match options.format {
        Format::Toml => format!(
            r##"schema = 1

# Generated by `rusk theme new`.
[meta]
name = "{name}"
author = ""
version = "0.1.0"
extends = "{extends}"

[fonts]
size = 15.0
line_height = 1.65

[metrics]
radius = 8.0
card_radius = 12.0
sidebar_width = 232.0

[colors.shell]
# window_bg = "#0b0c0e"
# accent = "#4f8dff"

[colors.editor]
# background = "#0e0f11"
# text = "#d7d8dd"
"##
        ),
        Format::Json => {
            let value = serde_json::json!({
                "$schema": "theme.schema.json",
                "schema": 1,
                "meta": {
                    "name": options.name,
                    "author": "",
                    "version": "0.1.0",
                    "extends": options.extends,
                },
                "fonts": { "size": 15.0, "line_height": 1.65 },
                "metrics": { "radius": 8.0, "card_radius": 12.0, "sidebar_width": 232.0 },
                "colors": {
                    "shell": {},
                    "editor": {},
                },
            });
            serde_json::to_string_pretty(&value).expect("theme template serialises")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(name: &str, format: Format) -> NewOptions {
        NewOptions {
            name: name.to_owned(),
            format,
            extends: "builtin:dark".to_owned(),
            dir: None,
        }
    }

    #[test]
    fn slugifies_names() {
        assert_eq!(slug("Ocean Night"), "ocean-night");
        assert_eq!(slug("  Ocean  Night  "), "ocean-night");
        assert_eq!(slug("A_B.C"), "a-b-c");
        assert_eq!(slug("!!!"), "theme");
    }

    #[test]
    fn toml_template_is_loadable() {
        let text = template(&options("Ocean Night", Format::Toml));
        let theme = theme::load_str(&text).expect("template theme");
        assert_eq!(theme.meta.name, "Ocean Night");
        assert_eq!(theme.meta.extends.as_deref(), Some("builtin:dark"));
    }

    #[test]
    fn json_template_is_valid() {
        let text = template(&options("Ocean Night", Format::Json));
        let value: serde_json::Value = serde_json::from_str(&text).expect("json template");
        assert_eq!(value["meta"]["name"], "Ocean Night");
        assert_eq!(value["$schema"], "theme.schema.json");
    }
}
