//! The branch and base fields with their lists, the worktree preview, the
//! Advanced section's arguments and environment rows, and the footer.

use std::time::Instant;

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    SharedString, div, prelude::*, px, svg,
};
use protocol::SpawnPlacement;

use super::widgets::{
    checkbox, dialog_footer, field, input_box, measurer, muted, note, popup_panel, press_control,
    radio_row, reveal_when_focused, spawn_button,
};
use super::{
    ARGS_HELP, ARGS_LABEL, CHECK_RADIUS, CURRENT_TAG, EnvInputs, FETCH_FAILED, HIDE_SECRET,
    LIST_MAX_HEIGHT, Measured, NO_ENV, NOTICE_RADIUS, OUTLINED, PREVIEW_HEADERS, RANDOM_TIP,
    REMOVE_ENV_TIP, REPLACE_SECRET, SAVED_SECRET, SECRET_TOGGLE, SEGMENT_RADIUS, SEGMENT_TEXT_SIZE,
    SHOW_SECRET, SUGGESTING, SpawnDialog,
};
use crate::assets::{SIDEBAR_CHEVRON_DOWN_ICON, SIDEBAR_CHEVRON_RIGHT_ICON};
use crate::buttons::{ButtonKind, ButtonSize, Layer, field_frame, focus_ring};
use crate::combobox::{ComboRow, list_placement};
use crate::driver_id::DriverId as _;
use crate::spawn_form::{ArgsNote, Control, EnvRow, ListField, SpawnForm};
use crate::spawn_preview::{
    CollisionNotice, RECREATE_LABEL, REUSE_NOTE, ReuseChoice, Tone, collision_notice, member_row,
    staleness_notice,
};
use crate::ui_theme::{UiTheme, theme};
use crate::{RootView, agent_options_view, tooltip};

/// A text field with its branch list: a click opens the list, a press
/// outside the field and the list closes it, and while it shows the list
/// hangs under the field (over it when there is more room there), inside
/// the dialog.
fn list_input(
    dialog: &SpawnDialog,
    list: ListField,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> Div {
    let control = list.control();
    let input = dialog.input(&control).cloned();
    let boxed = match &input {
        Some(input) => input_box(&control, input, focus, cx),
        None => div(),
    };
    let shown = dialog.form.list_shown(list);
    boxed
        .relative()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, _, cx| this.open_spawn_list(list, cx)),
        )
        .on_mouse_down_out(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
            this.close_spawn_list(list, cx);
        }))
        .when(shown, |boxed| {
            boxed
                .child(measurer(Measured::ListAnchor, cx))
                .child(branch_list(dialog, list, cx))
        })
}

/// The open list of `list`'s field, drawn over the dialog.
fn branch_list(dialog: &SpawnDialog, list: ListField, cx: &mut Context<RootView>) -> AnyElement {
    let t = theme(cx);
    let form = &dialog.form;
    let rows = form.list_rows(list);
    let highlight = form.list_highlight(list);
    let current = form.current_branch();
    let prefix = list.control().selector();
    let wanted = px(LIST_MAX_HEIGHT);
    let placement = match (dialog.panel_bounds, dialog.list_anchor) {
        (Some(panel), Some(anchor)) => list_placement(
            panel.top()..panel.bottom(),
            anchor.top()..anchor.bottom(),
            wanted,
        ),
        _ => (false, wanted),
    };
    let items: Vec<AnyElement> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let is_current =
                matches!(row, ComboRow::Branch(name) if Some(name.as_str()) == current);
            list_row(
                list,
                &prefix,
                index,
                row,
                (index == highlight, is_current),
                cx,
            )
        })
        .collect();
    popup_panel(
        format!("{prefix}-list"),
        placement,
        Some(&dialog.list_scroll),
        items,
        &t,
    )
}

/// One row of a branch list; `(highlighted, current)` say how it looks.
fn list_row(
    list: ListField,
    prefix: &str,
    index: usize,
    row: &ComboRow,
    (highlighted, current): (bool, bool),
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let name = format!("{prefix}-option-{index}");
    let tag_name = format!("{name}-current");
    let tag = current.then(|| muted(CURRENT_TAG, &t).driver_id(move || tag_name));
    let detail_name = format!("{name}-scopes");
    let detail = row
        .detail()
        .map(|detail| muted(detail.to_owned(), &t).driver_id(move || detail_name));
    div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .driver_id(|| name)
        .flex()
        .justify_between()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(SEGMENT_RADIUS))
        .cursor_pointer()
        .when(highlighted, move |row| row.bg(gpui::rgb(t.popover_hover)))
        .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
            this.hover_spawn_list(list, index, cx);
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                this.pick_spawn_list(list, index, cx);
            }),
        )
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .child(row.label())
                .children(detail),
        )
        .children(tag)
        .into_any_element()
}

