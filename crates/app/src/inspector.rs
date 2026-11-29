//! Theme Inspector: the token browser shown by `--theme-dev`.
//!
//! It renders a live snapshot of the resolved theme next to the document. Every
//! row can be clicked to copy the token name, and the bottom lists contrast
//! warnings from the theme crate.

use iced::border::Radius;
use iced::widget::{button, column, container, row, scrollable, space, text};
use iced::{Alignment, Border, Element, Length, Padding};

use crate::app::Message;
use crate::theme_ui::{IntoIced, ui};

const HEADINGS: [&str; 6] = [
    "heading.1",
    "heading.2",
    "heading.3",
    "heading.4",
    "heading.5",
    "heading.6",
];

/// Build the inspector panel.
pub fn view(spec: &theme::Theme, status: Option<&str>) -> Element<'static, Message> {
    let ui = ui();
    let mut items: Vec<Element<'static, Message>> = vec![
        text("Theme Inspector")
            .size(11)
            .color(ui.shell.muted)
            .into(),
        text(spec.meta.name.clone())
            .size(15)
            .color(ui.shell.accent)
            .into(),
    ];
    if let Some(status) = status {
        items.push(
            text(status.to_owned())
                .size(10)
                .color(ui.shell.subtle)
                .into(),
        );
    }

    items.push(group("shell"));
    for (name, color) in shell_tokens(&spec.colors.shell) {
        items.push(token_row(name, color));
    }

    items.push(group("editor"));
    for (name, color) in editor_tokens(&spec.colors.editor) {
        items.push(token_row(name, color));
    }

    items.push(group("heading"));
    for (name, color) in HEADINGS.iter().zip(spec.colors.heading) {
        items.push(token_row(name, color));
    }

    items.push(group("fonts"));
    items.push(value_row(
        "fonts.ui_family",
        spec.fonts
            .ui_family
            .as_deref()
            .unwrap_or("(platform default)"),
    ));
    items.push(value_row(
        "fonts.mono_family",
        spec.fonts
            .mono_family
            .as_deref()
            .unwrap_or("(platform default)"),
    ));
    items.push(value_row("fonts.size", format!("{:.1}", spec.fonts.size)));
    items.push(value_row(
        "fonts.line_height",
        format!("{:.2}", spec.fonts.line_height),
    ));

    items.push(group("metrics"));
    let metrics = &spec.metrics;
    for (name, value) in [
        ("metrics.radius", metrics.radius),
        ("metrics.card_radius", metrics.card_radius),
        ("metrics.sidebar_width", metrics.sidebar_width),
        ("metrics.content_padding_x", metrics.content_padding_x),
        ("metrics.content_padding_top", metrics.content_padding_top),
        (
            "metrics.content_padding_bottom",
            metrics.content_padding_bottom,
        ),
        ("metrics.scrollbar_width", metrics.scrollbar_width),
        ("metrics.scrollbar_gutter", metrics.scrollbar_gutter),
        ("metrics.scrollbar_min_thumb", metrics.scrollbar_min_thumb),
    ] {
        items.push(value_row(name, format!("{value:.1}")));
    }

    items.push(group("diagnostics"));
    let warnings = theme::contrast_warnings(spec);
    if warnings.is_empty() {
        items.push(
            text("No contrast warnings")
                .size(10)
                .color(ui.shell.subtle)
                .into(),
        );
    } else {
        for warning in warnings {
            items.push(
                text(warning)
                    .size(9)
                    .color(spec.colors.editor.code.into_iced())
                    .into(),
            );
        }
    }

    let body = scrollable(column(items).spacing(1).padding(Padding {
        top: 10.0,
        right: 10.0,
        bottom: 10.0,
        left: 10.0,
    }))
    .height(Length::Fill);

    let panel_bg = ui.shell.toolbar_bg;
    let panel_border = ui.shell.border;
    container(body)
        .width(Length::Fixed(300.0))
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(panel_bg.into()),
            border: Border {
                color: panel_border,
                width: 1.0,
                radius: Radius::from(0.0),
            },
            ..Default::default()
        })
        .into()
}

