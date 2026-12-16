//! The Target field and its list, the runtime and Open in choices, and the
//! worktree checkbox, mode and existing pick.

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    SharedString, deferred, div, prelude::*, px, relative, svg,
};

use super::widgets::{
    check_label, checkbox, choice, field, labelled_text, measurer, muted, note, now_unix,
    option_button, press_control, reveal_when_focused, segmented,
};
use super::{
    CURRENT_TAB_DISABLED, DISABLED_OPACITY, LIST_MAX_HEIGHT, LIST_RADIUS, Look, Measured,
    NO_TARGET_MATCH, SEGMENT_RADIUS, SpawnDialog,
};
use crate::assets::SIDEBAR_CHEVRON_DOWN_ICON;
use crate::buttons::{Layer, field_frame};
use crate::combobox::list_placement;
use crate::driver_id::DriverId as _;
use crate::runtime_icon::runtime_icon_view;
use crate::spawn_form::{Control, OpenChoice, Runtime, SpawnForm, Target, WorktreeMode};
use crate::ui_theme::theme;
use crate::{RootView, tooltip};

/// The Target field: a dropdown showing the chosen repo or workspace, or a
/// locked target's chip alone.
pub(super) fn target_field(
    dialog: &SpawnDialog,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> Div {
    let form = &dialog.form;
    let t = theme(cx);
    let label = field(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        "Target",
        &t,
    );
    if form.target_locked() {
        let chip = target_buttons(form, form.shown_targets(), focus, cx);
        return label.child(segmented(chip, &t));
    }
    label.child(target_dropdown(dialog, focus, cx))
}

/// The closed Target field, with its list while open: under the field (over
/// it when there is more room there), inside the dialog. A click on the
/// field opens or closes the list, and a press outside both closes it.
fn target_dropdown(dialog: &SpawnDialog, focus: &Control, cx: &mut Context<RootView>) -> Div {
    let form = &dialog.form;
    let t = theme(cx);
    let control = Control::TargetField;
    let focused = *focus == control;
    let selector = control.selector();
    let chosen = labelled_text("spawn-target-chosen".to_owned(), form.chosen_target_label())
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden();
    let chevron = svg()
        .path(SIDEBAR_CHEVRON_DOWN_ICON)
        .flex_none()
        .size(px(12.0))
        .text_color(gpui::rgb(t.text_2));
    let trigger = field_frame(focused, Layer::Floating, &t)
        .id(ElementId::Name(SharedString::from(selector.clone())))
        .driver_id(move || selector)
        .w_full()
        .justify_between()
        .gap(px(8.0))
        .cursor_pointer()
        .child(chosen)
        .child(chevron)
        .on_click(press_control(&control, cx));
    let trigger = reveal_when_focused(trigger, &control, focused, cx);
    div()
        .relative()
        .w_full()
        .child(trigger)
        .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
            this.close_spawn_target_list(event.position, window, cx);
        }))
        .when(form.target_list_open(), |field| {
            field
                .child(measurer(Measured::TargetAnchor, cx))
                .child(target_list(dialog, cx))
        })
}

/// One row of the open Target list, under its query field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TargetItem {
    /// A host's header, while the list is grouped: its wire key, its name,
    /// and whether it is offline.
    Header(String, String, bool),
    /// The muted line of a host with no target to list: its wire key, the
    /// note, and whether it is offline.
    Note(String, String, bool),
    /// A target, pickable or an offline host's.
    Row(Target),
    /// The one dimmed row while the query matches no target.
    NoMatch,
}

/// The open Target list's rows, top to bottom: every target the query
/// matches, repos then workspaces with an empty query and best first with
/// one; with two or more hosts listed, a header row per host over its own
/// targets (an offline host's dimmed and disabled, an empty host's
/// no-repos line); with a query matching nothing, the no-match row.
pub(super) fn target_items(form: &SpawnForm) -> Vec<TargetItem> {
    let mut items = Vec::new();
    if form.grouped() {
        for group in form.filtered_target_groups() {
            let key = group.host.wire().unwrap_or("local").to_owned();
            items.push(TargetItem::Header(
                key.clone(),
                group.label.clone(),
                group.offline,
            ));
            if group.targets.is_empty() {
                items.push(TargetItem::Note(key, group.no_repos_note(), group.offline));
            }
            items.extend(group.targets.into_iter().map(TargetItem::Row));
        }
    } else {
        items.extend(form.filtered_targets().into_iter().map(TargetItem::Row));
    }
    if items.is_empty() && !form.target_query().trim().is_empty() {
        items.push(TargetItem::NoMatch);
    }
    items
}

