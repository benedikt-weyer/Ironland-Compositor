//! Small layout helpers shared by every page, so rows line up the same way
//! everywhere: label column, control, and a reset button slot on the right.

use iced::{
    Element, Font, Length,
    widget::{Space, Text, button, column, container, row, text, toggler, tooltip},
};
use iconflow::{Pack, Size, Style, try_icon};

pub const LABEL_WIDTH: f32 = 220.0;
const RESET_WIDTH: f32 = 34.0;

/// A Lucide icon glyph (the fonts are loaded at startup).
pub fn icon<'a>(name: &str) -> Text<'a> {
    let glyph = try_icon(Pack::Lucide, name, Style::Regular, Size::Regular)
        .ok()
        .and_then(|icon| Some((char::from_u32(icon.codepoint)?, icon.family)));
    match glyph {
        Some((glyph, family)) => text(glyph.to_string())
            .size(16)
            .font(Font::with_name(family)),
        None => text(""),
    }
}

/// A small icon button with a tooltip; disabled when `on_press` is `None`.
pub fn icon_button<'a, M: Clone + 'a>(
    icon_name: &str,
    tip: &'a str,
    on_press: Option<M>,
) -> Element<'a, M> {
    tooltip(
        button(icon(icon_name))
            .on_press_maybe(on_press)
            .style(button::text),
        container(text(tip).size(13))
            .padding(6)
            .style(container::rounded_box),
        tooltip::Position::Bottom,
    )
    .into()
}

/// The reset slot of a row: a "reset to default" button while the value
/// differs from its default (`reset` is `Some`), else empty space of the
/// same width so the controls don't shift.
pub fn reset_slot<'a, M: Clone + 'a>(reset: Option<M>) -> Element<'a, M> {
    match reset {
        Some(message) => container(icon_button("rotate-ccw", "Reset to default", Some(message)))
            .width(RESET_WIDTH)
            .into(),
        None => Space::new().width(RESET_WIDTH).into(),
    }
}

/// `label | control | reset`.
pub fn setting_row<'a, M: Clone + 'a>(
    label: &'a str,
    control: impl Into<Element<'a, M>>,
    reset: Option<M>,
) -> Element<'a, M> {
    row![
        text(label).width(LABEL_WIDTH),
        container(control).width(Length::Fill),
        reset_slot(reset),
    ]
    .spacing(12)
    .align_y(iced::Center)
    .into()
}

/// An on/off row: the switch carries the label itself.
pub fn toggle_row<'a, M: Clone + 'a>(
    label: &'a str,
    value: bool,
    on_toggle: Option<impl Fn(bool) -> M + 'a>,
    reset: Option<M>,
) -> Element<'a, M> {
    row![
        toggler(value)
            .label(label)
            .on_toggle_maybe(on_toggle)
            .width(Length::Fill),
        reset_slot(reset),
    ]
    .spacing(12)
    .align_y(iced::Center)
    .into()
}

/// Muted explanatory text under a section.
pub fn hint<'a, M: 'a>(content: impl text::IntoFragment<'a>) -> Element<'a, M> {
    text(content).size(13).style(text::secondary).into()
}

/// Error text under an input whose content isn't valid.
pub fn error<'a, M: 'a>(content: impl text::IntoFragment<'a>) -> Element<'a, M> {
    text(content).size(13).style(text::danger).into()
}

/// A titled card holding `rows`, with `hint_text` below it (if any).
pub fn section<'a, M: Clone + 'a>(
    title: &'a str,
    rows: Vec<Element<'a, M>>,
    hint_text: &'a str,
) -> Element<'a, M> {
    let mut body = column(rows).spacing(10);
    if !hint_text.is_empty() {
        body = body.push(hint(hint_text));
    }
    column![
        text(title).size(17),
        container(body)
            .padding(16)
            .width(Length::Fill)
            .style(container::bordered_box),
    ]
    .spacing(8)
    .into()
}
