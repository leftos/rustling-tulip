//! The Settings › Accounts page: the saved accounts of the host Settings
//! shows (`settings_host`), one row each with Switch, the alias field, Up
//! and Down and Remove (a refused sign-in's row with Log in again first),
//! then Add current login, Log in a new account and
//! its Cancel, the running login's status line, the auto-switch block, and
//! the sessions block where the host reports its setting.
//! The alias fields, Up and Down and those two blocks' values wait
//! for OK or Apply, which sends them all at once (each with its own request
//! id, outside the page's one-write slot), and Cancel, the close button
//! and Escape discard them. The action buttons (Switch, Remove behind its
//! confirm, Add current login, Log in and Cancel login) act at once through
//! [`RootView::send_account_write`] and wait while one of their writes is
//! pending, as do the alias fields and Up and Down; the page shows what the
//! next `Accounts` or `AccountsUpdated` carries. The texts and the rows' actions live in [`crate::accounts`];
//! this module only draws them and forwards presses.

use chrono::Utc;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FocusHandle, Focusable as _, FontWeight,
    Keystroke, Stateful, Subscription, Window, div, prelude::*, px, relative,
};
use protocol::{
    AccountSnapshot, AutoSwitchState, AutoSwitchStrategy, ClientMessage, ConnectionOrigin,
    FEATURE_ACCOUNT_SPEND_CREDITS, FEATURE_ACCOUNTS,
};

use crate::accounts::sign_in::{
    RowButton, RowLogin, busy_tip, login_live, page_status, row_button, row_login,
};
use crate::accounts::{
    self, AliasChange, Level, Removal, Row, RowActions, SWITCH_FIRST, Tag, WriteAction,
};
use crate::accounts_view::{line_text, text_line_view};
use crate::buttons::{Layer, field_frame};
use crate::driver_id::DriverId as _;
use crate::fonts::{ui_px, ui_text_size, ui_weight, ui_weight_shift};
use crate::notice_view::modal_panel;
use crate::section::section;
use crate::session_menu::{backdrop, dialog_button, dialog_look};
use crate::settings_view::{
    AutoRule, HostPending, RowLock, SettingsControl, SettingsTab, ToggleState, choice_row, hint,
    input_frame, intern, settings_button, toggle,
};
use crate::spawn_view::{DISABLED_OPACITY, field};
use crate::target::HostKey;
use crate::text_input::{TextChanged, TextInput, TextInputEvent};
use crate::ui_theme::{UiTheme, theme};
use crate::{RootView, tagged_text, tooltip};

/// Why an admin control is disabled on any host but this machine.
const REMOTE_ORIGIN_TIP: &str = "Only on the machine running the daemon";
/// The auto-switch block's note while the host reports no engine.
const AUTO_MISSING: &str = "Auto-switch is not available on this host";
const AUTO_TOGGLE_LABEL: &str = "Switch accounts automatically";
const ADD_LOGIN_LABEL: &str = "Add current login";
const LOG_IN_LABEL: &str = "Log in a new account…";
const CANCEL_LOGIN_LABEL: &str = "Cancel login";
const UP_LABEL: &str = "Up";
const DOWN_LABEL: &str = "Down";
const REMOVE_LABEL: &str = "Remove";
/// A refused sign-in's row button, which starts a login.
const RELOGIN_LABEL: &str = "Log in again";
/// The narrowest a row's usage column gets, in px: its controls give way
/// first.
const INFO_MIN_WIDTH: f32 = 320.0;
/// The narrowest a row bar gets, in px, as it gives its room to the reset
/// text in a narrow usage column.
const ROW_BAR_MIN_WIDTH: f32 = 60.0;
/// A row's checkbox allowing the auto-switch to spend its prepaid credits,
/// and its tooltip while it is live.
const SPEND_CREDITS_LABEL: &str = "May spend credits";
const SPEND_CREDITS_TIP: &str =
    "Let auto-switch use this account's prepaid credits once every account is used up";
/// What the Remove confirm says removing a saved login does.
const REMOVE_CONFIRM_BODY: &str =
    "Its saved login is deleted from this computer. You can add it again by logging in.";
/// The section headings.
const TABLE_SECTION: &str = "Accounts";
const AUTO_SECTION: &str = "Auto-switch";
const SESSIONS_SECTION: &str = "Sessions";
const CONTINUE_LABEL: &str = "Continue sessions on another account without asking";
const CONTINUE_HINT: &str = "Normally a session started on one account stops and asks before it goes on \
     under another. With this on it goes on by itself, and the new account gets the conversation's \
     history. Applies to sessions started after you turn it on.";
/// An alias field's width, in px: an input's width, fixed so the rows line up.
const ALIAS_WIDTH: f32 = 160.0;
/// A row bar's size, in px.
const ROW_BAR: (f32, f32) = (120.0, 6.0);
/// The opacity of a row out of rotation or signed out.
const DIM_ROW: f32 = 0.6;

/// A control of the Accounts page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccountsControl {
    /// A row's Log in again button.
    Relogin(u32),
    /// The Cancel login button in a row's Log in again place while the login
    /// its press started runs.
    ReloginCancel(u32),
    Switch(u32),
    Alias(u32),
    Up(u32),
    Down(u32),
    Remove(u32),
    /// A row's May spend credits checkbox.
    SpendCredits(u32),
    AddLogin,
    LogIn,
    CancelLogin,
    AutoSwitch,
    ThresholdDown,
    ThresholdUp,
    HysteresisDown,
    HysteresisUp,
    /// A Cooldown segment, in seconds.
    Cooldown(u64),
    Strategy(AutoSwitchStrategy),
    /// A Forecast window segment, in minutes.
    Window(u32),
    /// The sessions block's toggle.
    ContinueSessions,
}

impl AccountsControl {
    /// The control's selector: `settings-accounts-…`, a row's ending in its
    /// account's number.
    pub(crate) fn selector_text(self) -> String {
        let part = match self {
            Self::Relogin(n) => format!("relogin-{n}"),
            Self::ReloginCancel(n) => format!("relogin-cancel-{n}"),
            Self::Switch(n) => format!("switch-{n}"),
            Self::Alias(n) => format!("alias-{n}"),
            Self::Up(n) => format!("up-{n}"),
            Self::Down(n) => format!("down-{n}"),
            Self::Remove(n) => format!("remove-{n}"),
            Self::SpendCredits(n) => format!("spend-credits-{n}"),
            Self::AddLogin => "add-login".to_owned(),
            Self::LogIn => "login".to_owned(),
            Self::CancelLogin => "cancel-login".to_owned(),
            Self::AutoSwitch => "auto".to_owned(),
            Self::ThresholdDown => "threshold-down".to_owned(),
            Self::ThresholdUp => "threshold-up".to_owned(),
            Self::HysteresisDown => "hysteresis-down".to_owned(),
            Self::HysteresisUp => "hysteresis-up".to_owned(),
            Self::Cooldown(secs) => format!("cooldown-{secs}"),
            Self::Strategy(AutoSwitchStrategy::Best) => "strategy-best".to_owned(),
            Self::Strategy(AutoSwitchStrategy::ConsumeFirst) => "strategy-consume-first".to_owned(),
            Self::Strategy(AutoSwitchStrategy::Unknown) => "strategy-unknown".to_owned(),
            Self::Window(minutes) => format!("window-{minutes}"),
            Self::ContinueSessions => "continue-sessions".to_owned(),
        };
        format!("settings-accounts-{part}")
    }

    /// The Settings control it is.
    pub(crate) fn control(self) -> SettingsControl {
        SettingsControl::Accounts {
            control: self,
            selector: intern(self.selector_text()),
        }
    }

    /// Whether it is an admin control, which every host but this machine
    /// disables.
    const fn admin(self) -> bool {
        matches!(
            self,
            Self::Relogin(_)
                | Self::ReloginCancel(_)
                | Self::Alias(_)
                | Self::Up(_)
                | Self::Down(_)
                | Self::Remove(_)
                | Self::SpendCredits(_)
                | Self::AddLogin
                | Self::LogIn
                | Self::CancelLogin
        )
    }
}

/// A button of the Remove confirm, in Tab order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoveButton {
    Cancel,
    Remove,
}

impl RemoveButton {
    pub(crate) const ALL: [Self; 2] = [Self::Cancel, Self::Remove];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Cancel => "Cancel",
            Self::Remove => REMOVE_LABEL,
        }
    }

    pub(crate) const fn selector(self) -> &'static str {
        match self {
            Self::Cancel => "account-remove-confirm-cancel",
            Self::Remove => "account-remove-confirm-remove",
        }
    }

    const fn other(self) -> Self {
        match self {
            Self::Cancel => Self::Remove,
            Self::Remove => Self::Cancel,
        }
    }
}

