//! A session as clients see it: its kind, mode, status and label, members, metrics, subagents
//! and pending input.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    AgentId, AgentState, AppearanceOverrides, RearrangeLayout, SessionChip, SessionSummary,
    TabEntry,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Single,
    Workspace,
    /// Plain shell launched outside any registered repo or workspace.
    Standalone,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Spawning,
    Idle,
    Working,
    AwaitingInput,
    Stopped,
    Error,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    Interactive,
    Headless,
    /// Non-agentic shell (pwsh/powershell/cmd on Windows, $SHELL/bash/sh on
    /// Unix) running in the session's primary cwd. Bypasses the agent CLI
    /// entirely; no model/permission/prompt fields apply.
    PlainShell,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionMember {
    pub repo_id: String,
    pub repo_name: String,
    pub branch: String,
    pub worktree_path: String,
    /// The commit HEAD pointed at in this member's tree when the session's line
    /// of work began; None for a folder outside git, an unborn HEAD, or a member
    /// recorded before the start was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct SessionMetrics {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
    pub last_activity_at: Option<DateTime<Utc>>,
}

/// One session of a remote host replaced by its successor, as
/// [`crate::ClientMessage::RebindHostSessions`] asks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostRebind {
    pub old_id: String,
    pub new_id: String,
}

/// How [`crate::ClientMessage::BindHostSessions`] lays out the sessions it binds.
/// Grows over time, so it carries a catch-all `Unknown` so an older daemon
/// keeps decoding a newer client's choice.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HostArrangement {
    /// Split the sessions across tabs of at most `max_per_tab` panes, in the
    /// order the client sent them; `None` puts every session in one tab. Each
    /// tab is laid out by `layout`.
    Auto {
        layout: RearrangeLayout,
        #[serde(default)]
        max_per_tab: Option<u32>,
    },
    /// Copy the host's tabs the user chose to follow — any layout its daemon
    /// sent in [`crate::DaemonMessage::HostLayouts`], the host's own by default —
    /// with their split trees, ratios and names. Sessions in `session_ids`
    /// the tabs do not place go into Auto Grid tabs of at most four panes
    /// after the copied ones.
    Follow { tabs: Vec<TabEntry> },
    /// Forward-compat fallback: an arrangement the current build does not
    /// know. Serializes as `{"kind":"unknown"}` if ever round-tripped; a
    /// daemon refuses it.
    #[serde(other)]
    Unknown,
}

