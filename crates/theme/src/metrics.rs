//! Colour-contrast diagnostics.
//!
//! These checks are advisory: a theme that fails them still loads. `rusk theme
//! check --contrast` and the Theme Inspector surface them.

use crate::{Color, Theme};

/// WCAG contrast ratio between two colours, from 1.0 to 21.0.
pub fn contrast(a: Color, b: Color) -> f32 {
    let (first, second) = (luminance(a), luminance(b));
    let (lighter, darker) = if first >= second {
        (first, second)
    } else {
        (second, first)
    };
    (lighter + 0.05) / (darker + 0.05)
}

/// Composite a translucent colour over an opaque one.
pub fn composite(foreground: Color, background: Color) -> Color {
    Color::rgb(
        foreground.r * foreground.a + background.r * (1.0 - foreground.a),
        foreground.g * foreground.a + background.g * (1.0 - foreground.a),
        foreground.b * foreground.a + background.b * (1.0 - foreground.a),
    )
}

/// Readability warnings for the most important text-on-surface pairs.
pub fn contrast_warnings(theme: &Theme) -> Vec<String> {
    let mut warnings = Vec::new();
    let editor = &theme.colors.editor;
    let shell = &theme.colors.shell;
    let regions = &theme.colors.regions;

    check(
        &mut warnings,
        "colors.editor.text on colors.editor.background",
        editor.text,
        editor.background,
        4.5,
    );
    check(
        &mut warnings,
        "colors.editor.link on colors.editor.background",
        editor.link,
        editor.background,
        3.0,
    );
    check(
        &mut warnings,
        "colors.editor.code on colors.editor.code_bg",
        editor.code,
        composite(editor.code_bg, editor.background),
        4.5,
    );
    check(
        &mut warnings,
        "colors.shell.text on colors.shell.window_bg",
        shell.text,
        shell.window_bg,
        4.5,
    );

    let sidebar_bg = regions.sidebar.background.unwrap_or(shell.sidebar_bg);
    let tree_bg = regions.tree.background.unwrap_or(sidebar_bg);
    check(
        &mut warnings,
        "colors.sidebar.text on colors.sidebar.background",
        regions.sidebar.text.unwrap_or(shell.text),
        sidebar_bg,
        4.5,
    );
    check(
        &mut warnings,
        "colors.toolbar.text on colors.toolbar.background",
        regions.toolbar.text.unwrap_or(shell.text),
        regions.toolbar.background.unwrap_or(shell.toolbar_bg),
        4.5,
    );
    let status_bg = regions.status_bar.background.unwrap_or(shell.toolbar_bg);
    check(
        &mut warnings,
        "colors.status_bar.text on colors.status_bar.background",
        regions.status_bar.text.unwrap_or(shell.text),
        status_bg,
        4.5,
    );
    check(
        &mut warnings,
        "colors.tree.text on colors.tree.background",
        regions.tree.text.unwrap_or(shell.muted),
        tree_bg,
        4.5,
    );
    let input_bg = regions.input.background.unwrap_or(editor.card_bg);
    check(
        &mut warnings,
        "colors.input.text on colors.input.background",
        regions.input.text.unwrap_or(shell.text),
        input_bg,
        4.5,
    );
    check(
        &mut warnings,
        "colors.button.text on colors.button.background",
        regions.button.text.unwrap_or(shell.text),
        regions.button.background.unwrap_or(shell.hover),
        4.5,
    );
    check(
        &mut warnings,
        "colors.button.primary_text on colors.button.primary_bg",
        regions.button.primary_text.unwrap_or(shell.ink),
        regions.button.primary_bg.unwrap_or(shell.accent),
        4.5,
    );

    warnings
}

fn check(out: &mut Vec<String>, label: &str, foreground: Color, background: Color, minimum: f32) {
    let ratio = contrast(foreground, background);
    if ratio < minimum {
        out.push(format!(
            "{label}: contrast {ratio:.2}:1 is below {minimum:.1}:1"
        ));
    }
}

fn luminance(color: Color) -> f32 {
    fn channel(value: f32) -> f32 {
        if value <= 0.039_28 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

#[cfg(test)]
mod tests {
    use super::{composite, contrast, contrast_warnings};
    use crate::{Color, Theme};

    #[test]
    fn black_on_white_is_maximum_contrast() {
        let ratio = contrast(Color::rgb(0.0, 0.0, 0.0), Color::rgb(1.0, 1.0, 1.0));
        assert!((ratio - 21.0).abs() < 0.01, "{ratio}");
    }

    #[test]
    fn identical_colours_have_no_contrast() {
        assert!(
            (contrast(Color::rgb(0.5, 0.5, 0.5), Color::rgb(0.5, 0.5, 0.5)) - 1.0).abs() < 0.001
        );
    }

    #[test]
    fn composite_mixes_alpha() {
        let blended = composite(Color::rgba(1.0, 1.0, 1.0, 0.5), Color::rgb(0.0, 0.0, 0.0));
        assert!((blended.r - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn the_builtin_themes_are_readable() {
        assert!(contrast_warnings(&Theme::builtin_dark()).is_empty());
        assert!(contrast_warnings(&Theme::builtin_light()).is_empty());
    }
}