pub(super) fn branch_field(
    dialog: &SpawnDialog,
    focus: &Control,
    now: Instant,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let form = &dialog.form;
    let label = match (form.is_workspace(), form.use_worktree()) {
        (true, true) => "New worktree branch (same across all members)",
        (true, false) => "Branch (same across all members)",
        (false, true) => "New worktree branch",
        (false, false) => "Branch",
    };
    let input = if form.has_list(ListField::Branch) {
        list_input(dialog, ListField::Branch, focus, cx)
    } else {
        input_box(&Control::Branch, &dialog.branch_input, focus, cx)
    };
    let random = form.use_worktree().then(|| {
        spawn_button(&Control::Random, OUTLINED, "Random", true, focus, cx)
            .tooltip(tooltip(RANDOM_TIP))
    });
    let pending =
        (form.use_worktree() && form.suggestion_pending(now)).then(|| muted(SUGGESTING, &t));
    field(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        label,
        &t,
    )
    .child(div().flex().gap(px(8.0)).child(input).children(random))
    .children(pending)
    .into_any_element()
}

pub(super) fn base_field(
    dialog: &SpawnDialog,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let form = &dialog.form;
    let input = list_input(dialog, ListField::Base, focus, cx);
    let failed = (form.fetch_failed() && !form.is_workspace()).then(|| muted(FETCH_FAILED, &t));
    field(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        "Base branch (optional)",
        &t,
    )
    .child(input)
    .children(failed)
    .into_any_element()
}

