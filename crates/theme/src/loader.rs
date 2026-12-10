//! Loading theme files: format detection, directory discovery, name resolution
//! and `extends` chains.
//!
//! A theme file only spells out what differs from its parent. Resolution starts
//! from [`Theme::default`] unless `meta.extends` names another theme, a sibling
//! file or a relative path.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::{
    Buttons, Colors, Editor, Fonts, Inputs, Meta, Metrics, Shell, Sidebar, StatusBar, Tabs, Theme,
    Toolbar, Tree,
};
use crate::{Color, SCHEMA_VERSION};

/// A theme file that failed to parse or validate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeError {
    pub message: String,
}

impl ThemeError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ThemeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ThemeError {}

/// The maximum depth of an `extends` chain.
const MAX_DEPTH: usize = 16;

/// A theme file format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Toml,
    Json,
}

impl Format {
    /// Detect the format from a file extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "toml" => Some(Self::Toml),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// Where a resolved theme came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Builtin,
    Project,
    Global,
    /// An explicit file passed to `--theme`.
    Path,
}

impl Source {
    /// A short label for status output.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::Project => "project",
            Self::Global => "global",
            Self::Path => "path",
        }
    }
}

/// A theme plus where it came from.
#[derive(Debug, Clone)]
pub struct LoadedTheme {
    pub theme: Theme,
    pub source: Source,
    pub path: Option<PathBuf>,
}

impl LoadedTheme {
    /// The fallback used when a requested theme cannot be loaded.
    pub fn builtin() -> Self {
        Self {
            theme: Theme::builtin_dark(),
            source: Source::Builtin,
            path: None,
        }
    }
}

/// Parse a TOML theme and merge it onto [`Theme::default`].
pub fn load_str(text: &str) -> Result<Theme, ThemeError> {
    let file = parse(text, Format::Toml)?;
    let base = match file.meta.extends.as_deref() {
        Some(parent) => Theme::builtin(parent).ok_or_else(|| unresolved_parent(parent))?,
        None => Theme::default(),
    };
    resolve(file, base)
}

/// Load a theme from a file, resolving its `extends` chain.
pub fn load_file(path: &Path) -> Result<Theme, ThemeError> {
    Resolver::new(None).theme_from_file(path)
}

/// Write a resolved theme back to disk as TOML or JSON.
///
/// The output is a complete theme file: every shell/editor colour, font,
/// metric and heading is written explicitly. Region overrides are only written
/// when the theme actually sets them, so files stay close to their source.
pub fn save_file(path: &Path, theme: &Theme) -> Result<(), ThemeError> {
    let format = Format::from_path(path).ok_or_else(|| {
        ThemeError::new(format!(
            "{}: expected a .toml or .json theme file",
            path.display()
        ))
    })?;

    let file = ThemeOut {
        schema: SCHEMA_VERSION,
        meta: &theme.meta,
        fonts: &theme.fonts,
        metrics: &theme.metrics,
        colors: ColorsOut {
            shell: &theme.colors.shell,
            editor: &theme.colors.editor,
            sidebar: &theme.colors.regions.sidebar,
            toolbar: &theme.colors.regions.toolbar,
            status_bar: &theme.colors.regions.status_bar,
            tabs: &theme.colors.regions.tabs,
            tree: &theme.colors.regions.tree,
            input: &theme.colors.regions.input,
            button: &theme.colors.regions.button,
            heading: theme
                .colors
                .heading
                .iter()
                .enumerate()
                .map(|(index, color)| HeadingOut {
                    level: index as u8 + 1,
                    color: *color,
                })
                .collect(),
        },
    };

    let text = match format {
        Format::Toml => toml::to_string_pretty(&file).map_err(|error| error.to_string()),
        Format::Json => serde_json::to_string_pretty(&file).map_err(|error| error.to_string()),
    }
    .map_err(|error| ThemeError::new(format!("{}: {error}", path.display())))?;

    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .map_err(|error| ThemeError::new(format!("{}: {error}", parent.display())))?;
    }
    fs::write(path, format!("{text}\n"))
        .map_err(|error| ThemeError::new(format!("{}: {error}", path.display())))
}