/// The open Remove confirm: the account it would remove, the name its title
/// shows, and the button with the keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoveConfirm {
    number: u32,
    label: String,
    focused: RemoveButton,
}

impl RemoveConfirm {
    /// The confirm for account `number`, shown as `label`: its alias, else
    /// its email. Cancel has the keyboard when it opens.
    pub(crate) fn open(number: u32, label: String) -> Self {
        Self {
            number,
            label,
            focused: RemoveButton::Cancel,
        }
    }

    /// `Remove {label}?`
    pub(crate) fn title(&self) -> String {
        format!("Remove {}?", self.label)
    }

    pub(crate) const fn number(&self) -> u32 {
        self.number
    }

    pub(crate) const fn focused(&self) -> RemoveButton {
        self.focused
    }

    /// A key while the confirm is open; returns the button it presses. Esc
    /// presses Cancel, Enter the focused button, and Tab or Shift+Tab moves
    /// the focus to the other button.
    fn key(&mut self, key: &str) -> Option<RemoveButton> {
        match key {
            "escape" => Some(RemoveButton::Cancel),
            "enter" => Some(self.focused),
            "tab" => {
                self.focused = self.focused.other();
                None
            }
            _ => None,
        }
    }

    /// A press of `pressed`, with `writing` saying an account write is
    /// pending: the account whose removal Remove sends, or nothing. Remove
    /// waits for the pending write, which leaves the confirm open and its
    /// Remove disabled until the write's answer arrives; Cancel is the
    /// caller's to close.
    pub(crate) fn press(&mut self, pressed: RemoveButton, writing: bool) -> Option<u32> {
        match pressed {
            RemoveButton::Cancel => None,
            RemoveButton::Remove if writing => None,
            RemoveButton::Remove => Some(self.number),
        }
    }
}

/// One account's alias field and the alias it last showed from the host.
pub(crate) struct AliasField {
    number: u32,
    input: Entity<TextInput>,
    focus: FocusHandle,
    /// The host's alias the field was last set to.
    base: String,
    /// The field's text, kept as it changes.
    draft: String,
    /// The request id and text of the alias Apply sent from the field,
    /// while that write is unanswered: the field keeps showing the text,
    /// which reads as unedited.
    applied: Option<(String, String)>,
    _subscriptions: Vec<Subscription>,
}

/// The Accounts page's alias fields, one per account it lists.
#[derive(Default)]
pub(crate) struct AliasFields(Vec<AliasField>);

impl std::fmt::Debug for AliasFields {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|field| (field.number, &field.base)))
            .finish()
    }
}

impl AliasFields {
    fn get(&self, number: u32) -> Option<&AliasField> {
        self.0.iter().find(|field| field.number == number)
    }

    fn get_mut(&mut self, number: u32) -> Option<&mut AliasField> {
        self.0.iter_mut().find(|field| field.number == number)
    }
}

/// What every control of the page is drawn with.
#[derive(Clone, Copy)]
struct Page {
    /// An account write is pending.
    writing: bool,
    /// The admin controls are locked: the host is not this machine, or its
    /// daemon calls this connection remote.
    locked: bool,
    /// The host lists the spend-credits feature, so each signed-in row
    /// offers its May spend credits checkbox.
    spend: bool,
    focused: Option<SettingsControl>,
}

/// A −/+ stepper row: its label, the value shown and the selector it is
/// tagged with, and each end with whether its step stays in bounds.
struct Stepper {
    label: &'static str,
    value: String,
    selector: &'static str,
    down: (AccountsControl, bool),
    up: (AccountsControl, bool),
}

impl RootView {
    /// Whether Settings offers the Accounts tab: while the connection to
    /// the host Settings shows lists the feature.
    pub(crate) fn accounts_tab_offered(&self) -> bool {
        self.conn_of(&self.settings_host)
            .is_some_and(|conn| conn.supports(FEATURE_ACCOUNTS))
    }

    /// Whether the rows offer May spend credits: while the connection to
    /// the host Settings shows lists the spend-credits feature.
    fn accounts_spend_offered(&self) -> bool {
        self.conn_of(&self.settings_host)
            .is_some_and(|conn| conn.supports(FEATURE_ACCOUNT_SPEND_CREDITS))
    }

    /// Whether the admin controls are disabled: on any host but this
    /// machine (the Local key on a local target), and on this machine when
    /// its daemon calls this connection remote.
    pub(crate) fn accounts_admin_locked(&self) -> bool {
        !self.is_this_machine(&self.settings_host)
            || self
                .conn_of(&self.settings_host)
                .and_then(crate::connection::Connection::origin)
                == Some(ConnectionOrigin::Remote)
    }

    /// Settings moved to another host: the alias fields, and any edit they
    /// hold, belong to the host they were built for and go, and so does an
    /// open Remove confirm.
    pub(crate) fn drop_account_alias_fields(&mut self) {
        self.settings_pending.account_aliases = AliasFields::default();
        self.settings_pending.remove_confirm = None;
    }

