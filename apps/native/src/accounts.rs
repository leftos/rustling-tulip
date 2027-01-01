//! Each host's saved agent accounts as its daemon last sent them, for the
//! footer's accounts chip and popover (and the Settings page that reads the
//! same state): the fold of `Accounts` and `AccountsUpdated`, the rule that
//! drops a reply an update overtook, and the plain view models the chip and
//! the popover draw. Plain Rust, fed from the root view's message folds;
//! every time the models show is read against a `now` and a time zone the
//! caller passes.
//!
//! The stale-reply rule: the client counts each host's `AccountsUpdated`
//! broadcasts. A `ListAccounts` or an account write is stamped with that
//! count and its request id, and its `Accounts` reply lands only while it is
//! the pending ask and the count has not moved since; a broadcast always
//! lands. A dropped reply to a write asks for the list again, since it was
//! the only post-write snapshot the client was sent.

use std::collections::HashMap;
use std::fmt::Display;

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use protocol::{
    AccountEventKind, AccountExtraUsage, AccountLoginState, AccountModelLimit, AccountPrepaid,
    AccountSnapshot, AccountUsageStatus, AccountUsageWindow, AutoSwitchState, AutoSwitchStrategy,
    DaemonMessage, FleetVerdict,
};

use crate::target::HostKey;

pub(crate) mod sign_in;

use sign_in::SignIn;

/// How old a row's usage may be before the row shows its age, in minutes.
const STALE_AFTER_MINUTES: i64 = 10;

/// The chip's text while no saved account is the one in use.
pub(crate) const NO_ACTIVE_ACCOUNT: &str = "No active account";
/// The second line of a row whose sign-in the provider refused.
pub(crate) const RELOGIN_LINE: &str = "Log in again from Settings › Accounts";
/// The same row's line on the Settings page, beside its Log in again button.
pub(crate) const RELOGIN_SETTINGS_LINE: &str = "Press Log in again and sign in with this account.";
/// The line of a row whose store the daemon cannot write.
pub(crate) const STORE_READ_ONLY: &str = "Store read-only";
/// The trigger of a switch the user asked for, which raises no toast.
const MANUAL_TRIGGER: &str = "manual";
/// A row's Switch button, and its label while its switch is pending.
const SWITCH_LABEL: &str = "Switch";
const SWITCHING_LABEL: &str = "Switching…";
/// The threshold stepper's step, in percentage points.
const THRESHOLD_STEP: f64 = 5.0;
/// The threshold stepper's lowest value, in percent.
const THRESHOLD_MIN: f64 = 50.0;
/// The threshold stepper's highest value, in percent.
const THRESHOLD_MAX: f64 = 95.0;

/// The Hysteresis stepper's step, lowest and highest value, in percentage
/// points.
const HYSTERESIS_STEP: f64 = 1.0;
const HYSTERESIS_MIN: f64 = 0.0;
const HYSTERESIS_MAX: f64 = 50.0;
/// The Cooldown row's choices, in minutes.
const COOLDOWN_MINUTES: [u64; 6] = [0, 1, 5, 15, 30, 60];
/// The Cooldown row's 0-minute segment.
const OFF_LABEL: &str = "Off";
/// The Strategy row's choices.
const STRATEGY_CHOICES: [(AutoSwitchStrategy, &str); 2] = [
    (AutoSwitchStrategy::Best, "Most headroom"),
    (AutoSwitchStrategy::ConsumeFirst, "Resets soonest"),
];
/// The Forecast window row's choices, in minutes.
const FORECAST_WINDOWS: [(u32, &str); 4] =
    [(30, "30 min"), (60, "1 h"), (120, "2 h"), (180, "3 h")];
/// What a Settings page row says in Remove's place on the account in use.
pub(crate) const SWITCH_FIRST: &str = "Switch first";
/// The page's line while a daemon-driven login runs.
const LOGIN_RUNNING_LINE: &str =
    "Finish the login in its terminal session, “Log in a new account”, in the sidebar.";
/// The page's line after a login added its account.
const LOGIN_SUCCEEDED: &str = "The new account was added.";
/// The page's line after a login failed with no message.
const LOGIN_FAILED: &str = "The login failed.";
/// The page's line after a login was cancelled with no message.
const LOGIN_CANCELLED: &str = "The login was cancelled.";

/// An ask sent to a host: its request id and the host's update count when
/// it was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ask {
    request_id: String,
    updates_at_ask: u64,
}

/// A write sent to a host and not answered yet.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WriteAsk {
    action: WriteAction,
    ask: Ask,
}

/// What the pending write asks a host's daemon to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WriteAction {
    Switch(u32),
    AddLogin,
    LogIn,
    CancelLogin,
    Remove(u32),
    AutoSwitch,
    SpendCredits,
}

/// A daemon-driven login on one host, until the next `LogIn` press or the
/// host's `Welcome`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Login {
    /// The login's terminal session runs; the user finishes it there.
    Running {
        /// Its session, as the daemon named it.
        session_id: Option<String>,
    },
    /// The login ended with `state` and `message`, which the page shows as
    /// its last result.
    Ended {
        state: AccountLoginState,
        message: Option<String>,
    },
}

/// One host's accounts.
#[derive(Debug, Default)]
struct HostAccounts {
    accounts: Vec<AccountSnapshot>,
    auto: Option<AutoSwitchState>,
    /// How many `AccountsUpdated` broadcasts this connection has sent.
    updates_seen: u64,
    /// The newest `ListAccounts` not answered yet.
    list: Option<Ask>,
    /// The account write not answered yet.
    write: Option<WriteAsk>,
    /// The writes Settings' Apply sent and the host has not answered yet;
    /// they hold no slot, so the page's own write stays free.
    applied: Vec<Ask>,
    /// The writes of the last Apply the host refused, by request id; while
    /// any is, its refusal stays shown through other replies, until the
    /// next Apply, the page's own next write or Settings opening again.
    refused_applied: Vec<String>,
    /// The daemon's refusal of the last ask, until the next reply lands.
    error: Option<String>,
    /// The daemon-driven login this connection last heard of.
    login: Option<Login>,
    /// The account whose row's press started it, until the next press.
    login_row: Option<u32>,
}

/// What a fold did: whether it changed what is shown, and whether the
/// client must ask for the list again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Folded {
    pub(crate) changed: bool,
    pub(crate) ask_again: bool,
}

/// Every host's accounts.
#[derive(Debug, Default)]
pub(crate) struct AccountsState {
    hosts: HashMap<HostKey, HostAccounts>,
    /// The `earliest_reset_at` of the last `AllExhausted` toast raised for
    /// each host, until a switch or the host's `Welcome`: the engine sends
    /// one on every tick that finds every account used up.
    exhausted_raised: HashMap<HostKey, Option<DateTime<Utc>>>,
    /// The host the accounts popover showed when it last opened; it keeps
    /// that host while it stays open.
    popover_host: Option<HostKey>,
}

impl AccountsState {
    /// The host the accounts popover showed when it last opened.
    pub(crate) const fn popover_host(&self) -> Option<&HostKey> {
        self.popover_host.as_ref()
    }

    /// The accounts popover opened on `host`.
    pub(crate) fn set_popover_host(&mut self, host: Option<HostKey>) {
        self.popover_host = host;
    }

    /// The body of the account toast `event` from `host` raises, as
    /// [`account_toast`] words it, `wanted` when the Account switches toggle
    /// is on: an `AllExhausted` raises only when its reset differs from the
    /// last one raised for the host, and any switch lets the next one raise.
    pub(crate) fn account_event_toast<Tz: TimeZone>(
        &mut self,
        host: &HostKey,
        event: &AccountEventKind,
        wanted: bool,
        now: DateTime<Utc>,
        tz: &Tz,
    ) -> Option<String>
    where
        Tz::Offset: Display,
    {
        if matches!(event, AccountEventKind::Switched { .. }) {
            self.exhausted_raised.remove(host);
        }
        if !wanted {
            return None;
        }
        if let AccountEventKind::AllExhausted { earliest_reset_at } = event {
            if self.exhausted_raised.get(host) == Some(earliest_reset_at) {
                return None;
            }
            self.exhausted_raised
                .insert(host.clone(), *earliest_reset_at);
        }
        account_toast(event, self.accounts(host), now, tz)
    }

    /// Folds what `msg` from `host` says about its accounts: a broadcast
    /// replaces them, a reply replaces them under the stale-reply rule, and
    /// a `Welcome` forgets everything the host's old connection said.
    pub(crate) fn fold(&mut self, host: &HostKey, msg: &DaemonMessage) -> Folded {
        match msg {
            DaemonMessage::Welcome { .. } => {
                self.exhausted_raised.remove(host);
                Folded {
                    changed: self.hosts.remove(host).is_some(),
                    ask_again: false,
                }
            }
            DaemonMessage::AccountsUpdated { accounts, auto } => {
                let state = self.hosts.entry(host.clone()).or_default();
                state.updates_seen += 1;
                state.accounts.clone_from(accounts);
                state.auto.clone_from(auto);
                Folded {
                    changed: true,
                    ask_again: false,
                }
            }
            DaemonMessage::Accounts {
                accounts,
                auto,
                request_id,
            } => self.reply(host, request_id.as_deref(), accounts, auto.as_ref()),
            DaemonMessage::AccountLogin {
                state,
                session_id,
                message,
                request_id,
            } => self.login_event(
                host,
                *state,
                session_id.as_deref(),
                message.as_deref(),
                request_id.as_deref(),
            ),
            _ => Folded::default(),
        }
    }

    /// The login event `state`, `message`, from `host`: the direct answer to
    /// the pending write `request_id` ends that write, `Started` starts the
    /// run the page shows and a terminal state ends it.
    fn login_event(
        &mut self,
        host: &HostKey,
        state: AccountLoginState,
        session_id: Option<&str>,
        message: Option<&str>,
        request_id: Option<&str>,
    ) -> Folded {
        let Some(host_state) = self.hosts.get_mut(host) else {
            return Folded::default();
        };
        let ours = request_id.is_some_and(|id| {
            host_state
                .write
                .as_ref()
                .is_some_and(|write| write.ask.request_id == id)
        });
        let mut changed = false;
        if ours {
            host_state.write = None;
            changed = true;
        }
        match state {
            AccountLoginState::Started => {
                // A run starting after one ended is someone else's: a press
                // of ours cleared the last run before it was sent.
                if !ours && matches!(host_state.login, Some(Login::Ended { .. })) {
                    host_state.login_row = None;
                }
                if !matches!(host_state.login, Some(Login::Running { .. })) {
                    host_state.login = Some(Login::Running {
                        session_id: session_id.map(str::to_owned),
                    });
                    changed = true;
                }
            }
            AccountLoginState::Succeeded
            | AccountLoginState::Failed
            | AccountLoginState::Cancelled => {
                host_state.login = Some(Login::Ended {
                    state,
                    message: message.map(str::to_owned),
                });
                changed = true;
            }
            AccountLoginState::Unknown => {}
        }
        Folded {
            changed,
            ask_again: false,
        }
    }

    /// The `Accounts` reply `request_id` from `host`.
    fn reply(
        &mut self,
        host: &HostKey,
        request_id: Option<&str>,
        accounts: &[AccountSnapshot],
        auto: Option<&AutoSwitchState>,
    ) -> Folded {
        let (Some(state), Some(id)) = (self.hosts.get_mut(host), request_id) else {
            tracing::debug!(?host, "accounts: dropping a reply no ask is waiting for");
            return Folded::default();
        };
        let (asked, write) = if state.list.as_ref().is_some_and(|ask| ask.request_id == id) {
            (state.list.take(), false)
        } else if state
            .write
            .as_ref()
            .is_some_and(|write| write.ask.request_id == id)
        {
            (state.write.take().map(|write| write.ask), true)
        } else if let Some(at) = state.applied.iter().position(|ask| ask.request_id == id) {
            (Some(state.applied.remove(at)), true)
        } else {
            tracing::debug!(
                ?host,
                "accounts: dropping a reply to an ask no longer pending"
            );
            return Folded::default();
        };
        if asked.is_none_or(|ask| ask.updates_at_ask != state.updates_seen) {
            tracing::debug!(
                ?host,
                write,
                "accounts: dropping a reply an update overtook"
            );
            return Folded {
                changed: write,
                ask_again: write,
            };
        }
        state.accounts = accounts.to_vec();
        state.auto = auto.cloned();
        if state.refused_applied.is_empty() {
            state.error = None;
        }
        Folded {
            changed: true,
            ask_again: false,
        }
    }

    /// A daemon `Error` from `host` answering `request_id`: when it answers
    /// the pending write or list, or a write Apply sent, the ask ends and `message` shows until
    /// the next reply lands. Returns whether it answered either.
    pub(crate) fn refused(&mut self, host: &HostKey, request_id: &str, message: &str) -> bool {
        let Some(state) = self.hosts.get_mut(host) else {
            return false;
        };
        if let Some(write) = state
            .write
            .as_ref()
            .filter(|write| write.ask.request_id == request_id)
        {
            if write.action == WriteAction::LogIn {
                state.login_row = None;
            }
            state.write = None;
        } else if state
            .list
            .as_ref()
            .is_some_and(|ask| ask.request_id == request_id)
        {
            state.list = None;
        } else if let Some(at) = state
            .applied
            .iter()
            .position(|ask| ask.request_id == request_id)
        {
            state.applied.remove(at);
            state.refused_applied.push(request_id.to_owned());
        } else {
            return false;
        }
        state.error = Some(message.to_owned());
        true
    }

    /// The `ListAccounts` `request_id` was sent to `host`; an older one's
    /// reply no longer lands.
    pub(crate) fn sent_list(&mut self, host: &HostKey, request_id: String) {
        let state = self.hosts.entry(host.clone()).or_default();
        state.list = Some(Ask {
            request_id,
            updates_at_ask: state.updates_seen,
        });
    }