/// A file-system friendly stem for a theme name.
pub fn slug(name: &str) -> String {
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

/// Load the theme selected by `--theme` / `RUSK_THEME`.
///
/// `None` selects `builtin:dark`. A value that looks like a path is loaded
/// directly; otherwise it is looked up in the project then global directories,
/// and finally among the built-in themes.
pub fn load(request: Option<&str>, project_root: Option<&Path>) -> Result<LoadedTheme, ThemeError> {
    let Some(request) = request.map(str::trim).filter(|request| !request.is_empty()) else {
        return Ok(LoadedTheme::builtin());
    };

    let mut resolver = Resolver::new(project_root.map(Path::to_path_buf));
    if looks_like_path(request) {
        let path = PathBuf::from(request);
        let theme = resolver.theme_from_file(&path)?;
        return Ok(LoadedTheme {
            theme,
            source: Source::Path,
            path: Some(path),
        });
    }

    if let Some((path, source)) = resolver.lookup_name(request) {
        let theme = resolver.theme_from_file(&path)?;
        return Ok(LoadedTheme {
            theme,
            source,
            path: Some(path),
        });
    }

    if let Some(theme) = Theme::builtin(request) {
        return Ok(LoadedTheme {
            theme,
            source: Source::Builtin,
            path: None,
        });
    }

    Err(ThemeError::new(format!(
        "cannot find theme `{request}` in the project or global theme directories"
    )))
}

/// The project root: the nearest ancestor containing `.rusk` or `.git`.
pub fn project_root(start: &Path) -> Option<PathBuf> {
    let start = if start.is_file() {
        start.parent()?
    } else {
        start
    };
    start
        .ancestors()
        .find(|dir| dir.join(".rusk").is_dir() || dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// The project-local theme directory.
pub fn project_dir(root: &Path) -> PathBuf {
    root.join(".rusk").join("themes")
}

/// The per-user theme directory for this platform.
pub fn global_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(|base| PathBuf::from(base).join("rusk").join("themes"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("rusk")
                .join("themes")
        })
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|base| base.join("rusk").join("themes"))
    }
}

/// A theme file found on disk.
#[derive(Debug, Clone)]
pub struct ThemeInfo {
    pub name: String,
    pub source: Source,
    pub format: Format,
    pub path: PathBuf,
}

/// List themes in the project and global directories, sorted by name.
///
/// Built-in themes are not included; callers can prepend them.
pub fn list(project_root: Option<&Path>) -> Vec<ThemeInfo> {
    let mut themes = Vec::new();
    if let Some(root) = project_root {
        collect_dir(&project_dir(root), Source::Project, &mut themes);
    }
    if let Some(dir) = global_dir() {
        collect_dir(&dir, Source::Global, &mut themes);
    }
    themes.sort_by_key(|theme| theme.name.to_lowercase());
    themes
}

fn collect_dir(dir: &Path, source: Source, out: &mut Vec<ThemeInfo>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && Format::from_path(path).is_some())
        .collect();
    files.sort();

    for path in files {
        let Some(file) = read_theme_file(&path) else {
            continue;
        };
        let name = file
            .meta
            .name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| {
                path.file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("?")
                    .to_owned()
            });
        let format = Format::from_path(&path).expect("filtered above");
        out.push(ThemeInfo {
            name,
            source,
            format,
            path,
        });
    }
}

fn looks_like_path(request: &str) -> bool {
    let path = Path::new(request);
    path.is_file()
        || request.ends_with(".toml")
        || request.ends_with(".json")
        || request.contains('/')
        || request.contains('\\')
}

fn parse(text: &str, format: Format) -> Result<ThemeFile, ThemeError> {
    match format {
        Format::Toml => toml::from_str(text).map_err(|error| ThemeError::new(error.to_string())),
        Format::Json => {
            serde_json::from_str(text).map_err(|error| ThemeError::new(error.to_string()))
        }
    }
}

fn unresolved_parent(parent: &str) -> ThemeError {
    ThemeError::new(format!("meta.extends: cannot resolve `{parent}`"))
}

/// Walks an `extends` chain while resolving a file.
struct Resolver {
    project_root: Option<PathBuf>,
    stack: Vec<PathBuf>,
}

impl Resolver {
    fn new(project_root: Option<PathBuf>) -> Self {
        Self {
            project_root,
            stack: Vec::new(),
        }
    }

    fn theme_from_file(&mut self, path: &Path) -> Result<Theme, ThemeError> {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        };
        let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());

        if self.stack.iter().any(|entry| entry == &key) {
            return Err(ThemeError::new(format!(
                "meta.extends: circular reference at {}",
                path.display()
            )));
        }
        if self.stack.len() >= MAX_DEPTH {
            return Err(ThemeError::new(format!(
                "meta.extends: chain deeper than {MAX_DEPTH} levels at {}",
                path.display()
            )));
        }

        let format = Format::from_path(&path).ok_or_else(|| {
            ThemeError::new(format!(
                "{}: expected a .toml or .json theme file",
                path.display()
            ))
        })?;
        let text = fs::read_to_string(&path)
            .map_err(|error| ThemeError::new(format!("{}: {error}", path.display())))?;
        let file = parse(&text, format)
            .map_err(|error| ThemeError::new(format!("{}: {error}", path.display())))?;

        self.stack.push(key);
        let base = match file.meta.extends.as_deref() {
            Some(parent) => {
                let dir = path.parent().unwrap_or_else(|| Path::new("."));
                self.parent(parent, dir)
            }
            None => Ok(Theme::default()),
        }?;
        let resolved = resolve(file, base);
        self.stack.pop();
        resolved
    }

    fn parent(&mut self, parent: &str, dir: &Path) -> Result<Theme, ThemeError> {
        if let Some(builtin) = Theme::builtin(parent) {
            return Ok(builtin);
        }
        if let Some(path) = sibling_theme_file(dir, parent) {
            return self.theme_from_file(&path);
        }
        if let Some((path, _)) = self.lookup_name(parent) {
            return self.theme_from_file(&path);
        }
        Err(unresolved_parent(parent))
    }

    fn lookup_name(&self, name: &str) -> Option<(PathBuf, Source)> {
        let project = self
            .project_root
            .as_ref()
            .map(|root| (project_dir(root), Source::Project));
        let global = global_dir().map(|dir| (dir, Source::Global));
        for (dir, source) in project.into_iter().chain(global) {
            if let Some(path) = named_theme_file(&dir, name) {
                return Some((path, source));
            }
        }
        None
    }
}

