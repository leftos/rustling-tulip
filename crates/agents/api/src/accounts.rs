//! The accounts seam: the saved agent logins a host switches between, and
//! their usage as last read.
//!
//! A plugin that keeps accounts hands the daemon an [`AccountsService`] for
//! the store [`AccountsConfig`] names. Every method blocks (it reads files,
//! and later ones send HTTP requests), so the daemon calls each one off its
//! async threads. What crosses the seam is plain data: the rows below, which
//! the daemon maps onto its wire types, never a plugin's own types.

use chrono::{DateTime, Utc};
use protocol::AutoSwitchStrategy;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::ResolvedRows;

/// Where a plugin's account service keeps its store, and where its requests
/// go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountsConfig {
    /// The account store's root folder. It may not exist yet.
    pub root: PathBuf,
    /// An origin (`scheme://host:port`, no path) every request the service
    /// sends goes to in place of the plugin's own endpoints: the tests' local
    /// server. Plain `http` is accepted only here; `None` in production.
    pub base_url: Option<String>,
    /// The agent's own config home, overriding the one the plugin resolves
    /// from the environment: tests only; `None` in production.
    pub agent_home: Option<PathBuf>,
}

impl AccountsConfig {
    /// The store at `root`, reached at the plugin's own endpoints.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            base_url: None,
            agent_home: None,
        }
    }
}

/// Which accounts a poll reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PollScope {
    /// Every account whose own schedule says it is due.
    OnDemand,
}

/// What a poll found: the store's snapshot after it, and when the next poll
/// is worth sending.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PollReport {
    pub snapshot: AccountsSnapshot,
    /// How long until the next poll; `None` when the store has no account,
    /// so there is nothing to poll until one is added.
    pub next_poll_in: Option<Duration>,
}

/// Why an account service could not answer. The message names no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountsError {
    pub message: String,
}

impl AccountsError {
    /// An error saying `message`.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for AccountsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AccountsError {}

/// What kind of failure an account write met.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AccountsFailureKind {
    /// A lock on the store or on the agent's files stayed held: retry in a
    /// few seconds.
    Busy,
    /// The service is shutting down and takes no write.
    Draining,
    /// No account has the number asked for.
    UnknownAccount,
    /// The write was refused as asked: the active account, a store that
    /// takes no write, a login that cannot be added, an invalid value.
    Refused,
    /// This agent's accounts do not support the write.
    Unsupported,
    /// The write failed.
    Failed,
}

/// Why an account write did not happen or did not finish. The message names
/// no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountsFailure {
    pub kind: AccountsFailureKind,
    /// The plugin's own name for the failure, such as `locks_busy`.
    pub code: String,
    /// One line for the user.
    pub message: String,
}

impl AccountsFailure {
    /// The failure of a write this agent's accounts do not support.
    #[must_use]
    pub fn unsupported() -> Self {
        Self {
            kind: AccountsFailureKind::Unsupported,
            code: "unsupported".to_owned(),
            message: "this agent's accounts do not support that".to_owned(),
        }
    }
}

impl fmt::Display for AccountsFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AccountsFailure {}

/// An account as a switch names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRef {
    /// The account's number in the store; `None` for a login no stored
    /// account has.
    pub number: Option<u32>,
    pub email: String,
}

/// What a switch came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchReport {
    /// Whether the login moved; `false` when the account already was the
    /// active one, a no-op.
    pub switched: bool,
    /// The login before the switch; `None` when there was none to name.
    pub from: Option<AccountRef>,
    /// The login now.
    pub to: AccountRef,
    /// What the switch did that the user should know of.
    pub warnings: Vec<String>,
    /// How long a running agent may go on with the login it had, when it
    /// caches its read of the login (about 30 s for a login kept in the
    /// macOS Keychain); `None` when the switch reaches it at once, or moved
    /// nothing.
    pub takes_effect_within: Option<Duration>,
}

/// How to run an agent's own login in a scratch config dir: the arguments
/// after the agent's program, and the environment the child gets. The
/// program itself is resolved by the daemon as for any spawn of that agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCommand {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// The variables the login child must not inherit from the daemon's
    /// environment: ones that would point the login away from the scratch
    /// dir, at the user's live login. The spawn applies `env` first and
    /// removes these after it, so `env` and `env_remove` never share a name:
    /// a shared name would be removed, and the daemon refuses such a command
    /// before it spawns anything.
    pub env_remove: Vec<String>,
    /// How the login opens its sign-in page in a browser the daemon picks;
    /// `None` when the agent's CLI has no way to name one.
    pub browser: Option<LoginBrowser>,
}

