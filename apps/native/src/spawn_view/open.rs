//! Opening the dialog, with its form or in its no-repos state, and the text
//! fields it makes and watches.

use gpui::{Context, Entity, Focusable as _, ScrollHandle, Subscription, Window, prelude::*};

use super::widgets::reveal_list_highlight;
use super::{
    ARGS_PLACEHOLDER, ENV_VALUE_PLACEHOLDER, EnvInputs, Field, OptionInput, SpawnDialog,
    SpawnEntry, SpawnModal, TARGET_QUERY_PLACEHOLDER, text_field,
};
use crate::spawn_form::{EnvRow, FormInputs, ListField, Lock, Prefill, SpawnForm, TabChoices};
use crate::text_input::{NavKey, TextChanged, TextInput, TextInputEvent};
use crate::{RootView, notices};

impl RootView {
    /// Opens the spawn dialog held on `lock`, prefilled from `prefill`, for
    /// an action the user reviews in it before anything spawns. When the
    /// dialog cannot open — another dialog is up, or the locked target left
    /// the registry — a notice titled `refusal_title` says why. Returns
    /// whether a dialog opened.
    pub(crate) fn open_prefilled_dialog(
        &mut self,
        lock: Option<Lock>,
        prefill: Prefill,
        refusal_title: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(reason) = self.spawn_dialog_blocker(lock.as_ref(), false) {
            tracing::warn!("{refusal_title}: no spawn dialog: {reason}");
            let notice = notices::spawn_refusal(refusal_title, reason);
            self.on_action_failed(notice, None, window, cx);
            return false;
        }
        self.open_spawn_dialog(
            SpawnEntry::Duplicate {
                lock,
                prefill: Box::new(prefill),
            },
            window,
            cx,
        )
    }

    /// Opens the dialog from `entry`, unless the connection is down or
    /// another dialog or menu is open. It starts on the preselected
    /// session's repo or workspace, else the focused one's; with no repo it
    /// opens in its no-repos state. Returns whether a dialog opened.
    pub(crate) fn open_spawn_dialog(
        &mut self,
        entry: SpawnEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_main_window(window) {
            self.open_in_main_window(cx, move |root, window, cx| {
                root.open_spawn_dialog(entry, window, cx);
            });
            return true;
        }
        if entry.lock().and_then(Lock::target).is_none() && !self.has_repos() {
            self.prefills.clear();
            if self.spawn_dialog_blocker(None, false).is_some() {
                return false;
            }
            self.open_no_repos_dialog(entry, window, cx);
            return true;
        }
        // A jump's sidebar selection opens only the toolbar's dialog, and that
        // opening uses it up.
        let preselected = matches!(entry, SpawnEntry::Toolbar)
            .then(|| self.preselected_target.clone())
            .flatten();
        let (aim, preselect, lock, prefill) = match entry {
            SpawnEntry::Toolbar => (None, None, None, None),
            SpawnEntry::Pane { aim, preselect } => (Some(aim), preselect, None, None),
            SpawnEntry::Locked { lock, preselect } => (None, preselect, Some(lock), None),
            SpawnEntry::Duplicate { lock, prefill } => (None, None, lock, Some(prefill)),
        };
        self.prefills.clear();
        if self.spawn_dialog_blocker(lock.as_ref(), false).is_some() {
            return false;
        }
        let focused = self.spawn_focus(preselect);
        let inputs = FormInputs {
            hosts: self.spawn_hosts(),
            focused: focused
                .as_ref()
                .map(|(host, session)| (host.clone(), session)),
            tabs: TabChoices::from_tabs(
                &self.sidebar.shown_tabs(self.tabs.tabs()),
                self.tabs.active_id(),
            ),
            lock,
            preselected,
        };
        let uses_preselection = inputs.preselected.is_some();
        let now = (self.now)();
        let Some((mut form, mut messages)) = SpawnForm::open(inputs, &mut self.branch_cache, now)
        else {
            return false;
        };
        if uses_preselection {
            self.preselected_target = None;
        }
        if let Some(prefill) = &prefill {
            messages.extend(form.apply_prefill(prefill, &self.branch_cache, now));
        }
        self.renaming = None;
        self.close_flyout();
        self.close_tab_menu(window, cx);
        self.close_more_menu(window, cx);
        let branch_input = cx.new(|cx| TextInput::new(form.branch().to_owned(), "", cx));
        let base_input = cx.new(|cx| TextInput::new(form.base().to_owned(), "", cx));
        let target_query = cx.new(|cx| TextInput::new("", TARGET_QUERY_PLACEHOLDER, cx));
        let args_input =
            cx.new(|cx| TextInput::new(form.args_text().to_owned(), ARGS_PLACEHOLDER, cx));
        let mut subscriptions = Self::watch_field(&branch_input, Field::Branch, window, cx);
        subscriptions.extend(Self::watch_field(&base_input, Field::Base, window, cx));
        subscriptions.extend(Self::watch_field(&args_input, Field::Args, window, cx));
        subscriptions.extend(Self::watch_target_query(&target_query, window, cx));
        self.spawn_dialog = Some(SpawnModal::Form(Box::new(SpawnDialog {
            form,
            aim,
            branch_input,
            base_input,
            args_input,
            option_inputs: Vec::new(),
            env_inputs: Vec::new(),
            _subscriptions: subscriptions,
            timer: None,
            preview_timer: None,
            scroll: ScrollHandle::new(),
            reveal: true,
            panel_bounds: None,
            list_anchor: None,
            target_anchor: None,
            target_query,
            target_scroll: ScrollHandle::new(),
            target_list_bounds: None,
            list_scroll: ScrollHandle::new(),
        })));
        self.sync_env_inputs(window, cx);
        self.sync_option_inputs(window, cx);
        self.send_all(messages);
        self.after_spawn_change(cx);
        self.apply_spawn_focus(window, cx);
        true
    }

