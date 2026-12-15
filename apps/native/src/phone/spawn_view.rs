//! The phone's spawn page: the desktop's spawn form, every field but Open
//! in, drawn as one scrolling page under its header, with Target, Existing
//! worktree, Branch and Base as pickers pushed over it; its text fields and
//! the timers that wake it; and the replies the root view kept for the form,
//! fed to it, with what the form asks in answer sent to its host.

use std::time::Instant;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FontWeight, Pixels, ScrollHandle,
    SharedString, Stateful, Subscription, Task, Window, div, point, prelude::*, px,
};
use protocol::{ClientMessage, DaemonMessage, OptionValue, SpawnPlacement, SpawnRequest};

use super::PhoneRoot;
use super::home_view::{SIDE_PADDING, TOUCH_TARGET};
use super::hosts_view::{self, field_box, field_box_plain, phone_button};
use super::settings_view::{BACK_LABEL, CHECK, CHEVRON, header_frame};
use super::spawn::{BackStep, Field, NO_REPOS_NOTE, PhoneSpawn, SpawnPage, SpawnReply, Step};
use crate::RootView;
use crate::agent_options::{FieldEditor, FieldView};
use crate::agent_options_view::UPDATE_CLIENT;
use crate::buttons::ButtonKind;
use crate::combobox::ComboRow;
use crate::driver_id::DriverId as _;
use crate::notices::{CheckoutChoice, CheckoutPrompt};
use crate::spawn_form::{
    Control, FormInputs, ListField, ShareButton, SpawnForm, Submission, TabChoices, Target,
    TargetGroup, WorktreeMode,
};
use crate::spawn_preview::{ReuseChoice, collision_notice, member_row, staleness_notice};
use crate::spawn_view::{
    self as desktop, ARGS_HELP, ARGS_LABEL, ARGS_PLACEHOLDER, CURRENT_TAG, DISABLED_OPACITY,
    ENV_VALUE_PLACEHOLDER, FETCH_FAILED, HIDE_SECRET, NO_ENV, NO_TARGET_MATCH, PREVIEW_HEADERS,
    REPLACE_SECRET, SAVED_SECRET, SECRET_TOGGLE, SHARE_BODY, SHARE_TITLE, SHOW_SECRET, SUGGESTING,
    TARGET_QUERY_PLACEHOLDER, muted, text_field,
};
use crate::target::HostKey;
use crate::text_input::{TextChanged, TextInput};
use crate::ui_theme::{UiTheme, theme};

/// The page's title over the form.
const TITLE: &str = "New session";
/// The footer's button that sends the spawn.
const SPAWN_LABEL: &str = "Spawn";
/// The Target row's label and its picker's title.
const TARGET_LABEL: &str = "Target";
/// The Runtime row's label.
const RUNTIME_LABEL: &str = "Runtime";
/// The Base row's label and its picker's title.
const BASE_LABEL: &str = "Base branch (optional)";
/// The Branch picker's button that asks the host for a fresh name.
const RANDOM_LABEL: &str = "Random";
/// A workspace's button that asks for the spawn's preview.
const PREVIEW_LABEL: &str = "Preview";
/// The Advanced section's toggle.
const ADVANCED_LABEL: &str = "Advanced";
/// The env section's label.
const ENV_LABEL: &str = "Extra environment variables";
/// The env section's button that adds a row.
const ADD_ENV_LABEL: &str = "Add";
/// An env row's button that removes it.
const REMOVE_ENV_LABEL: &str = "Remove";
/// An env row's key field while it is empty.
const ENV_KEY_PLACEHOLDER: &str = "KEY";

/// The selectors of the agent's text fields, by their place among them: a
/// field past the table draws without its Paste button.
const OPTION_SELECTORS: [&str; 16] = [
    "phone-spawn-opt-0",
    "phone-spawn-opt-1",
    "phone-spawn-opt-2",
    "phone-spawn-opt-3",
    "phone-spawn-opt-4",
    "phone-spawn-opt-5",
    "phone-spawn-opt-6",
    "phone-spawn-opt-7",
    "phone-spawn-opt-8",
    "phone-spawn-opt-9",
    "phone-spawn-opt-10",
    "phone-spawn-opt-11",
    "phone-spawn-opt-12",
    "phone-spawn-opt-13",
    "phone-spawn-opt-14",
    "phone-spawn-opt-15",
];

/// The selectors of the env rows' key and value fields, by row: a row past
/// the table draws its fields without their Paste buttons.
const ENV_SELECTORS: [(&str, &str); 16] = [
    ("phone-spawn-env-0-key", "phone-spawn-env-0-value"),
    ("phone-spawn-env-1-key", "phone-spawn-env-1-value"),
    ("phone-spawn-env-2-key", "phone-spawn-env-2-value"),
    ("phone-spawn-env-3-key", "phone-spawn-env-3-value"),
    ("phone-spawn-env-4-key", "phone-spawn-env-4-value"),
    ("phone-spawn-env-5-key", "phone-spawn-env-5-value"),
    ("phone-spawn-env-6-key", "phone-spawn-env-6-value"),
    ("phone-spawn-env-7-key", "phone-spawn-env-7-value"),
    ("phone-spawn-env-8-key", "phone-spawn-env-8-value"),
    ("phone-spawn-env-9-key", "phone-spawn-env-9-value"),
    ("phone-spawn-env-10-key", "phone-spawn-env-10-value"),
    ("phone-spawn-env-11-key", "phone-spawn-env-11-value"),
    ("phone-spawn-env-12-key", "phone-spawn-env-12-value"),
    ("phone-spawn-env-13-key", "phone-spawn-env-13-value"),
    ("phone-spawn-env-14-key", "phone-spawn-env-14-value"),
    ("phone-spawn-env-15-key", "phone-spawn-env-15-value"),
];

/// The Branch picker's field.
const BRANCH_INPUT: &str = "phone-spawn-branch-input";
/// The Base picker's field.
const BASE_INPUT: &str = "phone-spawn-base-input";
/// The Extra arguments field.
const ARGS_INPUT: &str = "phone-spawn-args";
/// The Target picker's search field.
const QUERY_INPUT: &str = "phone-spawn-target-query";

/// What the spawn page shows while open: the form with its fields, or the
/// note that no host offers anything to spawn into.
pub(super) enum SpawnScreen {
    NoRepos,
    Form(Box<SpawnInputs>),
}

/// The open form's text fields with what watches them, and the timers that
/// wake the page.
pub(super) struct SpawnInputs {
    branch: Entity<TextInput>,
    base: Entity<TextInput>,
    args: Entity<TextInput>,
    query: Entity<TextInput>,
    /// One per text or model field of the chosen agent, in order.
    options: Vec<OptionInput>,
    /// One pair per env row of the form, in order.
    env: Vec<EnvInputs>,
    _subscriptions: Vec<Subscription>,
    /// Sends the preview request once its debounce runs out.
    preview_timer: Option<Task<()>>,
    /// Wakes the page when the wait for a branch suggestion runs out.
    suggest_timer: Option<Task<()>>,
    /// Where the page's body is scrolled to.
    scroll: ScrollHandle,
}

/// The field of one of the agent's text or model fields, by the field's id.
struct OptionInput {
    id: String,
    input: Entity<TextInput>,
    _subscription: Subscription,
}