    /// The account write `action`, `request_id`, was sent to `host`; the
    /// last refusal goes.
    pub(crate) fn sent_write(&mut self, host: &HostKey, action: WriteAction, request_id: String) {
        let state = self.hosts.entry(host.clone()).or_default();
        state.write = Some(WriteAsk {
            action,
            ask: Ask {
                request_id,
                updates_at_ask: state.updates_seen,
            },
        });
        state.error = None;
        state.refused_applied.clear();
    }

    /// Settings' Apply sent `host` the account write `request_id`; it holds
    /// no slot, and the last refusal goes.
    pub(crate) fn sent_applied(&mut self, host: &HostKey, request_id: String) {
        let state = self.hosts.entry(host.clone()).or_default();
        state.applied.push(Ask {
            request_id,
            updates_at_ask: state.updates_seen,
        });
        state.error = None;
        state.refused_applied.clear();
    }

    /// Whether Settings' Apply write `request_id` to `host` is unanswered.
    pub(crate) fn applied_pending(&self, host: &HostKey, request_id: &str) -> bool {
        self.hosts
            .get(host)
            .is_some_and(|state| state.applied.iter().any(|ask| ask.request_id == request_id))
    }

    /// Whether `host` refused Settings' Apply write `request_id`, until
    /// the next Apply or the page's own next write.
    pub(crate) fn applied_refused(&self, host: &HostKey, request_id: &str) -> bool {
        self.hosts
            .get(host)
            .is_some_and(|state| state.refused_applied.iter().any(|id| id == request_id))
    }

    /// Settings opened: the refusals of an earlier Apply no longer show.
    pub(crate) fn forget_applied_refusals(&mut self) {
        for state in self.hosts.values_mut() {
            if !state.refused_applied.is_empty() {
                state.refused_applied.clear();
                state.error = None;
            }
        }
    }

    /// `host`'s accounts, in its daemon's order; none before it sent any.
    pub(crate) fn accounts(&self, host: &HostKey) -> &[AccountSnapshot] {
        self.hosts.get(host).map_or(&[], |state| &state.accounts)
    }

    /// `host`'s auto-switch state, while its daemon runs an engine.
    pub(crate) fn auto(&self, host: &HostKey) -> Option<&AutoSwitchState> {
        self.hosts.get(host)?.auto.as_ref()
    }

    /// The daemon's refusal of the last ask sent to `host`.
    pub(crate) fn error(&self, host: &HostKey) -> Option<&str> {
        self.hosts.get(host)?.error.as_deref()
    }

    /// The account whose switch `host` has not answered yet.
    pub(crate) fn switching(&self, host: &HostKey) -> Option<u32> {
        match self.hosts.get(host)?.write.as_ref()?.action {
            WriteAction::Switch(number) => Some(number),
            _ => None,
        }
    }

    /// Whether `host` has an account write pending.
    pub(crate) fn writing(&self, host: &HostKey) -> bool {
        self.hosts
            .get(host)
            .is_some_and(|state| state.write.is_some())
    }

    /// The daemon-driven login `host` last heard of, until the next `LogIn`
    /// press or its `Welcome`.
    pub(crate) fn login(&self, host: &HostKey) -> Option<&Login> {
        self.hosts.get(host)?.login.as_ref()
    }

    /// Whether a daemon-driven login runs on `host`.
    pub(crate) fn login_running(&self, host: &HostKey) -> bool {
        matches!(self.login(host), Some(Login::Running { .. }))
    }

    /// A login was asked of `host`, by the press on the row of account `row`
    /// or by the page's own button (`None`): the last run's lines go.
    pub(crate) fn start_login(&mut self, host: &HostKey, row: Option<u32>) {
        if let Some(state) = self.hosts.get_mut(host) {
            state.login = None;
            state.login_row = row;
        }
    }

    /// The listed account whose row's press started the login on `host`.
    pub(crate) fn login_row(&self, host: &HostKey) -> Option<u32> {
        let state = self.hosts.get(host)?;
        state
            .login_row
            .filter(|row| state.accounts.iter().any(|account| account.number == *row))
    }
}

/// The status line the page shows for `login`, or `None` before the host
/// ran a login: the run's state, and the daemon's message when it carried
/// one, its outcome line last.
pub(crate) fn login_status(login: Option<&Login>) -> Option<String> {
    match login? {
        Login::Running { .. } => Some(LOGIN_RUNNING_LINE.to_owned()),
        Login::Ended { state, message } => match state {
            AccountLoginState::Succeeded => Some(LOGIN_SUCCEEDED.to_owned()),
            AccountLoginState::Failed => Some(login_ended(
                "The login failed",
                LOGIN_FAILED,
                message.as_deref(),
                true,
            )),
            AccountLoginState::Cancelled => Some(login_ended(
                "The login was cancelled",
                LOGIN_CANCELLED,
                message.as_deref(),
                false,
            )),
            AccountLoginState::Started | AccountLoginState::Unknown => None,
        },
    }
}

/// The page's line for a login that ended: no message reads as `plain`, and
/// otherwise `message`'s first line is the daemon's reason and the lines
/// after it are the login's own screen, which reads first so the reason
/// comes last. A `failed` login drops the screen lines that say the login
/// succeeded, so the CLI's success line never reads above the failure.
fn login_ended(outcome: &str, plain: &str, message: Option<&str>, failed: bool) -> String {
    let Some(message) = message else {
        return plain.to_owned();
    };
    let Some((reason, screen)) = message.split_once('\n') else {
        return format!("{outcome}: {message}");
    };
    let screen: Vec<&str> = screen
        .lines()
        .filter(|line| !(failed && line.to_lowercase().contains("login successful")))
        .collect();
    if screen.is_empty() {
        return format!("{outcome}: {reason}");
    }
    format!("{}\n{outcome}: {reason}", screen.join("\n"))
}

/// How a usage bar and its percentage are coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Level {
    /// Below 80 %: the periwinkle fill.
    Normal,
    /// 80 % or more.
    Asking,
    /// 90 % or more.
    Danger,
    /// A row out of rotation.
    Faint,
}

/// One usage window's bar: its percentage text, its fill share (at least
/// 1 %, at most all) and its level.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Bar {
    pub(crate) pct: String,
    pub(crate) fill: f32,
    pub(crate) level: Level,
}

/// The level of a window used `pct` percent.
fn level(pct: f64) -> Level {
    if pct >= 90.0 {
        Level::Danger
    } else if pct >= 80.0 {
        Level::Asking
    } else {
        Level::Normal
    }
}

/// `window`'s bar; a `dim` row's is faint.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the fill is a share between 0.01 and 1"
)]
pub(crate) fn bar(window: &AccountUsageWindow, dim: bool) -> Bar {
    let pct = if window.pct.is_finite() {
        window.pct
    } else {
        0.0
    };
    Bar {
        pct: format!("{pct:.0}%"),
        fill: (pct / 100.0).clamp(0.01, 1.0) as f32,
        level: if dim { Level::Faint } else { level(pct) },
    }
}

/// The name an account goes by: its alias, else its email.
pub(crate) fn display_name(account: &AccountSnapshot) -> &str {
    alias(account).unwrap_or(&account.email)
}

/// An account's alias, when it has a non-empty one.
fn alias(account: &AccountSnapshot) -> Option<&str> {
    account
        .alias
        .as_deref()
        .filter(|alias| !alias.trim().is_empty())
}

/// The footer chip: the account in use and its two windows, or
/// [`NO_ACTIVE_ACCOUNT`] with no bars.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chip {
    pub(crate) name: String,
    pub(crate) five_hour: Option<Bar>,
    pub(crate) seven_day: Option<Bar>,
    /// The account in use, its sign-in refused: no bars, the danger dot.
    pub(crate) signed_out: bool,
}

impl Chip {
    /// The chip as one line: `{name} · 5h {pct} · 7d {pct}`, a window the
    /// account has none of left out.
    pub(crate) fn text(&self) -> String {
        if self.signed_out {
            return format!("{} · {}", self.name, Tag::SignInRefused.text());
        }
        std::iter::once(self.name.clone())
            .chain(
                [("5h", &self.five_hour), ("7d", &self.seven_day)]
                    .into_iter()
                    .filter_map(|(label, bar)| {
                        bar.as_ref().map(|bar| format!("{label} {}", bar.pct))
                    }),
            )
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// The chip for a host that `supports` the accounts feature and lists
/// `accounts`; none when it does not list the feature or keeps no account.
pub(crate) fn chip(supports: bool, accounts: &[AccountSnapshot]) -> Option<Chip> {
    if !supports || accounts.is_empty() {
        return None;
    }
    let Some(active) = accounts.iter().find(|account| account.active) else {
        return Some(Chip {
            name: NO_ACTIVE_ACCOUNT.to_owned(),
            five_hour: None,
            seven_day: None,
            signed_out: false,
        });
    };
    if active.status == AccountUsageStatus::ReloginRequired {
        return Some(signed_out_chip(active));
    }
    Some(Chip {
        name: display_name(active).to_owned(),
        five_hour: active.five_hour.as_ref().map(|window| bar(window, false)),
        seven_day: active.seven_day.as_ref().map(|window| bar(window, false)),
        signed_out: false,
    })
}

/// What [`chip_host`] knows about one host the window holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChipCandidate {
    pub(crate) host: HostKey,
    /// Its connection is open, it is no other host's duplicate.
    pub(crate) connected: bool,
    /// Its connection lists the accounts feature and its list is not empty.
    pub(crate) listed: bool,
}

/// The host whose accounts the footer chip and popover show, from `hosts`
/// (This PC first, then the remote hosts in saved order): the focused
/// pane's host when it is connected and lists accounts, else This PC when
/// it does, else the first connected remote host that does; `None` when
/// no host does.
pub(crate) fn chip_host(focused: &HostKey, hosts: &[ChipCandidate]) -> Option<HostKey> {
    let shows = |candidate: &&ChipCandidate| {
        candidate.listed && (candidate.connected || candidate.host == HostKey::Local)
    };
    hosts
        .iter()
        .filter(shows)
        .find(|candidate| candidate.host == *focused)
        .or_else(|| {
            hosts
                .iter()
                .filter(shows)
                .find(|candidate| candidate.host == HostKey::Local)
        })
        .or_else(|| hosts.iter().find(shows))
        .map(|candidate| candidate.host.clone())
}

/// The chip of `active`, whose sign-in was refused: its name and the tag,
/// no stale usage.
fn signed_out_chip(active: &AccountSnapshot) -> Chip {
    Chip {
        name: display_name(active).to_owned(),
        five_hour: None,
        seven_day: None,
        signed_out: true,
    }
}

/// The tag after a row's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tag {
    InUse,
    SignInRefused,
    OutOfRotation,
}

impl Tag {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::InUse => "In use",
            Self::SignInRefused => "sign-in refused",
            Self::OutOfRotation => "out of rotation",
        }
    }
}

/// One window line of a row: `5h`, `7d`, or a per-model limit labelled
/// `{model} 7d`, its bar and its reset text, which is danger-coloured when
/// the window is used up.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WindowLine {
    pub(crate) label: String,
    pub(crate) bar: Bar,
    pub(crate) reset: String,
    pub(crate) used_up: bool,
}

/// The width of a usage line's label column, at the UI text size, so every
/// line's bar and percentage line up whatever its label ("5h", "7d",
/// "Fable 7d").
pub(crate) const WINDOW_LABEL_WIDTH: f32 = 60.0;

/// A row's Switch button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SwitchButton {
    pub(crate) label: &'static str,
    pub(crate) enabled: bool,
}

/// One account's row in the popover.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Row {
    pub(crate) number: u32,
    pub(crate) name: String,
    /// The muted text after the name: the email beside an alias, and a
    /// stale row's age as `· {age}`.
    pub(crate) detail: Option<String>,
    pub(crate) active: bool,
    pub(crate) dim: bool,
    pub(crate) tag: Option<Tag>,
    pub(crate) reason: Option<&'static str>,
    pub(crate) windows: Vec<WindowLine>,
    /// The monthly extra-usage spend line, after the window lines.
    pub(crate) extra: Option<TextLine>,
    /// The prepaid balance line, after the extra-usage line.
    pub(crate) prepaid: Option<TextLine>,
    /// Whether the auto-switch may spend this account's prepaid credits;
    /// `None` on a row whose sign-in was refused, which offers no toggle.
    pub(crate) spend_credits: Option<bool>,
    pub(crate) switch: Option<SwitchButton>,
    /// What the sign-in's end makes the row say and offer, in place of the
    /// usual.
    pub(crate) sign_in: Option<SignIn>,
}

impl Row {
    /// Whether the provider refused the account's sign-in, so the user must
    /// log in again.
    pub(crate) fn relogin(&self) -> bool {
        self.reason == Some(RELOGIN_LINE)
    }

    /// The row's line on the Settings page: a refused sign-in says what to
    /// press there; any other reason reads as in the popover.
    pub(crate) fn settings_reason(&self) -> Option<&str> {
        match &self.sign_in {
            Some(sign_in) => Some(&sign_in.settings),
            None if self.relogin() => Some(RELOGIN_SETTINGS_LINE),
            None => self.reason,
        }
    }

    /// The row's line in the popover.
    pub(crate) fn popover_reason(&self) -> Option<&str> {
        self.sign_in
            .as_ref()
            .map(|sign_in| sign_in.popover.as_str())
            .or(self.reason)
    }

    /// Whether the Settings row offers Log in again.
    pub(crate) fn offers_log_in(&self) -> bool {
        self.sign_in
            .as_ref()
            .map_or_else(|| self.relogin(), |sign_in| sign_in.button)
    }

    /// Whether the row's line takes the asking colour.
    pub(crate) fn reason_asking(&self) -> bool {
        self.sign_in.as_ref().is_some_and(|sign_in| sign_in.asking)
    }
}

/// How a row's text line is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Normal,
    Muted,
    Danger,
}

/// A row's labelled text line with no bar: `Extra` or `Prepaid`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextLine {
    pub(crate) label: &'static str,
    pub(crate) text: String,
    pub(crate) tone: Tone,
}

/// The labels of a row's spend lines.
const EXTRA_LABEL: &str = "Extra";
const PREPAID_LABEL: &str = "Prepaid";
/// The Extra line while extra usage is off.
const EXTRA_OFF: &str = "off";

