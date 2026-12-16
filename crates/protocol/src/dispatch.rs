//! Dispatched agent runs and their status.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{SessionMetrics, SubagentSnapshot};

/// One live dispatch run, as the dispatch tool recorded it in its live-run
/// file plus what the daemon read from the run's stream
/// ([`crate::DaemonMessage::DispatchRuns`], [`crate::DaemonMessage::DispatchRunUpdated`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DispatchRunSnapshot {
    /// The run's id: the live-run file's name without its extension.
    pub run_id: String,
    /// The run's title, as the dispatch tool recorded it.
    pub title: String,
    /// An opaque string naming what the run works with, shown as it is. No
    /// code matches on it.
    pub backend: String,
    /// The run's tier, when it has one.
    #[serde(default)]
    pub tier: Option<u8>,
    /// The folder the run works in.
    pub worktree: String,
    /// The worktree's main checkout, resolved by the daemon. `None` for a
    /// plain checkout, a layout the daemon cannot resolve, or a missing
    /// worktree, and a client then places the run by its `worktree`.
    #[serde(default)]
    pub main_checkout: Option<String>,
    /// The run's output folder.
    pub run_dir: String,
    /// When the run's process started.
    pub started_at: DateTime<Utc>,
    /// The run's status.
    pub status: DispatchRunStatus,
    /// The stream's token counts, cost and last activity.
    #[serde(default)]
    pub metrics: SessionMetrics,
    /// The run's most recent actions, oldest first, capped by the daemon.
    #[serde(default)]
    pub recent_actions: Vec<String>,
    /// The run's own conversation id, from its stream.
    #[serde(default)]
    pub agent_session_id: Option<String>,
    /// The dispatching session's id, from the live-run file; `None` for a
    /// run started outside a session.
    #[serde(default)]
    pub session_id: Option<String>,
    /// The conversation the run continues, when it continues one.
    #[serde(default)]
    pub resumed_from: Option<String>,
    /// True for a run the dispatch tool resumed on its own.
    #[serde(default)]
    pub auto_resume: bool,
    /// The run's own subagents in tree order, as the daemon lists them: each
    /// first-layer subagent, oldest first, followed by its subtree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<SubagentSnapshot>,
}

/// A dispatch run's status, decided from its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchRunStatus {
    /// The stream has not reported its first status yet.
    Starting,
    /// The stream's first status arrived and the run has not ended.
    Working,
    /// A stop was asked for and the run is being ended.
    Stopping,
    /// The stream reported its final status; the live-run file usually goes
    /// moments later.
    Ended,
    /// Forward-compat fallback: a status the current build doesn't know.
    #[serde(other)]
    Unknown,
}
