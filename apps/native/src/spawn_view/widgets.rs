//! The dialog's widgets: the card with its title bar and footer, labels, notes,
//! buttons, checkboxes and input boxes, some shared with other dialogs, and how
//! a focused control scrolls into view.

use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, Entity, FontWeight, Keystroke, Pixels,
    ScrollHandle, SharedString, Stateful, Window, canvas, deferred, div, prelude::*, px, relative,
};

use super::targets::{TargetItem, target_items};
use super::{
    CHECK_LABEL_SIZE, CHECK_RADIUS, CHECK_SIZE, CLOSE_RADIUS, CLOSE_SIZE, DIALOG_PAD_X,
    DISABLED_OPACITY, LABEL_SIZE, LIST_RADIUS, Look, Measured, NOTE_SIZE, RADIO_DOT,
    SEGMENT_HEIGHT, SEGMENT_RADIUS, SEGMENT_TEXT_SIZE, SEGMENTED_RADIUS, SpawnDialog,
    TARGET_QUERY_PLACEHOLDER, TITLE_SIZE,
};
use crate::RootView;
use crate::buttons::{ButtonKind, ButtonSize, Layer, button, button_look, field_frame, focus_ring};
use crate::driver_id::DriverId as _;
use crate::notice_view::{MODAL_RADIUS, modal_panel};
use crate::spawn_form::{Control, ListField};
use crate::text_input::TextInput;
use crate::ui_theme::{UiTheme, theme};

/// The input shows the form's text and placeholder; `set_text` sends no
/// change back.
pub(crate) fn sync_field(
    input: &Entity<TextInput>,
    text: &str,
    placeholder: String,
    cx: &mut Context<RootView>,
) {
    input.update(cx, |input, cx| {
        if input.text() != text {
            input.set_text(text.to_owned(), cx);
        }
        input.set_placeholder(placeholder, cx);
    });
}

/// The Target list's query field holds the form's query: emptied when the
/// list closes or Esc clears it.
pub(super) fn sync_target_query(dialog: &SpawnDialog, cx: &mut Context<RootView>) {
    sync_field(
        &dialog.target_query,
        dialog.form.target_query(),
        TARGET_QUERY_PLACEHOLDER.to_owned(),
        cx,
    );
}

/// The character a key press types, while no Ctrl, Alt, Cmd or Fn is held
/// (Ctrl and Alt together are `AltGr` on Windows, which types), and it is
/// neither a space nor a control character: what opens the closed Target
/// field's list as its query.
pub(super) fn typed_character(keystroke: &Keystroke) -> Option<&str> {
    let held = keystroke.modifiers;
    let altgr = held.control && held.alt;
    if ((held.control || held.alt) && !altgr) || held.platform || held.function {
        return None;
    }
    keystroke.key_char.as_deref().filter(|text| {
        !text.is_empty() && !text.chars().any(|c| c.is_control() || c.is_whitespace())
    })
}

/// Scrolls the open Target list so its highlighted row shows.
pub(super) fn reveal_target_highlight(dialog: &SpawnDialog) {
    let Some(highlight) = dialog.form.target_highlight() else {
        return;
    };
    let at = target_items(&dialog.form)
        .iter()
        .position(|item| matches!(item, TargetItem::Row(target) if *target == highlight));
    if let Some(at) = at {
        dialog.target_scroll.scroll_to_item(at);
    }
}

/// Scrolls `list`'s open list so its highlighted row shows.
pub(super) fn reveal_list_highlight(dialog: &SpawnDialog, list: ListField) {
    if dialog.form.list_shown(list) {
        dialog
            .list_scroll
            .scroll_to_item(dialog.form.list_highlight(list));
    }
}

/// Seconds since the Unix epoch, for anything that reads an age.
pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

/// A dialog's card, `width` wide and tagged `id`: the modal card, its
/// header, body and footer bands drawn edge to edge. Its width is a
/// window-like cap; the text wraps and the card's height follows.
pub(crate) fn dialog_card(offset: i8, id: &'static str, width: f32, t: &UiTheme) -> Stateful<Div> {
    modal_panel(offset, id, t)
        .driver_id(move || id.to_owned())
        .w(px(width))
        .p(px(0.0))
        .gap(px(0.0))
}

/// A dialog's header band: the bold title, then `close` at the right, over
/// a divider.
pub(crate) fn dialog_title_bar(
    offset: i8,
    shift: i8,
    title: impl Into<SharedString>,
    close: impl IntoElement,
    t: &UiTheme,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.0))
        .pl(px(DIALOG_PAD_X))
        .pr(px(12.0))
        .py(px(11.0))
        .border_b_1()
        .border_color(gpui::rgb(t.line))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_size(crate::fonts::ui_px_at(offset, TITLE_SIZE))
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::BOLD))
                .child(title.into()),
        )
        .child(close)
}