/// The rows of `list` at `now` in time zone `tz`, as [`row`] words each, with
/// what its sign-in's end says and offers.
pub(crate) fn rows<Tz: TimeZone>(
    list: &[AccountSnapshot],
    switching: Option<u32>,
    writing: bool,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Vec<Row>
where
    Tz::Offset: Display,
{
    let others = list.len() > 1;
    list.iter()
        .map(|account| Row {
            sign_in: sign_in::sign_in(account, others, now, tz),
            ..row(account, switching, writing, now, tz)
        })
        .collect()
}

/// `account`'s row at `now` in time zone `tz`, while the switch to
/// `switching` is pending (none pending: `None`) and `writing` says an
/// account write is pending. The active row and a row whose sign-in was
/// refused offer no Switch; while any write is pending, no row's Switch
/// takes a click.
fn row<Tz: TimeZone>(
    account: &AccountSnapshot,
    switching: Option<u32>,
    writing: bool,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Row
where
    Tz::Offset: Display,
{
    let relogin = account.status == AccountUsageStatus::ReloginRequired;
    // Only a dimmed row's bars go faint; the account in use keeps its
    // levels even out of rotation.
    let dim = !account.active && (relogin || account.disabled);
    let tag = if account.active {
        Some(Tag::InUse)
    } else if relogin {
        Some(Tag::SignInRefused)
    } else if account.disabled {
        Some(Tag::OutOfRotation)
    } else {
        None
    };
    let reason = if relogin {
        Some(RELOGIN_LINE)
    } else if account.status == AccountUsageStatus::StoreUnwritable {
        Some(STORE_READ_ONLY)
    } else {
        None
    };
    let windows = if relogin {
        Vec::new()
    } else {
        let mut windows = [("5h", &account.five_hour), ("7d", &account.seven_day)]
            .into_iter()
            .filter_map(|(label, window)| {
                window
                    .as_ref()
                    .map(|window| window_line(label, window, dim, now, tz))
            })
            .collect::<Vec<WindowLine>>();
        windows.extend(model_lines(&account.model_limits, dim, now, tz));
        windows
    };
    let switch = (!account.active && !relogin).then(|| SwitchButton {
        label: if switching == Some(account.number) {
            SWITCHING_LABEL
        } else {
            SWITCH_LABEL
        },
        enabled: switching.is_none() && !writing,
    });
    let age = stale_age(account.fetched_at, now);
    let (extra, prepaid) = if relogin {
        (None, None)
    } else {
        spend_lines(account, now, tz)
    };
    let alias = alias(account);
    let detail = match (alias, age) {
        (Some(_), Some(age)) => Some(format!("{} · {age}", account.email)),
        (Some(_), None) => Some(account.email.clone()),
        (None, Some(age)) => Some(format!("· {age}")),
        (None, None) => None,
    };
    Row {
        number: account.number,
        name: display_name(account).to_owned(),
        detail,
        active: account.active,
        dim,
        tag,
        reason,
        windows,
        extra,
        prepaid,
        spend_credits: (!relogin).then_some(account.may_spend_credits),
        switch,
        sign_in: None,
    }
}

/// How long ago `fetched_at` was, once it is older than
/// [`STALE_AFTER_MINUTES`]; `None` while fresh or never fetched.
fn stale_age(fetched_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Option<String> {
    fetched_at
        .map(|at| now - at)
        .filter(|elapsed| *elapsed > TimeDelta::minutes(STALE_AFTER_MINUTES))
        .map(age_text)
}

/// `account`'s Extra and Prepaid lines at `now` in time zone `tz`, each
/// `None` when the daemon sent nothing for it.
fn spend_lines<Tz: TimeZone>(
    account: &AccountSnapshot,
    now: DateTime<Utc>,
    tz: &Tz,
) -> (Option<TextLine>, Option<TextLine>)
where
    Tz::Offset: Display,
{
    let extra = account
        .extra_usage
        .as_ref()
        .map(|extra| extra_line(extra, tz));
    let prepaid = account
        .prepaid
        .as_ref()
        .map(|prepaid| prepaid_line(prepaid, now));
    (extra, prepaid)
}

/// The Extra line: `off` while extra usage is off, else this month's
/// spend against its limit (or `no limit`), the reset's local date and
/// whether the limit is reached.
fn extra_line<Tz: TimeZone>(extra: &AccountExtraUsage, tz: &Tz) -> TextLine
where
    Tz::Offset: Display,
{
    if !extra.enabled || extra.user_disabled {
        return TextLine {
            label: EXTRA_LABEL,
            text: EXTRA_OFF.to_owned(),
            tone: Tone::Muted,
        };
    }
    let currency = extra.currency.as_deref();
    let used = money(extra.used.unwrap_or(0.0), currency);
    let mut parts = vec![match extra.limit {
        Some(limit) => format!("{used} of {}", money(limit, currency)),
        None => format!("{used} used · no limit"),
    }];
    if let Some(at) = extra.resets_at {
        parts.push(format!("resets {}", at.with_timezone(tz).format("%b %-d")));
    }
    if extra.spend_limit_reached {
        parts.push("limit reached".to_owned());
    }
    TextLine {
        label: EXTRA_LABEL,
        text: parts.join(" · "),
        tone: if extra.spend_limit_reached {
            Tone::Danger
        } else {
            Tone::Normal
        },
    }
}

/// The Prepaid line: the balance, whether it reloads on its own, and its
/// age once stale; a zero balance is muted.
fn prepaid_line(prepaid: &AccountPrepaid, now: DateTime<Utc>) -> TextLine {
    let mut text = minor_money(
        prepaid.amount_minor,
        prepaid.exponent,
        prepaid.currency.as_deref(),
    );
    if prepaid.auto_reload == Some(true) {
        text.push_str(" · auto-reload");
    }
    if let Some(age) = stale_age(prepaid.fetched_at, now) {
        text.push_str(" · ");
        text.push_str(&age);
    }
    TextLine {
        label: PREPAID_LABEL,
        text,
        tone: if prepaid.amount_minor == 0 {
            Tone::Muted
        } else {
            Tone::Normal
        },
    }
}

/// `amount` major units of `currency` with two decimals and thousands
/// separators, rounded half away from zero: `$`, `€` or `£` before the
/// amount for USD, EUR and GBP, any other code after it, none bare.
pub(crate) fn money(amount: f64, currency: Option<&str>) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a spend in cents fits an i64; `as` saturates past it"
    )]
    let cents = (amount * 100.0).round() as i64;
    cents_money(cents, currency)
}

/// `amount_minor / 10^exponent` units of `currency` as [`money`] writes
/// it, rounded to two decimals from the integer, half away from zero.
pub(crate) fn minor_money(amount_minor: i64, exponent: u32, currency: Option<&str>) -> String {
    let cents = if exponent <= 2 {
        amount_minor.saturating_mul(10_i64.pow(2 - exponent))
    } else {
        match 10_i64.checked_pow(exponent - 2) {
            Some(divisor) => {
                let whole = amount_minor / divisor;
                let rest = (amount_minor % divisor).unsigned_abs();
                if rest.saturating_mul(2) >= divisor.unsigned_abs() {
                    whole + amount_minor.signum()
                } else {
                    whole
                }
            }
            None => 0,
        }
    };
    cents_money(cents, currency)
}

/// `cents` hundredths of `currency`, as [`money`] writes them.
fn cents_money(cents: i64, currency: Option<&str>) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.unsigned_abs();
    let digits = (abs / 100).to_string();
    let mut whole = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            whole.push(',');
        }
        whole.push(digit);
    }
    let amount = format!("{whole}.{:02}", abs % 100);
    match currency {
        Some("USD") => format!("{sign}${amount}"),
        Some("EUR") => format!("{sign}€{amount}"),
        Some("GBP") => format!("{sign}£{amount}"),
        Some(code) => format!("{sign}{amount} {code}"),
        None => format!("{sign}{amount}"),
    }
}

/// The line for `window`, labelled `label`, of a row `dim` or not.
fn window_line<Tz: TimeZone>(
    label: impl Into<String>,
    window: &AccountUsageWindow,
    dim: bool,
    now: DateTime<Utc>,
    tz: &Tz,
) -> WindowLine
where
    Tz::Offset: Display,
{
    let used_up = window.pct >= 100.0;
    let reset = match (used_up, window.resets_at) {
        (true, Some(at)) => format!("used up · back {}", clock(at, now, tz)),
        (true, None) => "used up".to_owned(),
        (false, Some(at)) => format!("resets {}", clock(at, now, tz)),
        (false, None) => "not started".to_owned(),
    };
    WindowLine {
        label: label.into(),
        bar: bar(window, dim),
        reset,
        used_up,
    }
}

/// The per-model limit lines of a row: one per limit whose displayed
/// percentage is above zero, in the daemon's order, each labelled
/// `{model} 7d`.
fn model_lines<Tz: TimeZone>(
    limits: &[AccountModelLimit],
    dim: bool,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Vec<WindowLine>
where
    Tz::Offset: Display,
{
    limits
        .iter()
        .filter(|limit| {
            limit.pct > 0.0 && limit.pct.is_finite() && format!("{:.0}", limit.pct) != "0"
        })
        .map(|limit| {
            window_line(
                format!("{} 7d", limit.model),
                &AccountUsageWindow {
                    pct: limit.pct,
                    resets_at: limit.resets_at,
                },
                dim,
                now,
                tz,
            )
        })
        .collect()
}

/// A label as a selector id: lowercased, each run of other characters
/// collapsed to one `-`, and the ends trimmed of `-`.
pub(crate) fn label_slug(label: &str) -> String {
    let mut slug = String::with_capacity(label.len());
    let mut dash = false;
    for ch in label.chars() {
        if ch.is_alphanumeric() {
            slug.extend(ch.to_lowercase());
            dash = false;
        } else if !dash {
            slug.push('-');
            dash = true;
        }
    }
    slug.trim_matches('-').to_owned()
}

/// `at` on the wall clock of `tz`: `HH:MM` on `now`'s day, else
/// `Ddd HH:MM`.
fn clock<Tz: TimeZone>(at: DateTime<Utc>, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    let local = at.with_timezone(tz);
    if local.date_naive() == now.with_timezone(tz).date_naive() {
        local.format("%H:%M").to_string()
    } else {
        local.format("%a %H:%M").to_string()
    }
}

/// The body of the account toast `event` raises, its accounts named from
/// `accounts` (a number not listed is `account {n}`) and a reset time read
/// against `now` on the wall clock of `tz`; `None` for an event that raises
/// no toast: a manual switch, a quarantine change or an unknown event.
pub(crate) fn account_toast<Tz: TimeZone>(
    event: &AccountEventKind,
    accounts: &[AccountSnapshot],
    now: DateTime<Utc>,
    tz: &Tz,
) -> Option<String>
where
    Tz::Offset: Display,
{
    let name = |number: u32| {
        accounts
            .iter()
            .find(|account| account.number == number)
            .map_or_else(
                || format!("account {number}"),
                |account| display_name(account).to_owned(),
            )
    };
    match event {
        AccountEventKind::Switched { trigger, .. } if trigger == MANUAL_TRIGGER => None,
        AccountEventKind::Switched {
            from: Some(from),
            to,
            ..
        } => Some(format!("Switched from {} to {}", name(*from), name(*to))),
        AccountEventKind::Switched { from: None, to, .. } => {
            Some(format!("Switched to {}", name(*to)))
        }
        AccountEventKind::AllExhausted {
            earliest_reset_at: Some(at),
        } => Some(format!(
            "All accounts are used up; the first is back {}",
            clock(*at, now, tz)
        )),
        AccountEventKind::AllExhausted {
            earliest_reset_at: None,
        } => Some("All accounts are used up".to_owned()),
        AccountEventKind::Halted { message } => Some(format!("Auto-switch stopped: {message}")),
        AccountEventKind::Quarantined { .. }
        | AccountEventKind::Unquarantined { .. }
        | AccountEventKind::Unknown => None,
    }
}

/// The popover's title: the agent's display name and " accounts", or
/// "Accounts" before the host listed an agent.
pub(crate) fn header(agent_label: Option<&str>) -> String {
    agent_label.map_or_else(
        || "Accounts".to_owned(),
        |label| format!("{label} accounts"),
    )
}

/// The threshold one step from `current` (5 percentage points, within 50 to
/// 95), or `None` past the bound.
pub(crate) fn threshold_step(current: f64, up: bool) -> Option<f64> {
    let next = if up {
        (current / THRESHOLD_STEP).floor() * THRESHOLD_STEP + THRESHOLD_STEP
    } else {
        (current / THRESHOLD_STEP).ceil() * THRESHOLD_STEP - THRESHOLD_STEP
    };
    (THRESHOLD_MIN..=THRESHOLD_MAX)
        .contains(&next)
        .then_some(next)
}

/// The hysteresis one step from `current` (1 percentage point, within 0 to
/// 50), or `None` past the bound; a value outside the bounds steps back
/// onto the nearer one.
pub(crate) fn hysteresis_step(current: f64, up: bool) -> Option<f64> {
    let next = if up {
        (current.floor() + HYSTERESIS_STEP).max(HYSTERESIS_MIN)
    } else {
        (current.ceil() - HYSTERESIS_STEP).min(HYSTERESIS_MAX)
    };
    (HYSTERESIS_MIN..=HYSTERESIS_MAX)
        .contains(&next)
        .then_some(next)
}

/// What stands in a row's Remove place on the Settings page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Removal {
    /// The Remove button.
    Remove,
    /// The account in use: the text [`SWITCH_FIRST`], no button.
    SwitchFirst,
}

/// The buttons a Settings page row has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RowActions {
    /// Switch, as the popover offers it.
    pub(crate) switch: bool,
    pub(crate) up: bool,
    pub(crate) down: bool,
    pub(crate) removal: Removal,
}