/// How an agent's login names the browser it opens its sign-in page in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginBrowser {
    /// The variable the CLI reads its browser program from. It runs that
    /// program with one argument, the sign-in address.
    pub var: String,
    /// The hosts a sign-in address may have, each with its subdomains.
    pub hosts: Vec<String>,
}

/// What became of a captured login in the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginCaptureOutcome {
    /// The store holds the login.
    Stored,
    /// The account is the one in use, so the store kept the copy it had.
    InUse,
}

/// What a login capture found: the account's number, whether it is new to
/// the store, and what became of the login there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginCapture {
    pub number: u32,
    pub added: bool,
    pub outcome: LoginCaptureOutcome,
}

/// What one usage scan read: the complete lines it read past the last scan,
/// and the files whose read moved on. Both 0 when nothing was new.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageScan {
    pub lines: u64,
    pub files: u64,
}

/// The agent's usage priced at API list prices, per UTC hour: each hour, by
/// its start (RFC 3339, `2026-11-15T10:00:00Z`), holds one weight per working
/// folder and conversation that spent in it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageWeights {
    pub hours: BTreeMap<String, Vec<UsageWeight>>,
}

/// What one conversation, run in one working folder, spent in one hour.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageWeight {
    /// The working folder its messages were sent from; empty when they
    /// named none.
    pub cwd: String,
    /// The agent's id for the conversation; work it delegated counts under it.
    pub conversation: String,
    /// What its messages would cost at the API's list prices, in US dollars.
    pub usd: f64,
}

/// The subscription share the account polls have priced, per UTC hour, and
/// the monthly price each saved account was last priced at.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShareLedger {
    /// The share in US dollars per UTC hour, by the hour's start (RFC 3339,
    /// the key format of [`UsageWeights::hours`]).
    pub hours: BTreeMap<String, f64>,
    /// The part of each hour's share each account identity accounts for, by
    /// hour (the key format of [`ShareLedger::hours`]) then identity. An hour
    /// may hold less here than in `hours`: share recorded before identities
    /// were kept, or from an account with no identity.
    pub identity_hours: BTreeMap<String, BTreeMap<String, f64>>,
    /// Each saved account and the monthly price of its plan, in the plugin's
    /// order.
    pub accounts: Vec<AccountPrice>,
}

/// What the agent's dispatched runs spent at a provider billed by the token,
/// as the plugin's run log records it: the provider's name for display, and
/// one entry per finished run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DispatchSpend {
    /// The provider's name a client shows beside the figures; `None` for a
    /// plugin that keeps no run log.
    pub label: Option<String>,
    /// Each finished run, one per run.
    pub runs: Vec<SpendRun>,
}

/// One finished dispatched run's spend.
#[derive(Debug, Clone, PartialEq)]
pub struct SpendRun {
    /// The main checkout's folder name the run worked in.
    pub repo: String,
    /// When the run started.
    pub at: DateTime<Utc>,
    /// What the run cost, in US dollars.
    pub usd: f64,
}

/// The monthly price of one account's plan, as the share ledger last priced it.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountPrice {
    /// The store's identifier for the account.
    pub key: String,
    /// The plan's monthly price, in US dollars.
    pub price_usd: f64,
    /// An opaque identity for the account that is the same on every host
    /// where it is saved; empty when the plugin knows none.
    pub identity: String,
}

/// A plugin's accounts, as the daemon holds them: shared, and called from
/// several threads at once, so it holds no lock across calls. Every method
/// blocks. Every write defaults to [`AccountsFailure::unsupported`]; a write
/// answering `bool` says whether anything changed.
pub trait AccountsService: Send + Sync {
    /// Every account in the store, in the store's order, with the usage it
    /// last saved for each, and the auto-switch state where it can run.
    /// Sends no request: a missing or empty store is an empty snapshot.
    ///
    /// # Errors
    ///
    /// The store could not be opened or read.
    fn snapshot(&self) -> Result<AccountsSnapshot, AccountsError>;

