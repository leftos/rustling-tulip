//! The running-work strip as drawn: the parts of a [`Strip`] side by side,
//! each part a segment whose tooltip lists its items' tooltips, a lone
//! shell's command in the terminal font, and the words of what the agent is
//! doing on a line of their own over the others. Nothing on it takes a click.
//! It knows nothing of the pane that draws it.

use gpui::{
    AnyElement, Div, ElementId, IntoElement, SharedString, StyledText, div, prelude::*, px,
};

use crate::chat::{STRIP_SEPARATOR, Strip, StripItem, StripKind};
use crate::chat_view::{BODY_PAD_X, SMALL_TEXT_SIZE};
use crate::driver_id::DriverId as _;
use crate::ellipsis::ellipsized;
use crate::fonts::ui_px_at;
use crate::tooltip;
use crate::ui_theme::UiTheme;

/// The height of a strip of one line.
const STRIP_HEIGHT: f32 = 28.0;
/// The height of each line of a strip of two.
const LINE_HEIGHT: f32 = 20.0;
/// The space over and under the lines of a strip of two.
const LINES_PAD_Y: f32 = 4.0;

/// `strip` as a row at UI text size `offset`, with the shell command drawn
/// in `mono`. The words of what the agent is doing have the strip's width to
/// themselves: beside other parts they stand on a line over them.
pub fn strip_row(
    offset: i8,
    strip: &Strip,
    mono: &SharedString,
    t: &UiTheme,
) -> impl IntoElement + use<> {
    let parts: Vec<Part<'_>> = strip
        .parts
        .iter()
        .enumerate()
        .map(|(index, text)| Part {
            index,
            text,
            items: strip
                .items
                .iter()
                .filter(|item| item.part == index)
                .collect(),
        })
        .collect();
    let (words, counts): (Vec<_>, Vec<_>) = parts.into_iter().partition(Part::is_activity);
    let two_lines = !words.is_empty() && !counts.is_empty();
    let height = if two_lines { LINE_HEIGHT } else { STRIP_HEIGHT };
    div()
        .id("work-strip")
        .driver_id(|| "work-strip".to_owned())
        .flex_none()
        .flex()
        .flex_col()
        .overflow_hidden()
        .px(px(BODY_PAD_X))
        .when(two_lines, |strip| strip.py(px(LINES_PAD_Y)))
        .border_t_1()
        .border_color(gpui::rgb(t.line))
        .text_size(ui_px_at(offset, SMALL_TEXT_SIZE))
        .text_color(gpui::rgb(t.text_2))
        .children(
            [words, counts]
                .into_iter()
                .filter(|line| !line.is_empty())
                .map(|line| strip_line(&line, mono, t).h(ui_px_at(offset, height))),
        )
}

/// One part of a strip.
struct Part<'a> {
    /// Its place among the strip's parts.
    index: usize,
    text: &'a str,
    items: Vec<&'a StripItem>,
}

impl Part<'_> {
    /// Whether it is the words of what the agent is doing.
    fn is_activity(&self) -> bool {
        self.items
            .iter()
            .any(|item| item.kind == StripKind::Activity)
    }
}

/// `parts` side by side on one line.
fn strip_line(parts: &[Part<'_>], mono: &SharedString, t: &UiTheme) -> Div {
    let mut children: Vec<AnyElement> = Vec::with_capacity(parts.len() * 2);
    for part in parts {
        if !children.is_empty() {
            children.push(
                div()
                    .text_color(gpui::rgb(t.faint))
                    .child(STRIP_SEPARATOR)
                    .into_any_element(),
            );
        }
        children.push(segment(part, mono));
    }
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .whitespace_nowrap()
        .children(children)
}

/// `part` as drawn: its tooltip lists its items' tooltips, one per line, and
/// it has none when none of them has one. The words of what the agent is
/// doing end in `…` where they are wider than the strip.
fn segment(part: &Part<'_>, mono: &SharedString) -> AnyElement {
    let name = format!("work-item-{}", part.index);
    let tip = segment_tip(&part.items);
    let segment = div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .driver_id(|| name);
    let segment = if part.is_activity() {
        let words = SharedString::from(part.text.to_owned());
        let drawn = StyledText::new(words.clone());
        segment
            .relative()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .children(ellipsized("work-activity", words, drawn))
    } else {
        segment
            .flex()
            .flex_row()
            .children(segment_text(part.text, &part.items, mono))
    };
    match tip {
        Some(tip) => segment.tooltip(tooltip(tip)).into_any_element(),
        None => segment.into_any_element(),
    }
}

/// A segment's tooltip: its items' tooltips one per line, each said once,
/// in order; `None` when none has one.
fn segment_tip(items: &[&StripItem]) -> Option<String> {
    let mut tips: Vec<&str> = Vec::new();
    for tip in items.iter().filter_map(|item| item.tooltip.as_deref()) {
        if !tips.contains(&tip) {
            tips.push(tip);
        }
    }
    (!tips.is_empty()).then(|| tips.join("\n"))
}

/// A part's text as drawn: a lone shell's command (its item's label) in
/// `mono`, the rest as it is.
fn segment_text(text: &str, items: &[&StripItem], mono: &SharedString) -> Vec<AnyElement> {
    let plain = |text: &str| div().child(text.to_owned()).into_any_element();
    let [item] = items else {
        return vec![plain(text)];
    };
    let marker = format!("({}, ", item.label);
    if item.kind != StripKind::Shell {
        return vec![plain(text)];
    }
    let Some((before, after)) = text.split_once(&marker) else {
        return vec![plain(text)];
    };
    vec![
        plain(&format!("{before}(")),
        div()
            .font_family(mono.clone())
            .font_weight(crate::fonts::mono_weight())
            .child(item.label.clone())
            .into_any_element(),
        plain(&format!(", {after}")),
    ]
}

#[cfg(test)]
mod tests {
    use crate::chat::{SCREEN_READ_TIP, StripItem, StripKind};

    use super::segment_tip;

    fn shell_item(tooltip: Option<&str>) -> StripItem {
        StripItem {
            kind: StripKind::Shell,
            label: "background shell".to_owned(),
            tooltip: tooltip.map(str::to_owned),
            tappable: false,
            part: 0,
        }
    }

    #[test]
    fn two_screen_read_shells_say_their_tooltip_once() {
        let first = shell_item(Some(SCREEN_READ_TIP));
        let second = shell_item(Some(SCREEN_READ_TIP));
        assert_eq!(
            segment_tip(&[&first, &second]).as_deref(),
            Some(SCREEN_READ_TIP)
        );
    }

    #[test]
    fn distinct_tooltips_keep_their_order_one_per_line() {
        let items = [
            shell_item(Some("cargo test")),
            shell_item(None),
            shell_item(Some(SCREEN_READ_TIP)),
            shell_item(Some("cargo test")),
        ];
        let refs: Vec<&StripItem> = items.iter().collect();
        assert_eq!(
            segment_tip(&refs),
            Some(format!("cargo test\n{SCREEN_READ_TIP}"))
        );
        assert_eq!(segment_tip(&[&shell_item(None)]), None);
    }
}
