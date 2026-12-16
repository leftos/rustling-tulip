//! What the dialog does on a press, a key, a daemon message or a host's change:
//! submitting, closing, and moving the focus.

use std::mem;

use gpui::{Bounds, Context, Focusable as _, Keystroke, Pixels, Window, point};
use protocol::{AgentId, DaemonMessage};

use super::widgets::{reveal_offset, sync_field, sync_target_query, typed_character};
use super::{ENV_VALUE_PLACEHOLDER, SpawnModal, text_field};
use crate::RootView;
use crate::spawn_form::{Control, ListField, Outcome, Runtime, ShareButton, TabChoices, Target};
use crate::target::HostKey;

impl RootView {
    /// Closes the dialog and hands the keyboard back to the active pane.
    pub(crate) fn close_spawn_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.spawn_dialog.take().is_some() {
            self.focus_active_pane(window, cx);
            cx.notify();
        }
    }

    /// Sends the dialog's requests, the env name list's included, to the
    /// host its target is on.
    pub(super) fn send_all(&self, messages: Vec<protocol::ClientMessage>) {
        let host = self.spawn_form_host();
        for msg in messages {
            self.send_to(&host, msg);
        }
    }

    /// The host the open dialog's target is on; This PC with no form open.
    fn spawn_form_host(&self) -> HostKey {
        match &self.spawn_dialog {
            Some(SpawnModal::Form(dialog)) => dialog.form.host().clone(),
            _ => HostKey::Local,
        }
    }

    pub(super) fn submit_spawn_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return;
        };
        let outcome = dialog.form.submit(&mut self.branch_cache);
        self.on_spawn_outcome(outcome, window, cx);
    }

    pub(super) fn press_spawn_control(
        &mut self,
        control: &Control,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = (self.now)();
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return;
        };
        let outcome = dialog.form.press(control, &mut self.branch_cache, now);
        self.on_spawn_outcome(outcome, window, cx);
    }

    /// Chooses `agent` in the open spawn dialog, the focus left where the
    /// dialog put it: a container menu's agent row opens the dialog on that
    /// agent.
    pub(crate) fn choose_spawn_agent(
        &mut self,
        agent: AgentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = (self.now)();
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return;
        };
        let focus = dialog.form.focused();
        let control = Control::Runtime(Runtime::Agent(agent));
        let outcome = dialog.form.press(&control, &mut self.branch_cache, now);
        dialog.form.set_focus(focus);
        self.on_spawn_outcome(outcome, window, cx);
    }

    pub(super) fn answer_share(
        &mut self,
        button: ShareButton,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return;
        };
        let outcome = dialog.form.answer_share(button, &mut self.branch_cache);
        self.on_spawn_outcome(outcome, window, cx);
    }

    /// Carries out what the form decided.
    pub(super) fn on_spawn_outcome(
        &mut self,
        outcome: Outcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Outcome::Stay(messages) => {
                self.send_all(messages);
                self.sync_env_inputs(window, cx);
                self.sync_option_inputs(window, cx);
                self.after_spawn_change(cx);
                self.apply_spawn_focus(window, cx);
            }
            Outcome::Close => self.close_spawn_dialog(window, cx),
            Outcome::ConfirmShare => {
                self.spawn_focus.focus(window, cx);
                cx.notify();
            }
            Outcome::Spawn(submission) => {
                let host = self.spawn_form_host();
                if let Some(msg) = submission.default_change {
                    self.send_to(&host, msg);
                }
                let aim = match &mut self.spawn_dialog {
                    Some(SpawnModal::Form(dialog)) => dialog.aim.take(),
                    _ => None,
                };
                let open_in = match aim {
                    Some(aim) => aim.open_in(submission.open_in),
                    None => submission.open_in,
                };
                self.close_spawn_dialog(window, cx);
                self.spawn_on(&host, submission.request, open_in, cx);
            }
        }
    }

    /// The fields follow the form, a timer waits out a suggestion, and the
    /// preview follows the fields, a timer waiting out its debounce.
    pub(super) fn after_spawn_change(&mut self, cx: &mut Context<Self>) {
        let now = (self.now)();
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return;
        };
        dialog.form.follow_preview(now);
        dialog.preview_timer = dialog.form.preview_due().map(|due| {
            let delay = due.saturating_duration_since(now);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                // Fails only when the view is gone, and the dialog with it.
                this.update(cx, Self::send_due_preview).ok();
            })
        });
        let form = &dialog.form;
        let (branch, base) = (form.branch().to_owned(), form.base().to_owned());
        let placeholders = (form.branch_placeholder(now), form.default_base());
        sync_field(&dialog.branch_input, &branch, placeholders.0, cx);
        sync_field(&dialog.base_input, &base, placeholders.1, cx);
        sync_target_query(dialog, cx);
        let fields = form.option_fields();
        for option in &dialog.option_inputs {
            let Some(field) = fields.iter().find(|field| field.id == option.field) else {
                continue;
            };
            let Some((value, placeholder)) = text_field(field) else {
                continue;
            };
            // A field of a kind this client does not know takes no typing.
            let read_only = field.disabled;
            option
                .input
                .update(cx, |input, cx| input.set_read_only(read_only, cx));
            // The form reads the text trimmed: typed text it agrees with
            // stays as typed.
            let typed = option.input.read(cx).text().to_owned();
            let text = if typed.trim() == value { typed } else { value };
            sync_field(&option.input, &text, placeholder, cx);
        }
        let args_read_only = !form.args_supported();
        dialog
            .args_input
            .update(cx, |input, cx| input.set_read_only(args_read_only, cx));
        for (index, (row, inputs)) in form.env_rows().iter().zip(&dialog.env_inputs).enumerate() {
            sync_field(
                &inputs.value,
                &row.value,
                ENV_VALUE_PLACEHOLDER.to_owned(),
                cx,
            );
            let masked = form.env_value_masked(index);
            inputs
                .value
                .update(cx, |input, cx| input.set_masked(masked, cx));
        }
        dialog.timer = form
            .suggestion_deadline()
            .filter(|deadline| *deadline > now)
            .map(|deadline| {
                let delay = deadline.saturating_duration_since(now);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    // Fails only when the view is gone, and the dialog with it.
                    this.update(cx, Self::after_spawn_change).ok();
                })
            });
        cx.notify();
    }

    /// The preview debounce ran out: its request goes to the daemon.
    fn send_due_preview(&mut self, cx: &mut Context<Self>) {
        let now = (self.now)();
        let msg = match &mut self.spawn_dialog {
            Some(SpawnModal::Form(dialog)) => dialog.form.take_due_preview(now),
            _ => None,
        };
        if let Some(msg) = msg {
            self.send_to(&self.spawn_form_host(), msg);
        }
        cx.notify();
    }

    /// The keyboard goes where the form's focus is: a text field, else the
    /// dialog itself. The body then scrolls the focused control into view.
    pub(crate) fn apply_spawn_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            if self.spawn_dialog.is_some() {
                self.spawn_focus.focus(window, cx);
                cx.notify();
            }
            return;
        };
        dialog.reveal = true;
        let dialog = &*dialog;
        sync_target_query(dialog, cx);
        let input = if dialog.form.share_confirm().is_some() {
            None
        } else {
            dialog.input(&dialog.form.focused())
        };
        match input {
            Some(input) => input.read(cx).focus_handle(cx).focus(window, cx),
            None => self.spawn_focus.focus(window, cx),
        }
        cx.notify();
    }

    /// The focused control was laid out at `control`: after a focus change
    /// the body scrolls the least that shows it whole, and the window draws
    /// again at the new offset.
    pub(super) fn reveal_spawn_focus(
        &mut self,
        control: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return;
        };
        if !mem::take(&mut dialog.reveal) {
            return;
        }
        let viewport = dialog.scroll.bounds();
        let offset = dialog.scroll.offset();
        let y = reveal_offset(
            viewport.top()..viewport.bottom(),
            control.top()..control.bottom(),
            offset.y,
        );
        if y != offset.y {
            dialog.scroll.set_offset(point(offset.x, y));
            Self::defer_in_window(window, cx, |_, window, _| window.refresh());
        }
    }

    /// Whether a text field of the dialog holds the keyboard.
    fn spawn_field_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.form_dialog().is_some_and(|dialog| {
            dialog
                .inputs()
                .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
        })
    }

    /// A key while the dialog is open; returns whether it was the dialog's
    /// (every key but typing in a field is). Tab and Shift+Tab move the
    /// focus, Esc closes, Space and Enter press the focused control.
    pub(crate) fn on_spawn_dialog_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = keystroke.key.as_str();
        if matches!(self.spawn_dialog, Some(SpawnModal::NoRepos(_))) {
            match key {
                "escape" => self.close_spawn_dialog(window, cx),
                "enter" | "space" => self.add_repo(window, cx),
                _ => {}
            }
            return true;
        }
        let Some(form) = self.form_dialog().map(|dialog| &dialog.form) else {
            return false;
        };
        if let Some(button) = form.share_confirm() {
            self.on_share_key(key, button, window, cx);
            return true;
        }
        let focused = form.focused();
        let on_target = form.target_list_open() || focused == Control::TargetField;
        // Only the closed field itself, not a text field, types into it.
        let typed = typed_character(keystroke).filter(|_| !self.spawn_field_focused(window, cx));
        if on_target && self.on_target_list_key(key, typed, window, cx) {
            return true;
        }
        match key {
            "tab" => {
                if let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog {
                    dialog.form.move_focus(!keystroke.modifiers.shift);
                }
                self.apply_spawn_focus(window, cx);
                true
            }
            "escape" => {
                let list_closed =
                    ListField::of(&focused).is_some_and(|list| self.escape_spawn_list(list, cx));
                if !list_closed {
                    self.close_spawn_dialog(window, cx);
                }
                true
            }
            _ if self.spawn_field_focused(window, cx) => false,
            "enter" | "space" => {
                self.press_spawn_control(&focused, window, cx);
                true
            }
            _ => true,
        }
    }

    /// A key while the "Share this worktree?" confirm is open: Esc cancels,
    /// Enter and Space press the focused button, Tab moves the focus.
    fn on_share_key(
        &mut self,
        key: &str,
        focused: ShareButton,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match key {
            "escape" => self.answer_share(ShareButton::Cancel, window, cx),
            "enter" | "space" => self.answer_share(focused, window, cx),
            "tab" => {
                if let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog {
                    dialog.form.toggle_share_focus();
                }
                cx.notify();
            }
            _ => {}
        }
    }

    /// A daemon message from `host` the dialog follows. Suggestions are
    /// cached whether or not it is open. A host's repo or workspace list
    /// replaces that host's targets in the dialog.
    pub(crate) fn on_spawn_dialog_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let registry = matches!(
            msg,
            DaemonMessage::Repos { .. } | DaemonMessage::Workspaces { .. }
        );
        let suggestion = matches!(msg, DaemonMessage::BranchNameSuggestion { .. });
        // The dialog asks without a request id, so a reply carrying one
        // answers a launch-last wait instead.
        if let DaemonMessage::BranchNameSuggestion {
            target,
            name,
            request_id,
        } = msg
            && request_id.is_none()
            && let Some(target) = Target::from_suggest(host, target)
        {
            self.branch_cache.insert(target.clone(), name.clone());
            if let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog {
                dialog.form.on_suggestion(&target, name);
            }
        }
        if matches!(self.spawn_dialog, Some(SpawnModal::NoRepos(_))) {
            if registry && self.has_repos() {
                self.leave_no_repos(window, cx);
            }
            return;
        }
        if registry {
            self.refresh_spawn_registry(host, window, cx);
            return;
        }
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return;
        };
        let messages = match dialog.form.on_message(host, msg) {
            Some(messages) => messages,
            None if suggestion => Vec::new(),
            None => return,
        };
        self.send_all(messages);
        self.after_spawn_change(cx);
    }

    /// `host`'s connection changed state: the open dialog marks whether
    /// that host can be picked, and a dialog waiting for a repo opens its
    /// form once some host holds one. Nothing else of the form follows, so
    /// a host's drop never moves the target, drops its agents or fields, or
    /// closes a locked dialog; a spawn aimed at the dropped host is refused
    /// with the offline toast when it is asked for.
    pub(crate) fn on_spawn_host_connection(
        &mut self,
        host: &HostKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.spawn_dialog, Some(SpawnModal::Form(_))) {
            let offline = self.is_remote_offline(host);
            let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
                return;
            };
            if dialog.form.set_offline(host, offline) {
                cx.notify();
            }
        } else if matches!(self.spawn_dialog, Some(SpawnModal::NoRepos(_))) && self.has_repos() {
            self.leave_no_repos(window, cx);
        }
    }

    /// `host`'s repo or workspace list arrived: replaces that host's targets
    /// in the open dialog, and closes it when nothing is left to spawn into.
    /// A dialog that is not open, or is waiting for a repo, is left as it
    /// is.
    fn refresh_spawn_registry(
        &mut self,
        host: &HostKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.spawn_dialog, Some(SpawnModal::Form(_))) {
            return;
        }
        let now = (self.now)();
        let inputs = self.spawn_host_inputs(host);
        let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog else {
            return;
        };
        let Some(messages) = dialog
            .form
            .set_registry(inputs, &mut self.branch_cache, now)
        else {
            return self.close_spawn_dialog(window, cx);
        };
        // The target can move across hosts, which swaps the agents and
        // drops `${secret:…}` rows.
        self.sync_env_inputs(window, cx);
        self.sync_option_inputs(window, cx);
        self.apply_spawn_focus(window, cx);
        self.send_all(messages);
        self.after_spawn_change(cx);
    }

    /// The tabs changed: Open in follows them.
    pub(crate) fn refresh_spawn_tabs(&mut self) {
        if let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog {
            let tabs = TabChoices::from_tabs(
                &self.sidebar.shown_tabs(self.tabs.tabs()),
                self.tabs.active_id(),
            );
            dialog.form.set_tabs(tabs);
        }
    }
}