/// What follows the base field: a repo's staleness warning, a workspace's
/// Preview button and table, and the collision notice with its choice.
pub(super) fn preview_rows(
    form: &SpawnForm,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> Vec<AnyElement> {
    let t = theme(cx);
    let mut rows = Vec::new();
    if form.is_workspace() {
        let enabled = form.preview_enabled();
        let button = spawn_button(&Control::Preview, OUTLINED, "Preview", enabled, focus, cx);
        rows.push(div().flex().child(button).into_any_element());
        if !form.preview_members().is_empty() {
            rows.push(preview_table(crate::fonts::ui_weight_shift(cx), form, &t));
        }
    } else if let Some(text) = form.preview_members().first().and_then(staleness_notice) {
        rows.push(
            warning_box(&t)
                .driver_id(|| "spawn-base-stale".to_owned())
                .child(text)
                .into_any_element(),
        );
    }
    if let Some(notice) = form.collision().and_then(collision_notice) {
        rows.push(collision_box(&notice, form.reuse_choice(), focus, cx));
    }
    rows
}

/// A box outlined in the warning colour.
fn warning_box(t: &UiTheme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .px(px(11.0))
        .py(px(9.0))
        .rounded(px(NOTICE_RADIUS))
        .border_1()
        .border_color(gpui::rgb(t.warning))
}

/// The collision notice: what is already there, and Reuse or Recreate.
fn collision_box(
    notice: &CollisionNotice,
    chosen: ReuseChoice,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let recreate_note = if notice.danger {
        div()
            .driver_id(|| "spawn-collision-danger".to_owned())
            .text_color(gpui::rgb(t.danger))
            .child(notice.recreate_note)
    } else {
        muted(notice.recreate_note, &t)
    };
    let choices = [
        (
            ReuseChoice::Reuse,
            notice.reuse_label,
            muted(REUSE_NOTE, &t),
        ),
        (ReuseChoice::Recreate, RECREATE_LABEL, recreate_note),
    ]
    .into_iter()
    .map(|(choice, label, note)| {
        let control = Control::Reuse(choice);
        let focused = *focus == control;
        let text = div()
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .child(label)
            .child(note);
        let row = radio_row(
            &control.selector(),
            choice == chosen,
            focused,
            text,
            &theme(cx),
        )
        .on_click(press_control(&control, cx));
        div()
            .flex()
            .child(reveal_when_focused(row, &control, focused, cx))
            .into_any_element()
    });
    warning_box(&t)
        .driver_id(|| "spawn-collision".to_owned())
        .child(notice.headline.clone())
        .children(choices)
        .into_any_element()
}

/// One cell of the workspace preview table: fixed so the columns line up, and each cell's text wraps inside its column.
fn table_cell(column: usize, t: &UiTheme) -> Div {
    let cell = div().min_w(px(0.0));
    match column {
        0 => cell.w(px(90.0)),
        1 => cell.w(px(110.0)),
        2 => cell.flex_1().flex().flex_wrap().gap(px(4.0)),
        _ => cell.w(px(130.0)).text_color(gpui::rgb(t.muted)),
    }
}

/// Each member's repo, branch, what the spawn does there and its path.
fn preview_table(shift: i8, form: &SpawnForm, t: &UiTheme) -> AnyElement {
    let header = div()
        .flex()
        .gap(px(6.0))
        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
        .children(
            PREVIEW_HEADERS
                .iter()
                .enumerate()
                .map(|(column, title)| table_cell(column, t).child(*title)),
        );
    let (branch, default_base) = (form.branch().trim(), form.default_base());
    let rows = form.preview_members().iter().map(|member| {
        let row = member_row(member, branch, &default_base);
        let selector = format!("spawn-preview-row-{}", member.repo_id);
        let badges = row.badges.into_iter().map(|(text, tone)| {
            let color = match tone {
                Tone::Ok => t.spawn_badge_ok,
                Tone::Warn => t.warning,
            };
            div()
                .px(px(4.0))
                .rounded(px(3.0))
                .border_1()
                .border_color(gpui::rgb(color))
                .text_color(gpui::rgb(color))
                .child(text)
        });
        div()
            .driver_id(move || selector)
            .flex()
            .gap(px(6.0))
            .child(table_cell(0, t).child(row.repo))
            .child(table_cell(1, t).child(row.branch))
            .child(table_cell(2, t).children(badges))
            .child(table_cell(3, t).child(row.path))
    });
    div()
        .driver_id(|| "spawn-preview-table".to_owned())
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(header)
        .children(rows)
        .into_any_element()
}

/// The Advanced toggle, and while open the agent's Advanced fields and the
/// env rows.
pub(super) fn advanced_section(
    dialog: &SpawnDialog,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> Div {
    let t = theme(cx);
    let form = &dialog.form;
    let open = form.advanced_open();
    let control = Control::AdvancedToggle;
    let focused = *focus == control;
    let chevron = if open {
        SIDEBAR_CHEVRON_DOWN_ICON
    } else {
        SIDEBAR_CHEVRON_RIGHT_ICON
    };
    let toggle = div()
        .id("spawn-advanced")
        .driver_id(|| "spawn-advanced".to_owned())
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(2.0))
        .rounded(px(CHECK_RADIUS))
        .border_1()
        .border_color(gpui::rgba(t.transparent))
        .text_size(crate::fonts::ui_px(cx, SEGMENT_TEXT_SIZE))
        .text_color(gpui::rgb(t.text_2))
        .cursor_pointer()
        .hover(move |style| style.text_color(gpui::rgb(t.text)))
        .on_click(press_control(&control, cx))
        .child(
            svg()
                .path(chevron)
                .flex_none()
                .size(px(12.0))
                .text_color(gpui::rgb(t.text_2)),
        )
        .child("Advanced")
        .when(focused, |toggle| {
            toggle.child(focus_ring(CHECK_RADIUS, &theme(cx)))
        });
    let section = div().flex().flex_col().gap(px(14.0)).child(
        div()
            .flex()
            .child(reveal_when_focused(toggle, &control, focused, cx)),
    );
    if !open {
        return section;
    }
    section
        .children(agent_options_view::rows(
            form,
            &dialog.option_inputs,
            SpawnPlacement::Advanced,
            focus,
            cx,
        ))
        .children(args_field(dialog, focus, cx))
        .child(env_field(dialog, focus, cx))
}

/// The Extra arguments field, its help and its note, for an agent; `None`
/// for a plain shell.
fn args_field(dialog: &SpawnDialog, focus: &Control, cx: &mut Context<RootView>) -> Option<Div> {
    let form = &dialog.form;
    if !form.args_shown() {
        return None;
    }
    let t = theme(cx);
    let note = form.args_note();
    let input = input_box(&Control::Args, &dialog.args_input, focus, cx)
        .when(note.is_some_and(ArgsNote::blocks_spawn), |input| {
            input.border_color(gpui::rgb(t.warning))
        })
        .when(!form.args_supported(), |input| input.opacity(0.5));
    let line = note.map(|note| {
        let color = if note.blocks_spawn() {
            t.warning
        } else {
            t.muted
        };
        div()
            .driver_id(|| "spawn-args-note".to_owned())
            .text_color(gpui::rgb(color))
            .child(note.text())
    });
    let offset = crate::fonts::ui_text_size(cx);
    let help = self::note(offset, ARGS_HELP, &t);
    Some(
        field(offset, crate::fonts::ui_weight_shift(cx), ARGS_LABEL, &t)
            .child(div().flex().child(input))
            .children(line)
            .child(help),
    )
}

/// The env rows, each with its problem, and `+ Add env var`.
fn env_field(dialog: &SpawnDialog, focus: &Control, cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    let rows: Vec<AnyElement> = dialog
        .env_inputs
        .iter()
        .enumerate()
        .map(|(index, inputs)| env_row(dialog, index, inputs, focus, cx))
        .collect();
    let empty = rows.is_empty().then(|| muted(NO_ENV, &t));
    let dropped = dialog
        .form
        .env_section_note()
        .map(|text| muted(text.to_owned(), &t));
    let add = spawn_button(&Control::EnvAdd, OUTLINED, "+ Add env var", true, focus, cx);
    field(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        "Extra environment variables",
        &t,
    )
    .children(dropped)
    .children(empty)
    .children(rows)
    .child(div().flex().child(add))
}

fn env_row(
    dialog: &SpawnDialog,
    index: usize,
    inputs: &EnvInputs,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let form = &dialog.form;
    let problem = form.env_problem(index);
    let key = input_box(&Control::EnvKey(index), &inputs.key, focus, cx)
        .when(problem.is_some(), |key| {
            key.border_color(gpui::rgb(t.warning))
        });
    let remove = spawn_button(&Control::EnvRemove(index), OUTLINED, "✕", true, focus, cx)
        .tooltip(tooltip(REMOVE_ENV_TIP));
    let message = problem.map(|problem| {
        div()
            .driver_id(move || format!("spawn-env-problem-{index}"))
            .text_color(gpui::rgb(t.warning))
            .child(problem.message())
    });
    let note = form.env_row_note(index).map(|note| {
        let color = if note.is_warning() {
            t.warning
        } else {
            t.muted
        };
        div()
            .driver_id(move || format!("spawn-env-note-{index}"))
            .text_color(gpui::rgb(color))
            .child(note.text())
    });
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .child(key)
                .children(env_value_cells(dialog, index, focus, cx))
                .child(remove),
        )
        .children(message)
        .children(note)
        .into_any_element()
}