/// The buttons of `row`, place `index` of `count` rows: Switch where the
/// popover offers it, Up but on the first, Down but on the last, and Remove
/// but on the account in use, which says [`SWITCH_FIRST`] instead.
pub(crate) fn row_actions(row: &Row, index: usize, count: usize) -> RowActions {
    RowActions {
        switch: row.switch.is_some(),
        up: index > 0,
        down: index + 1 < count,
        removal: if row.active {
            Removal::SwitchFirst
        } else {
            Removal::Remove
        },
    }
}

/// The rotation order of `accounts` with account `number` moved one place
/// `up` or down; `None` when it is not listed or already at that end.
pub(crate) fn moved_order(accounts: &[AccountSnapshot], number: u32, up: bool) -> Option<Vec<u32>> {
    let mut order: Vec<u32> = accounts.iter().map(|account| account.number).collect();
    let at = order.iter().position(|listed| *listed == number)?;
    let to = if up {
        at.checked_sub(1)?
    } else {
        Some(at + 1).filter(|to| *to < order.len())?
    };
    order.swap(at, to);
    Some(order)
}

/// What an edit of the alias field sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AliasChange {
    Set(String),
    Clear,
}

impl AliasChange {
    /// The `alias` of the `SetAccountAlias` it sends.
    pub(crate) fn alias(self) -> Option<String> {
        match self {
            Self::Set(alias) => Some(alias),
            Self::Clear => None,
        }
    }
}

/// What an edit of the alias field to `typed` sends over the alias
/// `current`, both read trimmed: `None` when it changes nothing, a blank
/// field clearing it.
pub(crate) fn alias_change(current: Option<&str>, typed: &str) -> Option<AliasChange> {
    let typed = typed.trim();
    let current = current.map_or("", str::trim);
    (typed != current).then(|| {
        if typed.is_empty() {
            AliasChange::Clear
        } else {
            AliasChange::Set(typed.to_owned())
        }
    })
}

/// The note under Add current login, naming the agent `agent_label` (the
/// descriptor's label), or "the agent" before the host listed one.
pub(crate) fn add_login_note(agent_label: Option<&str>) -> String {
    let agent = agent_label.unwrap_or("the agent");
    format!(
        "Saves the login {agent} is using now. Don't /logout first: logging out can revoke the account you're leaving."
    )
}

/// One segment of a Settings choice row: the value it sends, its label and
/// whether it shows selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Segment<T> {
    pub(crate) value: T,
    pub(crate) label: String,
    pub(crate) selected: bool,
}

/// A cooldown of `secs` as a segment label: [`OFF_LABEL`], `{n} min`, or
/// `{n} s` for a value of no whole minutes.
fn cooldown_label(secs: u64) -> String {
    if secs == 0 {
        OFF_LABEL.to_owned()
    } else if secs.is_multiple_of(60) {
        format!("{} min", secs / 60)
    } else {
        format!("{secs} s")
    }
}

/// The Cooldown row's segments, in seconds, `current_secs` selected; a
/// current value off the list is a segment of its own, in its place by
/// value.
pub(crate) fn cooldown_segments(current_secs: u64) -> Vec<Segment<u64>> {
    let mut choices: Vec<u64> = COOLDOWN_MINUTES
        .iter()
        .map(|minutes| minutes * 60)
        .collect();
    if !choices.contains(&current_secs) {
        choices.push(current_secs);
        choices.sort_unstable();
    }
    choices
        .into_iter()
        .map(|value| Segment {
            value,
            label: cooldown_label(value),
            selected: value == current_secs,
        })
        .collect()
}

/// The Strategy row's segments, `current` selected; a strategy this build
/// does not know selects neither.
pub(crate) fn strategy_segments(current: AutoSwitchStrategy) -> Vec<Segment<AutoSwitchStrategy>> {
    STRATEGY_CHOICES
        .iter()
        .map(|(value, label)| Segment {
            value: *value,
            label: (*label).to_owned(),
            selected: *value == current,
        })
        .collect()
}

/// The Forecast window row's segments, in minutes, `current` selected; none
/// is while the host reports none or one off the list.
pub(crate) fn window_segments(current: Option<u32>) -> Vec<Segment<u32>> {
    FORECAST_WINDOWS
        .iter()
        .map(|(value, label)| Segment {
            value: *value,
            label: (*label).to_owned(),
            selected: Some(*value) == current,
        })
        .collect()
}

/// Why the engine is paused, while it is.
pub(crate) fn paused_line(auto: Option<&AutoSwitchState>) -> Option<String> {
    auto?
        .paused_reason
        .as_deref()
        .map(|reason| format!("Auto-switch paused: {reason}"))
}

/// The fleet forecast, while the engine sends a verdict.
pub(crate) fn forecast<Tz: TimeZone>(
    auto: Option<&AutoSwitchState>,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Option<String>
where
    Tz::Offset: Display,
{
    auto?
        .fleet_verdict
        .as_ref()
        .map(|verdict| verdict_line(verdict, now, tz))
}

/// The forecast's text for `verdict`.
fn verdict_line<Tz: TimeZone>(verdict: &FleetVerdict, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    let mut parts = vec![match verdict.blocked_at {
        _ if !verdict.runs_dry => "Rotation lasts the next 7 days".to_owned(),
        Some(at) if !blocked_now(verdict, now) => format!("Runs dry at {}", clock(at, now, tz)),
        _ => "All accounts used up".to_owned(),
    }];
    if verdict.runs_dry
        && let Some(back) = verdict.resumes_at
    {
        parts.push(format!("back {}", clock(back, now, tz)));
    }
    parts.push(match verdict.accounts {
        1 => "1 account".to_owned(),
        n => format!("{n} accounts"),
    });
    parts.join(" · ")
}

/// Whether every account is dry now: the timeline has a gap that has
/// begun, or one with no start.
pub(crate) fn blocked_now(verdict: &FleetVerdict, now: DateTime<Utc>) -> bool {
    verdict.runs_dry && verdict.blocked_at.is_none_or(|at| at <= now)
}

/// What the fleet card says about the accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FleetKind {
    /// They last the week at the current pace.
    Lasts,
    /// They run dry later at the current pace.
    RunsDry,
    /// Every account is blocked now.
    BlockedNow,
}

/// The Dashboard's accounts card, read from the fleet verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetCard {
    pub kind: FleetKind,
    pub title: String,
    /// When and for how long: `in …` and `for …` for a later run-dry,
    /// `until …` and `in …` for a blocked fleet.
    pub lines: Vec<String>,
    /// The forecast line.
    pub detail: String,
    /// The queue strip's accounts chip; none while the accounts last.
    pub chip: Option<String>,
}

