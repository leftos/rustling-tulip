//! The Dashboard's facts about a session: what it does now, its agents, its recent work and
//! pull request, the day's totals and its activity track.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What the daemon reads about one session for the Dashboard, sent on
/// [`crate::DaemonMessage::DashboardFacts`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionFacts {
    pub session_id: String,
    /// What the session is doing now.
    pub now: NowLine,
    /// The agents, shells, monitors and gate holds it runs, as a tree.
    #[serde(default)]
    pub agents: Vec<AgentNode>,
    /// `None` until the first assistant record, and for a model whose window
    /// is not known.
    #[serde(default)]
    pub context_percent: Option<u8>,
    /// The tokens the newest reply's context held; `None` until the first
    /// assistant record, and from a daemon that does not send it.
    #[serde(default)]
    pub context_tokens: Option<u64>,
    #[serde(default)]
    pub tokens_in: u64,
    #[serde(default)]
    pub tokens_out: u64,
    #[serde(default)]
    pub cost_usd: f64,
    /// Ten one-minute tool-call counts, oldest first; empty when none was
    /// read yet.
    #[serde(default)]
    pub activity: Vec<u16>,
    #[serde(default)]
    pub stuck: Vec<StuckReason>,
    #[serde(default)]
    pub last_activity_at: Option<DateTime<Utc>>,
    /// The detected issue identifier.
    #[serde(default)]
    pub issue: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

/// The daemon's part of a card's now line. The client words the cases it
/// alone knows (a pending prompt, an unseen turn, the summary).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NowLine {
    pub kind: NowKind,
    /// Worded by the daemon, e.g. `Running Bash · 1m: cargo test`; the age
    /// is also in `since`, so the client may re-render it.
    pub text: String,
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
}

/// Which of the daemon's now-line rules applies.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NowKind {
    InGate,
    QueuedForGate,
    WaitingOnSubagent,
    RunningTool,
    WaitingOnBackground,
    Thinking,
    /// Forward-compat fallback, and the kind when no daemon rule applies.
    #[serde(other)]
    Unknown,
}

/// Why a session or an agent looks stuck.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StuckReason {
    /// The last `count` tool calls failed in a row.
    ToolFailures { count: u16 },
    /// The context window is nearly full.
    ContextHigh,
    /// Forward-compat fallback: a reason the current build does not know.
    #[serde(other)]
    Unknown,
}

/// One node of a session's agent tree.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentNode {
    /// A row key stable across updates, e.g. `subagent:{agentId}` or `bg:{id}`.
    pub key: String,
    pub kind: AgentKind,
    pub name: String,
    /// What it runs now, or its result line.
    #[serde(default)]
    pub task: String,
    /// Ten one-minute tool-call counts, oldest first, for a dispatch run or a
    /// shell; empty otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activity: Vec<u16>,
    pub state: AgentState,
    pub started_at: DateTime<Utc>,
    #[serde(default)]
    pub stuck: Option<StuckReason>,
    /// A subagent's model, as a display name (`Opus 5.5`); `None` when
    /// unknown or for other nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// A subagent's effort level (`high`); `None` when unknown or for other
    /// nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default)]
    pub children: Vec<AgentNode>,
}

/// What an [`AgentNode`] is.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Subagent,
    Dispatch,
    Shell,
    Monitor,
    Gate,
    /// Forward-compat fallback: a kind the current build does not know.
    #[serde(other)]
    Unknown,
}

/// Where an [`AgentNode`] is in its run.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Running,
    Queued,
    Finished,
    Failed,
    /// Forward-compat fallback: a state the current build does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// The day's totals for the Dashboard header.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DayTotals {
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub commits: u32,
    #[serde(default)]
    pub issues_done: u32,
    /// Each open release's done and total issue counts, for the header bars.
    #[serde(default)]
    pub releases: Vec<ReleaseProgress>,
}

/// One release's progress, e.g. `vNext 11/18`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseProgress {
    pub name: String,
    pub done: u32,
    pub total: u32,
}

/// A session's recent work, for the detail drawer.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentWork {
    /// Commits since the session started, newest first, at most 20.
    #[serde(default)]
    pub commits: Vec<WorkCommit>,
    #[serde(default)]
    pub issues_done: Vec<WorkIssue>,
    /// Uncommitted files, cut at 50.
    #[serde(default)]
    pub files: Vec<WorkFile>,
    /// The uncommitted file count before the cut.
    #[serde(default)]
    pub files_total: u32,
    /// What landed, once the tree is clean and has commits.
    #[serde(default)]
    pub landed: Option<WorkTotals>,
    #[serde(default)]
    pub pull_request: Option<WorkPullRequest>,
}

/// One commit in [`RecentWork`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkCommit {
    pub sha: String,
    pub short_sha: String,
    pub subject: String,
    pub at: DateTime<Utc>,
}

/// One finished issue in [`RecentWork`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkIssue {
    pub key: String,
    pub title: String,
}

/// One uncommitted file in [`RecentWork`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkFile {
    pub path: String,
    /// A git status letter (`M`, `A`, `D`), as [`crate::GitFileChange`] carries.
    pub status: String,
    pub added: u32,
    pub deleted: u32,
}

/// Line and file totals of what a session landed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkTotals {
    pub files: u32,
    pub added: u32,
    pub deleted: u32,
}

/// The pull request a session's branch has open or landed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkPullRequest {
    pub number: u32,
    pub state: PullRequestState,
    pub checks: PullRequestChecks,
}

/// A pull request's state.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestState {
    Open,
    Merged,
    Closed,
    /// Forward-compat fallback: a state the current build does not know.
    #[serde(other)]
    Unknown,
}

/// The combined result of a pull request's checks.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestChecks {
    Passed,
    Failed,
    Pending,
    /// The pull request has no checks.
    None,
    /// Forward-compat fallback: a result the current build does not know.
    #[serde(other)]
    Unknown,
}

/// One stretch of a lane on the Dashboard's activity track.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActivitySegment {
    /// The repo or workspace name: the lane key.
    pub repo: String,
    /// `session-<id>` (a session's stretches and its gate holds) or
    /// `dispatch-<run id>`.
    pub key: String,
    pub kind: SegmentKind,
    pub label: String,
    /// `None` for a hold or a gap.
    #[serde(default)]
    pub activity: Option<SegmentActivity>,
    pub from: DateTime<Utc>,
    /// `None` while the stretch is still open.
    #[serde(default)]
    pub to: Option<DateTime<Utc>>,
}

/// What an [`ActivitySegment`] covers.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SegmentKind {
    Session,
    Dispatch,
    Hold,
    Gap,
    /// Forward-compat fallback: a kind the current build does not know.
    #[serde(other)]
    Unknown,
}

/// What a session or run was doing during an [`ActivitySegment`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SegmentActivity {
    Working,
    Asking,
    Idle,
    /// Forward-compat fallback: an activity the current build does not know.
    #[serde(other)]
    Unknown,
}