/// A dialog's footer band, on the raised ground under a divider; the caller
/// adds its buttons, which sit at the right.
pub(crate) fn dialog_footer(t: &UiTheme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_end()
        .gap(px(10.0))
        .px(px(DIALOG_PAD_X))
        .py(px(14.0))
        .border_t_1()
        .border_color(gpui::rgb(t.line))
        .bg(gpui::rgb(t.modal_inset))
        .rounded_b(px(MODAL_RADIUS - 1.0))
}

/// A dialog's close button, tagged `selector`: a borderless 28 px square
/// holding the ✕, ringed while `focused`; the caller adds the handler.
pub(crate) fn close_button(selector: &str, focused: bool, t: &UiTheme) -> Stateful<Div> {
    let name = selector.to_owned();
    div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .driver_id(|| name)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(CLOSE_SIZE))
        .rounded(px(CLOSE_RADIUS))
        .border_1()
        .border_color(gpui::rgba(t.transparent))
        .text_color(gpui::rgb(t.text_2))
        .cursor_pointer()
        .hover(|style| {
            style
                .bg(gpui::rgb(t.popover_hover))
                .text_color(gpui::rgb(t.text))
        })
        .child("✕")
        .when(focused, |close| close.child(focus_ring(CLOSE_RADIUS, t)))
}

/// The dialog's first rows, which stand under no divider.
pub(super) fn group() -> Div {
    div().flex().flex_col().gap(px(14.0))
}

/// A group of the dialog's rows under a divider.
pub(super) fn divided(t: &UiTheme) -> Div {
    group()
        .pt(px(14.0))
        .border_t_1()
        .border_color(gpui::rgb(t.line))
}

/// A field's label: small, semibold and secondary.
pub(crate) fn field_label(
    offset: i8,
    shift: i8,
    label: impl Into<SharedString>,
    t: &UiTheme,
) -> Div {
    div()
        .text_size(crate::fonts::ui_px_at(offset, LABEL_SIZE))
        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
        .text_color(gpui::rgb(t.text_2))
        .child(label.into())
}

/// A labelled field.
pub(crate) fn field(offset: i8, shift: i8, label: impl Into<SharedString>, t: &UiTheme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(field_label(offset, shift, label, t))
}

/// A segmented control: its segments in a well a step lighter than the
/// modal, inside a thin edge, wrapping onto more lines when they do not fit.
pub(crate) fn segmented(buttons: Vec<AnyElement>, t: &UiTheme) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded(px(SEGMENTED_RADIUS))
        .bg(gpui::rgb(t.modal_inset))
        .border_1()
        .border_color(gpui::rgb(t.line))
        .children(buttons)
}

pub(crate) fn muted(text: impl Into<SharedString>, t: &UiTheme) -> Div {
    div().text_color(gpui::rgb(t.muted)).child(text.into())
}

/// A note under a checkbox's or a radio's label.
pub(crate) fn note(offset: i8, text: impl Into<SharedString>, t: &UiTheme) -> Div {
    div()
        .text_size(crate::fonts::ui_px_at(offset, NOTE_SIZE))
        .text_color(gpui::rgb(t.subtle))
        .child(text.into())
}

/// A segment of a [`segmented`] control: filled and bold when chosen,
/// ringed when focused, dimmed and inert when disabled. The Settings
/// modal's choice rows are built from it too, so both places look the same.
pub(crate) fn choice_button(
    offset: i8,
    shift: i8,
    name: String,
    label: impl IntoElement,
    look: Look,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    t: &UiTheme,
) -> Stateful<Div> {
    let (text, weight) = if look.selected {
        (t.text, FontWeight::SEMIBOLD)
    } else {
        (t.text_2, FontWeight::MEDIUM)
    };
    div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .driver_id(move || name)
        .flex()
        .flex_grow(1.0)
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .min_h(crate::fonts::ui_px_at(offset, SEGMENT_HEIGHT))
        .px(px(12.0))
        .rounded(px(SEGMENT_RADIUS))
        .border_1()
        .border_color(gpui::rgba(t.transparent))
        .text_size(crate::fonts::ui_px_at(offset, SEGMENT_TEXT_SIZE))
        .font_weight(crate::fonts::ui_weight_at(shift, weight))
        .text_color(gpui::rgb(text))
        .when(look.selected, |segment| {
            segment.bg(gpui::rgb(t.popover_hover))
        })
        .when(look.enabled, |segment| {
            segment
                .cursor_pointer()
                .hover(move |style| style.text_color(gpui::rgb(t.text)))
                .on_click(on_click)
        })
        .when(!look.enabled, |segment| {
            segment.opacity(DISABLED_OPACITY).cursor_default()
        })
        .when(look.focused, |segment| {
            segment.child(focus_ring(SEGMENT_RADIUS, t))
        })
        .child(label)
}