    /// The Accounts tab was selected, or Settings moved to another host
    /// while it shows: the host Settings shows is asked for its list, as
    /// the popover does, the alias fields are built, and a Remove confirm
    /// left from an earlier visit goes.
    pub(crate) fn on_accounts_tab_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.settings_host.clone();
        self.ask_accounts_if_listed(&host);
        self.hold_account_alias_fields(window, cx);
        self.settings_pending.remove_confirm = None;
    }

    /// While the Accounts tab shows: one alias field per account listed,
    /// each settled against its host alias by [`Self::settle_alias_field`].
    pub(crate) fn hold_account_alias_fields(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_tab != SettingsTab::Accounts {
            return;
        }
        let host = self.settings_host.clone();
        let listed: Vec<(u32, String, String)> = self
            .accounts
            .accounts(&host)
            .iter()
            .map(|account| {
                (
                    account.number,
                    account.alias.clone().unwrap_or_default(),
                    account.email.clone(),
                )
            })
            .collect();
        let writing = self.accounts.writing(&host);
        let fields = &mut self.settings_pending.account_aliases.0;
        fields.retain(|field| listed.iter().any(|(number, ..)| *number == field.number));
        for (number, alias, email) in listed {
            if let Some(field) = self.settings_pending.account_aliases.get_mut(number) {
                Self::settle_alias_field(field, alias, &self.accounts, &host, cx);
                // While a write is pending the field takes no edits, and
                // keeps the keyboard if it has it.
                field
                    .input
                    .update(cx, |input, cx| input.set_read_only(writing, cx));
                continue;
            }
            let field = Self::new_alias_field(number, alias, email, window, cx);
            field
                .input
                .update(cx, |input, cx| input.set_read_only(writing, cx));
            self.settings_pending.account_aliases.0.push(field);
            // The frame drawn before the field was built takes no keys.
            cx.notify();
        }
    }

    /// Account `number`'s alias field showing `alias`, its placeholder
    /// `email`: a draft that waits for OK or Apply. Enter and leaving it
    /// send nothing; Esc is Cancel.
    fn new_alias_field(
        number: u32,
        alias: String,
        email: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AliasField {
        let input = cx.new(|cx| TextInput::new(alias.clone(), email, cx));
        let focus = input.read(cx).focus_handle(cx);
        let keys = Self::subscribe_in_window(
            window,
            cx,
            &input,
            |this, _, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::Cancel) {
                    this.close_appearance_editor(window, cx);
                }
            },
        );
        let edits = cx.subscribe(&input, move |this, input, _: &TextChanged, cx| {
            let text = input.read(cx).text().to_owned();
            if let Some(field) = this
                .settings_pending
                .account_aliases
                .0
                .iter_mut()
                .find(|field| field.number == number)
            {
                field.draft = text;
            }
            cx.notify();
        });
        AliasField {
            number,
            input,
            focus,
            base: alias.clone(),
            draft: alias,
            applied: None,
            _subscriptions: vec![keys, edits],
        }
    }

    /// `field` against its account's host `alias` on `host`, whose writes
    /// `state` tracks. A field holding an edit keeps it. An alias Apply sent
    /// keeps showing while its write is unanswered; once the host reports
    /// it, it is the field's base; once refused, the field keeps the text,
    /// which reads as edited again. An untouched field takes the host's
    /// alias, so a rename made elsewhere shows.
    fn settle_alias_field(
        field: &mut AliasField,
        alias: String,
        state: &accounts::AccountsState,
        host: &HostKey,
        cx: &mut Context<Self>,
    ) {
        if let Some((id, text)) = field.applied.take() {
            if alias == text {
                field.base = alias;
                return;
            }
            if state.applied_pending(host, &id) {
                field.applied = Some((id, text));
                return;
            }
            // Refused, or typed over since: the text is an edit again.
            if state.applied_refused(host, &id) || field.draft != text {
                return;
            }
        } else if field.base == alias || Self::alias_edit(field).is_some() {
            return;
        }
        field.base.clone_from(&alias);
        field.draft.clone_from(&alias);
        field
            .input
            .update(cx, |input, cx| input.set_text(alias, cx));
    }

    /// The edit `field` holds: its draft against the alias Apply sent from
    /// it while that is unanswered, else the alias it was last set to from
    /// the host, so a rename made elsewhere is never undone by a field the
    /// user did not touch.
    fn alias_edit(field: &AliasField) -> Option<AliasChange> {
        let base = field.applied.as_ref().map_or(&field.base, |(_, text)| text);
        accounts::alias_change(Some(base), &field.draft)
    }

    /// The alias fields of accounts the host Settings shows still lists
    /// that hold an edit Apply would send, with the text each sends; none
    /// while the admin controls are locked (any host but this machine).
    fn account_alias_drafts(&self) -> Vec<(u32, AliasChange, String)> {
        if self.accounts_admin_locked() {
            return Vec::new();
        }
        let list = self.accounts.accounts(&self.settings_host);
        self.settings_pending
            .account_aliases
            .0
            .iter()
            .filter(|field| list.iter().any(|account| account.number == field.number))
            .filter_map(|field| Some((field.number, Self::alias_edit(field)?, field.draft.clone())))
            .collect()
    }

    /// How many alias fields hold an edit Apply would send.
    pub(crate) fn account_alias_edits(&self) -> usize {
        self.account_alias_drafts().len()
    }

    /// Apply on the Accounts page: every edited alias field of a listed
    /// account sends its alias to the host Settings shows, a blank one
    /// clearing it, and shows it, unedited, until the write is answered.
    pub(crate) fn apply_account_aliases(&mut self, cx: &mut Context<Self>) {
        let host = self.settings_host.clone();
        for (number, change, text) in self.account_alias_drafts() {
            let alias = change.alias();
            let id = self.send_applied_account_write(&host, |request_id| {
                ClientMessage::SetAccountAlias {
                    number,
                    alias,
                    request_id,
                }
            });
            if let Some(field) = self.settings_pending.account_aliases.get_mut(number) {
                field.applied = Some((id, text));
            }
        }
        cx.notify();
    }

    /// The order Apply sends `host` for the `held` order: the held order
    /// over the daemon's current list, as the rows show it, or `None` when
    /// that is the daemon's own order.
    fn account_order_to_send(&self, host: &HostKey, held: &[u32]) -> Option<Vec<u32>> {
        let list = self.accounts.accounts(host);
        let shown: Vec<u32> = in_held_order(list, held)
            .iter()
            .map(|account| account.number)
            .collect();
        let daemon: Vec<u32> = list.iter().map(|account| account.number).collect();
        (shown != daemon).then_some(shown)
    }

    /// Whether `host`'s held order would send an order on Apply.
    pub(crate) fn account_order_pending(&self, host: &HostKey) -> bool {
        self.settings_pending
            .host(host)
            .iter()
            .any(|value| match value {
                HostPending::AccountOrder(order) => {
                    self.account_order_to_send(host, order).is_some()
                }
                _ => false,
            })
    }

    /// `host`'s accounts as the page shows them: the daemon's list in the
    /// order Up and Down hold, when they hold one.
    pub(crate) fn shown_accounts(&self, host: &HostKey) -> Vec<AccountSnapshot> {
        let list = self.accounts.accounts(host);
        let held = self
            .settings_pending
            .host(host)
            .iter()
            .find_map(|value| match value {
                HostPending::AccountOrder(order) => Some(order),
                _ => None,
            });
        match held {
            Some(order) => in_held_order(list, order),
            None => list.to_vec(),
        }
    }

    /// Up or Down on account `number`'s row: the shown order with it moved
    /// one place, held for Apply; the daemon's order holds nothing. Nothing
    /// while the page's own write is pending.
    fn hold_moved_order(&mut self, number: u32, up: bool, cx: &mut Context<Self>) {
        let host = self.settings_host.clone();
        if self.accounts.writing(&host) {
            return;
        }
        let Some(order) = accounts::moved_order(&self.shown_accounts(&host), number, up) else {
            return;
        };
        let saved = self
            .accounts
            .accounts(&host)
            .iter()
            .map(|account| account.number)
            .collect();
        self.settings_pending.set_host(
            &host,
            HostPending::AccountOrder(order),
            Some(&HostPending::AccountOrder(saved)),
        );
        cx.notify();
    }

    /// `host`'s auto-switch state as the page shows it: the daemon's, with
    /// every value the page holds for Apply over it.
    pub(crate) fn shown_auto(&self, host: &HostKey) -> Option<AutoSwitchState> {
        let mut auto = self.accounts.auto(host)?.clone();
        for value in self.settings_pending.host(host) {
            held_over(&mut auto, value);
        }
        Some(auto)
    }

    /// Apply reaching `host`'s held Accounts page values: the order in one
    /// `SetAccountOrder`, the toggle and threshold in one `SetAutoSwitch`,
    /// and every rule in one `SetAutoSwitchRules`, each only when held.
    pub(crate) fn apply_account_values(&mut self, host: &HostKey, values: Vec<HostPending>) {
        let held = HeldAccountValues::of(values);
        let order = held
            .order
            .as_deref()
            .and_then(|order| self.account_order_to_send(host, order));
        if let Some(order) = order {
            self.send_applied_account_write(host, |request_id| ClientMessage::SetAccountOrder {
                order,
                request_id,
            });
        }
        if held.enabled.is_some() || held.threshold_pct.is_some() {
            self.send_applied_account_write(host, |request_id| ClientMessage::SetAutoSwitch {
                enabled: held.enabled,
                threshold_pct: held.threshold_pct,
                request_id,
            });
        }
        let rules = held.rules;
        if rules != Rules::default() {
            self.send_applied_account_write(host, |request_id| ClientMessage::SetAutoSwitchRules {
                hysteresis_pct: rules.hysteresis_pct,
                cooldown_secs: rules.cooldown_secs,
                strategy: rules.strategy,
                rate_window_minutes: rules.rate_window_minutes,
                continue_across_accounts: rules.continue_across_accounts,
                request_id,
            });
        }
    }

    /// Sends `host` the account write `message` as a send of Apply: its own
    /// request id, recorded so the page's list takes its answer and OK
    /// waits for it, outside the page's one-write slot. Returns the id.
    pub(crate) fn send_applied_account_write(
        &mut self,
        host: &HostKey,
        message: impl FnOnce(Option<String>) -> ClientMessage,
    ) -> String {
        let request_id = crate::new_request_id();
        self.accounts.sent_applied(host, request_id.clone());
        self.send_setting(host, message(Some(request_id.clone())));
        request_id
    }

    /// The text account `number`'s alias field shows, once built.
    #[must_use]
    pub fn settings_account_alias(&self, number: u32, cx: &App) -> Option<String> {
        self.settings_pending
            .account_aliases
            .get(number)
            .map(|field| field.input.read(cx).text().to_owned())
    }

    /// Whether an alias field of the shown Accounts page has the keyboard.
    pub(crate) fn account_alias_focused(&self, window: &Window) -> bool {
        self.settings_tab == SettingsTab::Accounts
            && self
                .settings_pending
                .account_aliases
                .0
                .iter()
                .any(|field| field.focus.is_focused(window))
    }

    /// Account `number`'s alias field's focus, once built.
    pub(crate) fn alias_focus(&self, number: u32) -> Option<FocusHandle> {
        self.settings_pending
            .account_aliases
            .get(number)
            .map(|field| field.focus.clone())
    }

    /// The page's controls in drawing order; with `live_only`, only those
    /// that take input now. An alias field stays in the ring through a
    /// pending write, read-only, so the keyboard is not pulled from it.
    pub(crate) fn accounts_controls(&self, live_only: bool) -> Vec<SettingsControl> {
        let host = self.settings_host.clone();
        let writing = self.accounts.writing(&host);
        let locked = self.accounts_admin_locked();
        let switching = self.accounts.switching(&host);
        let running = self.accounts.login_running(&host);
        let list = self.shown_accounts(&host);
        let now = Utc::now();
        let admin = !writing && !locked;
        let spend = self.accounts_spend_offered();
        let page = Page {
            writing,
            locked,
            spend,
            focused: None,
        };
        let mut controls: Vec<(AccountsControl, bool)> = Vec::new();
        let rows = accounts::rows(&list, switching, writing, now, &Utc);
        for (index, row) in rows.iter().enumerate() {
            let actions = accounts::row_actions(row, index, list.len());
            let login = self.row_login_of(row.number);
            controls.extend(row_control_list(row, actions, page, running, &login));
        }
        controls.push((AccountsControl::AddLogin, admin));
        controls.push((AccountsControl::LogIn, admin && !running));
        if running {
            controls.push((AccountsControl::CancelLogin, admin));
        }
        if let Some(auto) = self.shown_auto(&host) {
            // The block holds its values for Apply, so it never waits for
            // the page's own write.
            let live = true;
            let threshold = |up| accounts::threshold_step(auto.threshold_pct, up).is_some();
            let hysteresis = |up| accounts::hysteresis_step(auto.hysteresis_pct, up).is_some();
            controls.extend([
                (AccountsControl::AutoSwitch, live),
                (AccountsControl::ThresholdDown, live && threshold(false)),
                (AccountsControl::ThresholdUp, live && threshold(true)),
                (AccountsControl::HysteresisDown, live && hysteresis(false)),
                (AccountsControl::HysteresisUp, live && hysteresis(true)),
            ]);
            controls.extend(
                accounts::cooldown_segments(auto.cooldown_secs)
                    .into_iter()
                    .map(|segment| (AccountsControl::Cooldown(segment.value), live)),
            );
            controls.extend(
                accounts::strategy_segments(auto.strategy)
                    .into_iter()
                    .map(|segment| (AccountsControl::Strategy(segment.value), live)),
            );
            controls.extend(
                accounts::window_segments(auto.rate_window_minutes)
                    .into_iter()
                    .map(|segment| (AccountsControl::Window(segment.value), live)),
            );
            if auto.continue_across_accounts.is_some() {
                controls.push((AccountsControl::ContinueSessions, live));
            }
        }
        controls
            .into_iter()
            .filter(|(_, live)| !live_only || *live)
            .map(|(control, _)| control.control())
            .collect()
    }

    /// A press of the page's `control`: its account write, sent at once
    /// unless a write is pending; an admin control sends nothing on a
    /// host that is not this machine, and a choice already selected nothing
    /// either.
    pub(crate) fn press_accounts_control(
        &mut self,
        control: AccountsControl,
        cx: &mut Context<Self>,
    ) {
        if control.admin() && self.accounts_admin_locked() {
            return;
        }
        let host = self.settings_host.clone();
        match control {
            AccountsControl::Switch(number) => {
                self.send_account_write(
                    &host,
                    WriteAction::Switch(number),
                    |request_id| ClientMessage::SwitchAccount { number, request_id },
                    cx,
                );
            }
            // The field takes keys; its draft waits for OK or Apply.
            AccountsControl::Alias(_) => {}
            AccountsControl::Up(number) | AccountsControl::Down(number) => {
                let up = matches!(control, AccountsControl::Up(_));
                self.hold_moved_order(number, up, cx);
            }
            AccountsControl::Remove(number) => self.open_remove_confirm(number, cx),
            AccountsControl::SpendCredits(number) => self.press_spend_credits(number, cx),
            AccountsControl::AddLogin => {
                self.send_account_write(
                    &host,
                    WriteAction::AddLogin,
                    |request_id| ClientMessage::AddCurrentLogin { request_id },
                    cx,
                );
            }
            // A refused row's Log in again names its account, so the daemon
            // opens that account's sign-in and saves no other.
            AccountsControl::LogIn | AccountsControl::Relogin(_) => {
                let account = match control {
                    AccountsControl::Relogin(number) => Some(number),
                    _ => None,
                };
                let sent = self.send_account_write(
                    &host,
                    WriteAction::LogIn,
                    |request_id| ClientMessage::StartAccountLogin {
                        account,
                        request_id,
                    },
                    cx,
                );
                if sent {
                    self.accounts.start_login(&host, account);
                }
            }
            AccountsControl::CancelLogin | AccountsControl::ReloginCancel(_) => {
                self.send_account_write(
                    &host,
                    WriteAction::CancelLogin,
                    |request_id| ClientMessage::CancelAccountLogin { request_id },
                    cx,
                );
            }
            AccountsControl::AutoSwitch
            | AccountsControl::ThresholdDown
            | AccountsControl::ThresholdUp
            | AccountsControl::HysteresisDown
            | AccountsControl::HysteresisUp
            | AccountsControl::Cooldown(_)
            | AccountsControl::Strategy(_)
            | AccountsControl::Window(_)
            | AccountsControl::ContinueSessions => self.press_auto_control(control, cx),
        }
    }

    /// A press of account `number`'s May spend credits checkbox: the
    /// opposite of its listed opt-in, sent at once unless a write is
    /// pending; nothing for an account no longer listed.
    fn press_spend_credits(&mut self, number: u32, cx: &mut Context<Self>) {
        let host = self.settings_host.clone();
        let Some(current) = self
            .accounts
            .accounts(&host)
            .iter()
            .find(|account| account.number == number)
            .map(|account| account.may_spend_credits)
        else {
            return;
        };
        self.send_account_write(
            &host,
            WriteAction::SpendCredits,
            |request_id| ClientMessage::SetAccountMaySpendCredits {
                number,
                enabled: !current,
                request_id,
            },
            cx,
        );
    }

    /// The Remove confirm, while Settings shows the Accounts page and the
    /// account it names is still listed. Leaving the page, closing Settings
    /// or the account going closes it.
    fn remove_confirm(&self) -> Option<&RemoveConfirm> {
        let on_page = self.settings_open() && self.settings_tab == SettingsTab::Accounts;
        self.settings_pending
            .remove_confirm
            .as_ref()
            .filter(|confirm| {
                on_page
                    && self
                        .accounts
                        .accounts(&self.settings_host)
                        .iter()
                        .any(|account| account.number == confirm.number())
            })
    }

    /// The Remove confirm's title and the selector of its focused button,
    /// while it shows.
    #[must_use]
    pub fn account_remove_confirm(&self) -> Option<(String, &'static str)> {
        self.remove_confirm()
            .map(|confirm| (confirm.title(), confirm.focused().selector()))
    }

    /// Remove on `number`'s row: its confirm opens with Cancel focused, and
    /// nothing is sent until its Remove is pressed.
    fn open_remove_confirm(&mut self, number: u32, cx: &mut Context<Self>) {
        let Some(label) = self
            .accounts
            .accounts(&self.settings_host)
            .iter()
            .find(|account| account.number == number)
            .map(remove_label)
        else {
            return;
        };
        self.settings_pending.remove_confirm = Some(RemoveConfirm::open(number, label));
        cx.notify();
    }

    /// A key while the Remove confirm shows; returns whether it took the
    /// key. Esc presses Cancel, Tab and Shift+Tab move between its buttons
    /// and Enter presses the focused one; every other key is the confirm's
    /// too, so nothing beneath it acts.
    pub(crate) fn on_account_remove_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.remove_confirm().is_none() {
            return false;
        }
        let mods = &keystroke.modifiers;
        if mods.control || mods.alt || mods.platform || mods.function {
            return true;
        }
        let pressed = self
            .settings_pending
            .remove_confirm
            .as_mut()
            .and_then(|confirm| confirm.key(keystroke.key.as_str()));
        match pressed {
            Some(pressed) => self.press_remove_button(pressed, window, cx),
            None => cx.notify(),
        }
        true
    }

    /// A press of the Remove confirm's `pressed` button: the confirm closes,
    /// and Remove first sends the account's removal.
    fn press_remove_button(
        &mut self,
        pressed: RemoveButton,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_pending.remove_confirm.is_none() {
            return;
        }
        let host = self.settings_host.clone();
        let writing = self.accounts.writing(&host);
        let remove = self
            .settings_pending
            .remove_confirm
            .as_mut()
            .and_then(|confirm| confirm.press(pressed, writing));
        let Some(number) = remove else {
            if pressed == RemoveButton::Remove {
                // The account write the page waits on is still pending.
                cx.notify();
                return;
            }
            self.close_remove_confirm(window, cx);
            return;
        };
        tracing::info!(number, "accounts: removing a saved login");
        let sent = self.send_account_write(
            &host,
            WriteAction::Remove(number),
            |request_id| ClientMessage::RemoveAccount { number, request_id },
            cx,
        );
        if sent {
            self.close_remove_confirm(window, cx);
        }
        cx.notify();
    }

    /// Closes the confirm and hands the keyboard back to the Settings frame.
    fn close_remove_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_pending.remove_confirm = None;
        self.settings_tabs_focus.focus(window, cx);
        cx.notify();
    }

    /// `host`'s accounts changed or were forgotten: a Remove confirm for the
    /// host Settings shows closes when its account left the list or its row
    /// no longer offers Remove, so a confirm never comes back unasked.
    pub(crate) fn settle_remove_confirm(&mut self, host: &HostKey) {
        if *host != self.settings_host || self.settings_pending.remove_confirm.is_none() {
            return;
        }
        let list = self.accounts.accounts(host);
        let removable = self
            .settings_pending
            .remove_confirm
            .as_ref()
            .and_then(|confirm| {
                list.iter()
                    .position(|account| account.number == confirm.number())
                    .map(|index| (index, &list[index]))
            })
            .is_some_and(|(index, _)| {
                accounts::rows(list, None, false, Utc::now(), &Utc)
                    .get(index)
                    .is_some_and(|row| {
                        accounts::row_actions(row, index, list.len()).removal == Removal::Remove
                    })
            });
        if !removable {
            self.settings_pending.remove_confirm = None;
        }
    }

    /// The Remove confirm over a backdrop that takes every click beneath it.
    pub(crate) fn account_remove_confirm_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = theme(cx);
        let confirm = self.remove_confirm()?;
        // Remove waits for a pending account write, and enables when its
        // answer arrives.
        let writing = self.accounts.writing(&self.settings_host);
        let buttons = RemoveButton::ALL.into_iter().map(|pressed| {
            let enabled = pressed == RemoveButton::Cancel || !writing;
            let button = dialog_button(
                pressed.selector(),
                pressed.label().to_owned(),
                dialog_look(
                    crate::fonts::ui_text_size(cx),
                    crate::fonts::ui_weight_shift(cx),
                    pressed == RemoveButton::Remove,
                    enabled,
                    &theme(cx),
                ),
                confirm.focused() == pressed,
            );
            if enabled {
                button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.press_remove_button(pressed, window, cx);
                }))
            } else {
                button
            }
        });
        let panel = modal_panel(
            crate::fonts::ui_text_size(cx),
            "account-remove-confirm-panel",
            &theme(cx),
        )
        .track_focus(&self.appearance_focus)
        .child(
            div()
                .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
                .child(confirm.title()),
        )
        .child(
            div()
                .text_color(gpui::rgb(t.muted))
                .child(REMOVE_CONFIRM_BODY),
        )
        .child(div().flex().justify_end().gap(px(8.0)).children(buttons));
        Some(backdrop("account-remove-confirm", panel, &theme(cx)))
    }

    /// A press of the auto-switch or sessions block's `control`, while the host
    /// reports an auto-switch state: the value it picks, or a stepper's
    /// step from the shown value, held for Apply; a value pressed back to
    /// the daemon's holds nothing.
    fn press_auto_control(&mut self, control: AccountsControl, cx: &mut Context<Self>) {
        let host = self.settings_host.clone();
        let (Some(saved), Some(shown)) =
            (self.accounts.auto(&host).cloned(), self.shown_auto(&host))
        else {
            return;
        };
        if let Some((value, saved)) = auto_hold(control, &shown, &saved) {
            self.settings_pending.set_host(&host, value, saved.as_ref());
            cx.notify();
        }
    }

    /// The Accounts page: the refusal of the last write, the account table
    /// and Add current login, then the auto-switch block and the sessions
    /// block.
    pub(crate) fn accounts_tab_content(
        &self,
        focused: Option<SettingsControl>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = theme(cx);
        let host = self.settings_host.clone();
        let now = Utc::now();
        let list = self.shown_accounts(&host);
        let writing = self.accounts.writing(&host);
        let switching = self.accounts.switching(&host);
        let page = Page {
            writing,
            locked: self.accounts_admin_locked(),
            spend: self.accounts_spend_offered(),
            focused,
        };
        let mut content = Vec::new();
        if let Some(message) = self.accounts.error(&host) {
            content.push(
                div()
                    .pb(px(12.0))
                    .text_color(gpui::rgb(t.danger_text))
                    .child(tagged_text("settings-accounts-error", message.to_owned()))
                    .into_any_element(),
            );
        }
        let rows = accounts::rows(&list, switching, writing, now, &chrono::Local)
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let actions = accounts::row_actions(row, index, list.len());
                self.page_row(row, actions, page, cx)
            })
            .collect::<Vec<_>>();
        let live = !page.writing && !page.locked;
        let running = self.accounts.login_running(&host);
        let add = locked_tip(
            settings_button(
                AccountsControl::AddLogin.control(),
                ADD_LOGIN_LABEL,
                live,
                focused,
                cx,
            ),
            page.locked,
        );
        let log_in = login_button(AccountsControl::LogIn, LOG_IN_LABEL, page, running, cx);
        let cancel = running.then(|| {
            locked_tip(
                settings_button(
                    AccountsControl::CancelLogin.control(),
                    CANCEL_LOGIN_LABEL,
                    live,
                    focused,
                    cx,
                ),
                page.locked,
            )
        });
        let buttons = div()
            .flex()
            .gap(px(8.0))
            .child(add)
            .child(log_in)
            .children(cancel);
        let status = page_status(self.accounts.login_row(&host), self.accounts.login(&host))
            .map(|text| status_lines(&text, "settings-accounts-login-status", cx));
        let label = self
            .sidebar
            .agents(&host)
            .first()
            .map(|descriptor| descriptor.label.as_str());
        let note = hint(ui_text_size(cx), accounts::add_login_note(label), &t)
            .driver_id(|| "settings-accounts-add-login-note".to_owned());
        let table = section(ui_text_size(cx), ui_weight_shift(cx), TABLE_SECTION)
            .children(rows)
            .child(buttons)
            .children(status)
            .child(note);
        content.push(table.into_any_element());
        content.push(self.auto_section(page, cx).into_any_element());
        content.extend(
            self.sessions_section(page, cx)
                .map(IntoElement::into_any_element),
        );
        content
    }

    /// The sessions block: whether new sessions go on under another account
    /// without asking; `None` while the host does not report the setting.
    fn sessions_section(&self, page: Page, cx: &mut Context<Self>) -> Option<Div> {
        let checked = self
            .shown_auto(&self.settings_host)?
            .continue_across_accounts?;
        let t = theme(cx);
        let switch = toggle(
            AccountsControl::ContinueSessions.control(),
            ToggleState {
                checked,
                enabled: true,
            },
            CONTINUE_LABEL,
            page.focused,
            cx,
        );
        let note = hint(ui_text_size(cx), CONTINUE_HINT, &t)
            .driver_id(|| "settings-accounts-continue-sessions-hint".to_owned());
        Some(
            section(ui_text_size(cx), ui_weight_shift(cx), SESSIONS_SECTION)
                .child(switch)
                .child(note),
        )
    }

    /// One account's row: its usage column, then its controls. The controls
    /// give way first: the usage column keeps [`INFO_MIN_WIDTH`] and the
    /// buttons wrap onto another line instead.
    fn page_row(&self, row: &Row, actions: RowActions, page: Page, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let n = row.number;
        let info = row_info(row, &self.row_login_of(n), cx);
        let controls = self.row_controls(row, actions, page, cx);
        div()
            .driver_id(move || format!("settings-accounts-row-{n}"))
            .flex()
            .items_center()
            .gap(px(10.0))
            .py(px(8.0))
            .border_t_1()
            .border_color(gpui::rgb(t.line))
            .when(row.dim, |row| row.opacity(DIM_ROW))
            .child(info)
            .child(controls)
    }

    /// A row's buttons over its May spend credits checkbox, right-aligned.
    /// The column shrinks before the usage column does, and its buttons
    /// wrap onto a second line when the row is too narrow for them.
    fn row_controls(
        &self,
        row: &Row,
        actions: RowActions,
        page: Page,
        cx: &mut Context<Self>,
    ) -> Div {
        let buttons = self.row_buttons(row, actions, page, cx);
        // The checkbox sits under the buttons, so the row keeps the width
        // its info column needs.
        div()
            .flex()
            .flex_col()
            .flex_shrink(1.0)
            .min_w_0()
            .items_end()
            .gap(px(4.0))
            .child(buttons)
            .children(Self::spend_toggle(row, page, cx))
    }

    /// What the row of account `number` shows of the login on the host
    /// Settings shows.
    fn row_login_of(&self, number: u32) -> RowLogin {
        let host = &self.settings_host;
        row_login(
            self.accounts.login_row(host),
            number,
            self.accounts.login(host),
        )
    }

    /// A row's Log in again (or, while the login its press started runs,
    /// Cancel login), alias field, Switch, Up, Down and Remove, or the text
    /// that stands in Remove's place on the account in use; Log in again
    /// waits while a login runs.
    fn row_buttons(
        &self,
        row: &Row,
        actions: RowActions,
        page: Page,
        cx: &mut Context<Self>,
    ) -> Div {
        let n = row.number;
        let running = self.accounts.login_running(&self.settings_host);
        let relogin = match row_button(row.offers_log_in(), &self.row_login_of(n)) {
            RowButton::None => None,
            RowButton::LogIn => Some(relogin_button(n, page, running, cx)),
            RowButton::Cancel => Some(cancel_relogin_button(n, page, cx)),
        };
        let alias = self.alias_view(n, page, cx);
        let switch = row
            .switch
            .as_ref()
            .filter(|_| actions.switch)
            .map(|button| {
                settings_button(
                    AccountsControl::Switch(n).control(),
                    button.label,
                    button.enabled,
                    page.focused,
                    cx,
                )
            });
        let up = actions
            .up
            .then(|| admin_button(AccountsControl::Up(n), UP_LABEL, page, cx));
        let down = actions
            .down
            .then(|| admin_button(AccountsControl::Down(n), DOWN_LABEL, page, cx));
        let removal = removal_view(actions.removal, n, page, cx);
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(px(6.0))
            .max_w_full()
            .children(relogin)
            .child(alias)
            .children(switch)
            .children(up)
            .children(down)
            .child(removal)
    }

    /// A row's May spend credits checkbox, while the host lists the feature
    /// and the row's sign-in was not refused: an admin control, its
    /// tooltip saying why while locked and what it allows otherwise.
    fn spend_toggle(row: &Row, page: Page, cx: &mut Context<Self>) -> Option<AnyElement> {
        let checked = row.spend_credits.filter(|_| page.spend)?;
        let control = AccountsControl::SpendCredits(row.number).control();
        let state = ToggleState {
            checked,
            enabled: !page.writing && !page.locked,
        };
        let tip = if page.locked {
            REMOTE_ORIGIN_TIP
        } else {
            SPEND_CREDITS_TIP
        };
        Some(
            div()
                .id(gpui::SharedString::from(format!(
                    "{}-tip",
                    control.selector()
                )))
                .child(toggle(
                    control,
                    state,
                    SPEND_CREDITS_LABEL,
                    page.focused,
                    cx,
                ))
                .tooltip(tooltip(tip))
                .into_any_element(),
        )
    }

    /// Account `number`'s alias field; while locked (any host but this
    /// machine), or before the field is built, a dimmed frame showing the
    /// alias that takes no keys.
    fn alias_view(&self, number: u32, page: Page, cx: &mut Context<Self>) -> AnyElement {
        let control = AccountsControl::Alias(number).control();
        if let Some(field) = self
            .settings_pending
            .account_aliases
            .get(number)
            .filter(|_| !page.locked)
        {
            return input_frame(control, &field.input, true, page.focused, cx)
                .w(px(ALIAS_WIDTH))
                .when(page.writing, |frame| frame.opacity(DISABLED_OPACITY))
                .into_any_element();
        }
        let t = theme(cx);
        let alias = self
            .accounts
            .accounts(&self.settings_host)
            .iter()
            .find(|account| account.number == number)
            .and_then(|account| account.alias.clone())
            .unwrap_or_default();
        let selector = control.selector();
        locked_tip(
            field_frame(false, Layer::Floating, &t)
                .id(selector)
                .driver_id(|| selector.to_owned())
                .w(px(ALIAS_WIDTH))
                .opacity(DISABLED_OPACITY)
                .text_color(gpui::rgb(t.subtle))
                .child(alias),
            page.locked,
        )
        .into_any_element()
    }

    /// The auto-switch block: its note while the host reports no engine,
    /// else the toggle, the two steppers, the three choice rows, the paused
    /// line and the forecast.
    fn auto_section(&self, page: Page, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let block = section(ui_text_size(cx), ui_weight_shift(cx), AUTO_SECTION);
        let Some(auto) = self.shown_auto(&self.settings_host) else {
            return block.child(
                div()
                    .driver_id(|| "settings-accounts-auto-missing".to_owned())
                    .text_color(gpui::rgb(t.subtle))
                    .child(tagged_text("settings-accounts-auto-missing", AUTO_MISSING)),
            );
        };
        let switch = toggle(
            AccountsControl::AutoSwitch.control(),
            ToggleState {
                checked: auto.enabled,
                enabled: true,
            },
            AUTO_TOGGLE_LABEL,
            page.focused,
            cx,
        );
        let threshold = stepper(
            Stepper {
                label: "Switch at",
                value: format!("{:.0}%", auto.threshold_pct),
                selector: "settings-accounts-threshold",
                down: (
                    AccountsControl::ThresholdDown,
                    accounts::threshold_step(auto.threshold_pct, false).is_some(),
                ),
                up: (
                    AccountsControl::ThresholdUp,
                    accounts::threshold_step(auto.threshold_pct, true).is_some(),
                ),
            },
            page,
            cx,
        );
        let hysteresis = stepper(
            Stepper {
                label: "Hysteresis",
                value: format!("{:.0}%", auto.hysteresis_pct),
                selector: "settings-accounts-hysteresis",
                down: (
                    AccountsControl::HysteresisDown,
                    accounts::hysteresis_step(auto.hysteresis_pct, false).is_some(),
                ),
                up: (
                    AccountsControl::HysteresisUp,
                    accounts::hysteresis_step(auto.hysteresis_pct, true).is_some(),
                ),
            },
            page,
            cx,
        );
        let lock = RowLock::Live;
        let cooldown = choices(
            accounts::cooldown_segments(auto.cooldown_secs),
            AccountsControl::Cooldown,
        );
        let strategy = choices(
            accounts::strategy_segments(auto.strategy),
            AccountsControl::Strategy,
        );
        let window = choices(
            accounts::window_segments(auto.rate_window_minutes),
            AccountsControl::Window,
        );
        let paused = accounts::paused_line(Some(&auto)).map(|line| {
            div()
                .text_color(gpui::rgb(t.asking))
                .child(tagged_text("settings-accounts-paused", line))
        });
        let forecast = accounts::forecast(Some(&auto), Utc::now(), &chrono::Local).map(|line| {
            div()
                .driver_id(|| "settings-accounts-forecast".to_owned())
                .text_color(gpui::rgb(t.text_2))
                .child(tagged_text("settings-accounts-forecast", line))
        });
        block
            .child(switch)
            .child(threshold)
            .child(hysteresis)
            .child(choice_row("Cooldown", &cooldown, lock, page.focused, cx))
            .child(choice_row("Strategy", &strategy, lock, page.focused, cx))
            .child(choice_row(
                "Forecast window",
                &window,
                lock,
                page.focused,
                cx,
            ))
            .children(paused)
            .children(forecast)
    }
}