    /// Reads the usage of the accounts `scope` names that are due, saves it
    /// in the store, and returns the snapshot after it with the wait until
    /// the next poll. A missing or empty store sends no request and is an
    /// empty snapshot with no next poll.
    ///
    /// # Errors
    ///
    /// The store or its settings could not be read, or the poll could not
    /// save what it read.
    fn poll(&self, scope: PollScope) -> Result<PollReport, AccountsError>;

    /// Refuses every new credential spend from now on and waits up to `bound`
    /// for the ones in flight: `true` when none is left.
    fn begin_shutdown(&self, bound: Duration) -> bool;

    /// Reads what the agent recorded since the last scan and adds its usage,
    /// priced at API list prices, to the hourly weights the store keeps
    /// ([`AccountsService::usage_weights`]). Blocks; one scan at a time. A
    /// plugin that keeps no weights reads nothing.
    ///
    /// # Errors
    ///
    /// The saved weights or the scan's state could not be read, set aside or
    /// written.
    fn scan_usage(&self) -> Result<UsageScan, AccountsError> {
        Ok(UsageScan::default())
    }

    /// The hourly weights the scans have saved; empty before the first scan
    /// that counted something, and for a plugin that keeps none. Blocks.
    ///
    /// # Errors
    ///
    /// The saved weights could not be read or do not parse.
    fn usage_weights(&self) -> Result<UsageWeights, AccountsError> {
        Ok(UsageWeights::default())
    }

    /// The share ledger the account polls keep, read without changing it;
    /// empty before the first poll that priced something, and for a plugin
    /// that keeps none. Blocks.
    ///
    /// # Errors
    ///
    /// The saved ledger could not be read or does not parse.
    fn share_ledger(&self) -> Result<ShareLedger, AccountsError> {
        Ok(ShareLedger::default())
    }

    /// What the agent's dispatched runs spent at a provider billed by the
    /// token, read without changing it from the plugin's run log beside the
    /// dispatch tool's live-run folder `live` (the one the daemon follows);
    /// empty with no label when `live` is `None`, and for a plugin that keeps
    /// no run log. Blocks.
    ///
    /// # Errors
    ///
    /// The run log is there but could not be read.
    fn dispatch_spend(&self, live: Option<&Path>) -> Result<DispatchSpend, AccountsError> {
        let _ = live;
        Ok(DispatchSpend::default())
    }

    /// Switches the agent's login to account `number`. Blocks, for lock waits
    /// and a network check of the outgoing login.
    ///
    /// # Errors
    ///
    /// The switch was refused or failed; nothing changed unless the failure
    /// says otherwise.
    fn switch_to(&self, number: u32) -> Result<SwitchReport, AccountsFailure> {
        let _ = number;
        Err(AccountsFailure::unsupported())
    }

    /// Adds the agent's current login to the store, or refreshes the stored
    /// account it already is, and returns that account's number. Blocks.
    ///
    /// # Errors
    ///
    /// The login could not be added.
    fn add_current_login(&self) -> Result<u32, AccountsFailure> {
        Err(AccountsFailure::unsupported())
    }

    /// The command that runs the agent's own login with its config in
    /// `scratch`, an absolute folder the daemon made for it; for stored
    /// account `account` when given, else for a login of any account. Sends
    /// nothing and runs nothing.
    ///
    /// # Errors
    ///
    /// `scratch` is refused (not absolute, or the agent's live config home),
    /// `account` is unknown or cannot sign in, or the agent has no such login.
    fn login_command(
        &self,
        scratch: &Path,
        account: Option<u32>,
    ) -> Result<LoginCommand, AccountsFailure> {
        let _ = (scratch, account);
        Err(AccountsFailure::unsupported())
    }

    /// Adds the login that [`AccountsService::login_command`] left in
    /// `scratch` to the store, or finds the stored account it already is,
    /// without changing the store's active account, since the live login did
    /// not change. With `expected`, a login that is not that stored account's
    /// is refused with code `other_account` before anything is written. Leaves
    /// `scratch` itself to the caller. Blocks.
    ///
    /// # Errors
    ///
    /// `scratch` is refused, holds no login to keep or another account's than
    /// `expected`, or the capture failed.
    fn capture_login_from(
        &self,
        scratch: &Path,
        expected: Option<u32>,
    ) -> Result<LoginCapture, AccountsFailure> {
        let _ = (scratch, expected);
        Err(AccountsFailure::unsupported())
    }

