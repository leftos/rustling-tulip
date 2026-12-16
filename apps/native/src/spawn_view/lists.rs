//! The dialog's open lists, the Target list and those under the branch, base and
//! env name fields: opening, closing, hovering, picking and measuring them.

use gpui::{Bounds, Context, Entity, Focusable as _, Pixels, Point, Subscription, Window};

use super::widgets::{reveal_list_highlight, reveal_target_highlight, sync_target_query};
use super::{Measured, SpawnModal};
use crate::RootView;
use crate::spawn_form::{Control, ListField, Outcome, Target};
use crate::text_input::{TextChanged, TextInput, TextInputEvent};

impl RootView {
    /// Enter in `list`'s field: commits the highlighted row while the list
    /// shows; returns whether it did.
    pub(super) fn enter_spawn_list(&mut self, list: ListField, cx: &mut Context<Self>) -> bool {
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return false;
        };
        let committed = dialog.form.enter_list(list, &mut self.branch_cache);
        if committed {
            self.after_spawn_change(cx);
        }
        committed
    }

    /// Esc in `list`'s field: closes the list while it shows; returns
    /// whether it did.
    pub(super) fn escape_spawn_list(&mut self, list: ListField, cx: &mut Context<Self>) -> bool {
        let closed = match &mut self.spawn_dialog {
            Some(SpawnModal::Form(dialog)) => dialog.form.escape_list(list),
            _ => false,
        };
        if closed {
            cx.notify();
        }
        closed
    }

    pub(super) fn open_spawn_list(&mut self, list: ListField, cx: &mut Context<Self>) {
        if let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog {
            dialog.form.open_list(list);
            reveal_list_highlight(dialog, list);
            cx.notify();
        }
    }

    /// Typing in the Target list's query field narrows the list, Enter
    /// picks its highlight, Esc clears the query and then closes the list,
    /// and the field taking the keyboard puts the dialog's focus on the
    /// Target field. Up and Down reach the dialog's own key handling.
    pub(super) fn watch_target_query(
        input: &Entity<TextInput>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        let keys = Self::subscribe_in_window(
            window,
            cx,
            input,
            |this, _, event: &TextInputEvent, window, cx| {
                let key = match event {
                    TextInputEvent::Submit => "enter",
                    TextInputEvent::Cancel => "escape",
                };
                this.on_target_list_key(key, None, window, cx);
            },
        );
        let edits = cx.subscribe(input, |this, input, _: &TextChanged, cx| {
            let text = input.read(cx).text().to_owned();
            if let Some(SpawnModal::Form(dialog)) = &mut this.spawn_dialog {
                dialog.form.edit_target_query(&text);
                reveal_target_highlight(dialog);
            }
            cx.notify();
        });
        let handle = input.read(cx).focus_handle(cx);
        let focus = cx.on_focus(&handle, window, |this, _, cx| {
            if let Some(SpawnModal::Form(dialog)) = &mut this.spawn_dialog
                && dialog.form.target_list_open()
            {
                dialog.form.set_focus(Control::TargetField);
            }
            cx.notify();
        });
        vec![keys, edits, focus]
    }

    pub(super) fn close_spawn_list(&mut self, list: ListField, cx: &mut Context<Self>) {
        if let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog {
            dialog.form.close_list(list);
            cx.notify();
        }
    }

    /// A press at `at` outside the Target field: closes its list unless the
    /// press is on the list itself, drawn outside the field.
    pub(super) fn close_spawn_target_list(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return;
        };
        if !dialog.form.target_list_open()
            || dialog
                .target_list_bounds
                .is_some_and(|bounds| bounds.contains(&at))
        {
            return;
        }
        dialog.form.close_target_list();
        sync_target_query(dialog, cx);
        // The hidden query field gives up the keyboard, but the body does
        // not scroll: the press goes on to whatever it landed on.
        if dialog
            .target_query
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
        {
            self.spawn_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn hover_spawn_target(&mut self, target: &Target, cx: &mut Context<Self>) {
        if let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog
            && dialog.form.hover_target(target)
        {
            cx.notify();
        }
    }

    /// A key on the Target field or its open list; returns whether it was
    /// the list's. Up and Down move through the list (Down opens it), Enter
    /// picks the highlighted row while it shows, Esc clears its query and
    /// then closes it, and Tab closes it on the way to the next control.
    /// While it shows, Space and other typing go to its query field; on the
    /// closed field, a `typed` character opens it with that as the query.
    pub(super) fn on_target_list_key(
        &mut self,
        key: &str,
        typed: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let now = (self.now)();
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return false;
        };
        let open = dialog.form.target_list_open();
        if open && key == "space" {
            return false;
        }
        if let Some(typed) = typed
            && !open
        {
            if !dialog.form.open_target_list_with(typed) {
                return false;
            }
            reveal_target_highlight(dialog);
            self.apply_spawn_focus(window, cx);
            return true;
        }
        match key {
            "up" | "down" => {
                dialog.form.target_list_nav(key == "down");
                reveal_target_highlight(dialog);
                // Only a list that opened moves the keyboard to its query.
                if dialog.form.target_list_open() == open {
                    cx.notify();
                } else {
                    self.apply_spawn_focus(window, cx);
                }
                true
            }
            "escape" => {
                let handled = dialog.form.escape_target_list();
                if !handled {
                    return false;
                }
                reveal_target_highlight(dialog);
                if dialog.form.target_list_open() {
                    // The query was cleared; the keyboard stays in it.
                    sync_target_query(dialog, cx);
                    cx.notify();
                } else {
                    self.apply_spawn_focus(window, cx);
                }
                true
            }
            "enter" | "space" => match dialog.form.enter_target_list(&mut self.branch_cache, now) {
                Some(messages) => {
                    self.on_spawn_outcome(Outcome::Stay(messages), window, cx);
                    true
                }
                None => false,
            },
            "tab" => {
                dialog.form.close_target_list();
                false
            }
            _ => false,
        }
    }

    pub(super) fn hover_spawn_list(
        &mut self,
        list: ListField,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog
            && dialog.form.hover_list(list, index)
        {
            cx.notify();
        }
    }

    pub(super) fn pick_spawn_list(
        &mut self,
        list: ListField,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return;
        };
        dialog.form.pick_list(list, index, &mut self.branch_cache);
        self.after_spawn_change(cx);
    }

    /// Keeps where the card or the listed field was laid out; a change
    /// draws again so the list is placed from it.
    pub(super) fn measure_spawn(
        &mut self,
        what: Measured,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return;
        };
        let slot = match what {
            Measured::Panel => &mut dialog.panel_bounds,
            Measured::ListAnchor => &mut dialog.list_anchor,
            Measured::TargetAnchor => &mut dialog.target_anchor,
            Measured::TargetList => &mut dialog.target_list_bounds,
        };
        if *slot != Some(bounds) {
            *slot = Some(bounds);
            Self::defer_in_window(window, cx, |_, window, _| window.refresh());
        }
    }
}