/// One subagent a session's agent or a dispatch run started, as its host
/// session's [`SessionSnapshot::subagents`] or its run's
/// [`crate::DispatchRunSnapshot::subagents`] lists it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SubagentSnapshot {
    /// The id the agent's own transcript file is named by: `a` and hex digits.
    pub agent_id: String,
    /// The id of the agent that started it; `None` for one the session's main
    /// conversation started. A daemon that predates the field sends none.
    #[serde(default)]
    pub parent_agent_id: Option<String>,
    /// How deep it sits under its host: 1 for one the main conversation
    /// started. A daemon that predates the field sends 0.
    #[serde(default)]
    pub depth: u8,
    /// The subagent type it was started as. `None` until known.
    #[serde(default)]
    pub agent_type: Option<String>,
    /// The description its launcher gave it. `None` until known.
    #[serde(default)]
    pub description: Option<String>,
    /// The model it runs on. `None` until known.
    #[serde(default)]
    pub model: Option<String>,
    /// The effort level it runs at. `None` until known.
    #[serde(default)]
    pub effort: Option<String>,
    /// Where it is in its run. A state this build does not know reads as
    /// [`AgentState::Unknown`].
    #[serde(default)]
    pub state: AgentState,
    /// How it ended, as its agent's plugin words it. `None` while it runs and
    /// for a run whose end is not known.
    #[serde(default)]
    pub end_status: Option<String>,
    /// When it was started. `None` when not known.
    #[serde(default)]
    pub started_at: Option<DateTime<Utc>>,
    /// When it finished or failed. `None` while it runs and when not known.
    #[serde(default)]
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "SessionSnapshot is the canonical session shape on the wire — \
              each bool maps to an orthogonal lifecycle state (orphan, abandoned, \
              parked, has-worktree) the UI surfaces independently."
)]
pub struct SessionSnapshot {
    pub id: String,
    pub label: String,
    /// Explicit label set through the app's session rename command. When
    /// `None`, clients may choose a dynamic display label, such as a terminal
    /// title emitted by the running program, while keeping `label` as the
    /// canonical repo/workspace fallback.
    #[serde(default)]
    pub user_label: Option<String>,
    pub kind: SessionKind,
    pub members: Vec<SessionMember>,
    pub status: SessionStatus,
    /// When `status` last changed; `None` from a daemon that predates it.
    #[serde(default)]
    pub status_since: Option<DateTime<Utc>>,
    /// Counts the session's `status` changes: the daemon adds one each time
    /// `status` changes, so a client holding an older value knows the status
    /// moved since. 0 for a session whose status never changed, and from a
    /// daemon that predates it.
    #[serde(default)]
    pub status_seq: u64,
    /// The session's latest summary from the summarizer; `None` until one is made.
    #[serde(default)]
    pub summary: Option<SessionSummary>,
    pub mode: SessionMode,
    pub started_at: DateTime<Utc>,
    pub exit_code: Option<i32>,
    pub metrics: SessionMetrics,
    pub recent_actions: Vec<String>,
    /// True when the session was reattached on daemon startup and we no
    /// longer have a live PTY/headless handle. The underlying agent
    /// process is still running but its stdio is detached from us, so the
    /// UI shows the session in read-only mode (scrollback only).
    #[serde(default)]
    pub is_orphan: bool,
    /// True when this session was abandoned mid-run: the previous daemon
    /// crashed (or was killed) and the agent process is gone. The UI
    /// shows a "Resume" affordance that replays the captured spawn config
    /// + `last_prompt` against a fresh session. Different from `is_orphan`
    ///   (which is "still running, just detached") and from a normal
    ///   `Stopped` session (which exited gracefully).
    #[serde(default)]
    pub is_abandoned: bool,
    /// The user's initial prompt at spawn time, surfaced on the snapshot
    /// so the abandoned-bucket UI can display "what this session was
    /// trying to do". `None` for sessions spawned without a prompt and
    /// for sidecars written before Phase B.1.
    #[serde(default)]
    pub last_prompt: Option<String>,
    /// For `kind == Workspace`, the id of the workspace this session belongs
    /// to. `None` for single-repo sessions. Clients use this to group sessions
    /// under their workspace node in the sidebar tree.
    #[serde(default)]
    pub workspace_id: Option<String>,
    /// The agent this session is bound to; `None` for a plain shell. A shell
    /// where an agent was started by hand keeps its agent after the agent
    /// ends, so `agent` alone does not say whether it is up: `program_name`
    /// is the agent's tag while it runs and the shell's own name once the
    /// shell is handed back.
    pub agent: Option<AgentId>,
    /// The chips the session's agent options show, evaluated by the daemon.
    /// Empty for a plain shell and for options that show none.
    #[serde(default)]
    pub agent_chips: Vec<SessionChip>,
    /// Window title last emitted by the agent via OSC 0/1/2 escape sequences.
    /// Distinct from `label` so clients can preserve explicit user labels and
    /// still expose dynamic terminal titles when no user override is set.
    /// `None` until the agent emits its first title.
    #[serde(default)]
    pub terminal_title: Option<String>,
    /// Short label for whatever program is driving this session — the agent token,
    /// `"pwsh"`, `"powershell"`, `"cmd"`, `"bash"`, `"sh"`, etc.
    /// Surfaced in the UI next to the session title so users can tell
    /// what's running at a glance regardless of mode. `None` for sessions
    /// reattached from sidecars written by daemons that pre-date this
    /// field — the UI falls back to `agent` in that case.
    #[serde(default)]
    pub program_name: Option<String>,
    /// Current working directory last reported by the session. Plain shells
    /// start with their spawn directory and update when the shell emits OSC 7
    /// after prompt redraws. `None` for older sidecars or non-PTY paths that
    /// have not reported a cwd.
    #[serde(default)]
    pub current_cwd: Option<String>,
    /// Session-level appearance overrides. `None` fields inherit from the
    /// owning repo/workspace, then the app default.
    #[serde(default)]
    pub appearance: AppearanceOverrides,
    /// True when the session was spawned with `use_worktree = true`, i.e.
    /// the daemon created (or reused) a per-session git worktree under
    /// `<repo>.wt/<branch>`. Drives the close-context-menu's "delete
    /// worktree" choice: only when this is true does the menu offer
    /// per-session worktree deletion. For orphans with no stored spawn config we conservatively default to
    /// `false` (the cleanup choice is hidden, but the worktree is still
    /// on disk for the user to clean up manually).
    #[serde(default)]
    pub has_per_session_worktree: bool,
    /// True when the session is parked: its process has stopped but the
    /// worktree is retained and the session remains in the sidebar so the
    /// user can resume it later. Set via `ParkSession`; cleared implicitly
    /// when the session is discarded or a new session is spawned from it.
    #[serde(default)]
    pub is_inactive: bool,
    /// Absolute on-disk paths of the per-session worktrees used by this
    /// session. Empty when `has_per_session_worktree` is false. Populated at
    /// spawn time; carried on the snapshot so `ListWorktrees` can mark which
    /// worktrees are currently in active use.
    #[serde(default)]
    pub worktree_paths: Vec<String>,
    /// The agent's conversation id: the one the daemon chose for the spawn,
    /// or one the agent's own hooks reported after it started a new
    /// conversation. `None` for shells, headless runs, and sessions whose
    /// conversation is not known.
    #[serde(default)]
    pub conversation_id: Option<String>,
    /// The session's subagents, in tree order: each first-layer subagent,
    /// oldest first, followed by its subtree. Empty for a session with none,
    /// and from a daemon that predates the field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<SubagentSnapshot>,
    /// True when the user asked that this session not count as busy (a dev
    /// server, a watcher): clients leave it out of their busy counts and
    /// attention highlight. It still raises notifications. Set via
    /// [`crate::ClientMessage::SetSessionBusyExcluded`]; kept by Resume, Restart and
    /// session recovery, not by Duplicate.
    #[serde(default)]
    pub busy_excluded: bool,
    /// What the session is waiting for while its status is
    /// [`SessionStatus::AwaitingInput`], as reported by the agent CLI's own
    /// hooks. `None` when nothing describes it: a session the hooks never
    /// reported on, or a daemon that predates the field. A kind from a newer
    /// daemon decodes as [`PendingInput::Unknown`].
    #[serde(default)]
    pub pending_input: Option<PendingInput>,
    /// True while the session is `Idle` but its agent's last turn ended with
    /// background work still running: a background shell, subagent, monitor
    /// or MCP task, or a pending one-shot wakeup. Always false beside any
    /// other status.
    #[serde(default)]
    pub background: bool,
    /// The session's current or last `Working` was promoted from its screen
    /// while hooks drive the session, and no hook has confirmed it as a turn
    /// (a prompt, a tool call or a Stop): a `/compact`'s spinner, not a turn
    /// the user started. A client counts no Finished when such a `Working`
    /// ends. A daemon that predates the field sends none, read as false.
    #[serde(default)]
    pub turn_unconfirmed: bool,
    /// The abandoned sessions this one replaced in place, oldest first: a
    /// Resume, an auto-resume or a Recover of an abandoned session names its
    /// predecessor here and keeps that predecessor's own list, the newest few
    /// ids in all. Set when the session is born and never changed, so every
    /// snapshot carries it for the life of the session. Empty for a session
    /// that replaced none, and a Duplicate or Restart inherits none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resumed_from: Vec<String>,
    /// What the session was spawned for. A daemon that predates the field, and
    /// a role this build does not know, both read as [`SessionRole::Normal`].
    #[serde(default)]
    pub role: SessionRole,
    /// The one word for the session's state, as the daemon computes it with
    /// [`status_label`] from this snapshot's own fields; each client words it
    /// its own way. A daemon that predates the field, and a label this build
    /// does not know, both read as [`StatusLabel::Unknown`], and a client
    /// then words `status` itself.
    #[serde(default)]
    pub status_label: StatusLabel,
}