/// The fields of a `SetAutoSwitchRules`; a field left out keeps its value.
#[derive(Clone, Copy, Default, PartialEq)]
struct Rules {
    hysteresis_pct: Option<f64>,
    cooldown_secs: Option<u64>,
    strategy: Option<AutoSwitchStrategy>,
    rate_window_minutes: Option<u32>,
    continue_across_accounts: Option<bool>,
}

impl Rules {
    /// `rule` set in its field.
    const fn hold(&mut self, rule: AutoRule) {
        match rule {
            AutoRule::Hysteresis(pct) => self.hysteresis_pct = Some(pct),
            AutoRule::Cooldown(secs) => self.cooldown_secs = Some(secs),
            AutoRule::Strategy(strategy) => self.strategy = Some(strategy),
            AutoRule::Window(minutes) => self.rate_window_minutes = Some(minutes),
            AutoRule::ContinueSessions(on) => self.continue_across_accounts = Some(on),
        }
    }
}

/// A host's held Accounts page values, as Apply's messages carry them.
#[derive(Default)]
struct HeldAccountValues {
    order: Option<Vec<u32>>,
    enabled: Option<bool>,
    threshold_pct: Option<f64>,
    rules: Rules,
}

impl HeldAccountValues {
    /// The Accounts page values among `values`; any other is left out.
    fn of(values: Vec<HostPending>) -> Self {
        let mut held = Self::default();
        for value in values {
            match value {
                HostPending::AccountOrder(order) => held.order = Some(order),
                HostPending::AutoSwitchEnabled(on) => held.enabled = Some(on),
                HostPending::AutoSwitchThreshold(pct) => held.threshold_pct = Some(pct),
                HostPending::AutoRule(rule) => held.rules.hold(rule),
                _ => {}
            }
        }
        held
    }
}

