//! Saved agent accounts: their usage windows, limits and login state, the fleet verdict and
//! automatic switching.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// How an account signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Oauth,
    ApiKey,
    /// Forward-compat fallback: a kind the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// What the last usage poll of an account found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountUsageStatus {
    Ok,
    TokenExpired,
    ApiKey,
    ReloginRequired,
    ForeignCredential,
    NoCredentials,
    StoreUnwritable,
    Unavailable,
    /// Forward-compat fallback: a status the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// One usage window of an account: how much of it is used, in percent (100
/// or more is exhausted), and when it resets, if known.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountUsageWindow {
    pub pct: f64,
    #[serde(default)]
    pub resets_at: Option<DateTime<Utc>>,
}

/// A per-model limit of an account, in the shape of [`AccountUsageWindow`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountModelLimit {
    pub model: String,
    pub pct: f64,
    #[serde(default)]
    pub resets_at: Option<DateTime<Utc>>,
}

/// An account's extra (paid) usage: whether it is on, whether the user turned
/// it off, whether its spend limit is reached, the monthly limit (`None` with
/// extra usage on means uncapped), what this period spent, its currency and
/// when the monthly spend resets. Amounts are in major currency units.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountExtraUsage {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub user_disabled: bool,
    #[serde(default)]
    pub spend_limit_reached: bool,
    #[serde(default)]
    pub limit: Option<f64>,
    /// What this period spent, in major currency units.
    #[serde(default)]
    pub used: Option<f64>,
    /// The spend's currency, such as `USD`.
    #[serde(default)]
    pub currency: Option<String>,
    /// When the monthly spend resets.
    #[serde(default)]
    pub resets_at: Option<DateTime<Utc>>,
}

/// An account's prepaid credit balance as last read: `amount_minor / 10^exponent` in `currency`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountPrepaid {
    /// The balance in minor units, such as cents.
    pub amount_minor: i64,
    /// How many decimal places the minor unit is.
    pub exponent: u32,
    /// The balance's currency; `None` for an organization with no prepaid balance.
    #[serde(default)]
    pub currency: Option<String>,
    /// Whether the organization tops its balance up on its own; `None` when not known.
    #[serde(default)]
    pub auto_reload: Option<bool>,
    /// When the balance was read.
    #[serde(default)]
    pub fetched_at: Option<DateTime<Utc>>,
}

/// One account as the host knows it, for display. It never carries a token,
/// a key or any other credential.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountSnapshot {
    /// The account's number in the host's account store.
    pub number: u32,
    pub email: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub organization_name: Option<String>,
    pub kind: AccountKind,
    /// Whether this is the account in use.
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub disabled: bool,
    pub status: AccountUsageStatus,
    #[serde(default)]
    pub five_hour: Option<AccountUsageWindow>,
    #[serde(default)]
    pub seven_day: Option<AccountUsageWindow>,
    #[serde(default)]
    pub model_limits: Vec<AccountModelLimit>,
    #[serde(default)]
    pub extra_usage: Option<AccountExtraUsage>,
    /// The prepaid credit balance, once a read of it has succeeded.
    #[serde(default)]
    pub prepaid: Option<AccountPrepaid>,
    /// The owner allows the auto-switch engine to spend this account's
    /// prepaid credits when it falls back to paid usage.
    #[serde(default)]
    pub may_spend_credits: bool,
    /// When the saved sign-in lapses and only a new login renews it; `None`
    /// for an API-key account or when the host does not know.
    #[serde(default)]
    pub sign_in_ends_at: Option<DateTime<Utc>>,
    /// When the usage shown was fetched.
    #[serde(default)]
    pub fetched_at: Option<DateTime<Utc>>,
    /// The last poll's failure, such as `http-429`.
    #[serde(default)]
    pub error: Option<String>,
}

