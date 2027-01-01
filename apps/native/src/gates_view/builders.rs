//! What a builder's block of the Gates panel draws beside its slots: the
//! reserved line, the runs held back from it and its own slots; and the line
//! that names the builders a queue row waits for.

use gpui::{AnyElement, Div, SharedString, StyledText, div, prelude::*, px};
use protocol::GateQueueTicket;

use super::{
    COLUMN_GAP, GLYPH, GLYPH_COLUMN, NAME_WIDTH, ROW_HEIGHT, SMALL_TEXT, Section, mono, note_line,
    tagged_box, timed,
};
use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::fonts::ui_px_at;
use crate::gates::builders::{HeldBackRow, hold_text, hold_tooltip, own_slots_text, waits_for};
pub(super) use crate::gates::builders::{
    Reserve, builder_title, over_limit, remote_title, routing_tooltip, run_tooltip, usual_seconds,
};
use crate::{needs_you, tagged_text, tooltip};

/// The gap between a queue row's columns, in px.
const QUEUE_GAP: f32 = 6.0;

/// One line of `text` that fills its flex row and ends in `…` when cut.
fn line(selector: &str, text: &str) -> Div {
    tagged_box(selector, text)
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(truncating(selector, StyledText::new(text.to_owned())))
}

/// The line of block `pool` that says a measuring run has reserved its
/// builder, the hold's age on the right; `None` while none has.
pub(super) fn hold_line(reserve: &Reserve<'_>, pool: &str, s: &Section<'_>) -> Option<AnyElement> {
    let hold = reserve.hold?;
    let id = format!("{pool}-hold");
    let age = hold
        .since
        .map(|since| needs_you::waited(s.now, since))
        .map(|age| {
            div()
                .flex_none()
                .whitespace_nowrap()
                .child(tagged_text(format!("{id}-time"), age))
        });
    let text = line(&id, &hold_text(hold));
    Some(
        note_line(s.offset, s.t.ochre)
            .id(SharedString::from(id.clone()))
            .driver_id(move || id)
            .flex()
            .items_center()
            .gap(px(COLUMN_GAP))
            .tooltip(tooltip(hold_tooltip(hold)))
            .child(text)
            .children(age)
            .into_any_element(),
    )
}

/// The runs held back from block `pool`'s builder under their caption;
/// nothing without one.
pub(super) fn held_back(reserve: &Reserve<'_>, pool: &str, s: &Section<'_>) -> Vec<AnyElement> {
    let id = format!("{pool}-held");
    let rows = reserve.held_back.iter().enumerate();
    let rows = rows.map(|(n, row)| held_back_row(format!("{id}-{n}"), row, s));
    let caption = (!reserve.held_back.is_empty()).then(|| {
        let id = id.clone();
        note_line(s.offset, s.t.subtle)
            .pt(px(4.0))
            .driver_id(move || id)
            .child("Held back")
            .into_any_element()
    });
    caption.into_iter().chain(rows).collect()
}

/// One held-back run: its command and how long it waits, then its folder and
/// what it waits behind.
fn held_back_row(selector: String, row: &HeldBackRow, s: &Section<'_>) -> AnyElement {
    let (t, offset) = (&s.t, s.offset);
    let waited = row
        .since
        .map_or_default(|since| needs_you::waited(s.now, since));
    let line_one = div()
        .flex()
        .items_center()
        .gap(px(COLUMN_GAP))
        .h(px(ROW_HEIGHT))
        .min_w(px(0.0))
        .child(
            div()
                .flex_none()
                .size(px(GLYPH))
                .mx(px((GLYPH_COLUMN - GLYPH) / 2.0))
                .rounded(px(2.0))
                .border_1()
                .border_color(gpui::rgb(t.ochre)),
        )
        .child(mono(
            line(&format!("{selector}-command"), &row.command),
            offset,
        ))
        .child(timed(&selector, waited, t.ochre, None, offset, t));
    let line_two = div()
        .flex()
        .min_w(px(0.0))
        .pl(px(GLYPH_COLUMN + COLUMN_GAP))
        .pb(px(4.0))
        .text_size(ui_px_at(offset, SMALL_TEXT))
        .text_color(gpui::rgb(t.subtle))
        .child(line(&format!("{selector}-detail"), &row.detail()));
    div()
        .id(SharedString::from(selector.clone()))
        .driver_id(move || selector)
        .flex()
        .flex_col()
        .w_full()
        .px(px(12.0))
        .when_some(row.tooltip.clone(), |row, tip| row.tooltip(tooltip(tip)))
        .child(line_one)
        .child(line_two)
        .into_any_element()
}

/// The line of block `pool` that says how many of its builder's own slots are
/// taken; `None` while the builder has not said.
pub(super) fn own_slots(reserve: &Reserve<'_>, pool: &str, s: &Section<'_>) -> Option<Div> {
    let text = own_slots_text(reserve.own_slots?, s.now);
    let id = format!("{pool}-own-slots");
    let text = line(&id, &text);
    Some(
        note_line(s.offset, s.t.subtle)
            .driver_id(move || id)
            .flex()
            .pt(px(2.0))
            .child(text),
    )
}

/// The second line of the queue row `selector`, which names the builders its
/// `ticket` waits for; `None` for a ticket that waits for none.
pub(super) fn waits_line(selector: &str, ticket: &GateQueueTicket, s: &Section<'_>) -> Option<Div> {
    let text = waits_for(ticket, s.gates.state.as_ref()?)?;
    let id = format!("{selector}-waits");
    let text = line(&id, &text);
    Some(
        note_line(s.offset, s.t.subtle)
            .driver_id(move || id)
            .flex()
            .pl(px(12.0 + NAME_WIDTH + QUEUE_GAP))
            .pb(px(4.0))
            .child(text),
    )
}