/// The open Target list: its query field, then its rows (see
/// [`target_items`]), which scroll under the field.
fn target_list(dialog: &SpawnDialog, cx: &mut Context<RootView>) -> AnyElement {
    let t = theme(cx);
    let form = &dialog.form;
    let pickable = form.filtered_targets();
    let highlight = form.target_highlight();
    let items: Vec<AnyElement> = target_items(form)
        .into_iter()
        .map(|item| match item {
            TargetItem::Header(key, label, offline) => {
                labelled_text(format!("spawn-target-host-{key}"), label)
                    .px(px(8.0))
                    .py(px(4.0))
                    .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                    .text_color(gpui::rgb(t.text_2))
                    .when(offline, |header| header.opacity(DISABLED_OPACITY))
                    .into_any_element()
            }
            TargetItem::Note(key, note, offline) => {
                labelled_text(format!("spawn-target-no-repos-{key}"), note)
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_color(gpui::rgb(t.muted))
                    .when(offline, |note| note.opacity(DISABLED_OPACITY))
                    .into_any_element()
            }
            TargetItem::Row(target) => target_row(form, &pickable, highlight.as_ref(), target, cx),
            TargetItem::NoMatch => labelled_text(
                "spawn-target-no-match".to_owned(),
                NO_TARGET_MATCH.to_owned(),
            )
            .px(px(8.0))
            .py(px(4.0))
            .text_color(gpui::rgb(t.muted))
            .opacity(DISABLED_OPACITY)
            .into_any_element(),
        })
        .collect();
    let (above, max_height) = match (dialog.panel_bounds, dialog.target_anchor) {
        (Some(panel), Some(anchor)) => list_placement(
            panel.top()..panel.bottom(),
            anchor.top()..anchor.bottom(),
            px(LIST_MAX_HEIGHT),
        ),
        _ => (false, px(LIST_MAX_HEIGHT)),
    };
    let query = field_frame(true, Layer::Floating, &t)
        .driver_id(|| "spawn-target-query".to_owned())
        .flex_none()
        .w_full()
        .child(dialog.target_query.clone());
    let rows = div()
        .id("spawn-target-rows")
        .debug_selector(|| "spawn-target-rows".to_owned())
        .track_scroll(&dialog.target_scroll)
        .flex()
        .flex_col()
        .flex_shrink(1.0)
        .min_h(px(0.0))
        .overflow_y_scroll()
        .children(items);
    let panel = div()
        .id("spawn-target-list")
        .debug_selector(|| "spawn-target-list".to_owned())
        .absolute()
        .left(px(0.0))
        .w_full()
        .when(above, |list| list.bottom(relative(1.0)).mb(px(2.0)))
        .when(!above, |list| list.top(relative(1.0)).mt(px(2.0)))
        .max_h(max_height)
        .flex()
        .flex_col()
        .gap(px(4.0))
        .p(px(4.0))
        .bg(gpui::rgb(t.popover))
        .border_1()
        .border_color(gpui::rgb(t.popover_edge))
        .rounded(px(LIST_RADIUS))
        .occlude()
        // A press on a header, a note or the padding keeps the keyboard in
        // the query field.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .child(measurer(Measured::TargetList, cx))
        .child(query)
        .child(rows);
    deferred(panel).with_priority(1).into_any_element()
}

/// One row of the Target list: a target that can be picked follows the
/// pointer and is picked by a press; an offline host's is dimmed and
/// inert. The chosen target carries a check.
fn target_row(
    form: &SpawnForm,
    pickable: &[Target],
    highlight: Option<&Target>,
    target: Target,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let pickable = pickable.contains(&target);
    let chosen = target == *form.target();
    let highlighted = highlight == Some(&target);
    let label = form.target_label(&target);
    let hovered = target.clone();
    let control = Control::Target(target);
    let name = control.selector();
    let row = div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .driver_id(|| name)
        .flex()
        .justify_between()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(SEGMENT_RADIUS))
        .when(highlighted, move |row| row.bg(gpui::rgb(t.popover_hover)))
        .child(label)
        .when(chosen, |row| row.child("✓"));
    if !pickable {
        return row.opacity(DISABLED_OPACITY).into_any_element();
    }
    row.cursor_pointer()
        .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
            this.hover_spawn_target(&hovered, cx);
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                this.press_spawn_control(&control, window, cx);
            }),
        )
        .into_any_element()
}