/// The key and value fields of one env row.
struct EnvInputs {
    key: Entity<TextInput>,
    value: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

impl SpawnInputs {
    /// The agent text field or env field tagged `selector`.
    fn dynamic(&self, selector: &str) -> Option<&Entity<TextInput>> {
        if let Some(at) = OPTION_SELECTORS.iter().position(|s| *s == selector) {
            return self.options.get(at).map(|option| &option.input);
        }
        ENV_SELECTORS
            .iter()
            .enumerate()
            .find_map(|(at, (key, value))| {
                let row = self.env.get(at)?;
                (*key == selector)
                    .then_some(&row.key)
                    .or_else(|| (*value == selector).then_some(&row.value))
            })
    }
}

impl PhoneRoot {
    /// Opens the spawn page over the hosts the window offers a spawn, on
    /// the shown session's repo or workspace when a session shows, and starts
    /// taking the form's replies; returns whether the form opened, which it
    /// does not while no host offers a repo or workspace: the page then says
    /// so, and opens the form in place once a host offers one.
    pub fn open_spawn(&mut self, cx: &mut Context<Self>) -> bool {
        self.forget_pending_open();
        self.attach = None;
        if self.open_spawn_form(cx) {
            return true;
        }
        self.spawn = None;
        self.spawn_screen = Some(SpawnScreen::NoRepos);
        self.root
            .update(cx, |root, _| root.set_phone_spawn_listening(true));
        cx.notify();
        false
    }

    /// Opens the form on the page, listening for its replies; returns
    /// whether a host offered a repo or workspace to open it on.
    fn open_spawn_form(&mut self, cx: &mut Context<Self>) -> bool {
        let shown = self.shown.clone();
        let opened = self.root.update(cx, |root, _| {
            let focused = shown
                .as_ref()
                .and_then(|(host, id)| Some((host.clone(), root.sidebar.session_on(host, id)?)));
            let inputs = FormInputs {
                hosts: root.spawn_hosts(),
                focused,
                tabs: TabChoices::default(),
                lock: None,
                preselected: None,
            };
            let now = (root.now)();
            let (spawn, messages) = PhoneSpawn::open(inputs, &mut root.branch_cache, now)?;
            send_all(root, spawn.host(), messages);
            root.set_phone_spawn_listening(true);
            Some(spawn)
        });
        let Some(spawn) = opened else {
            return false;
        };
        let inputs = Self::spawn_inputs(spawn.form(), cx);
        self.spawn = Some(spawn);
        self.spawn_screen = Some(SpawnScreen::Form(Box::new(inputs)));
        self.sync_spawn_inputs(cx);
        self.after_spawn_change(cx);
        true
    }

    /// The fixed fields of a form opened on `form`.
    fn spawn_inputs(form: &SpawnForm, cx: &mut Context<Self>) -> SpawnInputs {
        let (branch, on_branch) = Self::spawn_input(Field::Branch, form.branch(), "", cx);
        let (base, on_base) = Self::spawn_input(Field::Base, form.base(), "", cx);
        let (args, on_args) =
            Self::spawn_input(Field::Args, form.args_text(), ARGS_PLACEHOLDER, cx);
        let (query, on_query) =
            Self::spawn_input(Field::TargetQuery, "", TARGET_QUERY_PLACEHOLDER, cx);
        SpawnInputs {
            branch,
            base,
            args,
            query,
            options: Vec::new(),
            env: Vec::new(),
            _subscriptions: vec![on_branch, on_base, on_args, on_query],
            preview_timer: None,
            suggest_timer: None,
            scroll: ScrollHandle::new(),
        }
    }

    /// A field holding `text`, whose edits reach the form as `field`'s.
    fn spawn_input(
        field: Field,
        text: &str,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, Subscription) {
        let (text, placeholder) = (text.to_owned(), placeholder.to_owned());
        let input = cx.new(|cx| TextInput::new(text, placeholder, cx));
        let subscription = cx.subscribe(&input, move |this, input, _: &TextChanged, cx| {
            let text = input.read(cx).text().to_owned();
            this.spawn_field_edited(&field, &text, cx);
        });
        (input, subscription)
    }

    /// The user typed `text` in the form's `field`.
    fn spawn_field_edited(&mut self, field: &Field, text: &str, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        self.root.update(cx, |root, _| {
            spawn.edit(field, text, &mut root.branch_cache);
        });
        self.sync_spawn_inputs(cx);
        self.after_spawn_change(cx);
    }

    /// The agent's text fields and the env rows' fields follow the form: made
    /// afresh when the fields or the rows changed.
    fn sync_spawn_inputs(&mut self, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_ref() else {
            return;
        };
        let form = spawn.form();
        let texts: Vec<(String, String, String)> = form
            .option_fields()
            .iter()
            .filter_map(|field| {
                let (text, placeholder) = text_field(field)?;
                Some((field.id.clone(), text, placeholder))
            })
            .collect();
        let rows: Vec<(String, String)> = form
            .env_rows()
            .iter()
            .map(|row| (row.key.clone(), row.value.clone()))
            .collect();
        let Some(SpawnScreen::Form(inputs)) = self.spawn_screen.as_mut() else {
            return;
        };
        let same = (inputs.options.iter().map(|option| option.id.as_str()))
            .eq(texts.iter().map(|(id, _, _)| id.as_str()));
        if !same {
            inputs.options = texts
                .into_iter()
                .map(|(id, text, placeholder)| {
                    let field = Field::Option(id.clone());
                    let (input, subscription) = Self::spawn_input(field, &text, &placeholder, cx);
                    OptionInput {
                        id,
                        input,
                        _subscription: subscription,
                    }
                })
                .collect();
        }
        if inputs.env.len() != rows.len() {
            inputs.env = rows
                .iter()
                .enumerate()
                .map(|(index, (key, value))| Self::env_inputs(index, key, value, cx))
                .collect();
        }
    }

    /// The fields of env row `index`, holding `key` and `value`.
    fn env_inputs(index: usize, key: &str, value: &str, cx: &mut Context<Self>) -> EnvInputs {
        let (key, on_key) = Self::spawn_input(Field::EnvKey(index), key, ENV_KEY_PLACEHOLDER, cx);
        let (value, on_value) =
            Self::spawn_input(Field::EnvValue(index), value, ENV_VALUE_PLACEHOLDER, cx);
        EnvInputs {
            key,
            value,
            _subscriptions: [on_key, on_value],
        }
    }

    /// After any change to the form: the preview follows it, the timers are
    /// set from its deadlines, and the fields show what it holds.
    fn after_spawn_change(&mut self, cx: &mut Context<Self>) {
        let now = (self.root.read(cx).now)();
        let Some(spawn) = self.spawn.as_mut() else {
            cx.notify();
            return;
        };
        spawn.follow_preview(now);
        if let Some(SpawnScreen::Form(inputs)) = self.spawn_screen.as_mut() {
            let form = spawn.form();
            inputs.preview_timer = form
                .preview_due()
                .map(|due| Self::wake_at(due, now, Self::send_due_spawn_preview, cx));
            inputs.suggest_timer = form
                .suggestion_deadline()
                .filter(|deadline| *deadline > now)
                .map(|deadline| Self::wake_at(deadline, now, Self::after_spawn_change, cx));
            sync_fields(inputs, form, now, cx);
        }
        cx.notify();
    }