    /// Cleans up what a login run in `scratch` left outside it, for a run
    /// that ended without [`AccountsService::capture_login_from`] (cancelled,
    /// failed, timed out or stopped), such as a scratch credential item in
    /// the OS's credential store. Called before the daemon removes `scratch`
    /// itself; leaves `scratch` to the caller. Nothing to clean up is `Ok`.
    /// Blocks.
    ///
    /// # Errors
    ///
    /// What the run left could not be removed.
    fn discard_login(&self, scratch: &Path) -> Result<(), AccountsFailure> {
        let _ = scratch;
        Ok(())
    }

    /// Removes account `number` from the store. Blocks.
    ///
    /// # Errors
    ///
    /// The account is unknown or in use, or the removal failed.
    fn remove_account(&self, number: u32) -> Result<bool, AccountsFailure> {
        let _ = number;
        Err(AccountsFailure::unsupported())
    }

    /// Sets account `number`'s alias, or removes it with `None`. Blocks.
    ///
    /// # Errors
    ///
    /// The account is unknown, the alias is refused, or the write failed.
    fn set_alias(&self, number: u32, alias: Option<String>) -> Result<bool, AccountsFailure> {
        let _ = (number, alias);
        Err(AccountsFailure::unsupported())
    }

    /// Allows (`enabled` true) or forbids account `number` to spend its
    /// prepaid credits when the auto-switch engine falls back to paid usage.
    /// Blocks.
    ///
    /// # Errors
    ///
    /// The account is unknown, or the write failed.
    fn set_may_spend_credits(&self, number: u32, enabled: bool) -> Result<bool, AccountsFailure> {
        let _ = (number, enabled);
        Err(AccountsFailure::unsupported())
    }

    /// Sets the rotation order to `order`, which names every account in it
    /// once. Blocks.
    ///
    /// # Errors
    ///
    /// The order is not a permutation of the current one, or the write
    /// failed.
    fn set_order(&self, order: Vec<u32>) -> Result<bool, AccountsFailure> {
        let _ = order;
        Err(AccountsFailure::unsupported())
    }

    /// Turns auto-switch on or off, sets the usage, in percent, at which it
    /// switches away, or both; a `None` keeps its value. Blocks.
    ///
    /// # Errors
    ///
    /// The threshold is refused, auto-switch is unsupported here, or the
    /// settings could not be written.
    fn set_auto_switch(
        &self,
        enabled: Option<bool>,
        threshold_pct: Option<f64>,
    ) -> Result<bool, AccountsFailure> {
        let _ = (enabled, threshold_pct);
        Err(AccountsFailure::unsupported())
    }

    /// Sets auto-switch's rules: the hysteresis, in percentage points, the
    /// least time between two switches, how the engine picks its target, and
    /// the span the fleet forecast reads usage rise over, in minutes, and
    /// whether new sessions go on under another account without asking; a
    /// `None` keeps its value. Blocks.
    ///
    /// # Errors
    ///
    /// A rule is refused, auto-switch is unsupported here, or the settings
    /// could not be written.
    fn set_auto_switch_rules(&self, rules: AutoSwitchRules) -> Result<bool, AccountsFailure> {
        let _ = rules;
        Err(AccountsFailure::unsupported())
    }

    /// The variables each new session of this service's agent gets on top of
    /// its spawn plan, from the store's settings; `rows` are the spawn's
    /// resolved environment rows, and a variable a row names is left to the
    /// row. Settings that cannot be read give none, logged and never an
    /// error, so no spawn fails on them. Blocks.
    fn session_env(&self, rows: &ResolvedRows) -> Vec<(String, String)> {
        let _ = rows;
        Vec::new()
    }

    /// Runs one auto-switch engine tick when auto-switch is on: the engine
    /// is made on first use, claims and heartbeats its lease, and may switch
    /// the login. While auto-switch is off, or where it cannot run, nothing
    /// runs and no lease is claimed ([`EngineTick::Off`]); turning it off
    /// halts the engine and releases its lease at the next call. Blocks.
    ///
    /// # Errors
    ///
    /// The store could not be opened, or the tick's context could not be
    /// built; no tick ran.
    fn engine_tick(&self) -> Result<EngineTick, AccountsError> {
        Ok(EngineTick::Off)
    }
}