/// A checkbox row tagged `selector`: its box, the accent with a tick when
/// `checked` and a strong outline when not, ringed while `focused`, then
/// `label`. The caller adds the handler.
pub(crate) fn checkbox_row(
    offset: i8,
    shift: i8,
    selector: &str,
    checked: bool,
    focused: bool,
    label: impl IntoElement,
    t: &UiTheme,
) -> Stateful<Div> {
    let name = selector.to_owned();
    // Each state tags the box itself, building its name only when a spec reads
    // it, so a release render allocates nothing for them.
    let mark = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .mt(px(1.0))
        .size(px(CHECK_SIZE))
        .rounded(px(CHECK_RADIUS))
        .border_1()
        .text_size(px(11.0))
        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::BOLD))
        .when(checked, |mark| {
            mark.driver_id(|| format!("{name}-tick"))
                .bg(gpui::rgb(t.accent))
                .border_color(gpui::rgb(t.accent))
                .text_color(gpui::rgb(t.on_accent))
                .child("✓")
        })
        .when(!checked, |mark| {
            mark.driver_id(|| format!("{name}-empty"))
                .border_color(gpui::rgb(t.line_strong))
        })
        .when(focused, |mark| mark.child(focus_ring(CHECK_RADIUS, t)));
    div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .driver_id(|| name)
        .flex()
        .items_start()
        .gap(px(10.0))
        .text_size(crate::fonts::ui_px_at(offset, CHECK_LABEL_SIZE))
        .cursor_pointer()
        .child(mark)
        .child(label)
}

/// A checkbox's or a radio's label: its text, and a note under it.
pub(crate) fn check_label(text: impl Into<SharedString>, under: Option<Div>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(div().child(text.into()))
        .children(under)
}

/// A radio row tagged `selector`: its ring, the accent with a dot when
/// `chosen`, ringed while `focused`, then `label`.
pub(crate) fn radio_row(
    selector: &str,
    chosen: bool,
    focused: bool,
    label: impl IntoElement,
    t: &UiTheme,
) -> Stateful<Div> {
    let name = selector.to_owned();
    let ring = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .mt(px(1.0))
        .size(px(CHECK_SIZE))
        .rounded_full()
        .border_1()
        .border_color(gpui::rgb(if chosen { t.accent } else { t.line_strong }))
        .when(chosen, |ring| {
            ring.child(
                div()
                    .size(px(RADIO_DOT))
                    .rounded_full()
                    .bg(gpui::rgb(t.accent)),
            )
        })
        .when(focused, |ring| ring.child(focus_ring(CHECK_SIZE / 2.0, t)));
    div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .driver_id(|| name)
        .flex()
        .items_start()
        .gap(px(10.0))
        .cursor_pointer()
        .child(ring)
        .child(label)
}

/// A dialog control of `kind` and `size` holding `label`: it presses its
/// control, wears the ring while focused and is revealed into view then.
pub(super) fn spawn_button(
    control: &Control,
    (kind, size): (ButtonKind, ButtonSize),
    label: impl IntoElement,
    enabled: bool,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let focused = focus == control;
    let base = button(
        &control.selector(),
        button_look(
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            kind,
            size,
            enabled,
            Layer::Floating,
            &theme(cx),
        ),
    )
    .flex_none()
    .child(label)
    .when(focused, |button| {
        button.child(focus_ring(size.radius(), &theme(cx)))
    });
    let base = if enabled {
        base.on_click(press_control(control, cx))
    } else {
        base
    };
    reveal_when_focused(base, control, focused, cx)
}

/// `element` with the reveal marker while it is the focused control of the
/// scrolling body.
pub(crate) fn reveal_when_focused(
    element: Stateful<Div>,
    control: &Control,
    focused: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    if focused && in_body(control) {
        element.child(reveal_marker(cx))
    } else {
        element
    }
}

/// The listener that presses `control`.
pub(crate) fn press_control(
    control: &Control,
    cx: &mut Context<RootView>,
) -> impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static {
    let pressed = control.clone();
    cx.listener(move |this, _: &ClickEvent, window, cx| {
        this.press_spawn_control(&pressed, window, cx);
    })
}