    /// Runs `wake` on the page at `at`, `now` being now.
    fn wake_at(
        at: Instant,
        now: Instant,
        wake: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let delay = at.saturating_duration_since(now);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            // Fails only when the view is gone, and the page with it.
            this.update(cx, wake).ok();
        })
    }

    /// The preview debounce ran out: its request goes to the form's host.
    fn send_due_spawn_preview(&mut self, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        self.root.update(cx, |root, _| {
            if let Some(msg) = spawn.take_due_preview((root.now)()) {
                root.send_to(spawn.host(), msg);
            }
        });
        cx.notify();
    }

    /// A tap on the form's `control`; `pop` closes the picker it was on.
    fn spawn_press(&mut self, control: &Control, pop: bool, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        let step = self.root.update(cx, |root, _| {
            let now = (root.now)();
            spawn.press(control, &mut root.branch_cache, now)
        });
        if pop {
            spawn.back();
        }
        self.spawn_step(step, cx);
    }

    /// The share confirm's `button` was tapped: Launch anyway sends.
    fn spawn_answer_share(&mut self, button: ShareButton, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        let step = self.root.update(cx, |root, _| {
            spawn.answer_share(button, &mut root.branch_cache)
        });
        self.spawn_step(step, cx);
    }

    /// Carries out what a tap asked of the page: messages go to the form's
    /// host, or the spawn goes out; then the page follows the form.
    fn spawn_step(&mut self, step: Step, cx: &mut Context<Self>) {
        match step {
            Step::Stay(messages) => {
                if let Some(spawn) = self.spawn.as_ref() {
                    send_all(self.root.read(cx), spawn.host(), messages);
                }
            }
            Step::ConfirmShare => {}
            Step::Send(submission) => self.spawn_send(*submission, cx),
        }
        self.sync_spawn_inputs(cx);
        self.after_spawn_change(cx);
    }

    /// Sends the form's spawn to its host, the worktree default it changed
    /// first; while the host is offline nothing goes and the page says so.
    fn spawn_send(&mut self, submission: Submission, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        let host = spawn.host().clone();
        let (sent, name) = self.root.update(cx, |root, cx| {
            if let Some(msg) = submission.default_change {
                root.send_to(&host, msg);
            }
            let name = root.spawn_host_inputs(&host).label;
            (root.phone_spawn_send(&host, submission.request, cx), name)
        });
        match sent {
            Some(request_id) => spawn.sent(&host, request_id),
            None => spawn.send_failed(&name),
        }
    }

    /// A tap on row `index` of `list`; a branch or base pick closes its
    /// picker.
    fn spawn_pick_list(&mut self, list: ListField, index: usize, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        self.root.update(cx, |root, _| {
            spawn.pick_list(list, index, &mut root.branch_cache);
        });
        if !matches!(list, ListField::EnvValue(_)) {
            spawn.back();
        }
        self.after_spawn_change(cx);
    }

    /// Pushes `page`'s picker over the form.
    fn spawn_push(&mut self, page: SpawnPage, cx: &mut Context<Self>) {
        self.forget_pending_open();
        if let Some(spawn) = self.spawn.as_mut() {
            spawn.push(page);
        }
        self.after_spawn_change(cx);
    }

    /// One Back step on the spawn page: the picker on top pops, else the
    /// page closes, answering Cancel to a checkout prompt its spawn waits on
    /// and dropping the keyboard.
    pub(super) fn spawn_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_pending_open();
        let step = self
            .spawn
            .as_mut()
            .map_or(BackStep::Close, PhoneSpawn::back);
        if step == BackStep::Pop {
            self.after_spawn_change(cx);
            return;
        }
        self.close_spawn(cx);
        window.blur(cx);
        cx.notify();
    }

    /// The checkout prompt the page's spawn waits on, if one shows, is
    /// answered Cancel, so it never queues ahead of the next spawn's.
    fn cancel_spawn_checkout(&mut self, cx: &mut Context<Self>) {
        if self.spawn_checkout_prompt(self.root.read(cx)).is_none() {
            return;
        }
        self.root.update(cx, |root, cx| {
            root.answer_phone_checkout(CheckoutChoice::Cancel, cx);
        });
        if let Some(spawn) = self.spawn.as_mut() {
            spawn.checkout_cancelled();
        }
    }

    /// The phone draws only its open page's own checkout prompt, so any
    /// other the root shows, one a closed page's spawn raised late among
    /// them, is answered Cancel; else it would hold the prompt's one place
    /// and every later prompt would queue behind it.
    pub(super) fn cancel_foreign_checkout(&mut self, cx: &mut Context<Self>) {
        let root = self.root.read(cx);
        if root.checkout_prompt().is_none() || self.spawn_checkout_prompt(root).is_some() {
            return;
        }
        tracing::info!("phone: a checkout prompt no open page asks is answered Cancel");
        self.root.update(cx, |root, cx| {
            root.answer_phone_checkout(CheckoutChoice::Cancel, cx);
        });
    }

    /// The checkout prompt the page's spawn waits on, while `root` shows
    /// one.
    fn spawn_checkout_prompt<'a>(&self, root: &'a RootView) -> Option<&'a CheckoutPrompt> {
        let id = self.spawn.as_ref()?.out_request()?;
        root.checkout_prompt()
            .filter(|prompt| prompt.request_id.as_deref() == Some(id))
    }

    /// The checkout prompt's `choice` was tapped: Stash or Carry resends
    /// the spawn; Cancel forgets it and the form can be sent again.
    fn answer_spawn_checkout(&mut self, choice: CheckoutChoice, cx: &mut Context<Self>) {
        // A second tap lands after its prompt went: it answers nothing.
        if self.spawn_checkout_prompt(self.root.read(cx)).is_none() {
            return;
        }
        self.root
            .update(cx, |root, cx| root.answer_phone_checkout(choice, cx));
        if choice == CheckoutChoice::Cancel
            && let Some(spawn) = self.spawn.as_mut()
        {
            spawn.checkout_cancelled();
        }
        self.after_spawn_change(cx);
    }

    /// Closes the spawn page, answering Cancel to a checkout prompt its spawn
    /// waits on, and stops taking the form's replies.
    pub(super) fn close_spawn(&mut self, cx: &mut Context<Self>) {
        self.cancel_spawn_checkout(cx);
        self.spawn = None;
        self.spawn_screen = None;
        self.root
            .update(cx, |root, _| root.set_phone_spawn_listening(false));
    }

    /// The input of the spawn field tagged `selector` while the page on top
    /// draws it; `None` for any other.
    pub(super) fn spawn_field_input(&self, selector: &str) -> Option<Entity<TextInput>> {
        let page = self.spawn.as_ref()?.page();
        let Some(SpawnScreen::Form(inputs)) = &self.spawn_screen else {
            return None;
        };
        let input = match (selector, page) {
            (BRANCH_INPUT, SpawnPage::Branch) => &inputs.branch,
            (BASE_INPUT, SpawnPage::Base) => &inputs.base,
            (QUERY_INPUT, SpawnPage::Target) => &inputs.query,
            (ARGS_INPUT, SpawnPage::Form) => &inputs.args,
            (_, SpawnPage::Form) => inputs.dynamic(selector)?,
            _ => return None,
        };
        Some(input.clone())
    }

    /// The current branch the open spawn form's target reported, if any.
    #[must_use]
    pub fn spawn_current_branch(&self) -> Option<String> {
        let spawn = self.spawn.as_ref()?;
        spawn.form().current_branch().map(str::to_owned)
    }

    /// The open spawn form's Target row text.
    #[must_use]
    pub fn spawn_target_label(&self) -> Option<String> {
        Some(self.spawn.as_ref()?.form().chosen_target_label())
    }

    /// The spawn the open form would send as it stands.
    #[must_use]
    pub fn spawn_request(&self) -> Option<SpawnRequest> {
        Some(self.spawn.as_ref()?.form().build_request().0)
    }

    /// The open spawn page's error line, while it says something.
    #[must_use]
    pub fn spawn_error(&self) -> Option<String> {
        self.spawn.as_ref()?.error().map(str::to_owned)
    }

    /// Whether the open form masks env row `index`'s value.
    #[must_use]
    pub fn spawn_env_masked(&self, index: usize) -> bool {
        self.spawn
            .as_ref()
            .is_some_and(|spawn| spawn.form().env_value_masked(index))
    }

    /// Feeds the open spawn form the replies the root view kept for it,
    /// sends what they ask for to the form's host, and marks each host the
    /// form lists offline or back online. Nothing while no form is open.
    pub(super) fn take_spawn_messages(&mut self, cx: &mut Context<Self>) {
        if matches!(self.spawn_screen, Some(SpawnScreen::NoRepos)) {
            self.leave_spawn_no_repos(cx);
            return;
        }
        if self.spawn.is_none() {
            return;
        }
        let messages = self
            .root
            .update(cx, |root, _| root.take_phone_spawn_messages());
        let any = !messages.is_empty();
        for (host, msg) in messages {
            if matches!(
                msg,
                DaemonMessage::Repos { .. } | DaemonMessage::Workspaces { .. }
            ) {
                self.apply_registry(&host, cx);
            } else {
                self.spawn_message(&host, &msg, cx);
            }
        }
        self.forget_closed_spawn_host(cx);
        self.take_spawn_reply(cx);
        self.sync_spawn_offline(cx);
        if any {
            self.sync_spawn_inputs(cx);
            self.after_spawn_change(cx);
        }
    }

    /// The reply to the spawn out: a landing opens the new session, a
    /// refusal shows its text in place of the root's notice, and a host that
    /// dropped before it answered says so.
    fn take_spawn_reply(&mut self, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        if spawn.dropped() {
            return;
        }
        let Some(host) = spawn.out_host().cloned() else {
            return;
        };
        match spawn.take_reply() {
            Some(SpawnReply::Landed { session_id }) => self.open_session(host, &session_id, cx),
            Some(SpawnReply::Refused(_)) => {
                self.root.update(cx, RootView::dismiss_phone_action_failed);
            }
            None => {}
        }
    }

    /// A repo or workspace list or a host's connecting reached the no-repos
    /// page: the form opens in its place once a host offers a target.
    fn leave_spawn_no_repos(&mut self, cx: &mut Context<Self>) {
        let messages = self
            .root
            .update(cx, |root, _| root.take_phone_spawn_messages());
        if !messages.is_empty() && self.open_spawn_form(cx) {
            cx.notify();
        }
    }

    /// A spawn out to a host whose connection is no longer open gets no
    /// reply: the form forgets it, as the resumes out are forgotten.
    fn forget_closed_spawn_host(&mut self, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        let root = self.root.read(cx);
        let closed = spawn
            .out_host()
            .filter(|host| !hosts_view::host_open(root, host))
            .cloned();
        if let Some(host) = closed {
            spawn.forget_host(&host);
        }
    }

    /// `host`'s repos or workspaces changed: the form takes its new
    /// registry, or the page closes when nothing is left to spawn into.
    fn apply_registry(&mut self, host: &HostKey, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        let open = self.root.update(cx, |root, _| {
            let inputs = root.spawn_host_inputs(host);
            let now = (root.now)();
            let Some(messages) = spawn.registry_changed(inputs, &mut root.branch_cache, now) else {
                return false;
            };
            send_all(root, spawn.host(), messages);
            true
        });
        if !open {
            self.close_spawn(cx);
        }
    }

    /// Folds one kept reply from `host` into the form.
    fn spawn_message(&mut self, host: &HostKey, msg: &DaemonMessage, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        self.root.update(cx, |root, _| {
            let messages = spawn.on_message(host, msg, &mut root.branch_cache);
            send_all(root, spawn.host(), messages);
        });
    }

    /// Marks each host the window offers a spawn offline or back online in
    /// the form.
    fn sync_spawn_offline(&mut self, cx: &mut Context<Self>) {
        let Some(spawn) = self.spawn.as_mut() else {
            return;
        };
        let root = self.root.read(cx);
        for host in root.spawn_host_keys() {
            spawn.set_offline(&host, root.is_remote_offline(&host));
        }
    }

    /// While the spawn page is open: its header (Back and the title) over
    /// the form, the picker pushed over it, or the note that nothing can be
    /// spawned into, scrolling.
    pub(super) fn spawn_page(&self, cx: &mut Context<Self>) -> Option<Div> {
        let screen = self.spawn_screen.as_ref()?;
        let t = theme(cx);
        let (title, body) = match (screen, self.spawn.as_ref()) {
            (SpawnScreen::Form(inputs), Some(spawn)) => self.spawn_body(spawn, inputs, &t, cx),
            _ => (TITLE, padded().child(muted(NO_REPOS_NOTE, &t))),
        };
        let scroll = match screen {
            SpawnScreen::Form(inputs) => Some(inputs.scroll.clone()),
            SpawnScreen::NoRepos => None,
        };
        let share = self.spawn_share_layer(&t, cx);
        Some(
            div()
                .driver_id(|| "phone-spawn".to_owned())
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(Self::spawn_header(title, &t, cx))
                .child(
                    div()
                        .id("phone-spawn-body")
                        .driver_id(|| "phone-spawn-body".to_owned())
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .restrict_scroll_to_axis()
                        .when_some(scroll, |body, scroll| body.track_scroll(&scroll))
                        .child(body),
                )
                .children(share),
        )
    }

    /// The page's header: Back, then the title.
    fn spawn_header(title: &'static str, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        let back = phone_button("phone-spawn-back", ButtonKind::Outlined, cx)
            .min_h(px(TOUCH_TARGET))
            .flex_none()
            .child(BACK_LABEL)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.spawn_back(window, cx);
            }));
        header_frame(t).child(back).child(
            div()
                .driver_id(|| "phone-spawn-title".to_owned())
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                .child(title),
        )
    }

    /// The title and body of the page on top.
    fn spawn_body(
        &self,
        spawn: &PhoneSpawn,
        inputs: &SpawnInputs,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> (&'static str, Div) {
        let form = spawn.form();
        match spawn.page() {
            SpawnPage::Form => (TITLE, self.spawn_form_page(spawn, inputs, t, cx)),
            SpawnPage::Target => (TARGET_LABEL, target_page(form, &inputs.query, t, cx)),
            SpawnPage::Existing => (existing_label(form), existing_page(form, t, cx)),
            SpawnPage::Branch => {
                let page = list_page(form, ListField::Branch, &inputs.branch, t, cx);
                let random = form
                    .use_worktree()
                    .then(|| chip(&Control::Random, RANDOM_LABEL, false, true, cx));
                (branch_label(form), page.children(random))
            }
            SpawnPage::Base => (
                BASE_LABEL,
                list_page(form, ListField::Base, &inputs.base, t, cx),
            ),
        }
    }

    /// The form: Target, Runtime, the agent's Main fields, the worktree
    /// rows, Advanced, then the footer.
    fn spawn_form_page(
        &self,
        spawn: &PhoneSpawn,
        inputs: &SpawnInputs,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Div {
        let form = spawn.form();
        let now = (self.root.read(cx).now)();
        let target = nav_row(
            "phone-spawn-target",
            form.chosen_target_label(),
            SpawnPage::Target,
            cx,
        );
        padded()
            .child(section(TARGET_LABEL, cx).child(target))
            .child(runtime_row(form, cx))
            .children(agent_rows(form, inputs, SpawnPlacement::Main, t, cx))
            .children(worktree_rows(form, now, t, cx))
            .child(advanced_section(form, inputs, t, cx))
            .child(self.spawn_footer(spawn, t, cx))
    }

    /// The Spawn button, dimmed while the form cannot be sent, and the
    /// lines under it: the last refusal, or the spawn on its way.
    fn spawn_footer(&self, spawn: &PhoneSpawn, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        let sendable = spawn.form().can_submit() && !spawn.spawning();
        let submit = phone_button("phone-spawn-submit", ButtonKind::Primary, cx)
            .min_h(px(TOUCH_TARGET))
            .w_full()
            .justify_center()
            .child(SPAWN_LABEL)
            .when(!sendable, |button| button.opacity(DISABLED_OPACITY))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.spawn_press(&Control::Submit, false, cx);
            }));
        let error = spawn.error().map(|text| {
            div()
                .driver_id(|| "phone-spawn-error".to_owned())
                .text_color(gpui::rgb(t.danger))
                .child(text.to_owned())
        });
        let spawning = spawn.out_host().map(|host| {
            let name = self.root.read(cx).spawn_host_inputs(host).label;
            div()
                .driver_id(|| "phone-spawn-sending".to_owned())
                .text_color(gpui::rgb(t.muted))
                .child(format!("Spawning on {name}…"))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(submit)
            .children(error)
            .children(spawning)
    }

    /// The "Share this worktree?" confirm over the page, while the form asks
    /// it: Cancel returns to the form, Launch anyway sends.
    fn spawn_share_layer(&self, t: &UiTheme, cx: &mut Context<Self>) -> Option<Div> {
        self.spawn.as_ref()?.form().share_confirm()?;
        let buttons = [ShareButton::Cancel, ShareButton::Launch].map(|button| {
            let kind = if button == ShareButton::Launch {
                ButtonKind::Primary
            } else {
                ButtonKind::Outlined
            };
            phone_button(&format!("phone-{}", button.selector()), kind, cx)
                .min_h(px(TOUCH_TARGET))
                .flex_1()
                .justify_center()
                .child(button.label())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.spawn_answer_share(button, cx);
                }))
        });
        let panel = div()
            .driver_id(|| "phone-spawn-share".to_owned())
            .flex()
            .flex_col()
            .gap(px(12.0))
            .m(px(SIDE_PADDING))
            .p(px(16.0))
            .rounded(px(14.0))
            .border_1()
            .border_color(gpui::rgb(t.line))
            .bg(gpui::rgb(t.raised))
            .child(
                div()
                    .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                    .child(SHARE_TITLE),
            )
            .child(div().child(SHARE_BODY))
            .child(div().flex().gap(px(8.0)).children(buttons));
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .flex_col()
                .justify_center()
                .bg(gpui::rgba(t.scrim))
                .occlude()
                .child(panel),
        )
    }

    /// The checkout prompt the page's spawn waits on, as a sheet over the
    /// window: its title, what the switch would do, and Cancel, Stash &
    /// switch and Carry changes.
    pub(super) fn spawn_checkout_layer(
        &self,
        bottom: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let (title, message, notes) = {
            let root = self.root.read(cx);
            let prompt = self.spawn_checkout_prompt(root)?;
            (
                root.checkout_title()?,
                prompt.message(),
                prompt.choice_notes(),
            )
        };
        let t = theme(cx);
        let buttons = CheckoutChoice::ALL.map(|choice| {
            let kind = if choice == CheckoutChoice::Cancel {
                ButtonKind::Outlined
            } else {
                ButtonKind::Primary
            };
            phone_button(&format!("phone-spawn-{}", choice.selector()), kind, cx)
                .min_h(px(TOUCH_TARGET))
                .w_full()
                .justify_center()
                .child(choice.label())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.answer_spawn_checkout(choice, cx);
                }))
        });
        let panel = div()
            .id("phone-spawn-checkout")
            .driver_id(|| "phone-spawn-checkout".to_owned())
            .occlude()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(16.0))
            .pt(px(16.0))
            .pb(bottom + px(16.0))
            .rounded_t(px(14.0))
            .border_t_1()
            .border_color(gpui::rgb(t.line))
            .bg(gpui::rgb(t.raised))
            .child(
                div()
                    .driver_id(|| "phone-spawn-checkout-title".to_owned())
                    .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                    .child(title),
            )
            .child(
                div()
                    .driver_id(|| "phone-spawn-checkout-body".to_owned())
                    .child(message),
            )
            .children(notes.map(|note| muted(note, &t)))
            .children(buttons);
        let scrim = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(gpui::rgba(t.scrim))
            .occlude();
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .flex_col()
                .justify_end()
                .child(scrim)
                .child(panel),
        )
    }

    /// Opens the spawn page on its Target picker, as the shot example does;
    /// returns whether the form opened.
    pub fn open_spawn_target_for_shot(&mut self, cx: &mut Context<Self>) -> bool {
        let opened = self.open_spawn(cx);
        if opened {
            self.spawn_push(SpawnPage::Target, cx);
        }
        opened
    }

    /// Opens the spawn page with Advanced open and two env rows, the second
    /// named as a secret is, so its value is masked, as the shot example
    /// does; returns whether the form opened.
    pub fn open_spawn_advanced_for_shot(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.open_spawn(cx) {
            return false;
        }
        self.spawn_press(&Control::AdvancedToggle, false, cx);
        for (index, (key, value)) in [("RUST_LOG", "debug"), ("API_TOKEN", "tok-4f2a9c")]
            .into_iter()
            .enumerate()
        {
            self.spawn_press(&Control::EnvAdd, false, cx);
            self.spawn_field_edited(&Field::EnvKey(index), key, cx);
            self.spawn_field_edited(&Field::EnvValue(index), value, cx);
            if let Some(Some(input)) = ENV_SELECTORS
                .get(index)
                .map(|(selector, _)| self.spawn_field_input(selector))
            {
                input.update(cx, |input, cx| input.set_text(key.to_owned(), cx));
            }
        }
        true
    }

    /// Scrolls the spawn page's body to its end, as the shot example does
    /// once the page has drawn.
    pub fn scroll_spawn_to_end_for_shot(&mut self, cx: &mut Context<Self>) {
        if let Some(SpawnScreen::Form(inputs)) = &self.spawn_screen {
            let end = inputs.scroll.max_offset().y;
            inputs.scroll.set_offset(point(px(0.0), -end));
        }
        cx.notify();
    }
}