/// Env row `index`'s value part: a saved secret's read-only text and its
/// Replace button; else the value field, then the Show / Hide button and
/// the Secret toggle where they show.
fn env_value_cells(
    dialog: &SpawnDialog,
    index: usize,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> Vec<AnyElement> {
    let t = theme(cx);
    let form = &dialog.form;
    let saved = form
        .env_rows()
        .get(index)
        .is_some_and(EnvRow::is_saved_secret);
    if saved {
        let text = field_frame(false, Layer::Floating, &theme(cx))
            .driver_id(move || format!("spawn-env-saved-{index}"))
            .flex_1()
            .min_w(px(0.0))
            .text_color(gpui::rgb(t.muted))
            .child(SAVED_SECRET);
        let replace = spawn_button(
            &Control::EnvReplace(index),
            OUTLINED,
            REPLACE_SECRET,
            true,
            focus,
            cx,
        );
        return vec![text.into_any_element(), replace.into_any_element()];
    }
    let mut cells =
        vec![list_input(dialog, ListField::EnvValue(index), focus, cx).into_any_element()];
    if form.env_reveal_shown(index) {
        let label = if form.env_revealed(index) {
            HIDE_SECRET
        } else {
            SHOW_SECRET
        };
        let reveal = spawn_button(&Control::EnvReveal(index), OUTLINED, label, true, focus, cx);
        cells.push(reveal.into_any_element());
    }
    if form.env_secret_shown(index) {
        let checked = form.env_rows().get(index).is_some_and(|row| row.secret);
        let label = div().child(SECRET_TOGGLE);
        let toggle = checkbox(&Control::EnvSecret(index), checked, focus, label, cx);
        cells.push(
            div()
                .flex()
                .flex_none()
                .items_center()
                .child(toggle)
                .into_any_element(),
        );
    }
    cells
}

/// Cancel and Spawn, the footer's large buttons.
pub(super) fn footer(form: &SpawnForm, focus: &Control, cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    let cancel = (ButtonKind::Outlined, ButtonSize::Large);
    let submit = (ButtonKind::Primary, ButtonSize::Large);
    dialog_footer(&t)
        .child(spawn_button(
            &Control::Cancel,
            cancel,
            "Cancel",
            true,
            focus,
            cx,
        ))
        .child(spawn_button(
            &Control::Submit,
            submit,
            "Spawn",
            form.can_submit(),
            focus,
            cx,
        ))
}