/// A usage window the fleet verdict speaks of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FleetWindow {
    FiveHour,
    SevenDay,
    /// Forward-compat fallback: a window the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// Whether the accounts together last the coming week at their present rate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FleetVerdict {
    /// The window the first gap belongs to.
    pub window: FleetWindow,
    /// How many accounts are in the pool.
    pub members: u32,
    /// How many accounts are on the timeline.
    pub accounts: u32,
    /// The pooled remaining allowance, in 5-hour points.
    pub remaining: f64,
    /// The summed rate per hour, in the points of `rate_window`.
    pub rate: f64,
    pub rate_window: FleetWindow,
    /// Whether the timeline has a gap.
    #[serde(default)]
    pub runs_dry: bool,
    /// When the first gap starts.
    #[serde(default)]
    pub blocked_at: Option<DateTime<Utc>>,
    /// When the first gap ends.
    #[serde(default)]
    pub resumes_at: Option<DateTime<Utc>>,
    /// The earliest reset among the accounts.
    #[serde(default)]
    pub first_reset: Option<DateTime<Utc>>,
}

/// How auto-switch picks the account to switch to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AutoSwitchStrategy {
    /// The account with the most headroom.
    #[default]
    Best,
    /// The account whose weekly window resets soonest.
    ConsumeFirst,
    /// Forward-compat fallback: a strategy the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// The host's auto-switch engine as it stands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutoSwitchState {
    pub enabled: bool,
    /// The usage, in percent, at which the engine switches away.
    pub threshold_pct: f64,
    /// How far, in percentage points, usage must fall back before an account
    /// counts as recovered.
    pub hysteresis_pct: f64,
    /// The least time between two switches, in seconds.
    pub cooldown_secs: u64,
    /// How the engine picks the account to switch to.
    #[serde(default)]
    pub strategy: AutoSwitchStrategy,
    /// The span the fleet forecast's usage rise is read over, in minutes;
    /// `None` from a daemon that does not send it.
    #[serde(default)]
    pub rate_window_minutes: Option<u32>,
    /// Why the engine is paused (the lease holder, or the store's refusal);
    /// `None` while it runs.
    #[serde(default)]
    pub paused_reason: Option<String>,
    #[serde(default)]
    pub warm_up_done: bool,
    /// The engine's last decision, as it names it.
    #[serde(default)]
    pub last_decision: Option<String>,
    #[serde(default)]
    pub fleet_verdict: Option<FleetVerdict>,
    /// Whether a session goes on under another account after a switch without
    /// asking first; `None` from a daemon that does not send it.
    #[serde(default)]
    pub continue_across_accounts: Option<bool>,
}

/// What happened to the host's accounts, as [`crate::DaemonMessage::AccountEvent`]
/// carries it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AccountEventKind {
    /// The login moved from account `from` (`None` when it was no stored
    /// account) to account `to`. `trigger` names what moved it: `manual`
    /// for a user's switch, or the engine's reason, such as `at-limit`.
    Switched {
        from: Option<u32>,
        to: u32,
        trigger: String,
    },
    /// Every account is out of usage; `earliest_reset_at` is the first reset
    /// among them, when known.
    AllExhausted {
        #[serde(default)]
        earliest_reset_at: Option<DateTime<Utc>>,
    },
    /// Account `number` is held out of switching.
    Quarantined { number: u32 },
    /// Account `number` is back in switching.
    Unquarantined { number: u32 },
    /// The auto-switch engine stopped and will not run again until the
    /// daemon restarts; `message` says why.
    Halted { message: String },
    /// Forward-compat fallback: an event the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// Where a daemon-driven account login stands, as
/// [`crate::DaemonMessage::AccountLogin`] carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountLoginState {
    /// The login's terminal session is running; the user finishes the
    /// login in it.
    Started,
    /// The login finished and its account is in the store.
    Succeeded,
    /// The login ended without an account; `message` says why.
    Failed,
    /// The login was cancelled, stopped or ended by the daemon's shutdown;
    /// `message` says which when it was not the user's cancel.
    Cancelled,
    /// Forward-compat fallback: a state the current build doesn't know.
    #[serde(other)]
    Unknown,
}