/// One picker button per target in `targets`, each enabled only where the
/// form lets it be picked.
fn target_buttons(
    form: &SpawnForm,
    targets: Vec<Target>,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> Vec<AnyElement> {
    targets
        .into_iter()
        .map(|target| {
            let label = form.target_label(&target);
            let selected = &target == form.target();
            let enabled = form.target_enabled(&target);
            let control = Control::Target(target);
            let look = Look {
                selected,
                focused: focus == &control,
                enabled,
            };
            option_button(&control, label, look, cx).into_any_element()
        })
        .collect()
}

pub(super) fn runtime_field(form: &SpawnForm, focus: &Control, cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    let buttons = form
        .runtimes()
        .into_iter()
        .map(|runtime| {
            let selected = runtime == form.runtime();
            let key = match &runtime {
                Runtime::Agent(agent) => agent.0.clone(),
                Runtime::PlainShell => "shell".to_owned(),
            };
            let label = div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(runtime_icon_view(
                    &form.runtime_icon(&runtime),
                    crate::fonts::ui_px(cx, 12.0),
                    &format!("spawn-runtime-{key}"),
                    &t,
                ))
                .child(form.runtime_label(&runtime));
            choice(&Control::Runtime(runtime), label, selected, focus, cx)
        })
        .collect();
    field(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        "Runtime",
        &t,
    )
    .child(segmented(buttons, &t))
}

pub(super) fn open_in_field(form: &SpawnForm, focus: &Control, cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    if let Some(id) = form.open_in_locked() {
        let control = Control::OpenIn(OpenChoice::Tab(id.to_owned()));
        let name = form
            .tab_name(id)
            .map_or_else(|| id.to_owned(), str::to_owned);
        let look = Look {
            selected: true,
            focused: *focus == control,
            enabled: false,
        };
        let chip = option_button(&control, name, look, cx);
        return field(
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            "Open in",
            &t,
        )
        .child(segmented(vec![chip.into_any_element()], &t));
    }
    let chosen = form.open_in();
    let tabs = form.tabs();
    let current = Control::OpenIn(OpenChoice::CurrentTab);
    let current_label = div()
        .flex()
        .gap(px(6.0))
        .child("Current tab")
        .children(tabs.current.as_ref().map(|tab| muted(tab.name.clone(), &t)));
    let look = Look {
        selected: *chosen == OpenChoice::CurrentTab,
        focused: *focus == current,
        enabled: tabs.current.is_some(),
    };
    let current_button = option_button(&current, current_label, look, cx)
        .when(tabs.current.is_none(), |button| {
            button.tooltip(tooltip(CURRENT_TAB_DISABLED))
        })
        .into_any_element();
    let mut buttons = vec![current_button];
    let new_tab = OpenChoice::NewTab;
    let selected = *chosen == new_tab;
    buttons.push(choice(
        &Control::OpenIn(new_tab),
        "New tab",
        selected,
        focus,
        cx,
    ));
    for tab in &tabs.others {
        let option = OpenChoice::Tab(tab.id.clone());
        let selected = *chosen == option;
        buttons.push(choice(
            &Control::OpenIn(option),
            tab.name.clone(),
            selected,
            focus,
            cx,
        ));
    }
    field(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        "Open in",
        &t,
    )
    .child(segmented(buttons, &t))
}

pub(super) fn worktree_checkbox(
    form: &SpawnForm,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let (text, unchecked) = if form.is_workspace() {
        (
            "Create worktrees",
            "Unchecked: check out the branch in each member's main directory",
        )
    } else {
        (
            "Create a worktree",
            "Unchecked: run the agent in the repo's main directory",
        )
    };
    let label = check_label(
        text,
        Some(note(crate::fonts::ui_text_size(cx), unchecked, &t)),
    );
    checkbox(&Control::UseWorktree, form.use_worktree(), focus, label, cx)
}

pub(super) fn mode_field(
    form: &SpawnForm,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let (label, new) = if form.is_workspace() {
        ("Worktrees", "New worktrees")
    } else {
        ("Worktree", "New worktree")
    };
    let buttons = [
        (WorktreeMode::New, new),
        (WorktreeMode::Existing, "Use existing"),
    ]
    .into_iter()
    .map(|(mode, text)| choice(&Control::Mode(mode), text, form.mode() == mode, focus, cx))
    .collect();
    field(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        label,
        &t,
    )
    .child(segmented(buttons, &t))
    .into_any_element()
}

pub(super) fn existing_field(
    form: &SpawnForm,
    focus: &Control,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let label = if form.is_workspace() {
        "Existing worktree group"
    } else {
        "Existing worktree"
    };
    let now = now_unix();
    let options: Vec<AnyElement> = form
        .existing_options()
        .iter()
        .map(|option| {
            let selected = form.existing_selected() == Some(option.key.as_str());
            let control = Control::Existing(option.key.clone());
            choice(&control, option.label(now), selected, focus, cx)
        })
        .collect();
    let placeholder = form
        .existing_selected()
        .is_none()
        .then(|| muted(form.existing_placeholder(), &t));
    let note = form.existing_note().map(|text| muted(text, &t));
    let warning = form
        .existing_warning()
        .map(|text| div().text_color(gpui::rgb(t.warning)).child(text));
    field(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        label,
        &t,
    )
    .children(placeholder)
    .when(!options.is_empty(), |field| {
        field.child(segmented(options, &t).flex_col())
    })
    .children(note)
    .children(warning)
    .into_any_element()
}