/// Sends each of `messages` to `host`, in order.
fn send_all(root: &RootView, host: &HostKey, messages: Vec<ClientMessage>) {
    for msg in messages {
        root.send_to(host, msg);
    }
}

/// `input` shows `text` and `placeholder`; the text is set only when it
/// differs, so the caret stays where the typing left it.
fn sync_phone_field(
    input: &Entity<TextInput>,
    text: &str,
    placeholder: String,
    cx: &mut Context<PhoneRoot>,
) {
    input.update(cx, |input, cx| {
        if input.text() != text {
            input.set_text(text.to_owned(), cx);
        }
        input.set_placeholder(placeholder, cx);
    });
}

/// The fields show what `form` holds at `now`: the branch and base with
/// their placeholders, the Target query, the agent's text fields as typed
/// where the form agrees, Extra arguments read-only where the host takes
/// none, and the env values, masked where they are secret.
fn sync_fields(inputs: &SpawnInputs, form: &SpawnForm, now: Instant, cx: &mut Context<PhoneRoot>) {
    sync_phone_field(
        &inputs.branch,
        form.branch(),
        form.branch_placeholder(now),
        cx,
    );
    sync_phone_field(&inputs.base, form.base(), form.default_base(), cx);
    let query = TARGET_QUERY_PLACEHOLDER.to_owned();
    sync_phone_field(&inputs.query, form.target_query(), query, cx);
    let args_read_only = !form.args_supported();
    inputs
        .args
        .update(cx, |input, cx| input.set_read_only(args_read_only, cx));
    let fields = form.option_fields();
    for option in &inputs.options {
        if let Some(field) = fields.iter().find(|field| field.id == option.id) {
            sync_option(&option.input, field, cx);
        }
    }
    for (index, (row, env)) in form.env_rows().iter().zip(&inputs.env).enumerate() {
        sync_phone_field(&env.value, &row.value, ENV_VALUE_PLACEHOLDER.to_owned(), cx);
        let masked = form.env_value_masked(index);
        env.value
            .update(cx, |input, cx| input.set_masked(masked, cx));
    }
}