/// A dialog control's choice button, revealed into view when focused.
pub(crate) fn option_button(
    control: &Control,
    label: impl IntoElement,
    look: Look,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let button = choice_button(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        control.selector(),
        label,
        look,
        press_control(control, cx),
        &theme(cx),
    );
    reveal_when_focused(button, control, look.focused, cx)
}

/// Whether a control sits in the scrolling body, not the header or footer.
fn in_body(control: &Control) -> bool {
    !matches!(control, Control::Close | Control::Cancel | Control::Submit)
}

/// Laid over the focused control: where it lands tells the body how far to
/// scroll to show it. An absolute child sits inside its parent's border, so
/// the marker reaches out over the controls' 1px outline (`border_1`).
fn reveal_marker(cx: &mut Context<RootView>) -> impl IntoElement {
    let root = cx.weak_entity();
    canvas(
        move |bounds, window, cx| {
            // Fails only when the view is gone, and the dialog with it.
            root.update(cx, |this, cx| this.reveal_spawn_focus(bounds, window, cx))
                .ok();
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset(px(-1.0))
}

/// The body's new scroll offset (negative once scrolled down) that shows
/// `control` whole in `viewport` with the least movement, both ranges being
/// where they lie at `offset`. A control taller than the viewport shows its
/// top.
pub(super) fn reveal_offset(
    viewport: Range<Pixels>,
    control: Range<Pixels>,
    offset: Pixels,
) -> Pixels {
    let too_tall = control.end - control.start > viewport.end - viewport.start;
    if control.start < viewport.start || too_tall {
        offset + (viewport.start - control.start)
    } else if control.end > viewport.end {
        offset - (control.end - viewport.end)
    } else {
        offset
    }
}

pub(super) fn choice(
    control: &Control,
    label: impl IntoElement,
    selected: bool,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let look = Look {
        selected,
        focused: focus == control,
        enabled: true,
    };
    option_button(control, label, look, cx).into_any_element()
}

/// A dialog list's panel tagged `name`, drawn over the dialog above or
/// below its field (`above`) up to `max_height`, scrolling past it, by
/// `scroll` when the caller moves it.
pub(crate) fn popup_panel(
    name: String,
    (above, max_height): (bool, Pixels),
    scroll: Option<&ScrollHandle>,
    items: Vec<AnyElement>,
    t: &UiTheme,
) -> AnyElement {
    let panel = div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .debug_selector(|| name)
        .when_some(scroll, StatefulInteractiveElement::track_scroll)
        .absolute()
        .left(px(0.0))
        .w_full()
        .when(above, |list| list.bottom(relative(1.0)).mb(px(2.0)))
        .when(!above, |list| list.top(relative(1.0)).mt(px(2.0)))
        .max_h(max_height)
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .p(px(4.0))
        .bg(gpui::rgb(t.popover))
        .border_1()
        .border_color(gpui::rgb(t.popover_edge))
        .rounded(px(LIST_RADIUS))
        .occlude()
        .children(items);
    deferred(panel).with_priority(1).into_any_element()
}

/// `text` tagged `selector`, with its text tagged `<selector>=<text>`.
pub(crate) fn labelled_text(selector: String, text: String) -> Div {
    let tag = format!("{selector}={text}");
    div()
        .driver_id(move || selector)
        .child(div().driver_id(move || tag).child(text))
}

/// A checkbox of the dialog: its box and `label`, pressing its control.
pub(super) fn checkbox(
    control: &Control,
    checked: bool,
    focus: &Control,
    label: Div,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let focused = focus == control;
    let row = checkbox_row(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        &control.selector(),
        checked,
        focused,
        label,
        &theme(cx),
    )
    .on_click(press_control(control, cx));
    div()
        .flex()
        .child(reveal_when_focused(row, control, focused, cx))
        .into_any_element()
}

/// A text field in a box, tagged with its control's selector.
pub(crate) fn input_box(
    control: &Control,
    input: &Entity<TextInput>,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> Div {
    let selector = control.selector();
    let focused = focus == control;
    field_frame(focused, Layer::Floating, &theme(cx))
        .driver_id(move || selector)
        .flex_1()
        .min_w(px(0.0))
        .child(input.clone())
        .when(focused, |field| field.child(reveal_marker(cx)))
}

/// Measures where it is laid out, filling its parent, for `what`.
pub(super) fn measurer(what: Measured, cx: &mut Context<RootView>) -> impl IntoElement {
    let root = cx.weak_entity();
    canvas(
        move |bounds, window, cx| {
            // Fails only when the view is gone, and the dialog with it.
            root.update(cx, |this, cx| this.measure_spawn(what, bounds, window, cx))
                .ok();
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset(px(0.0))
}