    /// The dialog in its no-repos state, waiting to open the form from
    /// `entry` once a repo is registered.
    fn open_no_repos_dialog(
        &mut self,
        entry: SpawnEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.renaming = None;
        self.close_flyout();
        self.close_tab_menu(window, cx);
        self.close_more_menu(window, cx);
        self.spawn_dialog = Some(SpawnModal::NoRepos(Box::new(entry)));
        self.apply_spawn_focus(window, cx);
    }

    /// A repo arrived while the dialog waited in its no-repos state: the
    /// form opens from the entry it waited with, on that repo.
    pub(super) fn leave_no_repos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.spawn_dialog.take() {
            Some(SpawnModal::NoRepos(entry)) => {
                self.open_spawn_dialog(*entry, window, cx);
                if self.spawn_dialog.is_none() {
                    self.focus_active_pane(window, cx);
                    cx.notify();
                }
            }
            other => self.spawn_dialog = other,
        }
    }

    /// The fields of env row `index`, holding `row`.
    fn env_inputs(
        index: usize,
        row: &EnvRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> EnvInputs {
        let key = cx.new(|cx| TextInput::new(row.key.clone(), "KEY", cx));
        let value = cx.new(|cx| TextInput::new(row.value.clone(), ENV_VALUE_PLACEHOLDER, cx));
        let mut subscriptions = Self::watch_field(&key, Field::EnvKey(index), window, cx);
        subscriptions.extend(Self::watch_field(
            &value,
            Field::EnvValue(index),
            window,
            cx,
        ));
        EnvInputs {
            key,
            value,
            _subscriptions: subscriptions,
        }
    }

    /// A row added or removed: the env fields are made afresh from the
    /// form's rows, so each field's index matches its row again.
    pub(super) fn sync_env_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SpawnModal::Form(dialog)) = &self.spawn_dialog else {
            return;
        };
        let rows = dialog.form.env_rows().to_vec();
        if rows.len() == dialog.env_inputs.len() {
            return;
        }
        let inputs = rows
            .iter()
            .enumerate()
            .map(|(index, row)| Self::env_inputs(index, row, window, cx))
            .collect();
        if let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog {
            dialog.env_inputs = inputs;
        }
    }

    /// The chosen agent's text and model fields changed (another runtime,
    /// a field a rule hides or shows): their inputs are made afresh, each
    /// holding the form's value.
    pub(super) fn sync_option_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SpawnModal::Form(dialog)) = &self.spawn_dialog else {
            return;
        };
        let fields: Vec<(String, String, String)> = dialog
            .form
            .option_fields()
            .iter()
            .filter_map(|field| {
                text_field(field).map(|(text, hint)| (field.id.clone(), text, hint))
            })
            .collect();
        let same = fields.len() == dialog.option_inputs.len()
            && fields
                .iter()
                .zip(&dialog.option_inputs)
                .all(|((id, _, _), input)| *id == input.field);
        if same {
            return;
        }
        let inputs = fields
            .into_iter()
            .map(|(id, text, placeholder)| {
                let input = cx.new(|cx| TextInput::new(text, placeholder, cx));
                let subscriptions =
                    Self::watch_field(&input, Field::Option(id.clone()), window, cx);
                OptionInput {
                    field: id,
                    input,
                    _subscriptions: subscriptions,
                }
            })
            .collect();
        if let Some(SpawnModal::Form(dialog)) = &mut self.spawn_dialog {
            dialog.option_inputs = inputs;
        }
    }

    /// Enter submits, Esc closes, an edit
    /// reaches the form and a click in the field moves the form's focus
    /// there. In a field with a branch list, Enter and Esc go to the list
    /// while it shows, Up and Down move through it, and leaving the field
    /// closes it.
    fn watch_field(
        input: &Entity<TextInput>,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        let list = ListField::of(&field.control());
        let keys = Self::subscribe_in_window(
            window,
            cx,
            input,
            move |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => {
                    if !list.is_some_and(|list| this.enter_spawn_list(list, cx)) {
                        this.submit_spawn_dialog(window, cx);
                    }
                }
                TextInputEvent::Cancel => {
                    if !list.is_some_and(|list| this.escape_spawn_list(list, cx)) {
                        this.close_spawn_dialog(window, cx);
                    }
                }
            },
        );
        let edited = field.clone();
        let edits = cx.subscribe(input, move |this, input, _: &TextChanged, cx| {
            let text = input.read(cx).text().to_owned();
            if let Some(SpawnModal::Form(dialog)) = &mut this.spawn_dialog {
                let form = &mut dialog.form;
                match &edited {
                    Field::Branch => form.edit_branch(&text, &mut this.branch_cache),
                    Field::Base => form.edit_base(&text),
                    Field::Option(id) => form.edit_option_text(id, &text),
                    Field::Args => form.edit_args(&text),
                    Field::EnvKey(index) => form.edit_env_key(*index, &text),
                    Field::EnvValue(index) => form.edit_env_value(*index, &text),
                }
                if let Some(list) = list {
                    form.list_edited(list);
                    reveal_list_highlight(dialog, list);
                }
            }
            this.after_spawn_change(cx);
        });
        let handle = input.read(cx).focus_handle(cx);
        let focus = cx.on_focus(&handle, window, move |this, _, cx| {
            if let Some(SpawnModal::Form(dialog)) = &mut this.spawn_dialog {
                dialog.form.set_focus(field.control());
                dialog.reveal = true;
            }
            cx.notify();
        });
        let mut subscriptions = vec![keys, edits, focus];
        if let Some(list) = list {
            subscriptions.push(cx.subscribe(input, move |this, _, key: &NavKey, cx| {
                if let Some(SpawnModal::Form(dialog)) = &mut this.spawn_dialog {
                    dialog.form.list_nav(list, *key == NavKey::Down);
                    reveal_list_highlight(dialog, list);
                }
                cx.notify();
            }));
            subscriptions.push(cx.on_blur(&handle, window, move |this, _, cx| {
                this.close_spawn_list(list, cx);
            }));
        }
        subscriptions
    }
}