/// An agent text field shows `field`'s value: typed text the form reads
/// the same, trimmed, stays as typed. A kind this client does not know
/// takes no typing.
fn sync_option(input: &Entity<TextInput>, field: &FieldView, cx: &mut Context<PhoneRoot>) {
    let Some((value, placeholder)) = text_field(field) else {
        return;
    };
    let read_only = field.disabled;
    input.update(cx, |input, cx| input.set_read_only(read_only, cx));
    let typed = input.read(cx).text().to_owned();
    let text = if typed.trim() == value { typed } else { value };
    sync_phone_field(input, &text, placeholder, cx);
}

/// The phone selector of the form's `control`: the desktop's, prefixed.
fn phone_selector(control: &Control) -> String {
    format!("phone-{}", control.selector())
}

/// The page's padded column.
fn padded() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .px(px(SIDE_PADDING))
        .py(px(12.0))
}

/// A labelled part of the form: the label over what follows.
fn section(label: impl Into<SharedString>, cx: &App) -> Div {
    div().flex().flex_col().gap(px(6.0)).child(
        div()
            .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
            .child(label.into()),
    )
}

/// A wrapping row of chips.
fn chips(children: Vec<AnyElement>) -> Div {
    div().flex().flex_wrap().gap(px(8.0)).children(children)
}

