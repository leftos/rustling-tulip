//! The Costs report: its tiles, bars, rows and counted hours.

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

/// The costs report a daemon keeps ([`crate::DaemonMessage::Costs`]): the
/// subscriptions' share split by the usage weights into repos, local days and
/// sessions, beside what the same use would cost at API prices.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsReport {
    /// The Today, 7 days, 30 days and All tiles.
    pub tiles: CostsTiles,
    /// The saved accounts' monthly prices over the days in the current UTC
    /// month, in US dollars: the dashed subscriptions line of the bars.
    pub subscriptions_per_day_usd: f64,
    /// The 30 local days ending today, oldest first.
    #[serde(default)]
    pub bars: Vec<CostsBar>,
    /// The By repository table, sorted by 30-day share, highest first, then
    /// name; the row no repository matched last.
    #[serde(default)]
    pub by_repository: Vec<CostsRepoRow>,
    /// The By day table: the 30 local days ending today, newest first.
    #[serde(default)]
    pub by_day: Vec<CostsDayRow>,
    /// The By session table for each of today, 7 days and 30 days.
    pub by_session: CostsSessionLists,
    /// The monthly price used for each account.
    #[serde(default)]
    pub accounts: Vec<CostsAccount>,
    /// Every non-empty account identity this report counted, sorted by
    /// identity: with `subscription` set for an account this host still saves
    /// and did not skip, and with the spans of hours whose share it counted
    /// for that identity, oldest first. An identity with hours here but no
    /// longer saved is listed with its spans and `subscription: false`.
    #[serde(default)]
    pub counted: Vec<CostsCounted>,
    /// When counting began: the later of the share's and the weights' first
    /// hour; `None` while either has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<DateTime<Utc>>,
    /// The name of the provider the `dispatch_usd` figures are spent at, for
    /// display; `None` from a daemon that reads no dispatched runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_label: Option<String>,
}

/// The four tiles of a [`CostsReport`]: today, the 7 and 30 local days ending
/// today, and every hour counted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsTiles {
    pub today: CostsTile,
    pub week: CostsTile,
    pub month: CostsTile,
    pub all: CostsTile,
}

/// One tile: a range's share and API figures in US dollars, what the
/// subscriptions cost over its days, and whether it is partly counted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsTile {
    /// The range's part of the subscriptions' price.
    pub share_usd: f64,
    /// What the range's use would cost at API prices.
    pub api_usd: f64,
    /// What dispatched runs spent at [`CostsReport::dispatch_label`]'s
    /// provider in the range; not part of the share.
    #[serde(default)]
    pub dispatch_usd: f64,
    /// What the subscriptions cost over the range's days; `None` for All.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscriptions_usd: Option<f64>,
    /// The range starts before counting did, or an account has no readings
    /// for part of it.
    pub partly_counted: bool,
}

/// A share, an API figure and the dispatched runs' spend, in US dollars.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsFigures {
    pub share_usd: f64,
    pub api_usd: f64,
    #[serde(default)]
    pub dispatch_usd: f64,
}

/// One local day's bar in a [`CostsReport`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsBar {
    /// The local day, as an ISO date (`2026-11-30`).
    pub day: NaiveDate,
    pub share_usd: f64,
    pub api_usd: f64,
    /// What dispatched runs spent that day.
    #[serde(default)]
    pub dispatch_usd: f64,
}

/// One By repository row: the repository's figures today, over 7 and over 30
/// days.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsRepoRow {
    /// The repository's name, or the row's name for use no repository holds.
    pub label: String,
    /// `false` for the row of use no registered or git repository holds.
    pub matched: bool,
    pub today: CostsFigures,
    pub week: CostsFigures,
    pub month: CostsFigures,
}

/// One By day row: a local day's figures and how many conversations spent in
/// it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsDayRow {
    /// The local day, as an ISO date (`2026-11-30`).
    pub day: NaiveDate,
    pub share_usd: f64,
    pub api_usd: f64,
    /// What dispatched runs spent that day.
    #[serde(default)]
    pub dispatch_usd: f64,
    /// The conversations that spent in the day.
    pub sessions: u32,
}

/// One By session row.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsSessionRow {
    /// The session's label, or the row's name for conversations no session
    /// names.
    pub label: String,
    /// The session's repository, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub share_usd: f64,
    pub api_usd: f64,
}

/// The By session table for each of today, 7 days and 30 days.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsSessionLists {
    #[serde(default)]
    pub today: Vec<CostsSessionRow>,
    #[serde(default)]
    pub week: Vec<CostsSessionRow>,
    #[serde(default)]
    pub month: Vec<CostsSessionRow>,
}

/// The monthly price a [`CostsReport`] used for one account.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsAccount {
    /// The account store's identifier for the account.
    pub key: String,
    /// The plan's monthly price, in US dollars.
    pub price_usd: f64,
    /// An opaque identity for the account that is the same on every host
    /// where it is saved; empty when the host knows none.
    #[serde(default)]
    pub identity: String,
}

/// What a host's costs report counted for one account identity: in
/// [`CostsReport::counted`] what this host counted, in `GetCosts.skip` what
/// an earlier host counted and this one leaves out.
///
/// Each host prices a login's usage into the hour of its own poll, so two
/// hosts never put the same usage in the same hour; the rise is cumulative,
/// though, so whichever host keeps polling a login over a stretch of time
/// counts that stretch's usage once in total. A later host therefore leaves
/// out the identity's share for every hour inside any span listed for it,
/// whether or not the earlier host had share in that exact hour, and its own
/// spans cover only its hours outside the skipped spans: a run breaks wherever
/// a skipped span lies between two of its counted hours.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsCounted {
    pub identity: String,
    /// Whether the subscription was counted: set only for an identity of an
    /// account the host still saves and did not skip. A host leaves an
    /// account's subscription out only when a skip entry for its identity
    /// has this set.
    #[serde(default)]
    pub subscription: bool,
    /// The spans of hours the host counted share for, each one run of
    /// counted hours.
    #[serde(default)]
    pub spans: Vec<CostsHourSpan>,
}

/// An inclusive span of hours: the first and the last hour with counted
/// share, as one run. Each is an hour key as the host's ledger writes it, the
/// UTC hour's start in RFC 3339.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsHourSpan {
    pub first: String,
    pub last: String,
}