/// Find a theme file in `dir` whose stem or declared name matches `name`.
fn named_theme_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for extension in ["toml", "json"] {
        let candidate = dir.join(format!("{name}.{extension}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if !path.is_file() || Format::from_path(&path).is_none() {
            continue;
        }
        let Some(file) = read_theme_file(&path) else {
            continue;
        };
        if let Some(declared) = file.meta.name.as_deref()
            && declared.eq_ignore_ascii_case(name)
        {
            return Some(path);
        }
    }
    None
}

/// Resolve `spec` as a sibling file, with or without its extension.
fn sibling_theme_file(dir: &Path, spec: &str) -> Option<PathBuf> {
    let direct = dir.join(spec);
    if direct.is_file() {
        return Some(direct);
    }
    if Path::new(spec).extension().is_none() {
        for extension in ["toml", "json"] {
            let candidate = dir.join(format!("{spec}.{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn read_theme_file(path: &Path) -> Option<ThemeFile> {
    let format = Format::from_path(path)?;
    let text = fs::read_to_string(path).ok()?;
    parse(&text, format).ok()
}

fn resolve(file: ThemeFile, base: Theme) -> Result<Theme, ThemeError> {
    match file.schema {
        Some(SCHEMA_VERSION) => {}
        Some(other) => {
            return Err(ThemeError::new(format!(
                "schema: unsupported version {other} (expected {SCHEMA_VERSION})"
            )));
        }
        None => {
            return Err(ThemeError::new(format!(
                "schema: missing (expected `schema = {SCHEMA_VERSION}`)"
            )));
        }
    }

    let name = file
        .meta
        .name
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| ThemeError::new("meta.name: missing or empty"))?;

    let mut theme = Theme {
        meta: Meta {
            name,
            author: file.meta.author,
            version: file.meta.version,
            extends: file.meta.extends,
        },
        ..base
    };

    apply_fonts(&mut theme.fonts, file.fonts);
    apply_metrics(&mut theme.metrics, file.metrics);
    apply_colors(&mut theme.colors, file.colors)?;

    validate(&theme)?;
    Ok(theme)
}

fn apply_fonts(target: &mut Fonts, file: FontsFile) {
    if let Some(family) = file.ui_family {
        target.ui_family = Some(family);
    }
    if let Some(family) = file.mono_family {
        target.mono_family = Some(family);
    }
    if let Some(size) = file.size {
        target.size = size;
    }
    if let Some(line_height) = file.line_height {
        target.line_height = line_height;
    }
}

fn apply_metrics(target: &mut Metrics, file: MetricsFile) {
    macro_rules! merge {
        ($($field:ident),* $(,)?) => {
            $(
                if let Some(value) = file.$field {
                    target.$field = value;
                }
            )*
        };
    }

    merge!(
        radius,
        card_radius,
        sidebar_width,
        content_padding_x,
        content_padding_top,
        content_padding_bottom,
        scrollbar_width,
        scrollbar_gutter,
        scrollbar_min_thumb,
    );
}

fn apply_colors(target: &mut Colors, file: ColorsFile) -> Result<(), ThemeError> {
    merge_shell(&mut target.shell, file.shell);
    merge_editor(&mut target.editor, file.editor);
    merge_sidebar(&mut target.regions.sidebar, file.sidebar);
    merge_toolbar(&mut target.regions.toolbar, file.toolbar);
    merge_status_bar(&mut target.regions.status_bar, file.status_bar);
    merge_tabs(&mut target.regions.tabs, file.tabs);
    merge_tree(&mut target.regions.tree, file.tree);
    merge_inputs(&mut target.regions.input, file.input);
    merge_buttons(&mut target.regions.button, file.button);

    let mut seen = [false; 6];
    for heading in file.heading {
        let level = usize::from(heading.level);
        if !(1..=6).contains(&level) {
            return Err(ThemeError::new(format!(
                "colors.heading: level {} is outside 1..=6",
                heading.level
            )));
        }
        if seen[level - 1] {
            return Err(ThemeError::new(format!(
                "colors.heading: duplicate level {}",
                heading.level
            )));
        }
        seen[level - 1] = true;
        target.heading[level - 1] = heading.color;
    }
    Ok(())
}

fn merge_shell(target: &mut Shell, file: ShellFile) {
    macro_rules! merge {
        ($($field:ident),* $(,)?) => {
            $(
                if let Some(value) = file.$field {
                    target.$field = value;
                }
            )*
        };
    }

    merge!(
        window_bg,
        sidebar_bg,
        toolbar_bg,
        border,
        text,
        muted,
        subtle,
        accent,
        accent_soft,
        hover,
        pressed,
        current,
        ink,
    );
}

fn merge_editor(target: &mut Editor, file: EditorFile) {
    macro_rules! merge {
        ($($field:ident),* $(,)?) => {
            $(
                if let Some(value) = file.$field {
                    target.$field = value;
                }
            )*
        };
    }

    merge!(
        background,
        text,
        bold,
        emphasis,
        caret,
        selection,
        syntax,
        code,
        code_bg,
        code_comment,
        code_keyword,
        code_string,
        code_number,
        link,
        card_bg,
        card_border,
        rule,
        image,
        bullet,
        quote_bar,
        quote_bg,
        table_header_bg,
        table_rule,
        strike,
        highlight,
        scroll_track,
        scroll_thumb,
        scroll_thumb_active,
    );
}

/// Merge an optional region file onto its optional target fields.
macro_rules! merge_region {
    ($target:expr, $file:expr, $($field:ident),* $(,)?) => {
        $(
            if let Some(value) = $file.$field {
                $target.$field = Some(value);
            }
        )*
    };
}

fn merge_sidebar(target: &mut Sidebar, file: SidebarFile) {
    merge_region!(
        target,
        file,
        background,
        text,
        muted,
        hover_bg,
        selected_bg,
        selected_text,
        border,
    );
}

fn merge_toolbar(target: &mut Toolbar, file: ToolbarFile) {
    merge_region!(target, file, background, text, muted, border);
}

fn merge_status_bar(target: &mut StatusBar, file: StatusBarFile) {
    merge_region!(target, file, background, text, muted, accent, border,);
}

fn merge_tabs(target: &mut Tabs, file: TabsFile) {
    merge_region!(
        target,
        file,
        background,
        text,
        active_text,
        active_bg,
        hover_bg,
        border,
    );
}

fn merge_tree(target: &mut Tree, file: TreeFile) {
    merge_region!(
        target,
        file,
        background,
        text,
        muted,
        selected_text,
        selected_bg,
        hover_bg,
    );
}

fn merge_inputs(target: &mut Inputs, file: InputsFile) {
    merge_region!(
        target,
        file,
        background,
        text,
        placeholder,
        border,
        focus_border,
        selection,
    );
}

fn merge_buttons(target: &mut Buttons, file: ButtonsFile) {
    merge_region!(
        target,
        file,
        background,
        text,
        border,
        hover_bg,
        pressed_bg,
        primary_bg,
        primary_text,
        primary_hover_bg,
        primary_pressed_bg,
    );
}

fn validate(theme: &Theme) -> Result<(), ThemeError> {
    in_range("fonts.size", theme.fonts.size, 8.0, 48.0)?;
    in_range("fonts.line_height", theme.fonts.line_height, 1.0, 3.0)?;
    in_range(
        "metrics.sidebar_width",
        theme.metrics.sidebar_width,
        160.0,
        480.0,
    )?;
    positive("metrics.scrollbar_width", theme.metrics.scrollbar_width)?;
    positive("metrics.scrollbar_gutter", theme.metrics.scrollbar_gutter)?;
    positive(
        "metrics.scrollbar_min_thumb",
        theme.metrics.scrollbar_min_thumb,
    )?;
    non_negative("metrics.radius", theme.metrics.radius)?;
    non_negative("metrics.card_radius", theme.metrics.card_radius)?;
    non_negative("metrics.content_padding_x", theme.metrics.content_padding_x)?;
    non_negative(
        "metrics.content_padding_top",
        theme.metrics.content_padding_top,
    )?;
    non_negative(
        "metrics.content_padding_bottom",
        theme.metrics.content_padding_bottom,
    )?;
    Ok(())
}

fn in_range(key: &str, value: f32, min: f32, max: f32) -> Result<(), ThemeError> {
    if !value.is_finite() || !(min..=max).contains(&value) {
        return Err(ThemeError::new(format!(
            "{key}: {value} is outside {min}..={max}"
        )));
    }
    Ok(())
}

fn positive(key: &str, value: f32) -> Result<(), ThemeError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(ThemeError::new(format!("{key}: {value} must be positive")));
    }
    Ok(())
}

fn non_negative(key: &str, value: f32) -> Result<(), ThemeError> {
    if !value.is_finite() || value < 0.0 {
        return Err(ThemeError::new(format!(
            "{key}: {value} must not be negative"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Raw file shape
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ThemeFile {
    schema: Option<u32>,
    meta: MetaFile,
    fonts: FontsFile,
    metrics: MetricsFile,
    colors: ColorsFile,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct MetaFile {
    name: Option<String>,
    author: Option<String>,
    version: Option<String>,
    extends: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FontsFile {
    ui_family: Option<String>,
    mono_family: Option<String>,
    size: Option<f32>,
    line_height: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct MetricsFile {
    radius: Option<f32>,
    card_radius: Option<f32>,
    sidebar_width: Option<f32>,
    content_padding_x: Option<f32>,
    content_padding_top: Option<f32>,
    content_padding_bottom: Option<f32>,
    scrollbar_width: Option<f32>,
    scrollbar_gutter: Option<f32>,
    scrollbar_min_thumb: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ColorsFile {
    shell: ShellFile,
    editor: EditorFile,
    sidebar: SidebarFile,
    toolbar: ToolbarFile,
    status_bar: StatusBarFile,
    tabs: TabsFile,
    tree: TreeFile,
    input: InputsFile,
    button: ButtonsFile,
    heading: Vec<HeadingFile>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ShellFile {
    window_bg: Option<Color>,
    sidebar_bg: Option<Color>,
    toolbar_bg: Option<Color>,
    border: Option<Color>,
    text: Option<Color>,
    muted: Option<Color>,
    subtle: Option<Color>,
    accent: Option<Color>,
    accent_soft: Option<Color>,
    hover: Option<Color>,
    pressed: Option<Color>,
    current: Option<Color>,
    ink: Option<Color>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct EditorFile {
    background: Option<Color>,
    text: Option<Color>,
    bold: Option<Color>,
    emphasis: Option<Color>,
    caret: Option<Color>,
    selection: Option<Color>,
    syntax: Option<Color>,
    code: Option<Color>,
    code_bg: Option<Color>,
    code_comment: Option<Color>,
    code_keyword: Option<Color>,
    code_string: Option<Color>,
    code_number: Option<Color>,
    link: Option<Color>,
    card_bg: Option<Color>,
    card_border: Option<Color>,
    rule: Option<Color>,
    image: Option<Color>,
    bullet: Option<Color>,
    quote_bar: Option<Color>,
    quote_bg: Option<Color>,
    table_header_bg: Option<Color>,
    table_rule: Option<Color>,
    strike: Option<Color>,
    highlight: Option<Color>,
    scroll_track: Option<Color>,
    scroll_thumb: Option<Color>,
    scroll_thumb_active: Option<Color>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SidebarFile {
    background: Option<Color>,
    text: Option<Color>,
    muted: Option<Color>,
    hover_bg: Option<Color>,
    selected_bg: Option<Color>,
    selected_text: Option<Color>,
    border: Option<Color>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ToolbarFile {
    background: Option<Color>,
    text: Option<Color>,
    muted: Option<Color>,
    border: Option<Color>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct StatusBarFile {
    background: Option<Color>,
    text: Option<Color>,
    muted: Option<Color>,
    accent: Option<Color>,
    border: Option<Color>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct TabsFile {
    background: Option<Color>,
    text: Option<Color>,
    active_text: Option<Color>,
    active_bg: Option<Color>,
    hover_bg: Option<Color>,
    border: Option<Color>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct TreeFile {
    background: Option<Color>,
    text: Option<Color>,
    muted: Option<Color>,
    selected_text: Option<Color>,
    selected_bg: Option<Color>,
    hover_bg: Option<Color>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct InputsFile {
    background: Option<Color>,
    text: Option<Color>,
    placeholder: Option<Color>,
    border: Option<Color>,
    focus_border: Option<Color>,
    selection: Option<Color>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ButtonsFile {
    background: Option<Color>,
    text: Option<Color>,
    border: Option<Color>,
    hover_bg: Option<Color>,
    pressed_bg: Option<Color>,
    primary_bg: Option<Color>,
    primary_text: Option<Color>,
    primary_hover_bg: Option<Color>,
    primary_pressed_bg: Option<Color>,
}

#[derive(Debug, Deserialize)]
struct HeadingFile {
    level: u8,
    color: Color,
}

/// The serialised shape of a complete theme file.
#[derive(Serialize)]
struct ThemeOut<'a> {
    schema: u32,
    meta: &'a Meta,
    fonts: &'a Fonts,
    metrics: &'a Metrics,
    colors: ColorsOut<'a>,
}

#[derive(Serialize)]
struct ColorsOut<'a> {
    shell: &'a Shell,
    editor: &'a Editor,
    #[serde(skip_serializing_if = "Sidebar::is_empty")]
    sidebar: &'a Sidebar,
    #[serde(skip_serializing_if = "Toolbar::is_empty")]
    toolbar: &'a Toolbar,
    #[serde(skip_serializing_if = "StatusBar::is_empty")]
    status_bar: &'a StatusBar,
    #[serde(skip_serializing_if = "Tabs::is_empty")]
    tabs: &'a Tabs,
    #[serde(skip_serializing_if = "Tree::is_empty")]
    tree: &'a Tree,
    #[serde(skip_serializing_if = "Inputs::is_empty")]
    input: &'a Inputs,
    #[serde(skip_serializing_if = "Buttons::is_empty")]
    button: &'a Buttons,
    heading: Vec<HeadingOut>,
}

#[derive(Serialize)]
struct HeadingOut {
    level: u8,
    color: Color,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const MINIMAL: &str = r#"
schema = 1

[meta]
name = "Test"
"#;

    fn err(text: &str) -> ThemeError {
        load_str(text).expect_err("expected a theme error")
    }

    /// A unique directory removed when the test ends.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock before epoch")
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("rusk-theme-{}-{label}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn file(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create theme dir");
            }
            std::fs::write(&path, text).expect("write theme");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn minimal_theme_inherits_every_default() {
        let theme = load_str(MINIMAL).expect("valid theme");
        let default = Theme::default();

        assert_eq!(theme.meta.name, "Test");
        assert_eq!(theme.fonts, default.fonts);
        assert_eq!(theme.metrics, default.metrics);
        assert_eq!(theme.colors, default.colors);
    }

    #[test]
    fn overrides_colours_fonts_and_metrics() {
        let theme = load_str(
            r##"
schema = 1

[meta]
name = "Ocean Night"
author = "you"
version = "0.1.0"
extends = "builtin:dark"

[fonts]
size = 18.0
line_height = 1.6
mono_family = "JetBrains Mono"

[metrics]
sidebar_width = 280.0
card_radius = 10.0

[colors.shell]
window_bg = "#000000"
accent = "#11223344"

[colors.editor]
text = "#fafafa"

[[colors.heading]]
level = 3
color = "#ff0000"
"##,
        )
        .expect("valid theme");

        assert_eq!(theme.meta.author.as_deref(), Some("you"));
        assert_eq!(theme.meta.version.as_deref(), Some("0.1.0"));
        assert_eq!(theme.meta.extends.as_deref(), Some("builtin:dark"));
        assert_eq!(theme.fonts.size, 18.0);
        assert_eq!(theme.fonts.line_height, 1.6);
        assert_eq!(theme.fonts.mono_family.as_deref(), Some("JetBrains Mono"));
        assert_eq!(theme.metrics.sidebar_width, 280.0);
        assert_eq!(theme.metrics.card_radius, 10.0);
        assert_eq!(theme.colors.shell.window_bg, Color::rgb(0.0, 0.0, 0.0));
        assert_eq!(
            theme.colors.shell.accent,
            Color::rgba(
                0x11 as f32 / 255.0,
                0x22 as f32 / 255.0,
                0x33 as f32 / 255.0,
                0x44 as f32 / 255.0
            )
        );
        assert_eq!(
            theme.colors.editor.text,
            Color::rgb(250.0 / 255.0, 250.0 / 255.0, 250.0 / 255.0)
        );

        // Untouched headings keep the built-in values.
        assert_eq!(theme.colors.heading[0], Theme::default().colors.heading[0]);
        assert_eq!(theme.colors.heading[2], Color::rgb(1.0, 0.0, 0.0));
        assert_eq!(theme.colors.heading[5], Theme::default().colors.heading[5]);
    }

    #[test]
    fn missing_schema_is_rejected() {
        let error = err(r#"
[meta]
name = "Test"
"#);
        assert!(error.message.contains("schema"), "{error}");
    }

    #[test]
    fn unsupported_schema_is_rejected() {
        let error = err(r#"
schema = 2

[meta]
name = "Test"
"#);
        assert!(error.message.contains("unsupported"), "{error}");
    }

    #[test]
    fn missing_name_is_rejected() {
        let error = err("schema = 1\n");
        assert!(error.message.contains("meta.name"), "{error}");
    }

    #[test]
    fn malformed_colour_is_rejected() {
        let error = err(r#"
schema = 1

[meta]
name = "Test"

[colors.shell]
window_bg = "not-a-colour"
"#);
        assert!(error.message.contains("invalid color"), "{error}");
    }

    #[test]
    fn duplicate_heading_level_is_rejected() {
        let error = err(r##"
schema = 1

[meta]
name = "Test"

[[colors.heading]]
level = 2
color = "#ffffff"

[[colors.heading]]
level = 2
color = "#000000"
"##);
        assert!(error.message.contains("duplicate level 2"), "{error}");
    }

    #[test]
    fn heading_level_out_of_range_is_rejected() {
        let error = err(r##"
schema = 1

[meta]
name = "Test"

[[colors.heading]]
level = 7
color = "#ffffff"
"##);
        assert!(error.message.contains("outside 1..=6"), "{error}");
    }

    #[test]
    fn out_of_range_font_size_is_rejected() {
        let error = err(r#"
schema = 1

[meta]
name = "Test"

[fonts]
size = 96.0
"#);
        assert!(error.message.contains("fonts.size"), "{error}");
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let theme = load_str(
            r##"
schema = 1
unknown_top_level = true

[meta]
name = "Test"
mystery = "ignored"

[colors.shell]
window_bg = "#000000"
"##,
        );
        assert!(theme.is_ok());
    }

    #[test]
    fn unknown_extends_parent_is_rejected() {
        let error = err(r#"
schema = 1

[meta]
name = "Test"
extends = "solarized"
"#);
        assert!(error.message.contains("cannot resolve"), "{error}");
    }

    #[test]
    fn builtin_dark_has_the_designed_palette() {
        let theme = Theme::builtin_dark();

        assert_eq!(
            theme.colors.shell.window_bg,
            Color::from_hex("#1a1a1a").expect("valid")
        );
        assert_eq!(
            theme.colors.shell.accent,
            Color::from_hex("#4766f0").expect("valid")
        );
        assert_eq!(
            theme.colors.editor.background,
            Color::from_hex("#1c1c1c").expect("valid")
        );
        assert_eq!(
            theme.colors.editor.selection,
            Color::from_hex("#4766f042").expect("valid")
        );
        assert_eq!(
            theme.colors.heading[0],
            Color::from_hex("#f5f5f5").expect("valid")
        );
        assert_eq!(theme.fonts.size, 15.0);
        assert_eq!(theme.metrics.content_padding_x, 48.0);
        assert_eq!(theme.metrics.sidebar_width, 248.0);
    }

    #[test]
    fn loads_toml_and_json_files() {
        let dir = TempDir::new("formats");
        let toml = dir.file("a.toml", MINIMAL);
        assert_eq!(load_file(&toml).expect("toml theme").meta.name, "Test");

        let json = dir.file(
            "b.json",
            r##"{
                "schema": 1,
                "meta": { "name": "Json" },
                "colors": { "shell": { "window_bg": "#000000" } }
            }"##,
        );
        let theme = load_file(&json).expect("json theme");
        assert_eq!(theme.meta.name, "Json");
        assert_eq!(theme.colors.shell.window_bg, Color::rgb(0.0, 0.0, 0.0));
    }

    #[test]
    fn extends_a_relative_file() {
        let dir = TempDir::new("extends-file");
        dir.file(
            "base.toml",
            r##"
schema = 1

[meta]
name = "Base"

[colors.shell]
accent = "#112233"
"##,
        );
        let child = dir.file(
            "child.toml",
            r##"
schema = 1

[meta]
name = "Child"
extends = "base.toml"

[colors.shell]
window_bg = "#000000"
"##,
        );

        let theme = load_file(&child).expect("child theme");
        assert_eq!(
            theme.colors.shell.accent,
            Color::rgb(
                0x11 as f32 / 255.0,
                0x22 as f32 / 255.0,
                0x33 as f32 / 255.0
            )
        );
        assert_eq!(theme.colors.shell.window_bg, Color::rgb(0.0, 0.0, 0.0));
        assert_eq!(
            theme.colors.editor.text,
            Theme::default().colors.editor.text
        );
    }

    #[test]
    fn extends_a_sibling_without_its_extension() {
        let dir = TempDir::new("extends-sibling");
        dir.file(
            "base.toml",
            r##"
schema = 1

[meta]
name = "Base"

[colors.editor]
text = "#ffffff"
"##,
        );
        let child = dir.file(
            "child.toml",
            r#"
schema = 1

[meta]
name = "Child"
extends = "base"
"#,
        );

        let theme = load_file(&child).expect("child theme");
        assert_eq!(theme.colors.editor.text, Color::rgb(1.0, 1.0, 1.0));
    }

    #[test]
    fn circular_extends_is_rejected() {
        let dir = TempDir::new("extends-cycle");
        dir.file(
            "a.toml",
            r#"
schema = 1

[meta]
name = "A"
extends = "b.toml"
"#,
        );
        let b = dir.file(
            "b.toml",
            r#"
schema = 1

[meta]
name = "B"
extends = "a.toml"
"#,
        );

        let error = load_file(&b).expect_err("cycle must fail");
        assert!(error.message.contains("circular"), "{error}");
    }

    #[test]
    fn load_by_name_prefers_the_project_and_toml() {
        let root = TempDir::new("lookup");
        std::fs::create_dir_all(root.0.join(".git")).expect("git marker");
        root.file(
            ".rusk/themes/ocean.toml",
            r##"
schema = 1

[meta]
name = "Toml Ocean"

[colors.shell]
window_bg = "#010101"
"##,
        );
        root.file(
            ".rusk/themes/ocean.json",
            r#"{"schema":1,"meta":{"name":"Json Ocean"}}"#,
        );

        let loaded = load(Some("ocean"), Some(&root.0)).expect("ocean theme");
        assert_eq!(loaded.source, Source::Project);
        assert_eq!(loaded.theme.meta.name, "Toml Ocean");
        assert_eq!(
            loaded.theme.colors.shell.window_bg,
            Color::rgb(1.0 / 255.0, 1.0 / 255.0, 1.0 / 255.0)
        );
    }

    #[test]
    fn load_by_declared_name() {
        let root = TempDir::new("declared-name");
        root.file(
            ".rusk/themes/night.toml",
            r#"
schema = 1

[meta]
name = "Ocean Night"
"#,
        );

        let loaded = load(Some("Ocean Night"), Some(&root.0)).expect("declared name");
        assert_eq!(loaded.theme.meta.name, "Ocean Night");
    }

    #[test]
    fn an_unknown_name_is_an_error() {
        let root = TempDir::new("unknown-name");
        std::fs::create_dir_all(root.0.join(".rusk/themes")).expect("theme dir");

        let error = load(Some("nope"), Some(&root.0)).expect_err("missing theme");
        assert!(error.message.contains("cannot find"), "{error}");
    }

    #[test]
    fn an_explicit_path_is_loaded_directly() {
        let dir = TempDir::new("request-path");
        let path = dir.file("custom.toml", MINIMAL);

        let loaded = load(Some(path.to_str().expect("utf-8 path")), None).expect("path theme");
        assert_eq!(loaded.source, Source::Path);
        assert_eq!(loaded.theme.meta.name, "Test");
    }

    #[test]
    fn no_request_selects_the_builtin_theme() {
        let loaded = load(None, None).expect("builtin");
        assert_eq!(loaded.source, Source::Builtin);
        assert!(loaded.path.is_none());
        assert_eq!(loaded.theme, Theme::builtin_dark());
    }

    #[test]
    fn list_reports_project_themes() {
        let root = TempDir::new("list");
        root.file(
            ".rusk/themes/ocean.toml",
            r#"
schema = 1

[meta]
name = "Ocean Night"
"#,
        );
        root.file(
            ".rusk/themes/plain.json",
            r#"{"schema":1,"meta":{"name":"Plain"}}"#,
        );

        let themes = list(Some(&root.0));
        let names: Vec<&str> = themes.iter().map(|theme| theme.name.as_str()).collect();
        assert!(names.contains(&"Ocean Night"), "{names:?}");
        assert!(names.contains(&"Plain"), "{names:?}");
        assert!(
            themes
                .iter()
                .filter(|theme| theme.name == "Ocean Night" || theme.name == "Plain")
                .all(|theme| theme.source == Source::Project)
        );
    }

    #[test]
    fn region_overrides_are_optional() {
        let theme = load_str(
            r##"
schema = 1

[meta]
name = "Regions"

[colors.sidebar]
background = "#010203"
text = "#ffffff"

[colors.button]
primary_bg = "#123456"
"##,
        )
        .expect("region theme");

        assert_eq!(
            theme.colors.regions.sidebar.background,
            Some(Color::from_hex("#010203").expect("hex"))
        );
        assert_eq!(
            theme.colors.regions.sidebar.text,
            Some(Color::rgb(1.0, 1.0, 1.0))
        );
        assert_eq!(
            theme.colors.regions.button.primary_bg,
            Some(Color::from_hex("#123456").expect("hex"))
        );
        assert!(theme.colors.regions.toolbar.is_empty());
        assert!(theme.colors.regions.tree.is_empty());
    }

    #[test]
    fn saved_themes_round_trip_through_toml_and_json() {
        let dir = TempDir::new("save");
        let mut theme = Theme::builtin_dark();
        theme.meta.extends = None;
        theme.colors.regions.sidebar.background = Some(Color::from_hex("#010203").expect("hex"));
        theme.colors.regions.button.primary_bg = Some(Color::from_hex("#123456").expect("hex"));

        for name in ["round-trip.toml", "round-trip.json"] {
            let path = dir.0.join(name);
            save_file(&path, &theme).expect("save theme");
            let loaded = load_file(&path).expect("load saved theme");

            // Colours are stored as hex, so compare the emitted representation
            // rather than the original f32 channels.
            assert_eq!(loaded.meta, theme.meta, "{name}");
            assert_eq!(loaded.fonts, theme.fonts, "{name}");
            assert_eq!(loaded.metrics, theme.metrics, "{name}");
            assert_eq!(loaded.colors.regions, theme.colors.regions, "{name}");
            assert_eq!(
                loaded.colors.shell.window_bg.to_hex(),
                theme.colors.shell.window_bg.to_hex(),
                "{name}"
            );
            assert_eq!(
                loaded.colors.editor.background.to_hex(),
                theme.colors.editor.background.to_hex(),
                "{name}"
            );
            assert_eq!(
                loaded.colors.heading[5].to_hex(),
                theme.colors.heading[5].to_hex(),
                "{name}"
            );
        }
    }

    #[test]
    fn slugifies_theme_names() {
        assert_eq!(slug("Ocean Night"), "ocean-night");
        assert_eq!(slug("A_B.C"), "a-b-c");
        assert_eq!(slug("!!!"), "theme");
    }

    #[test]
    fn extends_builtin_light() {
        let theme = load_str(
            r#"
schema = 1

[meta]
name = "Light Child"
extends = "builtin:light"
"#,
        )
        .expect("light child");
        assert_eq!(
            theme.colors.shell.window_bg,
            Theme::builtin_light().colors.shell.window_bg
        );
    }

    #[test]
    fn the_sample_theme_loads() {
        let text = include_str!("../../../samples/themes/ocean-night.toml");
        let theme = load_str(text).expect("sample theme");
        assert_eq!(theme.meta.name, "Ocean Night");
        assert_eq!(theme.meta.extends.as_deref(), Some("builtin:dark"));
    }

    #[test]
    fn the_shipped_schema_is_valid_json() {
        let value: serde_json::Value =
            serde_json::from_str(crate::JSON_SCHEMA).expect("schema is valid JSON");
        assert!(value.get("$defs").is_some());
    }

    #[test]
    fn project_root_walks_up_to_git_or_rusk() {
        let root = TempDir::new("project-root");
        std::fs::create_dir_all(root.0.join(".git")).expect("git marker");
        let nested = root.0.join("a").join("b");
        std::fs::create_dir_all(&nested).expect("nested dir");

        assert_eq!(project_root(&nested), Some(root.0.clone()));
    }
}