/// The weight every chip's label draws, selected or not: the outlined
/// weight, so a picked chip's fill shows the choice without its label
/// growing and moving the chips beside it.
fn chip_weight(cx: &App) -> FontWeight {
    crate::fonts::ui_weight(cx, FontWeight::NORMAL)
}

/// A button for `control`, filled while `selected`, dimmed and inert
/// unless `enabled`.
fn chip(
    control: &Control,
    label: impl Into<SharedString>,
    selected: bool,
    enabled: bool,
    cx: &mut Context<PhoneRoot>,
) -> Stateful<Div> {
    let kind = if selected {
        ButtonKind::Primary
    } else {
        ButtonKind::Outlined
    };
    let button = phone_button(&phone_selector(control), kind, cx)
        .font_weight(chip_weight(cx))
        .min_h(px(TOUCH_TARGET))
        .justify_center()
        .child(label.into());
    if !enabled {
        return button.opacity(DISABLED_OPACITY);
    }
    let control = control.clone();
    button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        this.spawn_press(&control, false, cx);
    }))
}

/// A full-width row for `control` with a check mark while `checked`.
fn check_row(
    control: &Control,
    label: impl Into<SharedString>,
    checked: bool,
    enabled: bool,
    cx: &mut Context<PhoneRoot>,
) -> Stateful<Div> {
    let mark = div()
        .flex_none()
        .w(px(20.0))
        .child(if checked { CHECK } else { "" });
    let row = phone_button(&phone_selector(control), ButtonKind::Outlined, cx)
        .min_h(px(TOUCH_TARGET))
        .w_full()
        .gap(px(8.0))
        .child(mark)
        .child(div().flex_1().min_w_0().child(label.into()));
    if !enabled {
        return row.opacity(DISABLED_OPACITY);
    }
    let control = control.clone();
    row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        this.spawn_press(&control, false, cx);
    }))
}

/// A row tagged `selector` showing `value` and a chevron, which pushes
/// `page`'s picker.
fn nav_row(
    selector: &str,
    value: String,
    page: SpawnPage,
    cx: &mut Context<PhoneRoot>,
) -> Stateful<Div> {
    phone_button(selector, ButtonKind::Outlined, cx)
        .min_h(px(TOUCH_TARGET))
        .w_full()
        .gap(px(8.0))
        .child(div().flex_1().min_w_0().truncate().child(value))
        .child(div().flex_none().child(CHEVRON))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.spawn_push(page, cx)))
}

/// A line in the warning colour.
fn warning(text: impl Into<SharedString>, t: &UiTheme) -> Div {
    div().text_color(gpui::rgb(t.warning)).child(text.into())
}

/// The Runtime row: the host's agents, then a plain shell.
fn runtime_row(form: &SpawnForm, cx: &mut Context<PhoneRoot>) -> Div {
    let buttons = form
        .runtimes()
        .into_iter()
        .map(|runtime| {
            let selected = runtime == form.runtime();
            let label = form.runtime_label(&runtime);
            chip(&Control::Runtime(runtime), label, selected, true, cx).into_any_element()
        })
        .collect();
    section(RUNTIME_LABEL, cx).child(chips(buttons))
}