/// `auto` with the held `value` over it, when it is an auto-switch value.
fn held_over(auto: &mut AutoSwitchState, value: &HostPending) {
    match *value {
        HostPending::AutoSwitchEnabled(on) => auto.enabled = on,
        HostPending::AutoSwitchThreshold(pct) => auto.threshold_pct = pct,
        HostPending::AutoRule(AutoRule::Hysteresis(pct)) => auto.hysteresis_pct = pct,
        HostPending::AutoRule(AutoRule::Cooldown(secs)) => auto.cooldown_secs = secs,
        HostPending::AutoRule(AutoRule::Strategy(strategy)) => auto.strategy = strategy,
        HostPending::AutoRule(AutoRule::Window(minutes)) => {
            auto.rate_window_minutes = Some(minutes);
        }
        // A daemon that does not report the setting keeps its block hidden.
        HostPending::AutoRule(AutoRule::ContinueSessions(on)) => {
            auto.continue_across_accounts = auto.continue_across_accounts.map(|_| on);
        }
        _ => {}
    }
}

/// What a press of the auto-switch `control` holds over the `shown` state,
/// and the same setting at the daemon's `saved` value, which holds nothing;
/// `None` for a stepper end past its bound or a control of another block.
fn auto_hold(
    control: AccountsControl,
    shown: &AutoSwitchState,
    saved: &AutoSwitchState,
) -> Option<(HostPending, Option<HostPending>)> {
    let rule = |held: AutoRule, at: AutoRule| {
        (HostPending::AutoRule(held), Some(HostPending::AutoRule(at)))
    };
    match control {
        AccountsControl::AutoSwitch => Some((
            HostPending::AutoSwitchEnabled(!shown.enabled),
            Some(HostPending::AutoSwitchEnabled(saved.enabled)),
        )),
        AccountsControl::ThresholdDown | AccountsControl::ThresholdUp => {
            let up = control == AccountsControl::ThresholdUp;
            accounts::threshold_step(shown.threshold_pct, up).map(|pct| {
                (
                    HostPending::AutoSwitchThreshold(pct),
                    Some(HostPending::AutoSwitchThreshold(saved.threshold_pct)),
                )
            })
        }
        AccountsControl::HysteresisDown | AccountsControl::HysteresisUp => {
            let up = control == AccountsControl::HysteresisUp;
            accounts::hysteresis_step(shown.hysteresis_pct, up).map(|pct| {
                rule(
                    AutoRule::Hysteresis(pct),
                    AutoRule::Hysteresis(saved.hysteresis_pct),
                )
            })
        }
        AccountsControl::Cooldown(secs) => Some(rule(
            AutoRule::Cooldown(secs),
            AutoRule::Cooldown(saved.cooldown_secs),
        )),
        AccountsControl::Strategy(strategy) => Some(rule(
            AutoRule::Strategy(strategy),
            AutoRule::Strategy(saved.strategy),
        )),
        AccountsControl::Window(minutes) => Some((
            HostPending::AutoRule(AutoRule::Window(minutes)),
            saved
                .rate_window_minutes
                .map(|at| HostPending::AutoRule(AutoRule::Window(at))),
        )),
        AccountsControl::ContinueSessions => shown
            .continue_across_accounts
            .zip(saved.continue_across_accounts)
            .map(|(on, at)| {
                rule(
                    AutoRule::ContinueSessions(!on),
                    AutoRule::ContinueSessions(at),
                )
            }),
        AccountsControl::Relogin(_)
        | AccountsControl::ReloginCancel(_)
        | AccountsControl::Switch(_)
        | AccountsControl::Alias(_)
        | AccountsControl::Up(_)
        | AccountsControl::Down(_)
        | AccountsControl::Remove(_)
        | AccountsControl::SpendCredits(_)
        | AccountsControl::AddLogin
        | AccountsControl::LogIn
        | AccountsControl::CancelLogin => None,
    }
}