fn group(label: &'static str) -> Element<'static, Message> {
    container(text(label).size(10).color(ui().shell.muted))
        .padding(Padding {
            top: 10.0,
            right: 4.0,
            bottom: 2.0,
            left: 4.0,
        })
        .into()
}

fn token_row(name: &'static str, color: theme::Color) -> Element<'static, Message> {
    let palette = ui();
    let swatch_border = palette.shell.border;
    let text_color = palette.shell.text;
    let subtle = palette.shell.subtle;

    let swatch = container(space())
        .width(Length::Fixed(22.0))
        .height(Length::Fixed(14.0))
        .style(move |_| container::Style {
            background: Some(color.into_iced().into()),
            border: Border {
                color: swatch_border,
                width: 1.0,
                radius: Radius::from(3.0),
            },
            ..Default::default()
        });

    button(
        row![
            swatch,
            text(name).size(10).color(text_color).width(Length::Fill),
            text(color.to_hex()).size(9).color(subtle),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .on_press(Message::CopyToken(name.to_owned()))
    .padding(Padding {
        top: 2.0,
        right: 4.0,
        bottom: 2.0,
        left: 4.0,
    })
    .width(Length::Fill)
    .style(move |_theme, _status| button::Style {
        background: None,
        text_color,
        border: Border::default(),
        ..Default::default()
    })
    .into()
}

fn value_row(name: &'static str, value: impl Into<String>) -> Element<'static, Message> {
    let palette = ui();
    let text_color = palette.shell.text;
    button(
        row![
            text(name).size(10).color(text_color).width(Length::Fill),
            text(value.into()).size(9).color(palette.shell.subtle),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .on_press(Message::CopyToken(name.to_owned()))
    .padding(Padding {
        top: 2.0,
        right: 4.0,
        bottom: 2.0,
        left: 4.0,
    })
    .width(Length::Fill)
    .style(move |_theme, _status| button::Style {
        background: None,
        text_color,
        border: Border::default(),
        ..Default::default()
    })
    .into()
}

fn shell_tokens(shell: &theme::Shell) -> Vec<(&'static str, theme::Color)> {
    vec![
        ("shell.window_bg", shell.window_bg),
        ("shell.sidebar_bg", shell.sidebar_bg),
        ("shell.toolbar_bg", shell.toolbar_bg),
        ("shell.border", shell.border),
        ("shell.text", shell.text),
        ("shell.muted", shell.muted),
        ("shell.subtle", shell.subtle),
        ("shell.accent", shell.accent),
        ("shell.accent_soft", shell.accent_soft),
        ("shell.hover", shell.hover),
        ("shell.pressed", shell.pressed),
        ("shell.current", shell.current),
        ("shell.ink", shell.ink),
    ]
}

fn editor_tokens(editor: &theme::Editor) -> Vec<(&'static str, theme::Color)> {
    vec![
        ("editor.background", editor.background),
        ("editor.text", editor.text),
        ("editor.bold", editor.bold),
        ("editor.emphasis", editor.emphasis),
        ("editor.caret", editor.caret),
        ("editor.selection", editor.selection),
        ("editor.syntax", editor.syntax),
        ("editor.code", editor.code),
        ("editor.code_bg", editor.code_bg),
        ("editor.code_comment", editor.code_comment),
        ("editor.code_keyword", editor.code_keyword),
        ("editor.code_string", editor.code_string),
        ("editor.code_number", editor.code_number),
        ("editor.link", editor.link),
        ("editor.card_bg", editor.card_bg),
        ("editor.card_border", editor.card_border),
        ("editor.rule", editor.rule),
        ("editor.image", editor.image),
        ("editor.bullet", editor.bullet),
        ("editor.quote_bar", editor.quote_bar),
        ("editor.quote_bg", editor.quote_bg),
        ("editor.table_header_bg", editor.table_header_bg),
        ("editor.table_rule", editor.table_rule),
        ("editor.strike", editor.strike),
        ("editor.scroll_track", editor.scroll_track),
        ("editor.scroll_thumb", editor.scroll_thumb),
        ("editor.scroll_thumb_active", editor.scroll_thumb_active),
    ]
}