/// The agent's fields placed at `placement`, in the descriptor's order.
fn agent_rows(
    form: &SpawnForm,
    inputs: &SpawnInputs,
    placement: SpawnPlacement,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> Vec<AnyElement> {
    form.option_fields()
        .iter()
        .filter(|view| view.placement == placement)
        .map(|view| agent_field(view, inputs, t, cx).into_any_element())
        .collect()
}

/// One agent field as its kind draws: a check row, a choice's chips, a text
/// field with a model's suggestions, or a kind this client cannot edit.
fn agent_field(
    view: &FieldView,
    inputs: &SpawnInputs,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> Div {
    let help = view.help.clone().map(|text| muted(text, t));
    let body = match &view.editor {
        FieldEditor::Toggle => {
            let control = Control::FieldToggle(view.id.clone());
            let checked = view.value == OptionValue::Bool(true);
            let row = check_row(&control, view.label.clone(), checked, !view.disabled, cx);
            return div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(row)
                .children(help);
        }
        FieldEditor::Choice { choices, .. } => chips(
            choices
                .iter()
                .map(|choice| {
                    let control = Control::FieldChoice {
                        field: view.id.clone(),
                        choice: choice.selector.clone(),
                    };
                    let selected = choice.value == view.value;
                    chip(&control, choice.label.clone(), selected, !view.disabled, cx)
                        .into_any_element()
                })
                .collect(),
        ),
        FieldEditor::Text { .. } => option_text(view, inputs, &[], t, cx),
        FieldEditor::Model { suggestions, .. } => option_text(view, inputs, suggestions, t, cx),
        FieldEditor::Unknown => div()
            .driver_id({
                let selector = phone_selector(&Control::FieldText(view.id.clone()));
                move || selector
            })
            .opacity(DISABLED_OPACITY)
            .child(muted(UPDATE_CLIENT, t)),
    };
    section(view.label.clone(), cx).child(body).children(help)
}

/// A text or model field's box, and a chip per suggestion under it.
fn option_text(
    view: &FieldView,
    inputs: &SpawnInputs,
    suggestions: &[String],
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> Div {
    let field = inputs
        .options
        .iter()
        .enumerate()
        .find(|(_, option)| option.id == view.id)
        .map(|(at, option)| match OPTION_SELECTORS.get(at) {
            Some(selector) => field_box(selector, &option.input, t, cx),
            None => field_box_plain(&format!("phone-spawn-opt-{at}"), &option.input, t, cx),
        });
    let suggestions: Vec<AnyElement> = suggestions
        .iter()
        .map(|value| {
            let control = Control::FieldSuggestion {
                field: view.id.clone(),
                value: value.clone(),
            };
            let selected = view.value == OptionValue::Text(value.clone());
            chip(&control, value.clone(), selected, !view.disabled, cx).into_any_element()
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .when(view.disabled, |row| row.opacity(DISABLED_OPACITY))
        .children(field)
        .when(!suggestions.is_empty(), |row| row.child(chips(suggestions)))
}

/// The worktree check, its mode, the existing pick, the branch, the base
/// and the preview: a repo's check leads, a workspace's branch does.
fn worktree_rows(
    form: &SpawnForm,
    now: Instant,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> Vec<AnyElement> {
    if !form.git_choices_shown() {
        return Vec::new();
    }
    let branch = (!form.pinning()).then(|| branch_row(form, now, t, cx).into_any_element());
    let mut worktree = vec![worktree_row(form, t, cx).into_any_element()];
    if form.use_worktree() {
        worktree.push(mode_row(form, cx).into_any_element());
    }
    if form.pinning() {
        worktree.push(existing_row(form, t, cx).into_any_element());
    }
    let mut base = Vec::new();
    if form.use_worktree() && !form.pinning() {
        base.push(base_row(form, t, cx).into_any_element());
        base.extend(preview_rows(form, t, cx));
    }
    if form.is_workspace() {
        branch.into_iter().chain(worktree).chain(base).collect()
    } else {
        worktree.into_iter().chain(branch).chain(base).collect()
    }
}

/// The Create a worktree check and what leaving it unchecked does.
fn worktree_row(form: &SpawnForm, t: &UiTheme, cx: &mut Context<PhoneRoot>) -> Div {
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
    let row = check_row(&Control::UseWorktree, text, form.use_worktree(), true, cx);
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(row)
        .child(muted(unchecked, t))
}

/// New worktree or Use existing.
fn mode_row(form: &SpawnForm, cx: &mut Context<PhoneRoot>) -> Div {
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
    .map(|(mode, text)| {
        let selected = form.mode() == mode;
        chip(&Control::Mode(mode), text, selected, true, cx).into_any_element()
    })
    .collect();
    section(label, cx).child(chips(buttons))
}

/// The Existing worktree row's label.
fn existing_label(form: &SpawnForm) -> &'static str {
    if form.is_workspace() {
        "Existing worktree group"
    } else {
        "Existing worktree"
    }
}

/// The Existing worktree row: the picked worktree, else the placeholder,
/// pushing its picker; the form's note and warning under it.
fn existing_row(form: &SpawnForm, t: &UiTheme, cx: &mut Context<PhoneRoot>) -> Div {
    let now = desktop::now_unix();
    let value = form
        .existing_options()
        .iter()
        .find(|option| form.existing_selected() == Some(option.key.as_str()))
        .map_or_else(
            || form.existing_placeholder().to_owned(),
            |option| option.label(now),
        );
    let row = nav_row("phone-spawn-existing", value, SpawnPage::Existing, cx);
    section(existing_label(form), cx)
        .child(row)
        .children(form.existing_note().map(|text| muted(text, t)))
        .children(form.existing_warning().map(|text| warning(text, t)))
}

/// The Existing worktree picker: a row per worktree; a pick returns to the
/// form.
fn existing_page(form: &SpawnForm, t: &UiTheme, cx: &mut Context<PhoneRoot>) -> Div {
    let now = desktop::now_unix();
    let rows: Vec<AnyElement> = form
        .existing_options()
        .iter()
        .map(|option| {
            let control = Control::Existing(option.key.clone());
            let checked = form.existing_selected() == Some(option.key.as_str());
            let mark = div()
                .flex_none()
                .w(px(20.0))
                .child(if checked { CHECK } else { "" });
            phone_button(&phone_selector(&control), ButtonKind::Outlined, cx)
                .min_h(px(TOUCH_TARGET))
                .w_full()
                .gap(px(8.0))
                .child(mark)
                .child(div().flex_1().min_w_0().child(option.label(now)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.spawn_press(&control, true, cx);
                }))
                .into_any_element()
        })
        .collect();
    let placeholder = rows.is_empty().then(|| {
        muted(form.existing_placeholder(), t)
            .driver_id(|| "phone-spawn-existing-placeholder".to_owned())
    });
    padded()
        .children(placeholder)
        .children(rows)
        .children(form.existing_note().map(|text| muted(text, t)))
        .children(form.existing_warning().map(|text| warning(text, t)))
}

/// The Branch row's label and its picker's title.
fn branch_label(form: &SpawnForm) -> &'static str {
    match (form.is_workspace(), form.use_worktree()) {
        (true, true) => "New worktree branch (same across all members)",
        (true, false) => "Branch (same across all members)",
        (false, true) => "New worktree branch",
        (false, false) => "Branch",
    }
}

/// The Branch row: the branch, else its placeholder, pushing its picker;
/// the wait for a suggested name under it.
fn branch_row(form: &SpawnForm, now: Instant, t: &UiTheme, cx: &mut Context<PhoneRoot>) -> Div {
    let value = if form.branch().is_empty() {
        form.branch_placeholder(now)
    } else {
        form.branch().to_owned()
    };
    let pending =
        (form.use_worktree() && form.suggestion_pending(now)).then(|| muted(SUGGESTING, t));
    section(branch_label(form), cx)
        .child(nav_row("phone-spawn-branch", value, SpawnPage::Branch, cx))
        .children(pending)
}

/// The Base row: the base, else the default one, pushing its picker; the
/// failed fetch's line under it.
fn base_row(form: &SpawnForm, t: &UiTheme, cx: &mut Context<PhoneRoot>) -> Div {
    let value = if form.base().is_empty() {
        form.default_base()
    } else {
        form.base().to_owned()
    };
    let failed = (form.fetch_failed() && !form.is_workspace()).then(|| muted(FETCH_FAILED, t));
    section(BASE_LABEL, cx)
        .child(nav_row("phone-spawn-base", value, SpawnPage::Base, cx))
        .children(failed)
}

/// A branch or base picker: its field over the rows its list offers; a
/// row's tap picks it and returns to the form.
fn list_page(
    form: &SpawnForm,
    list: ListField,
    input: &Entity<TextInput>,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> Div {
    let (selector, rows) = match list {
        ListField::Branch => (BRANCH_INPUT, "phone-spawn-branch-row"),
        _ => (BASE_INPUT, "phone-spawn-base-row"),
    };
    padded()
        .child(field_box(selector, input, t, cx))
        .children(list_rows(form, list, rows, t, cx))
}

/// `list`'s rows, tagged `{prefix}-{index}`, each with its detail.
fn list_rows(
    form: &SpawnForm,
    list: ListField,
    prefix: &str,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> Vec<AnyElement> {
    let current = form.current_branch();
    form.list_rows(list)
        .into_iter()
        .enumerate()
        .map(|(index, row)| {
            let is_current =
                matches!(&row, ComboRow::Branch(name) if Some(name.as_str()) == current);
            let tag = is_current.then(|| {
                let selector = format!("{prefix}-{index}-current");
                muted(CURRENT_TAG, t).driver_id(move || selector)
            });
            phone_button(&format!("{prefix}-{index}"), ButtonKind::Outlined, cx)
                .min_h(px(TOUCH_TARGET))
                .w_full()
                .gap(px(8.0))
                .child(div().flex_1().min_w_0().truncate().child(row.label()))
                .children(
                    row.detail()
                        .map(|detail| div().flex_none().child(detail.to_owned())),
                )
                .children(tag)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.spawn_pick_list(list, index, cx);
                }))
                .into_any_element()
        })
        .collect()
}

/// The Target picker: its search field over a group per host, an offline
/// host's dimmed and inert, or the line that nothing matches.
fn target_page(
    form: &SpawnForm,
    query: &Entity<TextInput>,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> Div {
    let groups = form.filtered_target_groups();
    let none = groups
        .iter()
        .all(|group| group.targets.is_empty() && !group.offline)
        .then(|| muted(NO_TARGET_MATCH, t));
    padded()
        .child(field_box(QUERY_INPUT, query, t, cx))
        .children(none)
        .children(groups.iter().map(|group| target_group(form, group, t, cx)))
}

/// One host's group: its name, then its targets or the line saying why it
/// has none.
fn target_group(
    form: &SpawnForm,
    group: &TargetGroup,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> AnyElement {
    let key = group.host.wire().unwrap_or("local").to_owned();
    let offline = group.offline.then(|| {
        let key = key.clone();
        div()
            .driver_id(move || format!("phone-spawn-group-{key}-offline"))
            .text_color(gpui::rgb(t.muted))
            .child(group.no_repos_note())
    });
    let rows: Vec<AnyElement> = group
        .targets
        .iter()
        .map(|target| target_row(form, target, cx).into_any_element())
        .collect();
    let empty = (rows.is_empty() && !group.offline).then(|| muted(group.no_repos_note(), t));
    section(group.label.clone(), cx)
        .driver_id(move || format!("phone-spawn-group-{key}"))
        .children(offline)
        .children(empty)
        .children(rows)
        .into_any_element()
}

/// A target's row: a tap picks it and returns to the form; dimmed and
/// inert when it cannot be picked.
fn target_row(form: &SpawnForm, target: &Target, cx: &mut Context<PhoneRoot>) -> Stateful<Div> {
    let control = Control::Target(target.clone());
    let checked = form.target() == target;
    let mark = div()
        .flex_none()
        .w(px(20.0))
        .child(if checked { CHECK } else { "" });
    let row = phone_button(&phone_selector(&control), ButtonKind::Outlined, cx)
        .min_h(px(TOUCH_TARGET))
        .w_full()
        .gap(px(8.0))
        .child(mark)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(form.target_label(target)),
        );
    if !form.target_enabled(target) {
        return row.opacity(DISABLED_OPACITY);
    }
    row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        this.spawn_press(&control, true, cx);
    }))
}

