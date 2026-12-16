//! The Dashboard's session summaries, the settings, keys and test result of the summarizer that
//! writes them, and the state of the host's Linear API key.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::AlertKind;

/// Whether a summary came from a model call or from a fixed template.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SummarySource {
    /// A model call wrote it.
    Model,
    /// A fixed template wrote it, with no model call.
    Template,
    /// Forward-compat fallback: a source the current build does not know.
    #[serde(other)]
    Unknown,
}

/// One line of a session's summary ring.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SummaryLine {
    /// At most 100 characters.
    pub text: String,
    /// The newest report time the line covers.
    pub at: DateTime<Utc>,
    /// Whether a model call or a fixed template wrote the line.
    pub source: SummarySource,
    /// A working refresh's line; the next refresh or stop replaces it.
    #[serde(default)]
    pub provisional: bool,
}

/// A session's latest summary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSummary {
    /// `None` when a template wrote it and could not tell.
    #[serde(default)]
    pub kind: Option<AlertKind>,
    /// At most 8 words, for a Dashboard card.
    pub headline: String,
    /// The ring's lines, newest first: at most two on a snapshot, the whole
    /// ring on [`crate::DaemonMessage::SessionDetail`].
    #[serde(default)]
    pub lines: Vec<SummaryLine>,
    /// When the summary was made.
    pub updated_at: DateTime<Utc>,
    /// Whether a model call or a fixed template wrote it.
    pub source: SummarySource,
}

/// The summarizer's settings, set by
/// [`crate::ClientMessage::SetSummarizerSettings`] and reported on
/// [`crate::DaemonMessage::SummarizerStatus`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SummarizerSettings {
    pub enabled: bool,
    /// A provider id from [`crate::DaemonMessage::SummarizerStatus`]'s `providers`.
    /// A string, so protocol and app code name no vendor.
    pub provider: String,
    /// Where the provider's key comes from.
    #[serde(default)]
    pub key_source: SummarizerKeySource,
    /// The day's spending cap in US dollars; summaries stop once it is reached.
    pub daily_cap_usd: f64,
}

/// Where the summarizer reads its provider key from.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SummarizerKeySource {
    /// The key stored with [`crate::ClientMessage::SetSummarizerKey`].
    #[default]
    Stored,
    /// The named environment variable of the daemon's process.
    Env { variable: String },
    /// Forward-compat fallback: a source the current build does not know.
    #[serde(other)]
    Unknown,
}

/// A summarizer provider the daemon offers, for the Settings picker.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SummarizerProvider {
    /// The id [`SummarizerSettings::provider`] names.
    pub id: String,
    /// The picker's label.
    pub name: String,
    /// True when the provider needs a key.
    #[serde(default)]
    pub needs_key: bool,
    /// The one line under the choice that says where the text goes.
    #[serde(default)]
    pub privacy: String,
}

/// The state of one provider's key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SummarizerKey {
    pub provider: String,
    pub state: KeyState,
}

/// Whether a provider's key is usable, and where it came from.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KeyState {
    /// No key is stored.
    Missing,
    /// A key is stored.
    Stored,
    /// The key's environment variable is set.
    EnvFound,
    /// The key's environment variable is not set.
    EnvMissing,
    /// The provider refused the key.
    Rejected,
    /// A key may be stored, but the daemon cannot read Windows Credential
    /// Manager: it was started from an SSH login.
    Unreachable,
    /// Forward-compat fallback: a state the current build does not know.
    #[serde(other)]
    Unknown,
}

/// The state of the Linear API key a host uses, on
/// [`crate::DaemonMessage::LinearStatus`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinearKeyState {
    /// No key is saved and `LINEAR_API_KEY` is not set, or the daemon is
    /// off Linear (`RUSTLING_TULIP_LINEAR_OFFLINE=1`).
    Missing,
    /// A key is saved in the host's secret store.
    Stored,
    /// No key is saved; `LINEAR_API_KEY` is set and used.
    Environment,
    /// Linear refused the key in use.
    Rejected,
    /// The secret store is out of reach and `LINEAR_API_KEY` is not set.
    Unreachable,
    /// Forward-compat fallback: a state the current build does not know.
    #[serde(other)]
    Unknown,
}

/// The sample summary [`crate::DaemonMessage::SummaryTest`] carries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SummaryTestResult {
    #[serde(default)]
    pub kind: Option<AlertKind>,
    pub headline: String,
    pub notification: String,
    pub source: SummarySource,
}