/// The accounts of `list` in the held `order`: those it names first, in
/// its order, then any it leaves out in the daemon's order; a number it
/// names that is not listed is skipped.
fn in_held_order(list: &[AccountSnapshot], order: &[u32]) -> Vec<AccountSnapshot> {
    let mut shown: Vec<AccountSnapshot> = order
        .iter()
        .filter_map(|number| list.iter().find(|account| account.number == *number))
        .cloned()
        .collect();
    shown.extend(
        list.iter()
            .filter(|account| !order.contains(&account.number))
            .cloned(),
    );
    shown
}

/// The name the Remove confirm shows for `account`: its alias, else its
/// email, as its row shows it.
fn remove_label(account: &AccountSnapshot) -> String {
    accounts::display_name(account).to_owned()
}

/// `button` with the tooltip naming why it is locked (any host but this
/// machine) while `locked`.
fn locked_tip(button: Stateful<Div>, locked: bool) -> Stateful<Div> {
    button.when(locked, |button| button.tooltip(tooltip(REMOTE_ORIGIN_TIP)))
}

/// A choice row's choices from `segments`, each the control `control` makes
/// of its value.
fn choices<T>(
    segments: Vec<accounts::Segment<T>>,
    control: impl Fn(T) -> AccountsControl,
) -> Vec<(SettingsControl, &'static str, bool)> {
    segments
        .into_iter()
        .map(|segment| {
            (
                control(segment.value).control(),
                intern(segment.label),
                segment.selected,
            )
        })
        .collect()
}