/// What follows the base row: a repo's staleness warning, a workspace's
/// Preview button and members, and the collision with its choice.
fn preview_rows(form: &SpawnForm, t: &UiTheme, cx: &mut Context<PhoneRoot>) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    if form.is_workspace() {
        let enabled = form.preview_enabled();
        let button = chip(&Control::Preview, PREVIEW_LABEL, false, enabled, cx);
        rows.push(div().flex().child(button).into_any_element());
        let (branch, base) = (form.branch(), form.default_base());
        rows.extend(form.preview_members().iter().map(|member| {
            let row = member_row(member, branch, &base);
            let badges: Vec<String> = row.badges.into_iter().map(|(text, _)| text).collect();
            let lines = [row.repo, row.branch, badges.join(" · "), row.path];
            div()
                .flex()
                .flex_col()
                .children(
                    PREVIEW_HEADERS
                        .iter()
                        .zip(lines)
                        .map(|(header, line)| div().child(format!("{header}: {line}"))),
                )
                .into_any_element()
        }));
    } else if let Some(text) = form.preview_members().first().and_then(staleness_notice) {
        rows.push(
            warning(text, t)
                .driver_id(|| "phone-spawn-base-stale".to_owned())
                .into_any_element(),
        );
    }
    if let Some(notice) = form.collision().and_then(collision_notice) {
        let choices: Vec<AnyElement> = [
            (ReuseChoice::Reuse, notice.reuse_label),
            (ReuseChoice::Recreate, crate::spawn_preview::RECREATE_LABEL),
        ]
        .into_iter()
        .map(|(choice, label)| {
            let checked = form.reuse_choice() == choice;
            check_row(&Control::Reuse(choice), label, checked, true, cx).into_any_element()
        })
        .collect();
        let note = if notice.danger {
            div()
                .text_color(gpui::rgb(t.danger))
                .child(notice.recreate_note)
        } else {
            muted(notice.recreate_note, t)
        };
        rows.push(
            div()
                .driver_id(|| "phone-spawn-collision".to_owned())
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(warning(notice.headline.clone(), t))
                .children(choices)
                .child(muted(crate::spawn_preview::REUSE_NOTE, t))
                .child(note)
                .into_any_element(),
        );
    }
    rows
}

/// The Advanced toggle and, while open, the agent's Advanced fields, Extra
/// arguments and the env rows.
fn advanced_section(
    form: &SpawnForm,
    inputs: &SpawnInputs,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> Div {
    let open = form.advanced_open();
    let toggle = check_row(&Control::AdvancedToggle, ADVANCED_LABEL, open, true, cx);
    let section = div().flex().flex_col().gap(px(16.0)).child(toggle);
    if !open {
        return section;
    }
    section
        .children(agent_rows(form, inputs, SpawnPlacement::Advanced, t, cx))
        .children(args_field(form, &inputs.args, t, cx))
        .child(env_section(form, inputs, t, cx))
}

/// Extra arguments, with its note and help, for an agent; `None` for a
/// plain shell. Read-only where the host takes none.
fn args_field(
    form: &SpawnForm,
    input: &Entity<TextInput>,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> Option<Div> {
    if !form.args_shown() {
        return None;
    }
    let note = form.args_note().map(|note| {
        let color = if note.blocks_spawn() {
            t.warning
        } else {
            t.muted
        };
        div()
            .driver_id(|| "phone-spawn-args-note".to_owned())
            .text_color(gpui::rgb(color))
            .child(note.text())
    });
    let field = field_box(ARGS_INPUT, input, t, cx)
        .when(!form.args_supported(), |field| field.opacity(0.5));
    Some(
        section(ARGS_LABEL, cx)
            .child(field)
            .children(note)
            .child(muted(ARGS_HELP, t)),
    )
}

/// The env rows, the empty line, Add and the section's note.
fn env_section(
    form: &SpawnForm,
    inputs: &SpawnInputs,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> Div {
    let rows: Vec<AnyElement> = inputs
        .env
        .iter()
        .enumerate()
        .map(|(index, row)| env_row(form, index, row, t, cx))
        .collect();
    let empty = rows.is_empty().then(|| muted(NO_ENV, t));
    let dropped = form
        .env_section_note()
        .map(|text| muted(text.to_owned(), t));
    let add = chip(&Control::EnvAdd, ADD_ENV_LABEL, false, true, cx);
    section(ENV_LABEL, cx)
        .children(dropped)
        .children(empty)
        .children(rows)
        .child(div().flex().child(add))
}

/// Env row `index`: its key field, its value (a saved secret's tag, or the
/// value field with the names it offers), its buttons, its problem and note.
fn env_row(
    form: &SpawnForm,
    index: usize,
    row: &EnvInputs,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> AnyElement {
    let (key_selector, value_selector) = ENV_SELECTORS.get(index).copied().unzip();
    let key = match key_selector {
        Some(selector) => field_box(selector, &row.key, t, cx),
        None => field_box_plain(&format!("phone-spawn-env-{index}-key"), &row.key, t, cx),
    };
    let saved = form
        .env_rows()
        .get(index)
        .is_some_and(crate::spawn_form::EnvRow::is_saved_secret);
    let value = if saved {
        muted(SAVED_SECRET, t).driver_id(move || format!("phone-spawn-env-{index}-saved"))
    } else {
        match value_selector {
            Some(selector) => field_box(selector, &row.value, t, cx),
            None => field_box_plain(&format!("phone-spawn-env-{index}-value"), &row.value, t, cx),
        }
    };
    let list = ListField::EnvValue(index);
    let names = if form.list_shown(list) {
        list_rows(form, list, &format!("phone-spawn-env-{index}-name"), t, cx)
    } else {
        Vec::new()
    };
    let problem = form
        .env_problem(index)
        .map(|problem| warning(problem.message(), t));
    let note = form.env_row_note(index).map(|note| {
        let color = if note.is_warning() {
            t.warning
        } else {
            t.muted
        };
        div().text_color(gpui::rgb(color)).child(note.text())
    });
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(key)
        .child(value)
        .children(names)
        .child(chips(env_buttons(form, index, saved, cx)))
        .children(problem)
        .children(note)
        .into_any_element()
}

/// Env row `index`'s buttons: Replace on a saved secret, else Show / Hide
/// and Secret where they show; then Remove.
fn env_buttons(
    form: &SpawnForm,
    index: usize,
    saved: bool,
    cx: &mut Context<PhoneRoot>,
) -> Vec<AnyElement> {
    let mut buttons = Vec::new();
    if saved {
        let replace = chip(&Control::EnvReplace(index), REPLACE_SECRET, false, true, cx);
        buttons.push(replace.into_any_element());
    }
    if !saved && form.env_reveal_shown(index) {
        let label = if form.env_revealed(index) {
            HIDE_SECRET
        } else {
            SHOW_SECRET
        };
        buttons.push(chip(&Control::EnvReveal(index), label, false, true, cx).into_any_element());
    }
    if !saved && form.env_secret_shown(index) {
        let checked = form.env_rows().get(index).is_some_and(|row| row.secret);
        let secret = chip(&Control::EnvSecret(index), SECRET_TOGGLE, checked, true, cx);
        buttons.push(secret.into_any_element());
    }
    let remove = chip(
        &Control::EnvRemove(index),
        REMOVE_ENV_LABEL,
        false,
        true,
        cx,
    );
    buttons.push(remove.into_any_element());
    buttons
}