/// A session's state as one label: its lifecycle (parked, abandoned,
/// orphaned) first, then its status, with an idle session that has
/// background work apart from a plain idle one.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StatusLabel {
    /// Parked: the process stopped and the worktree is kept for a resume.
    Inactive,
    /// The previous daemon died mid-run and the agent process is gone.
    Abandoned,
    /// Still running, but reattached without its stdio.
    Orphan,
    /// Status [`SessionStatus::Spawning`].
    Starting,
    AwaitingInput,
    Working,
    /// Idle, with a background shell, subagent or wakeup still pending.
    Background,
    Idle,
    Error,
    /// Status [`SessionStatus::Stopped`], whatever its exit code.
    Stopped,
    /// From a daemon that predates the field, or a label this build does
    /// not know: the client words the status itself.
    #[default]
    #[serde(other)]
    Unknown,
}

/// The label `snapshot`'s own fields give, first match wins: parked,
/// abandoned, orphaned, then the status, with an idle session that has
/// background work labelled [`StatusLabel::Background`].
#[must_use]
pub fn status_label(snapshot: &SessionSnapshot) -> StatusLabel {
    if snapshot.is_inactive {
        return StatusLabel::Inactive;
    }
    if snapshot.is_abandoned {
        return StatusLabel::Abandoned;
    }
    if snapshot.is_orphan {
        return StatusLabel::Orphan;
    }
    match snapshot.status {
        SessionStatus::Spawning => StatusLabel::Starting,
        SessionStatus::AwaitingInput => StatusLabel::AwaitingInput,
        SessionStatus::Working => StatusLabel::Working,
        SessionStatus::Idle if snapshot.background => StatusLabel::Background,
        SessionStatus::Idle => StatusLabel::Idle,
        SessionStatus::Error => StatusLabel::Error,
        SessionStatus::Stopped => StatusLabel::Stopped,
    }
}