/// A −/+ stepper row; an end whose step leaves the bounds is disabled.
fn stepper(stepper: Stepper, page: Page, cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    let (down, down_ok) = stepper.down;
    let (up, up_ok) = stepper.up;
    let value = div()
        .min_w(px(40.0))
        .flex()
        .justify_center()
        .text_color(gpui::rgb(t.text))
        .child(tagged_text(stepper.selector, stepper.value));
    field(ui_text_size(cx), ui_weight_shift(cx), stepper.label, &t).child(
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(settings_button(
                down.control(),
                "−",
                down_ok,
                page.focused,
                cx,
            ))
            .child(value)
            .child(settings_button(up.control(), "+", up_ok, page.focused, cx)),
    )
}

/// The fill of a bar at `level`.
const fn bar_color(level: Level, t: &UiTheme) -> u32 {
    match level {
        Level::Normal => t.periwinkle,
        Level::Asking => t.asking,
        Level::Danger => t.danger,
        Level::Faint => t.faint,
    }
}

/// The text colour of a percentage at `level`.
const fn pct_color(level: Level, t: &UiTheme) -> u32 {
    match level {
        Level::Normal => t.text,
        Level::Asking => t.asking,
        Level::Danger => t.danger_text,
        Level::Faint => t.faint,
    }
}

/// One row's controls in drawing order, each with whether it takes input
/// now; `running` says a login runs, which holds Log in again, and `login`
/// that it is this row's, which puts Cancel login in its place.
fn row_control_list(
    row: &Row,
    actions: RowActions,
    page: Page,
    running: bool,
    login: &RowLogin,
) -> Vec<(AccountsControl, bool)> {
    let n = row.number;
    let admin = !page.writing && !page.locked;
    let relogin = match row_button(row.offers_log_in(), login) {
        RowButton::None => (false, AccountsControl::Relogin(n), false),
        RowButton::LogIn => (
            true,
            AccountsControl::Relogin(n),
            login_live(page.writing, page.locked, running),
        ),
        RowButton::Cancel => (true, AccountsControl::ReloginCancel(n), admin),
    };
    let switch = row
        .switch
        .as_ref()
        .filter(|_| actions.switch)
        .map(|switch| (true, AccountsControl::Switch(n), switch.enabled));
    let rest = [
        (true, AccountsControl::Alias(n), !page.locked),
        (actions.up, AccountsControl::Up(n), admin),
        (actions.down, AccountsControl::Down(n), admin),
        (
            actions.removal == Removal::Remove,
            AccountsControl::Remove(n),
            admin,
        ),
        (
            page.spend && row.spend_credits.is_some(),
            AccountsControl::SpendCredits(n),
            admin,
        ),
    ];
    std::iter::once(relogin)
        .chain(switch)
        .chain(rest)
        .filter(|(shown, _, _)| *shown)
        .map(|(_, control, live)| (control, live))
        .collect()
}

/// The lines of `text` about a login, each tagged `{tag}={line}`.
fn status_lines(text: &str, tag: &str, cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    let lines = text.lines().map(|line| {
        let line = line.to_owned();
        let tag = format!("{tag}={line}");
        hint(ui_text_size(cx), line, &t).driver_id(move || tag)
    });
    div().flex().flex_col().gap(px(2.0)).children(lines)
}

/// A row's usage column: its name line, the line saying why it needs
/// attention, the lines of the login its press started, its window lines and
/// its spend lines, never narrower than [`INFO_MIN_WIDTH`].
fn row_info(row: &Row, login: &RowLogin, cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    let n = row.number;
    let reason_color = if row.reason_asking() {
        t.asking
    } else {
        t.text_2
    };
    let reason = row.settings_reason().map(|reason| {
        div().text_color(gpui::rgb(reason_color)).child(tagged_text(
            format!("settings-accounts-reason-{n}"),
            reason.to_owned(),
        ))
    });
    let login = login
        .status
        .as_deref()
        .map(|text| status_lines(text, &format!("settings-accounts-row-{n}-login"), cx));
    let windows = row
        .windows
        .iter()
        .map(|line| window_line(line, n, &t, cx))
        .collect::<Vec<_>>();
    let spend = [("extra", &row.extra), ("prepaid", &row.prepaid)]
        .into_iter()
        .filter_map(|(id, line)| {
            line.clone()
                .map(|line| text_line_view(line, &format!("settings-accounts-{id}-{n}"), &t, cx))
        })
        .collect::<Vec<_>>();
    div()
        .driver_id(move || format!("settings-accounts-row-{n}-info"))
        .flex_1()
        .min_w(px(INFO_MIN_WIDTH))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(name_line(row, &t, cx))
        .children(reason)
        .children(login)
        .children(windows)
        .children(spend)
}