/// What one [`AccountsService::engine_tick`] came to.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineTick {
    /// Auto-switch is off or cannot run here: nothing ran and no lease was
    /// claimed. Nothing is worth calling again until the settings change.
    Off,
    /// A tick ran.
    Ran {
        /// What the tick did that a client may tell the user of, in order.
        events: Vec<AccountEventRow>,
        /// How long until the next tick.
        delay: Duration,
        /// Why the engine stands by; `None` while it decides.
        paused: Option<String>,
        /// Why the engine halted for good; `None` while it runs. A halted
        /// engine is not worth ticking again until the settings change.
        halted: Option<String>,
    },
}

/// Something that happened to a store's accounts that a client may tell the
/// user of.
#[derive(Debug, Clone, PartialEq)]
pub enum AccountEventRow {
    /// The login moved from account `from` (`None` when it was no stored
    /// account) to account `to`; `trigger` names what moved it, `manual`
    /// for a user's switch.
    Switched {
        from: Option<u32>,
        to: u32,
        trigger: String,
    },
    /// Every account is out of usage; the first reset among them, if known.
    AllExhausted {
        earliest_reset_at: Option<DateTime<Utc>>,
    },
    /// Account `number` is held out of switching.
    Quarantined { number: u32 },
    /// Account `number` is back in switching.
    Unquarantined { number: u32 },
    /// The auto-switch engine stopped for good; `message` says why.
    Halted { message: String },
}

/// Every account a store holds and the auto-switch state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccountsSnapshot {
    pub accounts: Vec<AccountRow>,
    /// `None` where auto-switch cannot run; while it is off, a state with
    /// `enabled: false`.
    pub auto: Option<AutoState>,
}

/// How an account signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountKindRow {
    Oauth,
    ApiKey,
}

/// One account of a store, for display. It never carries a credential.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountRow {
    /// The account's number in the store.
    pub number: u32,
    pub email: String,
    pub alias: Option<String>,
    pub org_name: Option<String>,
    pub kind: AccountKindRow,
    /// Whether this is the account in use.
    pub active: bool,
    /// Held out of automatic switching.
    pub disabled: bool,
    /// The owner allows the auto-switch engine to spend this account's
    /// prepaid credits when it falls back to paid usage.
    pub may_spend_credits: bool,
    /// When the saved sign-in lapses and only a new login renews it; `None`
    /// for an API-key account, or when the credential does not say or does
    /// not open.
    pub sign_in_ends_at: Option<DateTime<Utc>>,
    pub usage: UsageRow,
}

/// What the last usage read of an account found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageStatus {
    Ok,
    TokenExpired,
    ApiKey,
    ReloginRequired,
    ForeignCredential,
    NoCredentials,
    StoreUnwritable,
    Unavailable,
}

/// One usage window: how much of it is used, in percent (100 or more is
/// exhausted), and when it resets, if known.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageWindowRow {
    pub pct: f64,
    pub resets_at: Option<DateTime<Utc>>,
}

/// A per-model limit, in the shape of [`UsageWindowRow`].
#[derive(Debug, Clone, PartialEq)]
pub struct ModelLimitRow {
    pub model: String,
    pub pct: f64,
    pub resets_at: Option<DateTime<Utc>>,
}

/// An account's extra (paid) usage. Amounts are in major currency units;
/// `limit` is `None` when the spend is uncapped or the cap is not known.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtraUsageRow {
    pub enabled: bool,
    pub user_disabled: bool,
    pub spend_limit_reached: bool,
    pub limit: Option<f64>,
    /// What this period spent.
    pub used: Option<f64>,
    /// The spend's currency, such as `USD`.
    pub currency: Option<String>,
    /// When the monthly spend resets.
    pub resets_at: Option<DateTime<Utc>>,
}

/// An account's prepaid credit balance as last read:
/// `amount_minor / 10^exponent` in `currency`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepaidRow {
    pub amount_minor: i64,
    pub exponent: u32,
    pub currency: Option<String>,
    /// Whether the organization tops its balance up on its own; `None` when
    /// not known.
    pub auto_reload: Option<bool>,
    /// When the balance was read.
    pub fetched_at: Option<DateTime<Utc>>,
}