/// What a session was spawned for. A role is fixed for the life of the
/// session: no message changes it after the spawn.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionRole {
    /// A session the user spawned: a shell, an agent session, a workspace or
    /// a headless run.
    #[default]
    Normal,
    /// The account service's login session: an agent CLI login run in a
    /// scratch folder, not one of the user's own sessions.
    AccountLogin,
    /// Forward-compat fallback: a role this build does not know, treated as
    /// [`SessionRole::Normal`].
    #[serde(other)]
    Unknown,
}

/// What a session is waiting for, as the agent CLI's own hooks last reported
/// it. A newer daemon may send a `kind` this build does not know; it decodes
/// as [`PendingInput::Unknown`] rather than failing the containing snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PendingInput {
    /// An `AskUserQuestion` prompt, with its questions and their choices.
    Question { questions: Vec<PendingQuestion> },
    /// A permission prompt for one tool call, with what that call would do.
    Permission { tool_name: String, summary: String },
    /// A plan-mode approval prompt. `plan` is the plan text when the tool
    /// call carried one; some calls carry none.
    PlanApproval {
        #[serde(default)]
        plan: Option<String>,
    },
    /// A prompt the daemon can describe only with the agent's own message,
    /// such as an MCP server's elicitation.
    Other { message: String },
    /// Forward-compat fallback: a kind the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// One question of a [`PendingInput::Question`] prompt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingQuestion {
    /// The question the agent asks.
    pub question: String,
    /// The short heading the prompt shows above the question; empty when the
    /// payload carried none.
    #[serde(default)]
    pub header: String,
    /// The choice labels, in the order the prompt shows them.
    #[serde(default)]
    pub options: Vec<String>,
    /// Each option's description, in step with `options`: an empty string
    /// where an option has none. Empty from a daemon that predates it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub option_descriptions: Vec<String>,
    /// True when the prompt accepts more than one choice.
    #[serde(default)]
    pub multi_select: bool,
    /// True when any option carries a preview, which only the agent's own
    /// dialog in the pane draws, so a toast offers Go to pane, not answers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preview: bool,
}

/// What a waiting session's summary says it needs.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    /// The session waits for the user's answer or permission decision.
    NeedsAnswer,
    /// The session is working, and the summary reports its progress.
    WorkingUpdate,
    /// The session stopped waiting: its turn ended.
    DoneWaiting,
    /// Forward-compat fallback: a kind the current build does not know.
    #[serde(other)]
    Unknown,
}