/// A row's name, the muted detail after it and its tag.
fn name_line(row: &Row, t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    let n = row.number;
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .min_w_0()
        .child(
            div()
                .flex_none()
                .font_weight(ui_weight(cx, FontWeight::BOLD))
                .text_color(gpui::rgb(t.text))
                .child(tagged_text(
                    format!("settings-accounts-name-{n}"),
                    row.name.clone(),
                )),
        )
        .children(row.detail.clone().map(|detail| {
            div()
                .flex_1()
                .min_w_0()
                .text_color(gpui::rgb(t.subtle))
                .child(tagged_text(format!("settings-accounts-detail-{n}"), detail))
        }))
        .children(row.tag.map(|tag| tag_chip(tag, n, t, cx)))
}

/// A row's admin button `control` labelled `label`: live while no write is
/// pending on this machine, its tooltip saying why while locked.
fn admin_button(
    control: AccountsControl,
    label: &'static str,
    page: Page,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let live = !page.writing && !page.locked;
    locked_tip(
        settings_button(control.control(), label, live, page.focused, cx),
        page.locked,
    )
}

/// A button that starts a login: an admin button that also waits while a
/// login runs, its tooltip saying why.
fn login_button(
    control: AccountsControl,
    label: &'static str,
    page: Page,
    running: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let live = login_live(page.writing, page.locked, running);
    let button = settings_button(control.control(), label, live, page.focused, cx);
    locked_tip(button, page.locked).when_some(
        busy_tip(page.writing, page.locked, running),
        |button, tip| button.tooltip(tooltip(tip)),
    )
}

/// A row's Log in again button, its label tagged for the specs.
fn relogin_button(n: u32, page: Page, running: bool, cx: &mut Context<RootView>) -> Div {
    let button = login_button(
        AccountsControl::Relogin(n),
        RELOGIN_LABEL,
        page,
        running,
        cx,
    );
    div()
        .driver_id(move || format!("settings-accounts-relogin-{n}={RELOGIN_LABEL}"))
        .child(button)
}

/// The Cancel login button in a row's Log in again place, its label tagged
/// for the specs.
fn cancel_relogin_button(n: u32, page: Page, cx: &mut Context<RootView>) -> Div {
    let button = admin_button(
        AccountsControl::ReloginCancel(n),
        CANCEL_LOGIN_LABEL,
        page,
        cx,
    );
    div()
        .driver_id(move || format!("settings-accounts-relogin-cancel-{n}={CANCEL_LOGIN_LABEL}"))
        .child(button)
}

/// A row's Remove button, or the text standing in its place on the account
/// in use.
fn removal_view(removal: Removal, n: u32, page: Page, cx: &mut Context<RootView>) -> AnyElement {
    match removal {
        Removal::Remove => {
            admin_button(AccountsControl::Remove(n), REMOVE_LABEL, page, cx).into_any_element()
        }
        Removal::SwitchFirst => div()
            .text_color(gpui::rgb(theme(cx).subtle))
            .child(tagged_text(
                format!("settings-accounts-switch-first-{n}"),
                SWITCH_FIRST,
            ))
            .into_any_element(),
    }
}

/// A row's tag after its name.
fn tag_chip(tag: Tag, n: u32, t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    let (fill, text) = match tag {
        Tag::InUse => (t.accent, t.on_accent),
        Tag::SignInRefused => (t.danger_wash, t.danger_text),
        Tag::OutOfRotation => (t.chip, t.subtle),
    };
    div()
        .flex_none()
        .px(px(6.0))
        .rounded(px(4.0))
        .bg(gpui::rgb(fill))
        .text_color(gpui::rgb(text))
        .text_size(ui_px(cx, 10.5))
        .font_weight(ui_weight(cx, FontWeight::BOLD))
        .child(tagged_text(
            format!("settings-accounts-tag-{n}"),
            tag.text(),
        ))
}

/// A row's window line: its label, bar, percentage and reset text.
fn window_line(
    line: &accounts::WindowLine,
    n: u32,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Div {
    let label = line.label.as_str();
    let slug = accounts::label_slug(label);
    let reset_id = format!("settings-accounts-row-{n}-reset-{slug}");
    let (width, height) = ROW_BAR;
    let bar = div()
        .flex_shrink(1.0)
        .min_w(px(ROW_BAR_MIN_WIDTH))
        .w(px(width))
        .h(px(height))
        .rounded(px(height / 2.0))
        .bg(gpui::rgb(t.chip))
        .child(
            div()
                .h_full()
                .w(relative(line.bar.fill))
                .rounded(px(height / 2.0))
                .bg(gpui::rgb(bar_color(line.bar.level, t))),
        );
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .w(ui_px(cx, accounts::WINDOW_LABEL_WIDTH))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(ui_px(cx, 11.0))
                .text_color(gpui::rgb(t.subtle))
                .child(label.to_owned()),
        )
        .child(bar)
        .child(
            div()
                .w(px(36.0))
                .flex_none()
                .flex()
                .justify_end()
                .text_color(gpui::rgb(pct_color(line.bar.level, t)))
                .child(tagged_text(
                    format!("settings-accounts-{slug}-{n}"),
                    line.bar.pct.clone(),
                )),
        )
        .child(
            div()
                .driver_id(move || reset_id)
                // Sized by its text, so a narrow column shrinks the bar
                // and the text together.
                .flex_auto()
                .min_w_0()
                .text_color(gpui::rgb(if line.used_up {
                    t.danger_text
                } else {
                    t.text_2
                }))
                .child(line_text(
                    &format!("settings-accounts-reset-{slug}-{n}"),
                    line.reset.clone(),
                )),
        )
}

#[cfg(test)]
mod tests {
    use protocol::{AccountKind, AccountSnapshot, AccountUsageStatus};

    use super::{RemoveButton, RemoveConfirm, remove_label};

    /// An account with `alias` (none when `None`) and `email`.
    fn account(alias: Option<&str>, email: &str) -> AccountSnapshot {
        AccountSnapshot {
            number: 1,
            email: email.to_owned(),
            alias: alias.map(str::to_owned),
            organization_name: None,
            kind: AccountKind::Oauth,
            active: false,
            disabled: false,
            status: AccountUsageStatus::Ok,
            five_hour: None,
            seven_day: None,
            model_limits: Vec::new(),
            extra_usage: None,
            prepaid: None,
            may_spend_credits: false,
            sign_in_ends_at: None,
            fetched_at: None,
            error: None,
        }
    }

    #[test]
    fn the_confirm_opens_on_cancel_and_names_the_account() {
        let confirm = RemoveConfirm::open(2, "ops".to_owned());
        assert_eq!(confirm.title(), "Remove ops?");
        assert_eq!(confirm.number(), 2);
        assert_eq!(confirm.focused(), RemoveButton::Cancel);
    }

    #[test]
    fn enter_presses_the_focused_button_and_tab_moves_the_focus() {
        let mut confirm = RemoveConfirm::open(2, "ops".to_owned());
        assert_eq!(confirm.key("enter"), Some(RemoveButton::Cancel));
        assert!(confirm.key("tab").is_none(), "Tab presses nothing");
        assert_eq!(confirm.focused(), RemoveButton::Remove);
        assert_eq!(confirm.key("enter"), Some(RemoveButton::Remove));
        assert!(confirm.key("tab").is_none());
        assert_eq!(confirm.focused(), RemoveButton::Cancel);
    }

    #[test]
    fn escape_presses_cancel_from_either_button() {
        let mut confirm = RemoveConfirm::open(2, "ops".to_owned());
        assert_eq!(confirm.key("escape"), Some(RemoveButton::Cancel));
        confirm.key("tab");
        assert_eq!(confirm.key("escape"), Some(RemoveButton::Cancel));
        assert_eq!(confirm.focused(), RemoveButton::Remove, "Esc picks Cancel");
    }

    #[test]
    fn remove_waits_for_a_pending_write_and_sends_otherwise() {
        let mut confirm = RemoveConfirm::open(3, "lab".to_owned());
        assert_eq!(confirm.press(RemoveButton::Remove, true), None);
        assert_eq!(confirm.press(RemoveButton::Remove, false), Some(3));
        assert_eq!(confirm.press(RemoveButton::Cancel, true), None);
        assert_eq!(confirm.press(RemoveButton::Cancel, false), None);
    }

    #[test]
    fn the_title_names_the_alias_else_the_email() {
        assert_eq!(
            remove_label(&account(Some("ops"), "ops@example.com")),
            "ops"
        );
        assert_eq!(
            remove_label(&account(None, "sam@example.com")),
            "sam@example.com"
        );
        assert_eq!(
            remove_label(&account(Some("  "), "sam@example.com")),
            "sam@example.com",
            "a blank alias shows the email, as the row does"
        );
    }
}