/// An account's usage as last read.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageRow {
    pub status: UsageStatus,
    pub five_hour: Option<UsageWindowRow>,
    pub seven_day: Option<UsageWindowRow>,
    pub model_limits: Vec<ModelLimitRow>,
    pub extra_usage: Option<ExtraUsageRow>,
    /// The prepaid credit balance, once a read of it has succeeded.
    pub prepaid: Option<PrepaidRow>,
    /// When the usage shown was fetched.
    pub fetched_at: Option<DateTime<Utc>>,
    /// The last read's failure, such as `http-429`.
    pub error: Option<String>,
}

/// The auto-switch engine as it stands.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoState {
    pub enabled: bool,
    /// The usage, in percent, at which the engine switches away.
    pub threshold_pct: f64,
    /// How far, in percentage points, usage must fall back before an account
    /// counts as recovered.
    pub hysteresis_pct: f64,
    /// The least time between two switches, in seconds.
    pub cooldown_secs: u64,
    /// How the engine picks the account to switch to.
    pub strategy: AutoSwitchStrategy,
    /// The span the fleet forecast reads usage rise over, in minutes.
    pub rate_window_minutes: Option<u32>,
    /// Why the engine is paused; `None` while it runs.
    pub paused_reason: Option<String>,
    pub warm_up_done: bool,
    /// The engine's last decision, as it names it.
    pub last_decision: Option<String>,
    /// The fleet forecast over the accounts, computed whether or not
    /// auto-switch is on; `None` while it cannot be computed.
    pub fleet: Option<FleetRow>,
    /// Whether a session goes on under another account after a switch
    /// without asking first.
    pub continue_across_accounts: bool,
}

/// A usage window the fleet forecast speaks of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FleetWindowRow {
    /// The 5-hour window.
    FiveHour,
    /// The 7-day window.
    SevenDay,
}

/// The fleet forecast over a store's accounts: whether the pooled allowance,
/// spent at the accounts' present rate, lasts the coming week, and when it
/// runs dry.
#[derive(Debug, Clone, PartialEq)]
pub struct FleetRow {
    /// The window the first gap belongs to.
    pub window: FleetWindowRow,
    /// How many accounts are in the pool.
    pub members: u32,
    /// How many accounts are on the timeline.
    pub accounts: u32,
    /// The pooled remaining allowance, in 5-hour points.
    pub remaining: f64,
    /// The summed rate per hour, in the points of `rate_window`.
    pub rate: f64,
    /// The window whose points `rate` is in.
    pub rate_window: FleetWindowRow,
    /// Whether the timeline has a gap.
    pub runs_dry: bool,
    /// When the first gap starts.
    pub blocked_at: Option<DateTime<Utc>>,
    /// When the first gap ends.
    pub resumes_at: Option<DateTime<Utc>>,
    /// The earliest reset among the accounts.
    pub first_reset: Option<DateTime<Utc>>,
}

/// The auto-switch rules a [`AccountsService::set_auto_switch_rules`] sets; a
/// `None` field keeps its value.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AutoSwitchRules {
    /// How far, in percentage points, usage must fall back before an account
    /// counts as recovered.
    pub hysteresis_pct: Option<f64>,
    /// The least time between two switches, in seconds.
    pub cooldown_secs: Option<u64>,
    /// How the engine picks the account to switch to.
    pub strategy: Option<AutoSwitchStrategy>,
    /// The span the fleet forecast reads usage rise over, in minutes.
    pub rate_window_minutes: Option<u32>,
    /// Whether a session goes on under another account after a switch
    /// without asking first; it reaches sessions started after the write.
    pub continue_across_accounts: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A service that keeps no session settings.
    struct Plain;

    impl AccountsService for Plain {
        fn snapshot(&self) -> Result<AccountsSnapshot, AccountsError> {
            Ok(AccountsSnapshot::default())
        }

        fn poll(&self, _scope: PollScope) -> Result<PollReport, AccountsError> {
            Ok(PollReport {
                snapshot: AccountsSnapshot::default(),
                next_poll_in: None,
            })
        }

        fn begin_shutdown(&self, _bound: Duration) -> bool {
            true
        }
    }

    #[test]
    fn a_service_without_session_settings_adds_no_variables() {
        let rows = ResolvedRows::new(vec![("RT_ROW".to_owned(), "x".to_owned())]);

        assert_eq!(Plain.session_env(&rows), Vec::new());
    }
}