/// The card for `verdict` read against `now` on the wall clock of `tz`;
/// none without a verdict.
pub(crate) fn fleet_card<Tz: TimeZone>(
    verdict: Option<&FleetVerdict>,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Option<FleetCard>
where
    Tz::Offset: Display,
{
    let verdict = verdict?;
    let detail = verdict_line(verdict, now, tz);
    Some(match verdict.blocked_at {
        _ if !verdict.runs_dry => FleetCard {
            kind: FleetKind::Lasts,
            title: "The accounts last the week.".to_owned(),
            lines: Vec::new(),
            detail,
            chip: None,
        },
        Some(at) if !blocked_now(verdict, now) => {
            runs_dry_card(at, verdict.resumes_at, now, tz, detail)
        }
        _ => blocked_card(verdict.resumes_at, now, tz, detail),
    })
}

/// The card for accounts that run dry at `at`, back at `resumes`.
fn runs_dry_card<Tz: TimeZone>(
    at: DateTime<Utc>,
    resumes: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    tz: &Tz,
    detail: String,
) -> FleetCard
where
    Tz::Offset: Display,
{
    let when = at.with_timezone(tz).format("%a %H:%M").to_string();
    let span = span_text(at - now);
    let mut lines = vec![format!("in {span}")];
    if let Some(back) = resumes {
        lines.push(format!("for {}", span_text(back - at)));
    }
    FleetCard {
        kind: FleetKind::RunsDry,
        title: format!("Accounts run dry {when}"),
        lines,
        detail,
        chip: Some(format!("Accounts dry {when} · in {span}")),
    }
}

/// The card for a fleet blocked now, back at `resumes`.
fn blocked_card<Tz: TimeZone>(
    resumes: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    tz: &Tz,
    detail: String,
) -> FleetCard
where
    Tz::Offset: Display,
{
    let (lines, chip) = match resumes {
        Some(back) => {
            let until = back.with_timezone(tz).format("%H:%M").to_string();
            (
                vec![
                    format!("until {until}"),
                    format!("in {}", span_text(back - now)),
                ],
                format!("All accounts blocked · until {until}"),
            )
        }
        None => (Vec::new(), "All accounts blocked".to_owned()),
    };
    FleetCard {
        kind: FleetKind::BlockedNow,
        title: "All accounts blocked now".to_owned(),
        lines,
        detail,
        chip: Some(chip),
    }
}

/// A span as `{d}d {h}h {mm}m`, `{h}h {mm}m` or `{m}m`; a negative one
/// reads as `0m`.
fn span_text(span: TimeDelta) -> String {
    let minutes = span.num_minutes().max(0);
    let (days, hours, mins) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    if days > 0 {
        format!("{days}d {hours}h {mins:02}m")
    } else if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else {
        format!("{mins}m")
    }
}

/// The popover's footer: when the newest fetch among `accounts` was made;
/// none before any was.
pub(crate) fn checked_line(accounts: &[AccountSnapshot], now: DateTime<Utc>) -> Option<String> {
    let newest = accounts
        .iter()
        .filter_map(|account| account.fetched_at)
        .max()?;
    Some(format!("checked {}", age_text(now - newest)))
}

/// How long ago something `elapsed` back happened: `{n}s ago`, `{n}m ago`
/// or `{n}h ago`; a time ahead of the clock reads as just now.
pub(crate) fn age_text(elapsed: TimeDelta) -> String {
    let secs = elapsed.num_seconds().max(0);
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3600)
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use chrono::{DateTime, FixedOffset, TimeDelta, TimeZone, Utc};
    use protocol::{
        AccountEventKind, AccountExtraUsage, AccountKind, AccountLoginState, AccountModelLimit,
        AccountPrepaid, AccountSnapshot, AccountUsageStatus, AccountUsageWindow, AutoSwitchState,
        AutoSwitchStrategy, DaemonMessage, FleetVerdict, FleetWindow,
    };

    use super::{
        AccountsState, AliasChange, ChipCandidate, FleetKind, Level, Login, RELOGIN_LINE,
        RELOGIN_SETTINGS_LINE, Removal, RowActions, STORE_READ_ONLY, Segment, Tag, Tone,
        WriteAction, account_toast, add_login_note, age_text, alias_change, bar, checked_line,
        chip, chip_host, cooldown_segments, fleet_card, forecast, header, hysteresis_step,
        label_slug, login_status, minor_money, money, moved_order, paused_line, row, row_actions,
        strategy_segments, threshold_step, window_segments,
    };
    use crate::target::HostKey;

    /// Wednesday 4 November 2026, noon.
    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 4, 12, 0, 0)
            .single()
            .unwrap_or_default()
    }

    fn window(pct: f64, resets_at: Option<DateTime<Utc>>) -> AccountUsageWindow {
        AccountUsageWindow { pct, resets_at }
    }

    /// Account `number` aliased `alias`, both windows used a little and
    /// fetched just now.
    fn account(number: u32, alias: &str) -> AccountSnapshot {
        AccountSnapshot {
            number,
            email: format!("{alias}@example.com"),
            alias: Some(alias.to_owned()),
            organization_name: None,
            kind: AccountKind::Oauth,
            active: false,
            disabled: false,
            status: AccountUsageStatus::Ok,
            five_hour: Some(window(34.0, Some(now() + TimeDelta::hours(2)))),
            seven_day: Some(window(12.0, Some(now() + TimeDelta::days(2)))),
            model_limits: Vec::new(),
            extra_usage: None,
            prepaid: None,
            may_spend_credits: false,
            sign_in_ends_at: None,
            fetched_at: Some(now()),
            error: None,
        }
    }

    fn active(number: u32) -> AccountSnapshot {
        AccountSnapshot {
            active: true,
            ..account(number, &format!("a{number}"))
        }
    }

    fn auto(paused: Option<&str>) -> AutoSwitchState {
        AutoSwitchState {
            enabled: true,
            threshold_pct: 90.0,
            hysteresis_pct: 5.0,
            cooldown_secs: 300,
            strategy: AutoSwitchStrategy::Best,
            rate_window_minutes: None,
            paused_reason: paused.map(str::to_owned),
            warm_up_done: true,
            last_decision: None,
            fleet_verdict: None,
            continue_across_accounts: None,
        }
    }

    fn updated(accounts: Vec<AccountSnapshot>) -> DaemonMessage {
        DaemonMessage::AccountsUpdated {
            accounts,
            auto: None,
        }
    }

    fn reply(id: Option<&str>, accounts: Vec<AccountSnapshot>) -> DaemonMessage {
        DaemonMessage::Accounts {
            accounts,
            auto: None,
            request_id: id.map(str::to_owned),
        }
    }

    fn welcome() -> DaemonMessage {
        DaemonMessage::Welcome {
            protocol_version: 1,
            supported_versions: vec![1],
            features: Vec::new(),
            daemon_id: None,
            origin: None,
            build_version: None,
        }
    }

    /// The daemon's direct answer to the requester, `id` echoed.
    fn login_reply(state: AccountLoginState, id: &str) -> DaemonMessage {
        DaemonMessage::AccountLogin {
            state,
            session_id: Some("login-1".to_owned()),
            message: None,
            request_id: Some(id.to_owned()),
        }
    }

    /// The daemon's broadcast of `state`, which every connection hears.
    fn login_seen(state: AccountLoginState) -> DaemonMessage {
        DaemonMessage::AccountLogin {
            state,
            session_id: None,
            message: None,
            request_id: None,
        }
    }

    /// The broadcast of `state` carrying `message`.
    fn login_said(state: AccountLoginState, message: &str) -> DaemonMessage {
        DaemonMessage::AccountLogin {
            state,
            session_id: None,
            message: Some(message.to_owned()),
            request_id: None,
        }
    }

    fn in_use(state: &AccountsState, host: &HostKey) -> Option<u32> {
        state
            .accounts(host)
            .iter()
            .find(|account| account.active)
            .map(|account| account.number)
    }

    #[test]
    fn a_reply_with_the_pending_id_and_no_update_applies() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.sent_list(&host, "l1".to_owned());
        let folded = state.fold(&host, &reply(Some("l1"), vec![active(1), account(2, "b")]));
        assert!(folded.changed, "the reply lands");
        assert!(!folded.ask_again);
        assert_eq!(in_use(&state, &host), Some(1));
        assert_eq!(state.accounts(&host).len(), 2);
    }

    #[test]
    fn a_reply_after_a_newer_update_is_dropped() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.sent_list(&host, "l1".to_owned());
        assert!(state.fold(&host, &updated(vec![active(2)])).changed);
        let folded = state.fold(&host, &reply(Some("l1"), vec![active(1)]));
        assert!(!folded.changed, "an update came after the ask");
        assert!(!folded.ask_again, "a dropped list asks nothing");
        assert_eq!(
            in_use(&state, &host),
            Some(2),
            "the update's snapshot stays"
        );
    }

    #[test]
    fn a_reply_with_another_id_is_dropped() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.sent_list(&host, "l1".to_owned());
        assert!(
            !state
                .fold(&host, &reply(Some("other"), vec![active(1)]))
                .changed
        );
        assert!(!state.fold(&host, &reply(None, vec![active(1)])).changed);
        assert!(
            state.accounts(&host).is_empty(),
            "a stray reply lands nowhere"
        );

        state.sent_list(&host, "l2".to_owned());
        assert!(
            !state
                .fold(&host, &reply(Some("l1"), vec![active(1)]))
                .changed,
            "a newer ask replaced the older one"
        );
        assert!(
            state
                .fold(&host, &reply(Some("l2"), vec![active(3)]))
                .changed
        );
        assert_eq!(in_use(&state, &host), Some(3));
        assert!(
            !state
                .fold(&host, &reply(Some("l2"), vec![active(1)]))
                .changed,
            "an ask takes one reply"
        );
    }

    #[test]
    fn a_dropped_write_reply_asks_again() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.fold(&host, &updated(vec![active(1), account(2, "b")]));
        state.sent_write(&host, WriteAction::Switch(2), "s1".to_owned());
        assert_eq!(state.switching(&host), Some(2));
        state.fold(&host, &updated(vec![active(1), account(2, "b")]));
        let folded = state.fold(&host, &reply(Some("s1"), vec![account(1, "a"), active(2)]));
        assert!(folded.ask_again, "the write's own snapshot was dropped");
        assert!(folded.changed, "the write is no longer pending");
        assert_eq!(state.switching(&host), None);
        assert_eq!(in_use(&state, &host), Some(1));

        state.sent_write(&host, WriteAction::Switch(2), "s2".to_owned());
        let folded = state.fold(&host, &reply(Some("s2"), vec![account(1, "a"), active(2)]));
        assert!(folded.changed && !folded.ask_again, "no update overtook it");
        assert_eq!(in_use(&state, &host), Some(2));
    }

    #[test]
    fn a_dropped_write_reply_asks_again_for_every_action() {
        let actions = [
            WriteAction::Switch(2),
            WriteAction::AddLogin,
            WriteAction::Remove(2),
            WriteAction::AutoSwitch,
        ];
        for action in actions {
            let mut state = AccountsState::default();
            let host = HostKey::Local;
            state.fold(&host, &updated(vec![active(1), account(2, "b")]));
            state.sent_write(&host, action, "w1".to_owned());
            state.fold(&host, &updated(vec![active(1), account(2, "b")]));
            let folded = state.fold(&host, &reply(Some("w1"), vec![account(1, "a"), active(2)]));
            assert!(folded.ask_again, "{action:?} asks again");
            assert!(folded.changed, "{action:?} is no longer pending");
            assert!(!state.writing(&host), "{action:?} ended");
        }
    }

    #[test]
    fn a_pending_write_is_not_a_switch() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.sent_write(&host, WriteAction::AutoSwitch, "w1".to_owned());
        assert!(state.writing(&host));
        assert_eq!(state.switching(&host), None, "not a switch");
    }

    #[test]
    fn an_update_always_applies() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        assert!(state.fold(&host, &updated(vec![active(1)])).changed);
        assert_eq!(in_use(&state, &host), Some(1));
        state.sent_list(&host, "l1".to_owned());
        state.sent_write(&host, WriteAction::Switch(2), "s1".to_owned());
        assert!(state.fold(&host, &updated(vec![active(4)])).changed);
        assert_eq!(
            in_use(&state, &host),
            Some(4),
            "pending asks hold no update back"
        );
    }

    #[test]
    fn a_welcome_clears_the_host() {
        let mut state = AccountsState::default();
        let local = HostKey::Local;
        let other = HostKey::Remote("box".to_owned());
        state.fold(&local, &updated(vec![active(1)]));
        state.fold(&other, &updated(vec![active(2)]));
        state.sent_list(&local, "l1".to_owned());
        assert!(state.fold(&local, &welcome()).changed);
        assert!(
            state.accounts(&local).is_empty(),
            "the Welcome forgets the rows"
        );
        assert_eq!(in_use(&state, &other), Some(2), "and only that host's");
        assert!(
            !state
                .fold(&local, &reply(Some("l1"), vec![active(1)]))
                .changed,
            "an ask of the old connection lands nowhere"
        );
    }

    #[test]
    fn a_refusal_of_the_pending_write_shows_until_the_next_reply() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.fold(&host, &updated(vec![active(1), account(2, "b")]));
        state.sent_write(&host, WriteAction::Switch(2), "s1".to_owned());
        assert!(!state.refused(&host, "other", "no"), "not the write's id");
        assert!(state.refused(&host, "s1", "busy"));
        assert_eq!(state.error(&host), Some("busy"));
        assert_eq!(state.switching(&host), None);
        state.sent_list(&host, "l1".to_owned());
        state.fold(&host, &reply(Some("l1"), vec![active(1)]));
        assert_eq!(state.error(&host), None, "the next reply clears it");
    }

    #[test]
    fn an_applied_write_reply_replaces_the_list() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.fold(&host, &updated(vec![active(1), account(2, "b")]));
        state.sent_applied(&host, "a1".to_owned());
        state.sent_applied(&host, "a2".to_owned());
        let folded = state.fold(&host, &reply(Some("a2"), vec![account(1, "a"), active(2)]));
        assert!(folded.changed && !folded.ask_again, "the answer lands");
        assert_eq!(in_use(&state, &host), Some(2));
        let folded = state.fold(&host, &reply(Some("a1"), vec![active(1), account(2, "b")]));
        assert!(folded.changed, "the other applied write's answer lands too");
        assert_eq!(in_use(&state, &host), Some(1));
        assert!(
            !state
                .fold(&host, &reply(Some("a1"), vec![account(1, "a"), active(2)]))
                .changed,
            "an applied write takes one answer"
        );
    }

    #[test]
    fn a_refused_applied_write_shows_its_message() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.fold(&host, &updated(vec![active(1), account(2, "b")]));
        state.sent_applied(&host, "a1".to_owned());
        assert!(!state.refused(&host, "other", "no"), "not the write's id");
        assert!(state.refused(&host, "a1", "busy"));
        assert_eq!(state.error(&host), Some("busy"));
        assert!(!state.refused(&host, "a1", "busy"), "it was answered");
        state.sent_applied(&host, "a2".to_owned());
        assert_eq!(state.error(&host), None, "the next send clears it");
    }

    #[test]
    fn a_refused_applied_write_outlives_the_other_replies() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.fold(&host, &updated(vec![active(1), account(2, "b")]));
        state.sent_applied(&host, "a1".to_owned());
        state.sent_applied(&host, "a2".to_owned());
        state.sent_list(&host, "l1".to_owned());
        assert!(state.refused(&host, "a1", "mismatch"));
        assert!(state.applied_refused(&host, "a1"));
        assert!(!state.applied_pending(&host, "a1"));
        assert!(state.applied_pending(&host, "a2"));
        state.fold(&host, &reply(Some("a2"), vec![active(1), account(2, "c")]));
        assert_eq!(state.error(&host), Some("mismatch"), "a sibling's answer");
        state.fold(&host, &reply(Some("l1"), vec![active(1), account(2, "c")]));
        assert_eq!(state.error(&host), Some("mismatch"), "a list reply");
        state.forget_applied_refusals();
        assert_eq!(state.error(&host), None, "Settings opened again");
        assert!(!state.applied_refused(&host, "a1"));

        state.sent_applied(&host, "a3".to_owned());
        state.refused(&host, "a3", "busy");
        state.sent_write(&host, WriteAction::Switch(2), "s1".to_owned());
        assert_eq!(state.error(&host), None, "the page's own write clears it");
        assert!(state.refused(&host, "s1", "busy"));
        state.sent_list(&host, "l2".to_owned());
        state.fold(&host, &reply(Some("l2"), vec![active(1)]));
        assert_eq!(
            state.error(&host),
            None,
            "an own write's refusal: next reply"
        );
    }

    #[test]
    fn an_applied_write_is_not_the_pages_write() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.sent_applied(&host, "a1".to_owned());
        assert!(!state.writing(&host), "the page's write slot stays free");
        assert_eq!(state.switching(&host), None);
    }

    #[test]
    fn a_login_started_reply_clears_the_write_and_runs() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.sent_write(&host, WriteAction::LogIn, "w1".to_owned());
        let folded = state.fold(&host, &login_reply(AccountLoginState::Started, "w1"));
        assert!(folded.changed, "the start lands");
        assert!(!folded.ask_again);
        assert!(!state.writing(&host), "the start answered the write");
        assert!(state.login_running(&host), "the login runs");
        assert_eq!(
            login_status(state.login(&host)).as_deref(),
            Some(
                "Finish the login in its terminal session, “Log in a new account”, in the sidebar."
            )
        );
    }

    #[test]
    fn a_started_broadcast_after_the_reply_changes_nothing() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.sent_write(&host, WriteAction::LogIn, "w1".to_owned());
        state.fold(&host, &login_reply(AccountLoginState::Started, "w1"));
        let folded = state.fold(&host, &login_seen(AccountLoginState::Started));
        assert!(!folded.changed, "the run is already shown");
        assert!(state.login_running(&host));
    }

    #[test]
    fn a_terminal_login_state_ends_the_run_with_its_message() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.sent_write(&host, WriteAction::LogIn, "w1".to_owned());
        state.fold(&host, &login_reply(AccountLoginState::Started, "w1"));
        let folded = state.fold(
            &host,
            &login_said(AccountLoginState::Failed, "bad login\nsecond line"),
        );
        assert!(folded.changed, "the failure shows");
        assert!(!state.login_running(&host), "the run ended");
        assert_eq!(
            login_status(state.login(&host)).as_deref(),
            Some("second line\nThe login failed: bad login")
        );
    }

    #[test]
    fn a_cancelled_login_puts_its_reason_last() {
        let login = Login::Ended {
            state: AccountLoginState::Cancelled,
            message: Some("stopped\nsecond line".to_owned()),
        };
        assert_eq!(
            login_status(Some(&login)).as_deref(),
            Some("second line\nThe login was cancelled: stopped")
        );
    }

    #[test]
    fn a_failed_login_drops_the_cli_success_line() {
        let ended = |state, message: &str| Login::Ended {
            state,
            message: Some(message.to_owned()),
        };
        let failed = ended(
            AccountLoginState::Failed,
            "reason\nOpening the browser to sign in…\nLogin successful.",
        );
        assert_eq!(
            login_status(Some(&failed)).as_deref(),
            Some("Opening the browser to sign in…\nThe login failed: reason")
        );
        let lower = ended(AccountLoginState::Failed, "reason\nlogin successful");
        assert_eq!(
            login_status(Some(&lower)).as_deref(),
            Some("The login failed: reason"),
            "no screen line left reads as a one-line failure"
        );
        let cancelled = ended(AccountLoginState::Cancelled, "stopped\nLogin successful.");
        assert_eq!(
            login_status(Some(&cancelled)).as_deref(),
            Some("Login successful.\nThe login was cancelled: stopped"),
            "only a failure drops the line"
        );
    }

    #[test]
    fn a_one_line_failed_login_reads_as_before() {
        let login = Login::Ended {
            state: AccountLoginState::Failed,
            message: Some("bad login".to_owned()),
        };
        assert_eq!(
            login_status(Some(&login)).as_deref(),
            Some("The login failed: bad login")
        );
    }

    #[test]
    fn a_cancel_answered_by_the_terminal_state_clears_the_write() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.sent_write(&host, WriteAction::LogIn, "w1".to_owned());
        state.fold(&host, &login_reply(AccountLoginState::Started, "w1"));
        state.sent_write(&host, WriteAction::CancelLogin, "c1".to_owned());
        let folded = state.fold(&host, &login_reply(AccountLoginState::Cancelled, "c1"));
        assert!(folded.changed, "the cancel's answer lands");
        assert!(
            !state.writing(&host),
            "the terminal state answered the write"
        );
        assert_eq!(
            login_status(state.login(&host)).as_deref(),
            Some("The login was cancelled.")
        );
    }

    #[test]
    fn an_unknown_login_state_changes_nothing() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.sent_write(&host, WriteAction::LogIn, "w1".to_owned());
        state.fold(&host, &login_reply(AccountLoginState::Started, "w1"));
        let folded = state.fold(&host, &login_seen(AccountLoginState::Unknown));
        assert!(!folded.changed, "an unknown state shows nothing");
        assert!(state.login_running(&host), "the run still shows");
    }

    #[test]
    fn a_welcome_forgets_the_login() {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.sent_write(&host, WriteAction::LogIn, "w1".to_owned());
        state.fold(&host, &login_reply(AccountLoginState::Started, "w1"));
        assert!(state.fold(&host, &welcome()).changed);
        assert_eq!(state.login(&host), None, "the old connection's login goes");
        assert_eq!(login_status(state.login(&host)), None);
    }

    #[test]
    fn no_chip_without_the_feature() {
        assert_eq!(chip(false, &[active(1)]), None);
    }

    #[test]
    fn no_chip_with_no_accounts() {
        assert_eq!(chip(true, &[]), None);
    }

    #[test]
    fn the_chip_reads_no_active_account_without_an_active_row() {
        let shown = chip(true, &[account(1, "main")]).map(|chip| chip.text());
        assert_eq!(shown.as_deref(), Some("No active account"));
    }

    #[test]
    fn the_chip_names_the_active_account_and_its_windows() {
        let mut main = account(1, "main");
        main.active = true;
        let shown = chip(true, &[account(2, "ops"), main]).map(|chip| chip.text());
        assert_eq!(shown.as_deref(), Some("main · 5h 34% · 7d 12%"));
        let mut bare = active(3);
        bare.alias = None;
        let shown = chip(true, &[bare]).map(|chip| chip.name);
        assert_eq!(
            shown.as_deref(),
            Some("a3@example.com"),
            "no alias: the email"
        );
    }

    #[test]
    fn no_paused_line_while_running() {
        assert_eq!(paused_line(None), None);
        assert_eq!(paused_line(Some(&auto(None))), None, "running, not paused");
        assert_eq!(
            paused_line(Some(&auto(Some("held by another engine")))).as_deref(),
            Some("Auto-switch paused: held by another engine")
        );
    }

    #[test]
    fn threshold_step_moves_by_five_within_bounds() {
        let rows = [
            (80.0, true, Some(85.0)),
            (80.0, false, Some(75.0)),
            (82.5, true, Some(85.0)),
            (82.5, false, Some(80.0)),
            (95.0, true, None),
            (50.0, false, None),
            (99.9, false, Some(95.0)),
            (99.9, true, None),
            (49.0, true, Some(50.0)),
        ];
        for (current, up, want) in rows {
            assert_eq!(threshold_step(current, up), want, "{current} up={up}");
        }
    }

    #[test]
    fn no_forecast_without_a_fleet_verdict() {
        assert_eq!(forecast(None, now(), &Utc), None);
        assert_eq!(forecast(Some(&auto(None)), now(), &Utc), None);
        let verdict = FleetVerdict {
            window: FleetWindow::FiveHour,
            members: 3,
            accounts: 3,
            remaining: 10.0,
            rate: 1.0,
            rate_window: FleetWindow::FiveHour,
            runs_dry: false,
            blocked_at: None,
            resumes_at: None,
            first_reset: None,
        };
        let lasting = AutoSwitchState {
            fleet_verdict: Some(verdict.clone()),
            ..auto(None)
        };
        assert_eq!(
            forecast(Some(&lasting), now(), &Utc).as_deref(),
            Some("Rotation lasts the next 7 days · 3 accounts")
        );
        let dry = AutoSwitchState {
            fleet_verdict: Some(FleetVerdict {
                runs_dry: true,
                blocked_at: Some(now() + TimeDelta::hours(6)),
                resumes_at: Some(now() + TimeDelta::hours(8)),
                ..verdict
            }),
            ..auto(None)
        };
        assert_eq!(
            forecast(Some(&dry), now(), &Utc).as_deref(),
            Some("Runs dry at 18:00 · back 20:00 · 3 accounts")
        );
    }

    /// A fleet of 3 accounts, running dry at `blocked_at` and back at
    /// `resumes_at` while `runs_dry`.
    fn fleet(
        runs_dry: bool,
        blocked_at: Option<DateTime<Utc>>,
        resumes_at: Option<DateTime<Utc>>,
    ) -> FleetVerdict {
        FleetVerdict {
            window: FleetWindow::FiveHour,
            members: 3,
            accounts: 3,
            remaining: 10.0,
            rate: 1.0,
            rate_window: FleetWindow::FiveHour,
            runs_dry,
            blocked_at,
            resumes_at,
            first_reset: None,
        }
    }

    #[test]
    fn fleet_card_is_none_without_a_verdict() {
        assert_eq!(fleet_card(None, now(), &Utc), None);
    }

    #[test]
    fn fleet_card_lasts() {
        let card = fleet_card(Some(&fleet(false, None, None)), now(), &Utc)
            .expect("a verdict draws a card");
        assert_eq!(card.kind, FleetKind::Lasts);
        assert_eq!(card.title, "The accounts last the week.");
        assert_eq!(card.lines, Vec::<String>::new());
        assert_eq!(card.detail, "Rotation lasts the next 7 days · 3 accounts");
        assert_eq!(card.chip, None, "no chip while the accounts last");
    }

    #[test]
    fn fleet_card_runs_dry_later_with_and_without_a_resume() {
        let at = now() + TimeDelta::days(2) + TimeDelta::hours(11) + TimeDelta::minutes(2);
        let back = at + TimeDelta::hours(15) + TimeDelta::minutes(37);
        let card = fleet_card(Some(&fleet(true, Some(at), Some(back))), now(), &Utc)
            .expect("a verdict draws a card");
        assert_eq!(card.kind, FleetKind::RunsDry);
        assert_eq!(card.title, "Accounts run dry Fri 23:02");
        assert_eq!(card.lines, ["in 2d 11h 02m", "for 15h 37m"]);
        assert_eq!(
            card.detail,
            "Runs dry at Fri 23:02 · back Sat 14:39 · 3 accounts"
        );
        assert_eq!(
            card.chip.as_deref(),
            Some("Accounts dry Fri 23:02 · in 2d 11h 02m")
        );

        let open = fleet_card(Some(&fleet(true, Some(at), None)), now(), &Utc)
            .expect("a verdict draws a card");
        assert_eq!(open.kind, FleetKind::RunsDry);
        assert_eq!(
            open.lines,
            ["in 2d 11h 02m"],
            "no for-line without a resume"
        );
    }

    #[test]
    fn fleet_card_blocked_now_with_and_without_a_resume() {
        let back = now() + TimeDelta::hours(4) + TimeDelta::minutes(33);
        let card = fleet_card(Some(&fleet(true, None, Some(back))), now(), &Utc)
            .expect("a verdict draws a card");
        assert_eq!(card.kind, FleetKind::BlockedNow);
        assert_eq!(card.title, "All accounts blocked now");
        assert_eq!(card.lines, ["until 16:33", "in 4h 33m"]);
        assert_eq!(
            card.detail,
            "All accounts used up · back 16:33 · 3 accounts"
        );
        assert_eq!(
            card.chip.as_deref(),
            Some("All accounts blocked · until 16:33")
        );

        let open = fleet_card(Some(&fleet(true, None, None)), now(), &Utc)
            .expect("a verdict draws a card");
        assert_eq!(open.kind, FleetKind::BlockedNow);
        assert_eq!(
            open.lines,
            Vec::<String>::new(),
            "no until or in without a resume"
        );
        assert_eq!(open.chip.as_deref(), Some("All accounts blocked"));
    }

    #[test]
    fn a_run_dry_time_already_past_is_blocked_now() {
        let past = fleet(true, Some(now() - TimeDelta::minutes(1)), None);
        let card = fleet_card(Some(&past), now(), &Utc).expect("a verdict draws a card");
        assert_eq!(card.kind, FleetKind::BlockedNow);
        let at_now = fleet(true, Some(now()), None);
        let card = fleet_card(Some(&at_now), now(), &Utc).expect("a verdict draws a card");
        assert_eq!(
            card.kind,
            FleetKind::BlockedNow,
            "a gap starting now has begun"
        );
    }

    #[test]
    fn forecast_says_one_account() {
        let lasting = |accounts| AutoSwitchState {
            fleet_verdict: Some(FleetVerdict {
                window: FleetWindow::FiveHour,
                members: accounts,
                accounts,
                remaining: 10.0,
                rate: 1.0,
                rate_window: FleetWindow::FiveHour,
                runs_dry: false,
                blocked_at: None,
                resumes_at: None,
                first_reset: None,
            }),
            ..auto(None)
        };
        assert_eq!(
            forecast(Some(&lasting(1)), now(), &Utc).as_deref(),
            Some("Rotation lasts the next 7 days · 1 account")
        );
        assert_eq!(
            forecast(Some(&lasting(0)), now(), &Utc).as_deref(),
            Some("Rotation lasts the next 7 days · 0 accounts")
        );
    }

    #[test]
    fn a_relogin_row_says_on_the_settings_page_what_to_press() {
        let mut refused = account(5, "client");
        refused.status = AccountUsageStatus::ReloginRequired;
        let refused = row(&refused, None, false, now(), &Utc);
        assert!(refused.relogin());
        assert_eq!(refused.reason, Some(RELOGIN_LINE), "the popover's line");
        assert_eq!(
            refused.settings_reason(),
            Some(RELOGIN_SETTINGS_LINE),
            "the Settings page's line"
        );

        let mut read_only = account(3, "lab");
        read_only.status = AccountUsageStatus::StoreUnwritable;
        let read_only = row(&read_only, None, false, now(), &Utc);
        assert!(!read_only.relogin());
        assert_eq!(read_only.settings_reason(), Some(STORE_READ_ONLY));

        let ready = row(&account(2, "ops"), None, false, now(), &Utc);
        assert!(!ready.relogin());
        assert_eq!(ready.settings_reason(), None);
    }

    #[test]
    fn no_switch_on_the_active_or_a_relogin_row() {
        let in_use = row(&active(1), None, false, now(), &Utc);
        assert_eq!(in_use.switch, None, "the active row");
        assert_eq!(in_use.tag, Some(Tag::InUse));
        assert!(in_use.active);

        let mut refused = account(5, "client");
        refused.status = AccountUsageStatus::ReloginRequired;
        let refused = row(&refused, None, false, now(), &Utc);
        assert_eq!(refused.switch, None, "a relogin row");
        assert_eq!(refused.tag, Some(Tag::SignInRefused));
        assert_eq!(refused.reason, Some(RELOGIN_LINE));
        assert!(refused.windows.is_empty(), "no bars");
        assert!(refused.dim);

        let ready = row(&account(2, "ops"), None, false, now(), &Utc);
        let button = ready.switch.expect("an ordinary row offers Switch");
        assert_eq!((button.label, button.enabled), ("Switch", true));
        assert_eq!(ready.windows.len(), 2);

        let pending = row(&account(2, "ops"), Some(2), false, now(), &Utc).switch;
        let pending = pending.expect("the pending row keeps its button");
        assert_eq!((pending.label, pending.enabled), ("Switching…", false));
        let other = row(&account(3, "lab"), Some(2), false, now(), &Utc).switch;
        assert_eq!(other.map(|button| button.enabled), Some(false));

        let busy = row(&account(2, "ops"), None, true, now(), &Utc).switch;
        assert_eq!(
            busy.map(|button| (button.label, button.enabled)),
            Some(("Switch", false)),
            "a write other than a switch only disables it"
        );

        let mut spare = account(4, "spare");
        spare.disabled = true;
        let spare = row(&spare, None, false, now(), &Utc);
        assert_eq!(spare.tag, Some(Tag::OutOfRotation));
        assert!(spare.switch.is_some(), "still switchable");
        assert!(
            spare
                .windows
                .iter()
                .all(|line| line.bar.level == Level::Faint)
        );
    }

    #[test]
    fn a_stale_row_shows_its_age_after_its_email() {
        let mut ops = account(2, "ops");
        ops.fetched_at = Some(now() - TimeDelta::minutes(30));
        assert_eq!(
            row(&ops, None, false, now(), &Utc).detail.as_deref(),
            Some("ops@example.com · 30m ago")
        );
        ops.fetched_at = Some(now() - TimeDelta::minutes(5));
        assert_eq!(
            row(&ops, None, false, now(), &Utc).detail.as_deref(),
            Some("ops@example.com"),
            "fresh enough"
        );
        ops.alias = None;
        ops.fetched_at = Some(now() - TimeDelta::hours(2));
        let bare = row(&ops, None, false, now(), &Utc);
        assert_eq!(bare.name, "ops@example.com");
        assert_eq!(bare.detail.as_deref(), Some("· 2h ago"));
    }

    #[test]
    fn a_read_only_store_row_shows_its_reason() {
        let mut lab = account(3, "lab");
        lab.status = AccountUsageStatus::StoreUnwritable;
        assert_eq!(
            row(&lab, None, false, now(), &Utc).reason,
            Some(STORE_READ_ONLY)
        );
        assert_eq!(
            row(&account(3, "lab"), None, false, now(), &Utc).reason,
            None
        );
    }

    #[test]
    fn money_reads_usd_eur_and_gbp_with_their_symbols() {
        assert_eq!(money(1020.03, Some("USD")), "$1,020.03");
        assert_eq!(money(1020.03, Some("EUR")), "€1,020.03");
        assert_eq!(money(1020.03, Some("GBP")), "£1,020.03");
    }

    #[test]
    fn money_puts_another_code_after_the_amount() {
        assert_eq!(money(1020.03, Some("CAD")), "1,020.03 CAD");
    }

    #[test]
    fn money_without_a_currency_is_the_bare_amount() {
        assert_eq!(money(1020.03, None), "1,020.03");
    }

    #[test]
    fn money_groups_thousands_and_pads_two_decimals() {
        assert_eq!(money(1_234_567.0, Some("USD")), "$1,234,567.00");
        assert_eq!(money(999.5, Some("USD")), "$999.50");
        assert_eq!(money(0.0, Some("USD")), "$0.00");
        assert_eq!(money(-5.5, Some("USD")), "-$5.50", "a negative amount");
    }

    #[test]
    fn money_rounds_half_away_from_zero() {
        assert_eq!(money(1234.565, Some("USD")), "$1,234.57");
        assert_eq!(money(2.004, Some("USD")), "$2.00");
    }

    #[test]
    fn minor_money_reads_cents() {
        assert_eq!(minor_money(102_003, 2, Some("USD")), "$1,020.03");
    }

    #[test]
    fn minor_money_with_exponent_zero() {
        assert_eq!(minor_money(1500, 0, Some("JPY")), "1,500.00 JPY");
    }

    #[test]
    fn minor_money_with_exponent_three_rounds_to_two_decimals() {
        assert_eq!(minor_money(1_020_035, 3, Some("USD")), "$1,020.04");
        assert_eq!(minor_money(1_020_034, 3, Some("USD")), "$1,020.03");
    }

    /// Extra usage on, `used` spent of `limit` dollars, resetting on 1 December.
    fn extra(used: Option<f64>, limit: Option<f64>) -> AccountExtraUsage {
        AccountExtraUsage {
            enabled: true,
            user_disabled: false,
            spend_limit_reached: false,
            limit,
            used,
            currency: Some("USD".to_owned()),
            resets_at: Utc.with_ymd_and_hms(2026, 12, 1, 2, 0, 0).single(),
        }
    }

    /// Account 2 with `extra` as its extra usage.
    fn with_extra(extra: AccountExtraUsage) -> AccountSnapshot {
        AccountSnapshot {
            extra_usage: Some(extra),
            ..account(2, "ops")
        }
    }

    fn extra_line_of(account: &AccountSnapshot) -> Option<(String, Tone)> {
        row(account, None, false, now(), &Utc)
            .extra
            .map(|line| (line.text, line.tone))
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "it is compared with a row's optional line"
    )]
    fn line(text: &str, tone: Tone) -> Option<(String, Tone)> {
        Some((text.to_owned(), tone))
    }

    #[test]
    fn extra_usage_off_reads_off_muted() {
        let off = AccountExtraUsage {
            enabled: false,
            ..extra(Some(3.0), Some(50.0))
        };
        let shown = row(&with_extra(off), None, false, now(), &Utc).extra;
        let shown = shown.expect("an Extra line");
        assert_eq!(
            (shown.label, shown.text.as_str(), shown.tone),
            ("Extra", "off", Tone::Muted)
        );
    }

    #[test]
    fn extra_usage_the_user_turned_off_reads_off() {
        let off = AccountExtraUsage {
            user_disabled: true,
            ..extra(Some(3.0), Some(50.0))
        };
        assert_eq!(extra_line_of(&with_extra(off)), line("off", Tone::Muted));
    }

    #[test]
    fn capped_extra_usage_reads_used_of_limit() {
        assert_eq!(
            extra_line_of(&with_extra(extra(Some(12.5), Some(50.0)))),
            line("$12.50 of $50.00 · resets Dec 1", Tone::Normal)
        );
    }

    #[test]
    fn uncapped_extra_usage_reads_used_and_no_limit() {
        assert_eq!(
            extra_line_of(&with_extra(extra(Some(1020.03), None))),
            line("$1,020.03 used · no limit · resets Dec 1", Tone::Normal)
        );
    }

    #[test]
    fn extra_usage_with_no_spend_reads_zero() {
        assert_eq!(
            extra_line_of(&with_extra(extra(None, Some(50.0)))),
            line("$0.00 of $50.00 · resets Dec 1", Tone::Normal)
        );
    }

    #[test]
    fn extra_usage_at_its_limit_says_so_in_danger() {
        let reached = AccountExtraUsage {
            spend_limit_reached: true,
            ..extra(Some(50.0), Some(50.0))
        };
        assert_eq!(
            extra_line_of(&with_extra(reached)),
            line(
                "$50.00 of $50.00 · resets Dec 1 · limit reached",
                Tone::Danger
            )
        );
    }

    #[test]
    fn extra_usage_with_no_reset_leaves_the_reset_out() {
        let open = AccountExtraUsage {
            resets_at: None,
            ..extra(Some(12.5), Some(50.0))
        };
        assert_eq!(
            extra_line_of(&with_extra(open)),
            line("$12.50 of $50.00", Tone::Normal)
        );
    }

    #[test]
    fn the_extra_reset_date_is_the_callers_local_date() {
        let west = FixedOffset::west_opt(5 * 3600).expect("a valid offset");
        let shown = row(
            &with_extra(extra(Some(12.5), Some(50.0))),
            None,
            false,
            now(),
            &west,
        );
        assert_eq!(
            shown.extra.map(|line| line.text).as_deref(),
            Some("$12.50 of $50.00 · resets Nov 30")
        );
    }

    #[test]
    fn no_extra_line_without_extra_usage() {
        assert_eq!(
            row(&account(2, "ops"), None, false, now(), &Utc).extra,
            None
        );
    }

    /// A prepaid balance of `amount_minor` cents, read at `fetched_at`.
    fn prepaid(
        amount_minor: i64,
        auto_reload: Option<bool>,
        fetched_at: DateTime<Utc>,
    ) -> AccountPrepaid {
        AccountPrepaid {
            amount_minor,
            exponent: 2,
            currency: Some("USD".to_owned()),
            auto_reload,
            fetched_at: Some(fetched_at),
        }
    }

    fn prepaid_line_of(prepaid: AccountPrepaid) -> Option<(String, Tone)> {
        let ops = AccountSnapshot {
            prepaid: Some(prepaid),
            ..account(2, "ops")
        };
        row(&ops, None, false, now(), &Utc)
            .prepaid
            .map(|line| (line.text, line.tone))
    }

    #[test]
    fn a_prepaid_balance_names_its_auto_reload() {
        let ops = AccountSnapshot {
            prepaid: Some(prepaid(102_003, Some(true), now())),
            ..account(2, "ops")
        };
        let shown = row(&ops, None, false, now(), &Utc).prepaid;
        let shown = shown.expect("a Prepaid line");
        assert_eq!(
            (shown.label, shown.text.as_str(), shown.tone),
            ("Prepaid", "$1,020.03 · auto-reload", Tone::Normal)
        );
        assert_eq!(
            prepaid_line_of(prepaid(102_003, Some(false), now())),
            line("$1,020.03", Tone::Normal),
            "auto-reload off"
        );
        assert_eq!(
            prepaid_line_of(prepaid(102_003, None, now())),
            line("$1,020.03", Tone::Normal),
            "auto-reload not known"
        );
    }

    #[test]
    fn a_stale_prepaid_balance_shows_its_age() {
        let stale = now() - TimeDelta::minutes(30);
        assert_eq!(
            prepaid_line_of(prepaid(102_003, Some(true), stale)),
            line("$1,020.03 · auto-reload · 30m ago", Tone::Normal)
        );
        let fresh = now() - TimeDelta::minutes(5);
        assert_eq!(
            prepaid_line_of(prepaid(102_003, None, fresh)),
            line("$1,020.03", Tone::Normal),
            "fresh enough"
        );
    }

    #[test]
    fn a_zero_prepaid_balance_is_muted() {
        assert_eq!(
            prepaid_line_of(prepaid(0, None, now())),
            line("$0.00", Tone::Muted)
        );
    }

    #[test]
    fn no_prepaid_line_without_a_prepaid_balance() {
        assert_eq!(
            row(&account(2, "ops"), None, false, now(), &Utc).prepaid,
            None
        );
    }

    #[test]
    fn a_refused_sign_in_row_has_no_spend_lines_and_no_credits_toggle() {
        let refused = AccountSnapshot {
            status: AccountUsageStatus::ReloginRequired,
            extra_usage: Some(extra(Some(12.5), Some(50.0))),
            prepaid: Some(prepaid(102_003, Some(true), now())),
            may_spend_credits: true,
            ..account(5, "client")
        };
        let shown = row(&refused, None, false, now(), &Utc);
        assert_eq!(shown.extra, None);
        assert_eq!(shown.prepaid, None);
        assert_eq!(shown.spend_credits, None);
    }

    #[test]
    fn a_row_carries_its_spend_credits_opt_in() {
        let allowed = AccountSnapshot {
            may_spend_credits: true,
            ..account(2, "ops")
        };
        assert_eq!(
            row(&allowed, None, false, now(), &Utc).spend_credits,
            Some(true)
        );
        assert_eq!(
            row(&account(2, "ops"), None, false, now(), &Utc).spend_credits,
            Some(false)
        );
    }

    #[test]
    fn age_text_reads_seconds_minutes_hours() {
        assert_eq!(age_text(TimeDelta::seconds(12)), "12s ago");
        assert_eq!(age_text(TimeDelta::seconds(190)), "3m ago");
        assert_eq!(age_text(TimeDelta::seconds(7300)), "2h ago");
        assert_eq!(age_text(TimeDelta::seconds(-5)), "0s ago", "a clock skew");
    }

    #[test]
    fn reset_texts_name_today_a_later_day_not_started_and_used_up() {
        let mut lab = account(3, "lab");
        lab.five_hour = Some(window(
            40.0,
            Some(now() + TimeDelta::hours(5) + TimeDelta::minutes(40)),
        ));
        lab.seven_day = Some(window(20.0, Some(now() + TimeDelta::hours(21))));
        let resets: Vec<String> = row(&lab, None, false, now(), &Utc)
            .windows
            .into_iter()
            .map(|line| line.reset)
            .collect();
        assert_eq!(resets, ["resets 17:40", "resets Thu 09:00"]);

        lab.five_hour = Some(window(0.0, None));
        lab.seven_day = Some(window(
            100.0,
            Some(now() + TimeDelta::hours(6) + TimeDelta::minutes(5)),
        ));
        let lines = row(&lab, None, false, now(), &Utc).windows;
        let shown: Vec<(&str, bool)> = lines
            .iter()
            .map(|line| (line.reset.as_str(), line.used_up))
            .collect();
        assert_eq!(
            shown,
            [("not started", false), ("used up · back 18:05", true)]
        );
    }

    /// A per-model limit of `model` at `pct`, resetting at `resets_at`.
    fn model_limit(model: &str, pct: f64, resets_at: Option<DateTime<Utc>>) -> AccountModelLimit {
        AccountModelLimit {
            model: model.to_owned(),
            pct,
            resets_at,
        }
    }

    #[test]
    fn a_row_shows_a_model_limit_above_zero_after_its_7d_line() {
        let mut lab = account(3, "lab");
        let resets = now() + TimeDelta::hours(30);
        lab.model_limits = vec![
            model_limit("Fable", 37.4, Some(resets)),
            model_limit("Opus", 0.4, None),
            model_limit("Sonnet", 0.0, None),
        ];
        let lines = row(&lab, None, false, now(), &Utc).windows;
        let labels: Vec<&str> = lines.iter().map(|line| line.label.as_str()).collect();
        assert_eq!(labels, ["5h", "7d", "Fable 7d"]);
        assert_eq!(lines[2].bar.pct, "37%");
        assert_eq!(lines[2].reset, "resets Thu 18:00");
        assert!(!lines[2].used_up);
    }

    #[test]
    fn a_row_with_only_zero_model_limits_shows_no_model_line() {
        let mut lab = account(3, "lab");
        lab.model_limits = vec![
            model_limit("Fable", 0.0, Some(now())),
            model_limit("Opus", f64::NAN, None),
        ];
        let labels: Vec<String> = row(&lab, None, false, now(), &Utc)
            .windows
            .into_iter()
            .map(|line| line.label)
            .collect();
        assert_eq!(labels, ["5h", "7d"]);
    }

    #[test]
    fn label_slug_turns_a_model_limit_label_into_an_id() {
        assert_eq!(label_slug("Fable 7d"), "fable-7d");
        assert_eq!(label_slug("5h"), "5h");
        assert_eq!(label_slug("  Opus__7d  "), "opus-7d");
    }

    #[test]
    fn bar_levels_and_least_fill() {
        let level = |pct: f64| bar(&window(pct, None), false).level;
        assert_eq!(level(95.0), Level::Danger);
        assert_eq!(level(90.0), Level::Danger);
        assert_eq!(level(85.0), Level::Asking);
        assert_eq!(level(80.0), Level::Asking);
        assert_eq!(level(50.0), Level::Normal);
        assert_eq!(bar(&window(95.0, None), true).level, Level::Faint);
        let fill = |pct: f64| bar(&window(pct, None), false).fill;
        assert!((fill(0.0) - 0.01).abs() < f32::EPSILON, "at least 1 %");
        assert!((fill(150.0) - 1.0).abs() < f32::EPSILON);
        assert!((fill(34.0) - 0.34).abs() < 1e-6);
        assert_eq!(bar(&window(34.4, None), false).pct, "34%");
    }

    #[test]
    fn checked_line_names_the_newest_fetch() {
        let mut older = account(1, "a");
        older.fetched_at = Some(now() - TimeDelta::minutes(5));
        let mut newer = account(2, "b");
        newer.fetched_at = Some(now() - TimeDelta::seconds(12));
        assert_eq!(
            checked_line(&[older.clone(), newer], now()).as_deref(),
            Some("checked 12s ago")
        );
        older.fetched_at = None;
        assert_eq!(checked_line(&[older], now()), None, "nothing fetched yet");
    }

    fn candidate(host: &HostKey, connected: bool, listed: bool) -> ChipCandidate {
        ChipCandidate {
            host: host.clone(),
            connected,
            listed,
        }
    }

    fn remote_key(name: &str) -> HostKey {
        HostKey::Remote(name.to_owned())
    }

    #[test]
    fn the_chip_follows_the_focused_panes_host_when_it_lists_accounts() {
        let pc = remote_key("pc");
        let hosts = [
            candidate(&HostKey::Local, true, true),
            candidate(&pc, true, true),
        ];
        assert_eq!(chip_host(&pc, &hosts), Some(pc));
    }

    #[test]
    fn the_chip_falls_back_to_this_pc_when_the_focused_host_lists_none() {
        let pc = remote_key("pc");
        let hosts = [
            candidate(&HostKey::Local, true, true),
            candidate(&pc, true, false),
        ];
        assert_eq!(chip_host(&pc, &hosts), Some(HostKey::Local));
    }

    #[test]
    fn the_chip_falls_back_to_the_first_connected_remote_host_that_lists_accounts() {
        let offline = remote_key("offline");
        let empty = remote_key("empty");
        let first = remote_key("first");
        let second = remote_key("second");
        let hosts = [
            candidate(&HostKey::Local, true, false),
            candidate(&offline, false, true),
            candidate(&empty, true, false),
            candidate(&first, true, true),
            candidate(&second, true, true),
        ];
        assert_eq!(
            chip_host(&HostKey::Local, &hosts),
            Some(first),
            "the first in saved order that is connected and lists accounts"
        );
        assert_eq!(
            chip_host(&offline, &hosts),
            Some(remote_key("first")),
            "an offline focused host is passed over"
        );
    }

    #[test]
    fn no_chip_host_when_no_host_lists_accounts() {
        let pc = remote_key("pc");
        let hosts = [
            candidate(&HostKey::Local, true, false),
            candidate(&pc, false, true),
        ];
        assert_eq!(chip_host(&HostKey::Local, &hosts), None);
    }

    #[test]
    fn header_names_the_default_agent() {
        assert_eq!(header(Some("Agent")), "Agent accounts");
        assert_eq!(header(None), "Accounts");
    }

    #[test]
    fn the_chip_of_a_signed_out_active_account_says_so() {
        let mut main = active(1);
        main.status = AccountUsageStatus::ReloginRequired;
        let shown = chip(true, &[main]).expect("the account in use still shows");
        assert_eq!(shown.text(), "a1 · sign-in refused");
        assert!(shown.signed_out);
        assert_eq!(shown.five_hour, None, "no stale usage");
        assert_eq!(shown.seven_day, None);
    }

    #[test]
    fn row_actions_follow_the_place_and_the_account_in_use() {
        let first = row(&active(1), None, false, now(), &Utc);
        assert_eq!(
            row_actions(&first, 0, 3),
            RowActions {
                switch: false,
                up: false,
                down: true,
                removal: Removal::SwitchFirst,
            },
            "the first row is the one in use: no Switch, no Up, Switch first"
        );
        let middle = row(&account(2, "ops"), None, false, now(), &Utc);
        assert_eq!(
            row_actions(&middle, 1, 3),
            RowActions {
                switch: true,
                up: true,
                down: true,
                removal: Removal::Remove,
            }
        );
        let last = row(&account(3, "lab"), None, false, now(), &Utc);
        let actions = row_actions(&last, 2, 3);
        assert!(actions.up && !actions.down, "no Down on the last row");
        let only = row_actions(&last, 0, 1);
        assert!(!only.up && !only.down, "a lone row moves nowhere");
        let mut refused = account(4, "client");
        refused.status = AccountUsageStatus::ReloginRequired;
        let refused = row(&refused, None, false, now(), &Utc);
        assert!(!row_actions(&refused, 1, 3).switch, "as in the popover");
        assert_eq!(row_actions(&refused, 1, 3).removal, Removal::Remove);
    }

    #[test]
    fn a_move_swaps_the_row_with_its_neighbour() {
        let accounts = [active(1), account(2, "b"), account(3, "c")];
        assert_eq!(moved_order(&accounts, 2, true), Some(vec![2, 1, 3]));
        assert_eq!(moved_order(&accounts, 2, false), Some(vec![1, 3, 2]));
        assert_eq!(
            moved_order(&accounts, 1, true),
            None,
            "the first goes no higher"
        );
        assert_eq!(moved_order(&accounts, 3, false), None, "the last no lower");
        assert_eq!(moved_order(&accounts, 9, true), None, "an unknown account");
    }

    #[test]
    fn hysteresis_step_moves_by_one_within_bounds() {
        let rows = [
            (5.0, true, Some(6.0)),
            (5.0, false, Some(4.0)),
            (4.5, true, Some(5.0)),
            (4.5, false, Some(4.0)),
            (50.0, true, None),
            (0.0, false, None),
            (60.0, false, Some(50.0)),
            (-3.0, true, Some(0.0)),
        ];
        for (current, up, want) in rows {
            assert_eq!(hysteresis_step(current, up), want, "{current} up={up}");
        }
    }

    fn shown<T: Copy>(segments: &[Segment<T>]) -> Vec<(T, &str, bool)> {
        segments
            .iter()
            .map(|segment| (segment.value, segment.label.as_str(), segment.selected))
            .collect()
    }

    #[test]
    fn cooldown_segments_list_the_choices_and_the_current_value() {
        assert_eq!(
            shown(&cooldown_segments(300)),
            [
                (0, "Off", false),
                (60, "1 min", false),
                (300, "5 min", true),
                (900, "15 min", false),
                (1800, "30 min", false),
                (3600, "60 min", false),
            ]
        );
        let extra = cooldown_segments(600);
        assert_eq!(extra.len(), 7, "a value off the list is its own segment");
        assert_eq!(
            shown(&extra)[3],
            (600, "10 min", true),
            "in its place by value"
        );
        assert!(
            extra.iter().filter(|segment| segment.selected).count() == 1,
            "only the current value is selected"
        );
        assert_eq!(shown(&cooldown_segments(90))[2], (90, "90 s", true));
        assert_eq!(shown(&cooldown_segments(0))[0], (0, "Off", true));
    }

    #[test]
    fn strategy_segments_select_the_known_strategy_only() {
        assert_eq!(
            shown(&strategy_segments(AutoSwitchStrategy::Best)),
            [
                (AutoSwitchStrategy::Best, "Most headroom", true),
                (AutoSwitchStrategy::ConsumeFirst, "Resets soonest", false),
            ]
        );
        assert!(strategy_segments(AutoSwitchStrategy::ConsumeFirst)[1].selected);
        assert!(
            strategy_segments(AutoSwitchStrategy::Unknown)
                .iter()
                .all(|segment| !segment.selected),
            "a strategy this build does not know selects neither"
        );
    }

    #[test]
    fn window_segments_select_the_current_window() {
        assert_eq!(
            shown(&window_segments(Some(120))),
            [
                (30, "30 min", false),
                (60, "1 h", false),
                (120, "2 h", true),
                (180, "3 h", false),
            ]
        );
        assert!(
            window_segments(None)
                .iter()
                .all(|segment| !segment.selected),
            "no window reported selects none"
        );
        assert!(
            window_segments(Some(45))
                .iter()
                .all(|segment| !segment.selected),
            "a window off the list selects none"
        );
    }

    #[test]
    fn an_alias_edit_sends_only_a_change() {
        assert_eq!(alias_change(Some("ops"), "ops"), None, "unchanged");
        assert_eq!(alias_change(Some("ops"), " ops "), None, "spaces only");
        assert_eq!(
            alias_change(Some("ops"), "work"),
            Some(AliasChange::Set("work".to_owned()))
        );
        assert_eq!(
            alias_change(Some("ops"), "  "),
            Some(AliasChange::Clear),
            "blank clears"
        );
        assert_eq!(alias_change(None, ""), None, "nothing to clear");
        assert_eq!(
            alias_change(None, "lab").and_then(AliasChange::alias),
            Some("lab".to_owned())
        );
        assert_eq!(AliasChange::Clear.alias(), None);
    }

    #[test]
    fn the_add_login_note_names_the_agent() {
        assert_eq!(
            add_login_note(Some("Agent")),
            "Saves the login Agent is using now. Don't /logout first: logging out can revoke the account you're leaving."
        );
        assert!(add_login_note(None).starts_with("Saves the login the agent is using now."));
    }

    #[test]
    fn an_active_account_out_of_rotation_keeps_its_bar_colours() {
        let mut main = active(1);
        main.disabled = true;
        let shown = row(&main, None, false, now(), &Utc);
        assert!(!shown.dim);
        let levels: Vec<Level> = shown.windows.iter().map(|line| line.bar.level).collect();
        assert_eq!(levels, [Level::Normal, Level::Normal]);
    }

    /// Accounts 1 (`work`) and 2 (`home`), as a host lists them.
    fn listed() -> Vec<AccountSnapshot> {
        vec![account(1, "work"), account(2, "home")]
    }

    fn switched(from: Option<u32>, to: u32, trigger: &str) -> AccountEventKind {
        AccountEventKind::Switched {
            from,
            to,
            trigger: trigger.to_owned(),
        }
    }

    #[test]
    fn account_toast_names_both_accounts_of_an_auto_switch() {
        let event = switched(Some(1), 2, "at-limit");
        assert_eq!(
            account_toast(&event, &listed(), now(), &Utc).as_deref(),
            Some("Switched from work to home")
        );
    }

    #[test]
    fn account_toast_names_only_the_new_account_without_a_from() {
        let event = switched(None, 2, "at-limit");
        assert_eq!(
            account_toast(&event, &listed(), now(), &Utc).as_deref(),
            Some("Switched to home")
        );
    }

    #[test]
    fn account_toast_names_an_unlisted_account_by_number() {
        let event = switched(Some(1), 7, "at-limit");
        assert_eq!(
            account_toast(&event, &listed(), now(), &Utc).as_deref(),
            Some("Switched from work to account 7")
        );
        let mut no_alias = account(2, "home");
        no_alias.alias = None;
        assert_eq!(
            account_toast(&event, &[no_alias], now(), &Utc).as_deref(),
            Some("Switched from account 1 to account 7"),
            "a number the list lacks is named by its number"
        );
        let to_email = switched(None, 2, "at-limit");
        let mut no_alias = account(2, "home");
        no_alias.alias = None;
        assert_eq!(
            account_toast(&to_email, &[no_alias], now(), &Utc).as_deref(),
            Some("Switched to home@example.com"),
            "a listed account without an alias goes by its email"
        );
    }

    #[test]
    fn account_toast_is_none_for_a_manual_switch() {
        for from in [Some(1), None] {
            let event = switched(from, 2, "manual");
            assert_eq!(account_toast(&event, &listed(), now(), &Utc), None);
        }
    }

    #[test]
    fn account_toast_gives_the_first_reset_of_all_exhausted() {
        let today = AccountEventKind::AllExhausted {
            earliest_reset_at: Some(now() + TimeDelta::hours(3)),
        };
        assert_eq!(
            account_toast(&today, &listed(), now(), &Utc).as_deref(),
            Some("All accounts are used up; the first is back 15:00")
        );
        let tomorrow = AccountEventKind::AllExhausted {
            earliest_reset_at: Some(now() + TimeDelta::hours(21)),
        };
        assert_eq!(
            account_toast(&tomorrow, &listed(), now(), &Utc).as_deref(),
            Some("All accounts are used up; the first is back Thu 09:00")
        );
    }

    #[test]
    fn account_toast_says_all_used_up_without_a_reset() {
        let event = AccountEventKind::AllExhausted {
            earliest_reset_at: None,
        };
        assert_eq!(
            account_toast(&event, &listed(), now(), &Utc).as_deref(),
            Some("All accounts are used up")
        );
    }

    #[test]
    fn account_toast_carries_the_halt_message() {
        let event = AccountEventKind::Halted {
            message: "the store is read-only".to_owned(),
        };
        assert_eq!(
            account_toast(&event, &listed(), now(), &Utc).as_deref(),
            Some("Auto-switch stopped: the store is read-only")
        );
    }

    fn exhausted(at: Option<DateTime<Utc>>) -> AccountEventKind {
        AccountEventKind::AllExhausted {
            earliest_reset_at: at,
        }
    }

    /// The account toast `event` from `host` raises through `state`, with
    /// the toggle on.
    fn raised(state: &mut AccountsState, host: &HostKey, event: &AccountEventKind) -> bool {
        state
            .account_event_toast(host, event, true, now(), &Utc)
            .is_some()
    }

    #[test]
    fn a_repeated_all_exhausted_with_the_same_reset_raises_once() {
        let mut state = AccountsState::default();
        let at = Some(now() + TimeDelta::hours(3));
        assert!(raised(&mut state, &HostKey::Local, &exhausted(at)));
        assert!(
            !raised(&mut state, &HostKey::Local, &exhausted(at)),
            "the next tick says the same"
        );
        let other = HostKey::Remote("box".to_owned());
        assert!(
            raised(&mut state, &other, &exhausted(at)),
            "each host is told once"
        );
        let mut unknown = AccountsState::default();
        assert!(raised(&mut unknown, &HostKey::Local, &exhausted(None)));
        assert!(
            !raised(&mut unknown, &HostKey::Local, &exhausted(None)),
            "an unknown reset repeated is the same"
        );
    }

    #[test]
    fn an_all_exhausted_with_a_new_reset_raises_again() {
        let mut state = AccountsState::default();
        let first = Some(now() + TimeDelta::hours(3));
        let later = Some(now() + TimeDelta::hours(5));
        assert!(raised(&mut state, &HostKey::Local, &exhausted(first)));
        assert_eq!(
            state.account_event_toast(&HostKey::Local, &exhausted(later), true, now(), &Utc),
            Some("All accounts are used up; the first is back 17:00".to_owned())
        );
        assert!(
            raised(&mut state, &HostKey::Local, &exhausted(None)),
            "a reset no longer known is new too"
        );
    }

    #[test]
    fn a_switch_lets_the_next_all_exhausted_raise() {
        for trigger in ["manual", "at-limit"] {
            let mut state = AccountsState::default();
            let at = Some(now() + TimeDelta::hours(3));
            assert!(raised(&mut state, &HostKey::Local, &exhausted(at)));
            let switch = AccountEventKind::Switched {
                from: Some(1),
                to: 2,
                trigger: trigger.to_owned(),
            };
            state.account_event_toast(&HostKey::Local, &switch, false, now(), &Utc);
            assert!(
                raised(&mut state, &HostKey::Local, &exhausted(at)),
                "a {trigger} switch, even with the toggle off"
            );
        }
    }

    #[test]
    fn a_welcome_lets_the_next_all_exhausted_raise() {
        let mut state = AccountsState::default();
        let at = Some(now() + TimeDelta::hours(3));
        assert!(raised(&mut state, &HostKey::Local, &exhausted(at)));
        state.fold(&HostKey::Local, &welcome());
        assert!(raised(&mut state, &HostKey::Local, &exhausted(at)));
    }

    #[test]
    fn account_toast_is_none_for_quarantine_and_unknown() {
        for event in [
            AccountEventKind::Quarantined { number: 1 },
            AccountEventKind::Unquarantined { number: 1 },
            AccountEventKind::Unknown,
        ] {
            assert_eq!(
                account_toast(&event, &listed(), now(), &Utc),
                None,
                "{event:?}"
            );
        }
    }
}
