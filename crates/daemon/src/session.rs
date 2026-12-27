//! In-memory session registry: spawned agent and shell processes plus their state.

use crate::activity_log;
use crate::background_work::BackgroundWork;
use crate::conversations::discovery::Discovery;
use crate::headless::HeadlessHandle;
use crate::history;
use crate::host_shutdown;
use crate::orphan::{self, OrphanMeta};
use crate::paths::Dirs;
use crate::pty::{LifecycleItem, PtyExit, PtyHandle};
use crate::screen::SharedScreen;
use crate::scrollback::{self, ScrollbackWriter};
use crate::stream_state::push_capped;
use crate::sync::{lock, read, write};
use crate::termstate::{self, BracketedPasteTracker};
use chrono::{DateTime, Utc};
use protocol::{
    AgentId, AppearanceOverrides, PendingInput, SessionKind, SessionMember, SessionMetrics,
    SessionMode, SessionRole, SessionSnapshot, SessionStatus, SpawnConfig, SubagentSnapshot,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::{broadcast, mpsc, oneshot};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

/// On-disk cap for the persisted `recent_actions` tail. Smaller than the
/// in-memory cap because the sidecar is read on every daemon startup and
/// we don't want it ballooning. Trimmed to fit under [`RECENT_ACTIONS_TAIL_BYTE_CAP`].
const RECENT_ACTIONS_TAIL_ENTRIES: usize = 10;

/// Soft byte cap on the persisted `recent_actions` tail. Roughly 1 KB —
/// keeps sidecars compact. Entries are dropped from the front until the
/// remaining set fits.
const RECENT_ACTIONS_TAIL_BYTE_CAP: usize = 1024;
pub(crate) const EVENT_BROADCAST_CAPACITY: usize = 256;

/// Most lines a session's summary ring keeps.
pub(crate) const SUMMARY_RING_MAX_LINES: usize = 12;

/// Oldest line a session's summary ring keeps.
pub(crate) const SUMMARY_RING_MAX_AGE: chrono::TimeDelta = chrono::TimeDelta::hours(2);

/// Lines the snapshot's summary carries.
const SNAPSHOT_SUMMARY_LINES: usize = 2;

/// Drop the ring's lines older than [`SUMMARY_RING_MAX_AGE`] at `now`, then
/// keep the newest [`SUMMARY_RING_MAX_LINES`]; `lines` is newest first.
pub(crate) fn prune_summary_ring(lines: &mut Vec<protocol::SummaryLine>, now: DateTime<Utc>) {
    let oldest = now - SUMMARY_RING_MAX_AGE;
    lines.retain(|line| line.at >= oldest);
    lines.truncate(SUMMARY_RING_MAX_LINES);
}

/// `summary` as restored: its ring pruned at `now`, `None` when no line is
/// left.
fn restored_summary(
    summary: Option<protocol::SessionSummary>,
    now: DateTime<Utc>,
) -> Option<protocol::SessionSummary> {
    let mut summary = summary?;
    prune_summary_ring(&mut summary.lines, now);
    (!summary.lines.is_empty()).then_some(summary)
}

/// `summary` as `summary.json` keeps it: without its provisional lines,
/// `None` when no other line is left.
fn persisted_summary(summary: &protocol::SessionSummary) -> Option<protocol::SessionSummary> {
    let lines: Vec<protocol::SummaryLine> = summary
        .lines
        .iter()
        .filter(|line| !line.provisional)
        .cloned()
        .collect();
    (!lines.is_empty()).then(|| protocol::SessionSummary {
        kind: summary.kind,
        headline: summary.headline.clone(),
        lines,
        updated_at: summary.updated_at,
        source: summary.source,
    })
}

/// The connection whose request made a session update, and the request's
/// id. Its own connection's forwarder echoes the id; no other client sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOrigin {
    pub connection: u64,
    pub request_id: String,
}

#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// Boxed because `SessionSnapshot` is wide; keeping it inline makes
    /// every other variant of this enum that big too. The origin is set
    /// when a client's request made the update.
    Updated(Box<SessionSnapshot>, Option<UpdateOrigin>),
    Removed(String),
    Attention {
        session_id: String,
        reason: protocol::AttentionReason,
    },
    /// The agent running inside the session's shell ended; see
    /// [`SessionRecord::end_agent_in_shell`].
    AgentExited {
        session_id: String,
    },
    /// Something the status watcher did, or would not do, to the session's
    /// terminal on its own, for the clients to tell the user.
    Notice {
        session_id: String,
        notice: protocol::SessionNoticeKind,
    },
    /// A finished turn was summarized into the session's ring; sent after the
    /// `Updated` that carries the line.
    WaitingAlert {
        session_id: String,
        kind: Option<protocol::AlertKind>,
        notification: String,
        source: protocol::SummarySource,
    },
}

/// Atomic snapshot returned by `attach_lifecycle`'s task when a client requests
/// it via the `scrollback_snapshot_req` channel. `live` receives, from that
/// same task, every PTY chunk it persists after building `data`, so a
/// freshly-spawned forwarder task reading from `live` produces exactly the
/// bytes after the snapshot — no overlap with `data`, no gap. It closes at
/// the session's exit, once every chunk before the exit is in it.
#[derive(Debug)]
pub struct ScrollbackSnapshot {
    pub data: Vec<u8>,
    pub truncated: bool,
    pub live: mpsc::UnboundedReceiver<Vec<u8>>,
}

/// Per-session sender side of the snapshot-request channel. Cloned by the
/// `LoadScrollback` handler each time it needs an atomic snapshot. Stored on
/// the `SessionRecord` so the handler can find it via the registry.
pub type ScrollbackSnapshotReq = mpsc::UnboundedSender<oneshot::Sender<ScrollbackSnapshot>>;

/// The `WaitingAlert` of a line published while a turn end is held: it goes
/// out with the update that lands `Idle`, and is lost with a dropped turn end.
#[derive(Debug, Clone)]
pub struct TurnAlert {
    pub kind: Option<protocol::AlertKind>,
    pub notification: String,
    pub source: protocol::SummarySource,
}

impl TurnAlert {
    /// The alert as `session_id`'s registry event.
    pub fn event(self, session_id: &str) -> SessionEvent {
        SessionEvent::WaitingAlert {
            session_id: session_id.to_owned(),
            kind: self.kind,
            notification: self.notification,
            source: self.source,
        }
    }
}

/// A main-agent `Stop` whose `Idle` waits while the session's Stop hooks may
/// still send the agent back to work. The status watcher resolves it from
/// what the screen shows.
#[derive(Debug, Clone)]
pub struct TurnEnd {
    /// The `Stop`'s hook time, which names that one `Stop`.
    pub event_time: u128,
    /// The background flag the `Stop` reported, written when `Idle` lands.
    pub background: bool,
    /// The alert of a line published while held.
    pub alert: Option<TurnAlert>,
    /// When the `Stop` was held.
    pub held_at: tokio::time::Instant,
}

/// A status change met `record`'s held turn end: a move to `Idle` lands its
/// flag and answers its alert, and any other move drops it.
fn settle_turn_end(record: &mut SessionRecord, id: &str) -> Option<SessionEvent> {
    let held = record.turn_end.take()?;
    if record.status != SessionStatus::Idle {
        info!(session_id = id, why = "status_change", "turn end dropped");
        return None;
    }
    record.background = held.background;
    info!(session_id = id, how = "status_change", "turn end landed");
    held.alert.map(|alert| alert.event(id))
}

/// Most conversations a fork origin keeps behind its copy.
pub(crate) const FORK_ORIGIN_DEPTH: usize = 4;

/// The conversations a background fork copy left: `copy` is the id the fork
/// moved the record to, `earlier` the ids it forked from, newest first. They
/// count only while the record's conversation id is still `copy`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ForkOrigin {
    pub copy: String,
    pub earlier: Vec<String>,
}

/// The conversations a session in `conversation_id` can be continued in, in
/// order: the id itself, then `origin`'s earlier ids while the origin is keyed
/// to that id. Empty without an id.
pub(crate) fn candidate_conversations(
    conversation_id: Option<&str>,
    origin: Option<&ForkOrigin>,
) -> Vec<String> {
    let Some(id) = conversation_id else {
        return Vec::new();
    };
    let mut candidates = vec![id.to_owned()];
    if let Some(origin) = origin.filter(|origin| origin.copy == id) {
        candidates.extend(origin.earlier.iter().cloned());
    }
    candidates
}

impl SessionRecord {
    /// The conversations this session can be continued in, as
    /// [`candidate_conversations`] lists them for its conversation id and
    /// fork origin.
    #[must_use]
    pub fn conversation_candidates(&self) -> Vec<String> {
        candidate_conversations(self.conversation_id.as_deref(), self.fork_origin.as_ref())
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent runtime flags on one record; a state machine would not describe them"
)]
pub struct SessionRecord {
    pub id: String,
    /// Effective label surfaced to clients. Equals `user_label` when set,
    /// otherwise `default_label`. Kept eagerly synchronized so callers
    /// don't have to recompute on every snapshot.
    pub label: String,
    /// Daemon-generated default label (`<repo>:<branch>` for single,
    /// `<workspace>:<branch>` for workspace). Stable for the lifetime of
    /// the session record — re-applied when the user clears their rename
    /// override.
    pub default_label: String,
    /// Optional user-provided rename override. `None` means "use the
    /// default". Persisted to the orphan sidecar so the override survives
    /// daemon restarts and reattaches.
    pub user_label: Option<String>,
    /// What the session was spawned for. Fixed at spawn and never persisted
    /// to the orphan sidecar: a reattached session reads as
    /// [`SessionRole::Normal`], which the start-up login sweep makes safe for
    /// the account login session.
    pub role: SessionRole,
    pub kind: SessionKind,
    pub members: Vec<SessionMember>,
    pub mode: SessionMode,
    pub started_at: DateTime<Utc>,
    pub status: SessionStatus,
    /// When `status` last changed. [`SessionRegistry::update_from`] stamps it
    /// whenever an update moves the status, and every record-creation path
    /// stamps one, so a client can tell how long a session has been waiting.
    pub status_since: Option<DateTime<Utc>>,
    /// Counts `status` changes: [`SessionRegistry::update_from`] adds one
    /// wherever it stamps `status_since`. 0 on a new record; a reattach
    /// restores it from the sidecar.
    pub status_seq: u64,
    pub exit_code: Option<i32>,
    pub metrics: SessionMetrics,
    pub recent_actions: Vec<String>,
    pub pty: Option<Arc<PtyHandle>>,
    pub headless: Option<Arc<HeadlessHandle>>,
    /// The headless handle a stop or a park took ([`Self::take_headless`])
    /// while its child's exit is still to be recorded, so a later stop waits
    /// for the same end of the child's process tree. Cleared as the exit is
    /// recorded. Runtime-only: neither mirrored into the sidecar nor sent on
    /// the wire.
    pub headless_stopping: Option<Arc<HeadlessHandle>>,
    /// Workspace this session belongs to (`Some` iff `kind == Workspace`).
    /// Used by clients to group sessions in the sidebar tree.
    pub workspace_id: Option<String>,
    /// Which agent is driving this session; a plain shell carries the
    /// default agent, so its status watcher keeps that agent's rules.
    /// Surfaced to clients via the `SessionSnapshot.agent` field, `None`
    /// there for a plain shell.
    pub agent: AgentId,
    /// Latest window title emitted by the agent/shell via OSC 0/1/2. Kept
    /// separate from `label` so explicit app renames can still win and the UI
    /// can filter transient shell titles like `C:\WINDOWS\system32\cmd.exe`.
    /// `None` until the first OSC title arrives.
    pub terminal_title: Option<String>,
    /// Short program name driving this session. For `Mode::PlainShell`
    /// this is the shell label (`"pwsh"`, `"cmd"`, `"bash"`, …); for
    /// `Mode::Interactive` / `Mode::Headless` it's the agent token.
    /// Mirrored on disk via
    /// [`crate::orphan::OrphanMeta::program_name`] so reattach restores
    /// the same chip after a daemon restart.
    pub program_name: Option<String>,
    /// Latest cwd reported by the PTY. Plain shells initialize this from the
    /// spawn cwd and update it from OSC 7 prompt sequences.
    pub current_cwd: Option<String>,
    /// Session-level appearance overrides. Stored after daemon validation.
    pub appearance: AppearanceOverrides,
    /// Persisted spawn-time configuration used to clone this session via
    /// [`protocol::ClientMessage::DuplicateSession`]. Always `Some` for
    /// sessions spawned by daemons that know about this field; `None`
    /// only for orphans reattached from sidecars written by earlier
    /// daemon versions. The duplicate handler rejects clones in the
    /// `None` case and the `GetSpawnConfig` reply surfaces `None` so the
    /// UI can fall back to opening the spawn dialog with defaults.
    pub spawn_config: Option<SpawnConfig>,
    /// True iff this record was reattached as an abandoned session: the
    /// previous daemon crashed mid-run and the agent process is gone.
    /// Surfaced to clients via `SessionSnapshot::is_abandoned`. Distinct
    /// from a normal stopped session (which exited gracefully) and from
    /// an orphan (whose process is still running, just detached).
    pub is_abandoned: bool,
    /// True when the session is parked: process stopped, worktree retained,
    /// session kept in the registry so the user can resume it. Set by the
    /// `ParkSession` handler; cleared by `DiscardSession`.
    pub is_inactive: bool,
    /// Absolute paths of the per-session worktrees created (or reused) at
    /// spawn time. Populated by the spawn pipeline; empty for in-place
    /// sessions (`use_worktree = false`) and for reattached orphans that
    /// pre-date this field. Used by `ListWorktrees` to cross-reference which
    /// worktrees are currently in active use.
    pub worktree_paths: Vec<String>,
    /// User's initial prompt at spawn, retained on the record so it can
    /// be surfaced via `SessionSnapshot::last_prompt` and replayed by the
    /// abandoned-resume handler.
    pub last_prompt: Option<String>,
    /// Notifier feeding user-input byte counts into
    /// `pty_state::watch_plain_shell` so the shell's classifier can tell echo
    /// from command output. `Some` for plain-shell sessions whose status
    /// watcher is running; `None` for agent, headless, orphaned or stopped
    /// sessions. Cleared by the exit watcher when the child dies.
    pub input_notifier: Option<mpsc::UnboundedSender<usize>>,
    /// The rendered screen of an interactive or plain-shell PTY session,
    /// fed from its output broadcast; `None` for headless and orphan
    /// records.
    pub screen: Option<SharedScreen>,
    /// Sender for the `attach_lifecycle` task's snapshot-request channel.
    /// `Some` for PTY sessions whose lifecycle task is running. The
    /// `LoadScrollback` handler uses this to ask the lifecycle task for an
    /// atomic (scrollback bytes, live-receiver) pair, ensuring the per-client
    /// forwarder picks up exactly where the persisted scrollback left off.
    /// `None` for headless, orphaned, or abandoned sessions (no live PTY) —
    /// in those cases `LoadScrollback` falls back to a direct file read with
    /// no live forwarder.
    pub scrollback_snapshot_req: Option<ScrollbackSnapshotReq>,
    /// The request that spawned this session, when it carried an id. Kept
    /// so a connection that lagged past its spawn reply gets it again after
    /// the resync list.
    pub spawn_origin: Option<UpdateOrigin>,
    /// The agent's conversation id: the one its plugin planned at spawn (or
    /// discovery found), moved by the agent's own `SessionStart` hook when a
    /// `/clear` or fork starts a new conversation. `None` for shells,
    /// headless runs and sessions whose conversation is not known yet; a
    /// hook-reported id can fill it in.
    pub conversation_id: Option<String>,
    /// The conversations the agent's own background host runs under this
    /// session, as its injected hooks reported them, oldest first. They can
    /// outlive the session's process, so the daemon stops them with it.
    /// Mirrored into the sidecar; neither the wire nor the history has it.
    pub background_copies: Vec<String>,
    /// The conversations the background fork copy in `conversation_id` left,
    /// set by the copy's own `SessionStart` and read only while its `copy` is
    /// still `conversation_id` ([`Self::conversation_candidates`]). Mirrored
    /// into the sidecar; the wire does not have it, and the history carries
    /// its ids as fallback conversations.
    pub fork_origin: Option<ForkOrigin>,
    /// The folder the agent runs in, when discovery found it somewhere other
    /// than the session's start folder or the session has none: an agent
    /// typed into a shell, found by its process. Readers of the agent's
    /// transcripts take it before [`crate::history::primary_cwd`]
    /// ([`crate::history::agent_folder`]). Cleared with the conversation id
    /// when the shell's agent starts again; mirrored to the sidecar.
    pub agent_folder: Option<String>,
    /// The session's subagents, in tree order, as its snapshot lists them;
    /// rebuilt from the agent's own files by the list service. Runtime-only:
    /// the sidecar and the history entry carry none, so a daemon restart
    /// starts with an empty list.
    pub subagents: Vec<SubagentSnapshot>,
    /// True when the user asked that this session not count as busy. Set by
    /// `SetSessionBusyExcluded`, mirrored into the sidecar and copied into the
    /// session's history entry, so reattach, Resume and recovery keep it.
    pub busy_excluded: bool,
    /// What the session is waiting for while its status is
    /// [`SessionStatus::AwaitingInput`], as the agent CLI's own hooks last
    /// reported it. `None` until a hook reports one; copied into
    /// [`SessionSnapshot::pending_input`]. Mirrored to the sidecar beside the
    /// status, so a session reattached `AwaitingInput` keeps what it was
    /// asking; any other restored status starts with none.
    pub pending_input: Option<PendingInput>,
    /// Whose hook raised [`Self::pending_input`]: main's, a subagent's, or
    /// unknown for a label-less `Notification` that filled an empty slot;
    /// [`PromptOwner::Main`] while nothing is pending. A subagent's view ends
    /// only a prompt that is not main's, and a main turn end leaves one that
    /// is not main's waiting. Runtime-only: neither mirrored into the sidecar
    /// nor sent on the wire, so a prompt restored on reattach reads as
    /// main's. Reset with the prompt by [`Self::clear_pending`].
    pub pending_owner: PromptOwner,
    /// The hook event that raised [`Self::pending_input`] and when it was
    /// applied, which the screen watcher's draw guard counts its deadline
    /// from; `None` for a prompt a `Notification` filled, one the screen
    /// raised and one restored on reattach. Runtime-only, and cleared with
    /// the prompt by [`Self::clear_pending`].
    pub pending_raise: Option<PromptRaise>,
    /// Time of the last hook event applied to this session, in nanoseconds
    /// since the Unix epoch, from the shim's `X-RT-Hook-Time` header. Async
    /// hooks finish out of order, so an event at or before this time is
    /// dropped. Runtime-only: a daemon restart resets it along with the
    /// hook-driven state.
    pub last_hook_time: Option<u128>,
    /// [`Self::last_hook_time`] of the last main-agent hook event: a
    /// subagent's event moves only the ordering stamp. The screen watcher
    /// compares this one to tell whether another writer moved the record, so
    /// a subagent's tool calls never hold off the screen ending a prompt or a
    /// turn. Runtime-only, like the ordering stamp.
    pub main_hook_time: Option<u128>,
    /// True once a mapped hook event has been applied to this session. While
    /// true, a plain shell runs the screen check in place of its classifier.
    /// Set by the first accepted signal from
    /// [`crate::hook_status::apply_signal`]; cleared by a daemon restart's
    /// rebuild of the record (see [`Self::last_hook_time`]),
    /// by a plain shell's own `SessionEnd`, and by the shell watcher's hand-back
    /// to the shell's own classifier when its agent ended without one (the
    /// shell's prompt back for a whole confirm window); after those two the
    /// classifier owns its status again. Runtime-only: neither mirrored into the sidecar
    /// nor sent on the wire.
    pub hook_driven: bool,
    /// Set when the pinned conversation's own `SessionEnd` with reason clear
    /// or resume applies; the next applied user-source `SessionStart` may
    /// then name a new conversation, and clears it. Runtime-only, like
    /// [`Self::hook_driven`]: neither mirrored into the sidecar nor sent on
    /// the wire.
    pub pin_handoff: bool,
    /// True while the session's last entry into `Working` was the screen's
    /// promotion from `Idle` with no background work pending, and no
    /// main-agent prompt, tool call or turn end has been applied since: a
    /// `/compact`'s spinner, not a turn. Set by that promotion, kept by the
    /// screen's move from `AwaitingInput` back to `Working`, cleared by any
    /// other entry into `Working` ([`crate::pty_state::apply_status`]) and by
    /// a hook that confirms the turn; leaving `Working` keeps it, so the `Idle` that ends
    /// such a run carries it. Copied into
    /// [`SessionSnapshot::turn_unconfirmed`], read as false while hooks do not
    /// drive the session. Runtime-only, like [`Self::hook_driven`].
    pub turn_unconfirmed: bool,
    /// The assistant message the last `Stop` ended its turn with, trimmed and
    /// capped at 8 KiB, as the agent CLI's own hook reported it. `None` until
    /// a `Stop` reports one; a `Stop` with no message keeps the previous one.
    /// Runtime-only: neither mirrored into the sidecar nor sent on the wire.
    pub last_assistant_message: Option<String>,
    /// The session's latest summary, its `lines` the whole summary ring,
    /// newest first. Each push and each restore prunes it to at most
    /// [`SUMMARY_RING_MAX_LINES`] lines, none older than
    /// [`SUMMARY_RING_MAX_AGE`]; between them a line stays however old it
    /// grows, so a quiet session keeps its Summary column. Written to
    /// `summary.json` beside the sidecar and restored with it; the snapshot
    /// carries the newest two lines.
    pub summary: Option<protocol::SessionSummary>,
    /// True while the session is `Idle` but the main agent's last `Stop`
    /// reported background work still running; copied into
    /// [`SessionSnapshot::background`]. Set by that `Stop`, or with the `Idle`
    /// of the turn end it held, cleared by any status change
    /// ([`crate::pty_state::apply_status`]) and by the writers that set a
    /// terminal status directly. Runtime-only: a reattached or rebuilt record
    /// starts with it false.
    pub background: bool,
    /// The conversations live dispatch runs name, shared with the registry
    /// that holds this record; [`Self::snapshot`] reports background work
    /// while [`Self::conversation_id`] is among them. Empty, so never linked,
    /// for a record outside a registry.
    pub(crate) dispatch_links: crate::dispatch_runs::DispatchLinks,
    /// The main `Stop` whose `Idle` is held while the status stays `Working`;
    /// `None` otherwise. Every status change settles it in the registry
    /// update: a move to `Idle` keeps its flag and alert, unless the writer
    /// took it first. Runtime-only: neither mirrored into the sidecar nor
    /// sent on the wire, so a restart loses it.
    pub turn_end: Option<TurnEnd>,
    /// The background tasks and one-shot wakeups the main agent's last `Stop`
    /// reported still running, with the time each was first seen. Each such
    /// `Stop` replaces the lists; nothing else writes them. Runtime-only:
    /// never mirrored into the sidecar, so a reattached or rebuilt record
    /// starts empty and the next `Stop` fills it again.
    pub work: BackgroundWork,
    /// True when the session's PTY child is the user's shell and its agent
    /// was typed into it at spawn: the record stays an interactive agent
    /// session while its status runs on the shell's watcher. Mirrored into
    /// the sidecar so a reattach picks the same watcher.
    pub agent_in_shell: bool,
    /// The label of the shell an [`Self::agent_in_shell`] session runs, the
    /// leaf's program once the agent has ended. `None` for every other
    /// session. Mirrored into the sidecar.
    pub shell_label: Option<String>,
    /// True once the end of the agent's current run in its shell was
    /// announced to the clients, so one run announces once; a `SessionStart`
    /// hook clears it. Runtime-only.
    pub agent_exit_announced: bool,
    /// The agent whose plugin maps a plain shell's hook events: the agent a
    /// recovered shell typed its resume command into, or the agent the
    /// screen saw in a promoted shell (see
    /// [`Self::agent_shown_in_plain_shell`]). `None` for every other
    /// session, since an agent session maps with [`Self::agent`]; a plain
    /// shell without one maps no hook event. Set at spawn or at promotion,
    /// and mirrored into the sidecar.
    pub hook_agent: Option<AgentId>,
    /// The recovered selection's options a shell hosting a recovered agent
    /// maps its hook events with. Empty for every other session. Written to
    /// the sidecar once at spawn and never changed after.
    pub hook_options: protocol::OptionValues,
    /// The abandoned sessions this one replaced in place, oldest first (see
    /// [`protocol::SessionSnapshot::resumed_from`]). Written to the sidecar once
    /// at spawn and never changed after.
    pub resumed_from: Vec<String>,
    /// Whether clients have heard of this session: false while the record
    /// is pending, set by [`PendingInsert::publish_from`] as it sends the
    /// first `SessionUpdated`. A client-facing listing skips an unannounced
    /// record, an update to one is applied without a broadcast, and every
    /// other event naming it waits in [`Self::held_events`].
    pub announced: bool,
    /// The events about this session that arose while it was pending
    /// (attention, turn-end alerts, notices, an agent's end), in arrival
    /// order. The publish replays the ones still true right after the first
    /// `SessionUpdated`; a discard drops them. Empty once announced.
    /// Runtime-only: never mirrored into the sidecar.
    pub held_events: Vec<SessionEvent>,
    /// The registry's listing key: when clients first heard of the session,
    /// handed out by [`PendingInsert::publish_from`] and strictly increasing
    /// within a run. A recovered session keeps the key its sidecar holds, so
    /// a restart lists sessions in the order the previous run did, and one
    /// whose sidecar predates the key takes its `started_at` as its key.
    /// `None` only while a fresh record is pending; a listing falls back to
    /// `started_at` for it. Mirrored into the sidecar.
    pub listed_at: Option<DateTime<Utc>>,
    /// The cols and rows last applied to this session's PTY. Until a client's
    /// `Resize` has sized this session it is `None`, and any `Resize` applies;
    /// after that a claimed one does, and an unclaimed one only from
    /// [`Self::size_client`], so a client without recent input cannot take the
    /// size from the one typing. Runtime-only: every new or rebuilt record
    /// starts `None`, and it is never mirrored into the sidecar.
    pub applied_size: Option<(u16, u16)>,
    /// The id of the client that owns the session's size: the one whose
    /// `Resize` was last applied to the PTY, or whose claim last found the
    /// session already at [`Self::applied_size`]. It moves only on one of
    /// those two and is never cleared, so it lasts for the record's life,
    /// also after that client disconnects. Runtime-only like `applied_size`.
    /// A relaunched client keeps its id, so its unclaimed attach size
    /// replaces the one it left behind.
    pub size_client: Option<String>,
    /// How many times [`SessionRegistry::clear_answered_prompt_if`] has
    /// cleared this record's wait: a client's chat answer, or the status
    /// watcher's own clear when a subagent's dialog leaves the screen. The
    /// watcher tells a chat answer from a hook ending the wait by it moving;
    /// its own clear runs only on a reading that shows no dialog, so it never
    /// disarms the dialog edge. Runtime-only: neither mirrored into the
    /// sidecar nor sent on the wire.
    pub chat_answers: u64,
}

/// Whose hook raised a session's pending prompt, which decides what may end
/// it (see [`SessionRecord::pending_owner`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PromptOwner {
    /// The main agent's hook raised it; also the value while nothing is
    /// pending, and for a prompt restored on reattach.
    #[default]
    Main,
    /// A subagent's hook raised it, or a subagent's `Notification` filled an
    /// empty slot.
    Subagent,
    /// A `Notification` with no `agent_id` filled an empty slot: the prompt
    /// on screen may be either agent's.
    Unknown,
}

/// The hook event that raised a pending prompt (see
/// [`SessionRecord::pending_raise`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptRaise {
    /// The raising event's hook time, which names the prompt to the screen
    /// watcher's memory of the dialogs it read.
    pub event_time: u128,
    /// When the raise was applied, on the tokio clock.
    pub at: tokio::time::Instant,
    /// The subagent whose hook raised the prompt, as the
    /// [`Self::agent_key`] of its `agent_id` (a key, so the raise stays
    /// `Copy`); `None` for main's prompt and for a subagent's payload that
    /// names no agent. That subagent's stop ends the prompt.
    pub raiser: Option<u64>,
}

impl PromptRaise {
    /// The key [`Self::raiser`] stores for the subagent `agent_id`.
    #[must_use]
    pub fn agent_key(agent_id: &str) -> u64 {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        BuildHasherDefault::<DefaultHasher>::default().hash_one(agent_id)
    }
}

/// What the screen's sighting of an agent in a shell did to its record (see
/// [`SessionRecord::agent_shown_in_plain_shell`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShownAgent {
    /// The record is not a plain shell with no hook agent; nothing changed.
    Ignored,
    /// A plain shell became one running an agent.
    Promoted,
    /// A promoted shell whose agent had ended runs one again. `previous` is
    /// the conversation id the last run held, which the new run's waiter
    /// must never claim.
    Restarted { previous: Option<String> },
    /// A promoted shell's running agent was seen again, as after a reattach.
    Redetected,
}

/// The shell label a promoted shell takes when its record names no program:
/// the label a plain shell's spawn gives a shell it cannot name.
pub const UNNAMED_SHELL_LABEL: &str = "shell";

/// The agent a record names for a session that runs none: a plain shell, the
/// recovered shell among them.
pub fn default_agent() -> AgentId {
    agent_registry::default_agent()
}

impl SessionRecord {
    /// Drop the pending prompt, whose it was and its raise, together.
    pub fn clear_pending(&mut self) {
        self.pending_input = None;
        self.pending_owner = PromptOwner::Main;
        self.pending_raise = None;
    }

    /// The agent whose plugin maps this session's hook events: its own agent,
    /// or a plain shell's [`Self::hook_agent`], so `None` for a plain shell
    /// without one.
    pub fn hook_plugin_agent(&self) -> Option<AgentId> {
        if self.mode == SessionMode::PlainShell {
            self.hook_agent.clone()
        } else {
            Some(self.agent.clone())
        }
    }

    /// The agent the wire and the sidecar name for this session: `None` for
    /// a plain shell, which runs none.
    pub fn wire_agent(&self) -> Option<AgentId> {
        (self.mode != SessionMode::PlainShell).then(|| self.agent.clone())
    }

    /// Whether the session's status runs on the shell's watcher and its
    /// hooks end with the agent inside the shell: a plain shell, or an agent
    /// typed into its shell.
    pub fn shell_hosted(&self) -> bool {
        self.mode == SessionMode::PlainShell || self.agent_in_shell
    }

    /// The agent inside this session's shell ended: the work it reported
    /// ended with it, and the leaf names the shell again. Answers whether the
    /// clients are to be told, which is once per agent run and never for a
    /// session whose agent is not typed into its shell.
    pub fn end_agent_in_shell(&mut self) -> bool {
        self.work = BackgroundWork::default();
        if !self.agent_in_shell || self.agent_exit_announced {
            return false;
        }
        self.agent_exit_announced = true;
        if let Some(shell) = &self.shell_label {
            self.program_name = Some(shell.clone());
        }
        true
    }

    /// A new agent run started inside this session's shell (its
    /// `SessionStart` hook): the leaf names the agent, and the run's end is
    /// announced again.
    pub fn start_agent_in_shell(&mut self) {
        if !self.agent_in_shell {
            return;
        }
        self.agent_exit_announced = false;
        if let Some(plugin) = agent_registry::plugin(&self.agent) {
            self.program_name = Some(plugin.descriptor().tag.clone());
        } else {
            warn!(
                session_id = %self.id,
                "no agent plugin `{}` is registered; the leaf keeps its program name",
                self.agent.0
            );
        }
    }

    /// Whether this plain shell was promoted: the screen saw an agent run in
    /// it. Its snapshot then reports an interactive agent session.
    pub fn promoted_shell(&self) -> bool {
        self.mode == SessionMode::PlainShell && self.agent_in_shell
    }

    /// The agent this session's snapshot and screen dump name: a promoted
    /// shell's agent, else [`Self::wire_agent`].
    pub fn snapshot_agent(&self) -> Option<AgentId> {
        if self.promoted_shell() {
            Some(self.agent.clone())
        } else {
            self.wire_agent()
        }
    }

    /// The screen showed an agent running in this session's shell. A plain
    /// shell not yet promoted, with no hook agent from its spawn or recovery
    /// and not driven by hooks, becomes one running [`Self::agent`] (the
    /// agent whose screen rules its watcher reads with): every promotion
    /// field is set together, and the run starts. Its shell label is its
    /// program name, or [`UNNAMED_SHELL_LABEL`] when it has none. A promoted
    /// shell starts a run again ([`Self::start_agent_in_shell`]); one whose
    /// agent had ended (its leaf names the shell) drops the last run's
    /// conversation id, answering it so the new run's waiter never claims it.
    /// Any other record is left to its hooks.
    pub fn agent_shown_in_plain_shell(&mut self) -> ShownAgent {
        if self.mode != SessionMode::PlainShell {
            return ShownAgent::Ignored;
        }
        // A promoted shell carries the hook agent its promotion set, so a
        // later run is keyed on `agent_in_shell` before the hook-agent gate.
        if self.agent_in_shell {
            let ended = self.shell_label.is_some() && self.program_name == self.shell_label;
            let previous = if ended {
                self.agent_folder = None;
                self.conversation_id.take()
            } else {
                None
            };
            self.start_agent_in_shell();
            return if ended {
                ShownAgent::Restarted { previous }
            } else {
                ShownAgent::Redetected
            };
        }
        if self.hook_agent.is_some() || self.hook_driven {
            return ShownAgent::Ignored;
        }
        self.agent_in_shell = true;
        self.shell_label = Some(
            self.program_name
                .clone()
                .unwrap_or_else(|| UNNAMED_SHELL_LABEL.to_owned()),
        );
        self.hook_agent = Some(self.agent.clone());
        self.start_agent_in_shell();
        ShownAgent::Promoted
    }

    /// Take the headless handle to end its child, leaving it in
    /// [`Self::headless_stopping`] until the child's exit is recorded; one
    /// whose child is already gone is not left there, since its exit may
    /// have been recorded before.
    pub fn take_headless(&mut self) -> Option<Arc<HeadlessHandle>> {
        let handle = self.headless.take()?;
        if !handle.finished() {
            self.headless_stopping = Some(Arc::clone(&handle));
        }
        Some(handle)
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        // Orphan = session still tracked but with no live stdio handle, and
        // not in a terminal state. After the child exits we keep the record
        // around with status=Stopped and pty=None — that's not an orphan,
        // it's just a finished session.
        let is_orphan = self.pty.is_none()
            && self.headless.is_none()
            && !matches!(self.status, SessionStatus::Stopped | SessionStatus::Error);
        // Surface "this session created a per-session worktree" so the
        // close-context-menu can offer worktree cleanup. Computed from
        // the persisted spawn config; orphans with no stored config
        // conservatively report `false`.
        let has_per_session_worktree =
            self.spawn_config
                .as_ref()
                .is_some_and(|cfg| match &cfg.target {
                    protocol::SpawnTarget::Single { use_worktree, .. }
                    | protocol::SpawnTarget::Workspace { use_worktree, .. } => *use_worktree,
                    protocol::SpawnTarget::Standalone { .. } => false,
                });
        // A promoted shell reports the agent it runs, as an interactive
        // session; the record itself stays a plain shell.
        let promoted = self.promoted_shell();
        let agent = self.snapshot_agent();
        let mode = if promoted {
            SessionMode::Interactive
        } else {
            self.mode
        };
        let agent_chips = if agent.is_some() {
            self.agent_chips()
        } else {
            Vec::new()
        };
        let mut snapshot = SessionSnapshot {
            id: self.id.clone(),
            label: self.label.clone(),
            user_label: self.user_label.clone(),
            kind: self.kind.clone(),
            members: self.members.clone(),
            status: self.status,
            status_since: self.status_since,
            status_seq: self.status_seq,
            summary: self
                .summary
                .as_ref()
                .map(|summary| protocol::SessionSummary {
                    lines: summary
                        .lines
                        .iter()
                        .take(SNAPSHOT_SUMMARY_LINES)
                        .cloned()
                        .collect(),
                    ..summary.clone()
                }),
            mode,
            started_at: self.started_at,
            exit_code: self.exit_code,
            metrics: self.metrics.clone(),
            recent_actions: self.recent_actions.clone(),
            is_orphan,
            is_abandoned: self.is_abandoned,
            last_prompt: self.last_prompt.clone(),
            workspace_id: self.workspace_id.clone(),
            agent,
            agent_chips,
            terminal_title: self.terminal_title.clone(),
            program_name: self.program_name.clone(),
            current_cwd: self.current_cwd.clone(),
            appearance: self.appearance.clone(),
            has_per_session_worktree,
            is_inactive: self.is_inactive,
            worktree_paths: self.worktree_paths.clone(),
            conversation_id: self.conversation_id.clone(),
            subagents: self.subagents.clone(),
            busy_excluded: self.busy_excluded,
            pending_input: self.pending_input.clone(),
            background: self.background
                || self
                    .conversation_id
                    .as_deref()
                    .is_some_and(|id| self.dispatch_links.is_linked(id)),
            turn_unconfirmed: self.hook_driven && self.turn_unconfirmed,
            resumed_from: self.resumed_from.clone(),
            role: self.role,
            status_label: protocol::StatusLabel::Unknown,
        };
        snapshot.status_label = protocol::status_label(&snapshot);
        snapshot
    }

    /// Put `line` at the front of the summary ring, replacing a provisional
    /// line there, prune the ring at `now`, and make `kind`, `headline` and
    /// the line's source the latest summary, made at `now`.
    pub(crate) fn push_summary_line(
        &mut self,
        kind: Option<protocol::AlertKind>,
        headline: String,
        line: protocol::SummaryLine,
        now: DateTime<Utc>,
    ) {
        let mut lines = self.summary.take().map_or_default(|summary| summary.lines);
        if lines.first().is_some_and(|first| first.provisional) {
            lines.remove(0);
        }
        let source = line.source;
        lines.insert(0, line);
        prune_summary_ring(&mut lines, now);
        self.summary = Some(protocol::SessionSummary {
            kind,
            headline,
            lines,
            updated_at: now,
            source,
        });
    }

    /// Put the provisional `line` at the front of the summary ring, replacing
    /// a provisional line there, and prune the ring at `now`. The latest
    /// summary's `kind`, `headline`, `source` and `updated_at` stay as they
    /// were; a session with no summary yet gets one with no kind and no
    /// headline, stamped `now`.
    pub(crate) fn push_provisional_line(
        &mut self,
        line: protocol::SummaryLine,
        now: DateTime<Utc>,
    ) {
        let line = protocol::SummaryLine {
            provisional: true,
            ..line
        };
        let summary = self
            .summary
            .get_or_insert_with(|| protocol::SessionSummary {
                kind: None,
                headline: String::new(),
                lines: Vec::new(),
                updated_at: now,
                source: line.source,
            });
        if summary.lines.first().is_some_and(|first| first.provisional) {
            summary.lines.remove(0);
        }
        summary.lines.insert(0, line);
        prune_summary_ring(&mut summary.lines, now);
    }

    /// Drop a provisional line at the front of the summary ring; a summary
    /// left with no line goes. Returns whether a line was dropped.
    pub(crate) fn drop_provisional_line(&mut self) -> bool {
        let Some(summary) = self.summary.as_mut() else {
            return false;
        };
        if !summary.lines.first().is_some_and(|first| first.provisional) {
            return false;
        }
        summary.lines.remove(0);
        if summary.lines.is_empty() {
            self.summary = None;
        }
        true
    }

    /// When the latest stop line was made: the summary's `updated_at` while
    /// it holds a line that is not provisional, else `None`. A stop line
    /// moves it; a provisional line never does.
    pub(crate) fn stop_line_stamp(&self) -> Option<DateTime<Utc>> {
        self.summary
            .as_ref()
            .filter(|summary| summary.lines.iter().any(|line| !line.provisional))
            .map(|summary| summary.updated_at)
    }

    /// The chips the agent's descriptor shows for the options this session
    /// was spawned with (none recorded reads as no options).
    fn agent_chips(&self) -> Vec<protocol::SessionChip> {
        let Some(plugin) = agent_registry::plugin(&self.agent) else {
            warn!(
                session_id = %self.id,
                "no agent plugin `{}` is registered; the session shows no chips",
                self.agent.0
            );
            return Vec::new();
        };
        let empty = protocol::OptionValues::new();
        let options = self
            .spawn_config
            .as_ref()
            .and_then(|cfg| cfg.agent.as_ref())
            .map_or(&empty, |selection| &selection.options);
        agent_api::session_chips(plugin.descriptor(), options)
    }
}

pub struct SessionRegistry {
    by_id: RwLock<HashMap<String, Arc<Mutex<SessionRecord>>>>,
    events: broadcast::Sender<SessionEvent>,
    /// `Dirs` is `Some` once `run()` initializes the registry. Without it
    /// the registry can't sync `recent_actions` back to disk — callers
    /// that construct registries in tests (none today) would pass `None`.
    dirs: Option<Dirs>,
    /// One gate per session, serialising every write and the delete of that
    /// session's sidecar. Two read-modify-writes racing each other would
    /// otherwise be free to leave the older of the two on disk, and a write
    /// racing the delete could put a sidecar back for a session that ended.
    /// Sessions never wait on each other's disk I/O. Lock order: a sidecar
    /// gate, then the registry map, then a record; this map's own lock is
    /// only held to look a gate up, with no other lock held.
    sidecar_gates: Mutex<HashMap<String, Arc<Mutex<SidecarGate>>>>,
    /// One gate per session, made with its record and dropped by `remove`,
    /// that bars the lifecycle task's scrollback writes once a discard or
    /// dismiss has deleted the session's dir. Distinct from the sidecar gate,
    /// which a stop closes while the session's scrollback keeps growing.
    scrollback_gates: Mutex<HashMap<String, ScrollbackGate>>,
    /// The sessions waiting for their conversation ids to be discovered.
    discovery: Discovery,
    /// Whether a session's stop line is on its way: the turn pipeline
    /// answers it once built. Asked under the record lock when a session
    /// leaves `Working` or `AwaitingInput` for `Idle`, so it takes no
    /// registry lock.
    stop_line_due: RwLock<Option<StopLineDue>>,
    /// The conversations live dispatch runs name; every record inserted gets
    /// a clone, so its snapshot sees the links.
    dispatch_links: crate::dispatch_runs::DispatchLinks,
    /// The highest listing key [`PendingInsert::publish_from`] has handed
    /// out or restored. Held across a publish's key assignment and its
    /// broadcast, so keys go up in the order clients hear of sessions. Taken
    /// first, before the publishing record's lock, and `by_id` is never
    /// taken under it; a listing takes `by_id`, then each record's lock.
    publish: Mutex<Option<DateTime<Utc>>>,
}

/// Answers whether a session's stop line is on its way.
pub(crate) type StopLineDue = Box<dyn Fn(&str) -> bool + Send + Sync>;

/// A session's scrollback gate: it holds the session's open
/// [`ScrollbackWriter`], the lifecycle task (or the headless stdout task)
/// appends scrollback and saves the terminal state under it, and deleting the
/// session's dir closes the writer and the gate for good. Session ids are
/// never reused, so it never reopens.
#[derive(Clone, Debug, Default)]
pub struct ScrollbackGate {
    state: Arc<Mutex<GateState>>,
}

#[derive(Debug, Default)]
struct GateState {
    deleted: bool,
    writer: Option<ScrollbackWriter>,
}

impl ScrollbackGate {
    /// Runs `write` with the session's writer under the gate unless the
    /// session's dir was deleted; the writer is made for `dirs` and
    /// `session_id` on first use. `None` when the gate is closed.
    pub(crate) fn write<R>(
        &self,
        dirs: &Dirs,
        session_id: &str,
        write: impl FnOnce(&mut ScrollbackWriter) -> R,
    ) -> Option<R> {
        let mut state = lock(&self.state);
        if state.deleted {
            return None;
        }
        let writer = state
            .writer
            .get_or_insert_with(|| ScrollbackWriter::new(dirs, session_id));
        Some(write(writer))
    }

    /// Trims the writer's file on the blocking pool, under the gate, and
    /// waits for it: a delete waits for a trim in flight, and a trim after a
    /// delete is skipped.
    pub(crate) async fn trim(&self) {
        let gate = self.clone();
        if let Err(err) =
            tokio::task::spawn_blocking(move || gate.with_writer(ScrollbackWriter::trim)).await
        {
            warn!(?err, "scrollback trim task failed");
        }
    }

    /// Runs `with` on the open writer, if any, unless the gate is closed.
    fn with_writer(&self, with: impl FnOnce(&mut ScrollbackWriter)) {
        let mut state = lock(&self.state);
        if state.deleted {
            return;
        }
        if let Some(writer) = state.writer.as_mut() {
            with(writer);
        }
    }

    /// Flushes the writer, so a read of the file sees every chunk written.
    fn flush(&self) {
        self.with_writer(ScrollbackWriter::flush);
    }

    /// Closes the writer's file; a later write reopens it.
    pub(crate) fn close_writer(&self) {
        lock(&self.state).writer = None;
    }

    /// Whether the gate holds a writer, whose file is then open.
    #[cfg(test)]
    fn has_open_writer(&self) -> bool {
        lock(&self.state).writer.is_some()
    }

    /// Closes the gate and the writer's file, then runs `delete` under it, so
    /// no write is part-way through while the dir goes and none follows.
    fn delete(&self, delete: impl FnOnce()) {
        let mut state = lock(&self.state);
        state.deleted = true;
        state.writer = None;
        delete();
    }
}

/// The per-session sidecar lock's state.
#[derive(Debug, Default)]
struct SidecarGate {
    /// The sidecar was deleted because the session ended; no write may
    /// bring it back. Session ids are never reused, so this never resets.
    deleted: bool,
}

/// The listing key a publish hands out: now, or just past the highest key
/// handed out so far when the clock reads no later than it (a step back, or
/// two publishes inside one clock tick).
fn next_listing_key(last: Option<DateTime<Utc>>) -> DateTime<Utc> {
    let now = Utc::now();
    last.and_then(|last| last.checked_add_signed(chrono::TimeDelta::microseconds(1)))
        .map_or(now, |next| now.max(next))
}

/// A record's snapshot beside the origin of the request that spawned it.
fn snapshot_with_spawn_origin(rec: &SessionRecord) -> (SessionSnapshot, Option<UpdateOrigin>) {
    (rec.snapshot(), rec.spawn_origin.clone())
}

impl SessionRegistry {
    pub fn new(dirs: Dirs) -> Arc<Self> {
        let (events, _) = broadcast::channel(EVENT_BROADCAST_CAPACITY);
        Arc::new(Self {
            by_id: RwLock::new(HashMap::new()),
            events,
            dirs: Some(dirs),
            sidecar_gates: Mutex::new(HashMap::new()),
            scrollback_gates: Mutex::new(HashMap::new()),
            discovery: Discovery::default(),
            stop_line_due: RwLock::new(None),
            dispatch_links: crate::dispatch_runs::DispatchLinks::default(),
            publish: Mutex::new(None),
        })
    }

    /// The conversations live dispatch runs name, shared with every record
    /// in the registry.
    pub(crate) fn dispatch_links(&self) -> &crate::dispatch_runs::DispatchLinks {
        &self.dispatch_links
    }

    /// Send an update of every session on `conversation_id`, whose link to a
    /// live dispatch run came or went, through the usual update path.
    pub(crate) fn notify_conversation(&self, conversation_id: &str) {
        let ids: Vec<String> = read(&self.by_id)
            .iter()
            .filter(|(_, record)| lock(record).conversation_id.as_deref() == Some(conversation_id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.update(&id, |_| {});
        }
    }

    /// Ask `due` from now on whether a session's stop line is on its way.
    pub(crate) fn set_stop_line_due(&self, due: StopLineDue) {
        *write(&self.stop_line_due) = Some(due);
    }

    /// Whether `id`'s stop line is on its way; false while no turn pipeline
    /// answers.
    fn stop_line_is_due(&self, id: &str) -> bool {
        read(&self.stop_line_due)
            .as_ref()
            .is_some_and(|due| due(id))
    }

    /// `id`'s scrollback gate, made with its record; one is made here for a
    /// record inserted before this was asked.
    pub(crate) fn scrollback_gate(&self, id: &str) -> ScrollbackGate {
        lock(&self.scrollback_gates)
            .entry(id.to_owned())
            .or_default()
            .clone()
    }

    /// Delete the session's `sessions/<id>/` dir for good, inside its
    /// scrollback gate: the lifecycle task writes no scrollback or terminal
    /// state for it afterwards, so output still queued behind a discard
    /// cannot recreate the dir. The gate is looked up, never made: with no
    /// entry the record is already removed, and the delete that removed it
    /// closed the gate its lifecycle task holds, so the dir goes directly.
    pub fn delete_session_dir(&self, id: &str) {
        let Some(dirs) = self.dirs.as_ref() else {
            return;
        };
        let gate = lock(&self.scrollback_gates).get(id).cloned();
        match gate {
            Some(gate) => gate.delete(|| orphan::try_delete_session_dir(dirs, id)),
            None => orphan::try_delete_session_dir(dirs, id),
        }
    }

    /// The sessions waiting for their conversation ids to be discovered.
    pub(crate) fn discovery(&self) -> &Discovery {
        &self.discovery
    }

    /// The config dirs this registry persists into; `None` for a registry
    /// that writes no files.
    pub(crate) fn dirs(&self) -> Option<&Dirs> {
        self.dirs.as_ref()
    }

    /// The sidecar gate for `id`, created on first use.
    fn sidecar_gate(&self, id: &str) -> Arc<Mutex<SidecarGate>> {
        Arc::clone(lock(&self.sidecar_gates).entry(id.to_owned()).or_default())
    }

    /// Drop `id`'s map entry if it is still `gate`: a writer that found the
    /// record gone under a gate it made (or kept past `remove`) leaves no
    /// entry behind, and never takes out a newer one.
    fn forget_gate(&self, id: &str, gate: &Arc<Mutex<SidecarGate>>) {
        let mut gates = lock(&self.sidecar_gates);
        if gates.get(id).is_some_and(|held| Arc::ptr_eq(held, gate)) {
            gates.remove(id);
        }
    }

    /// Run `write` with `id`'s record inside the session's sidecar gate,
    /// unless its sidecar was deleted when the session ended or the record
    /// is gone. The record is looked up under the gate, so a write racing
    /// `remove` either sees the record or skips.
    fn with_sidecar_gate(&self, id: &str, write: impl FnOnce(&Arc<Mutex<SessionRecord>>)) {
        let gate = self.sidecar_gate(id);
        let held = lock(&gate);
        if held.deleted {
            return;
        }
        let Some(arc) = self.get(id) else {
            drop(held);
            self.forget_gate(id, &gate);
            return;
        };
        write(&arc);
    }

    /// Whether the scrollback gates map holds an entry for `id`.
    #[cfg(test)]
    fn has_scrollback_gate(&self, id: &str) -> bool {
        lock(&self.scrollback_gates).contains_key(id)
    }

    /// Whether the gates map holds an entry for `id`.
    #[cfg(test)]
    fn has_sidecar_gate(&self, id: &str) -> bool {
        lock(&self.sidecar_gates).contains_key(id)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SessionEvent> {
        self.events.subscribe()
    }

    /// Every session's snapshot, pending ones included, in the order clients
    /// first heard of them ([`SessionRecord::listed_at`]; a session without
    /// that key by its `started_at`), ties by id, so a client that appends
    /// each new session to its list (see `update_session`) sees the same
    /// order on a reload as it built live. The daemon's own readers use
    /// this; a client is sent [`Self::listed_snapshots`].
    pub fn snapshots(&self) -> Vec<SessionSnapshot> {
        self.listing(false, SessionRecord::snapshot)
    }

    /// [`Self::snapshots`] without the records no client has heard of yet:
    /// the list a client is sent, so it never lists a pending record that
    /// may still be discarded without a `SessionRemoved`.
    pub fn listed_snapshots(&self) -> Vec<SessionSnapshot> {
        self.listing(true, SessionRecord::snapshot)
    }

    /// Every session's snapshot with the origin of the request that spawned
    /// it, each pair read under one lock, in [`Self::snapshots`]'s order.
    #[cfg(test)]
    pub fn snapshots_with_spawn_origins(&self) -> Vec<(SessionSnapshot, Option<UpdateOrigin>)> {
        self.listing(false, snapshot_with_spawn_origin)
    }

    /// [`Self::snapshots_with_spawn_origins`] without the records no client
    /// has heard of yet: the list a lagged client is resent.
    pub fn listed_snapshots_with_spawn_origins(
        &self,
    ) -> Vec<(SessionSnapshot, Option<UpdateOrigin>)> {
        self.listing(true, snapshot_with_spawn_origin)
    }

    /// One `row` per record (only the announced ones when `announced_only`),
    /// each read under its record lock, in listing order: by listing key,
    /// falling back to `started_at`, then by id.
    fn listing<T>(&self, announced_only: bool, row: impl Fn(&SessionRecord) -> T) -> Vec<T> {
        let guard = read(&self.by_id);
        let mut rows: Vec<(DateTime<Utc>, String, T)> = guard
            .values()
            .filter_map(|rec| {
                let rec = lock(rec);
                let listed = rec.announced || !announced_only;
                listed.then(|| {
                    let key = rec.listed_at.unwrap_or(rec.started_at);
                    (key, rec.id.clone(), row(&rec))
                })
            })
            .collect();
        drop(guard);
        rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        rows.into_iter().map(|(_, _, row)| row).collect()
    }

    pub fn get(&self, id: &str) -> Option<Arc<Mutex<SessionRecord>>> {
        let guard = read(&self.by_id);
        guard.get(id).cloned()
    }

    /// Hold the registry map's write lock until the returned guard drops, so
    /// a test can prove a path takes no registry lock.
    #[cfg(test)]
    pub(crate) fn hold_map(&self) -> impl Sized + '_ {
        write(&self.by_id)
    }

    pub fn insert(&self, record: SessionRecord) {
        self.insert_from(record, None);
    }

    /// [`Self::insert`], its broadcast carrying `origin`.
    pub fn insert_from(&self, record: SessionRecord, origin: Option<UpdateOrigin>) {
        self.insert_pending(record).publish_from(origin);
    }

    /// Put `record` into the registry map WITHOUT firing `SessionUpdated`. The
    /// returned [`PendingInsert`] hands back the `Arc<Mutex<SessionRecord>>` so
    /// the caller can patch fields (typically `scrollback_snapshot_req` and
    /// `input_notifier`, which depend on infrastructure spawned after the
    /// record is in the map) before publishing. Calling `publish()` fires the
    /// snapshot exactly once, so clients see the record fully wired up.
    pub fn insert_pending(&self, mut record: SessionRecord) -> PendingInsert<'_> {
        record.dispatch_links = self.dispatch_links.clone();
        let id = record.id.clone();
        let arc = Arc::new(Mutex::new(record));
        lock(&self.scrollback_gates).entry(id.clone()).or_default();
        {
            let mut guard = write(&self.by_id);
            guard.insert(id, arc.clone());
        }
        PendingInsert {
            registry: self,
            arc,
        }
    }

    pub fn remove(&self, id: &str) {
        {
            let mut guard = write(&self.by_id);
            // A record no client heard of goes without a word, as a discard does.
            if let Some(arc) = guard.remove(id)
                && lock(&arc).announced
            {
                let _ = self.events.send(SessionEvent::Removed(id.to_string()));
            }
        }
        // Every sidecar write checks the record under the gate, so a write
        // still holding this gate skips, and one that makes a new gate finds
        // the record gone.
        lock(&self.sidecar_gates).remove(id);
        // A lifecycle task keeps its own clone of the scrollback gate.
        lock(&self.scrollback_gates).remove(id);
    }

    pub fn update<F>(&self, id: &str, f: F)
    where
        F: FnOnce(&mut SessionRecord),
    {
        self.update_from(id, None, f);
    }

    /// Mirror a record's persisted fields (see [`orphan::RecordMirror`]) into
    /// its sidecar. The values are read under the record lock inside the
    /// session's sidecar gate, so the last writer always writes the newest
    /// values. A record that is already gone, or whose sidecar was deleted
    /// when it ended, is skipped rather than resurrected. A session without a
    /// sidecar on disk is a no-op (see [`orphan::try_sync_record_fields`]).
    pub fn sync_sidecar(&self, id: &str) {
        let Some(dirs) = self.dirs.as_ref() else {
            return;
        };
        self.with_sidecar_gate(id, |arc| Self::sync_record(dirs, id, arc));
    }

    /// Write a session's spawn-time sidecar, then mirror the record into it,
    /// both inside the session's sidecar gate. A status tick that lands
    /// between the snapshot `meta` was built from and this write finds no
    /// sidecar to update, so the write alone would leave the stale snapshot
    /// on disk until the session's next change. Writes nothing once the
    /// record is gone or the session has ended and its sidecar was deleted —
    /// a child that exits at once can get there before its spawn does.
    pub fn write_sidecar(&self, meta: &OrphanMeta) {
        let Some(dirs) = self.dirs.as_ref() else {
            return;
        };
        let id = meta.session_id.as_str();
        self.with_sidecar_gate(id, |arc| {
            orphan::try_write_meta(dirs, meta);
            Self::sync_record(dirs, id, arc);
        });
    }

    /// Delete a session's sidecar because the session ended, inside its
    /// sidecar gate, and bar every later write of it: a sync still draining
    /// after the exit would otherwise put back a sidecar that the next daemon
    /// start reads as an abandoned session.
    ///
    /// A session the registry no longer holds has no writer left to bar
    /// (every write checks the record under the gate), so its sidecar is
    /// deleted without making a gate for it.
    pub fn delete_sidecar(&self, id: &str) {
        let Some(dirs) = self.dirs.as_ref() else {
            return;
        };
        if self.get(id).is_none() {
            Self::delete_sidecar_files(dirs, id);
            return;
        }
        let gate = self.sidecar_gate(id);
        let mut gate = lock(&gate);
        gate.deleted = true;
        Self::delete_sidecar_files(dirs, id);
    }

    /// Remove the session's `meta.json` and `summary.json`.
    fn delete_sidecar_files(dirs: &Dirs, id: &str) {
        orphan::try_delete_meta(dirs, id);
        if let Err(err) = orphan::delete_summary(dirs, id) {
            warn!(error = %format!("{err:#}"), session_id = %id, "failed to delete the session summary");
        }
    }

    /// Write the session's summary to its `summary.json`, inside its sidecar
    /// gate: skipped once the record is gone or its sidecar was deleted, and
    /// while no `meta.json` exists (see [`orphan::write_summary`]).
    pub fn sync_summary(&self, id: &str) {
        let Some(dirs) = self.dirs.as_ref() else {
            return;
        };
        self.with_sidecar_gate(id, |arc| {
            let summary = lock(arc).summary.as_ref().and_then(persisted_summary);
            if let Some(summary) = summary {
                orphan::try_write_summary(dirs, id, &summary);
            }
        });
    }

    /// The summary `id` saved beside its sidecar, pruned for a restore.
    fn restore_summary(&self, id: &str) -> Option<protocol::SessionSummary> {
        let dirs = self.dirs.as_ref()?;
        restored_summary(orphan::load_summary(dirs, id), Utc::now())
    }

    /// `id`'s sidecar gate, so a test can hold it and stand in for a write
    /// that is part-way through.
    #[cfg(test)]
    fn hold_sidecar_sync(&self, id: &str) -> Arc<Mutex<SidecarGate>> {
        self.sidecar_gate(id)
    }

    fn sync_record(dirs: &Dirs, id: &str, arc: &Arc<Mutex<SessionRecord>>) {
        orphan::try_sync_record_fields(dirs, id, &Self::record_mirror(arc));
    }

    /// The record's persisted fields, read under its lock.
    fn record_mirror(arc: &Arc<Mutex<SessionRecord>>) -> orphan::RecordMirror {
        let guard = lock(arc);
        orphan::RecordMirror {
            agent: guard.agent.clone(),
            recent_actions_tail: trim_recent_tail(&guard.recent_actions),
            status: guard.status,
            status_since: guard.status_since,
            status_seq: guard.status_seq,
            pending_input: guard.pending_input.clone(),
            terminal_title: guard.terminal_title.clone(),
            current_cwd: guard.current_cwd.clone(),
            default_label: guard.default_label.clone(),
            user_label: guard.user_label.clone(),
            label: guard.label.clone(),
            appearance: guard.appearance.clone(),
            conversation_id: guard.conversation_id.clone(),
            background_copies: guard.background_copies.clone(),
            fork_origin: guard.fork_origin.clone(),
            agent_folder: guard.agent_folder.clone(),
            busy_excluded: guard.busy_excluded,
            program_name: guard.program_name.clone(),
            agent_in_shell: guard.agent_in_shell,
            shell_label: guard.shell_label.clone(),
            hook_agent: guard.hook_agent.clone(),
            listed_at: guard.listed_at,
        }
    }

    /// Tell every client that the agent inside session `id`'s shell ended.
    /// Sent after the update that recorded the end, so it follows that
    /// update's `SessionUpdated`. Held while the record is pending, and
    /// dropped at its publish.
    pub fn announce_agent_exited(&self, id: &str) {
        self.emit_scoped(
            id,
            SessionEvent::AgentExited {
                session_id: id.to_owned(),
            },
        );
    }

    /// Tell every client `notice` about session `id`'s terminal, or, while
    /// the record is pending, once it is published.
    pub fn announce_notice(&self, id: &str, notice: protocol::SessionNoticeKind) {
        self.emit_scoped(
            id,
            SessionEvent::Notice {
                session_id: id.to_owned(),
                notice,
            },
        );
    }

    /// Send `event` about session `id`, or hold it on the record while the
    /// record is pending, for its publish to replay. Decided and sent under
    /// the record lock, which the publish holds while it flips `announced`
    /// and replays, so nothing slips out ahead of the first
    /// `SessionUpdated`. A record already gone sends as before.
    fn emit_scoped(&self, id: &str, event: SessionEvent) {
        let Some(arc) = self.get(id) else {
            let _ = self.events.send(event);
            return;
        };
        let mut rec = lock(&arc);
        if rec.announced {
            let _ = self.events.send(event);
        } else {
            rec.held_events.push(event);
        }
    }

    /// [`Self::update`], its broadcast carrying `origin`. Returns whether
    /// the registry holds `id`.
    pub fn update_from<F>(&self, id: &str, origin: Option<UpdateOrigin>, f: F) -> bool
    where
        F: FnOnce(&mut SessionRecord),
    {
        self.update_from_if_changed(id, origin, |record| {
            f(record);
            true
        })
    }

    /// [`Self::update`], but `f` answers whether it changed anything. The
    /// sidecar write and the broadcast are skipped when it answers `false`,
    /// so a hot path can test and act in one lock without publishing a no-op
    /// update. Returns whether the registry holds `id`.
    pub fn update_if_changed<F>(&self, id: &str, f: F) -> bool
    where
        F: FnOnce(&mut SessionRecord) -> bool,
    {
        self.update_from_if_changed(id, None, f)
    }

    /// [`Self::update_if_changed`], where `f` answers `None` when it changed
    /// nothing, else the event, if any, to send right after the
    /// `SessionUpdated`, decided under the same record lock.
    pub fn update_if_changed_then<F>(&self, id: &str, f: F) -> bool
    where
        F: FnOnce(&mut SessionRecord) -> Option<Option<SessionEvent>>,
    {
        self.update_inner(id, None, f)
    }

    /// Session `id`'s pending prompt was answered: while `still` holds for the
    /// record, a hook-driven record leaves `AwaitingInput` at once, with no
    /// settle window, and drops its pending input. The tests and the clear
    /// share one registry update, so a hook event cannot slip between them; a
    /// session without hooks is left alone. The same update counts the clear
    /// in [`SessionRecord::chat_answers`], which tells the status watcher the
    /// move was a chat answer's. A clear that moves the status logs `cause`
    /// on the `status_trace` target.
    pub fn clear_answered_prompt_if<F>(&self, id: &str, cause: &'static str, still: F)
    where
        F: FnOnce(&SessionRecord) -> bool,
    {
        let mut left_awaiting = false;
        self.update_if_changed(id, |rec| {
            let waiting = rec.status == SessionStatus::AwaitingInput || rec.pending_input.is_some();
            if !rec.hook_driven || !waiting || !still(rec) {
                return false;
            }
            if rec.status == SessionStatus::AwaitingInput {
                rec.status = SessionStatus::Idle;
                left_awaiting = true;
            }
            rec.clear_pending();
            rec.chat_answers = rec.chat_answers.wrapping_add(1);
            true
        });
        if left_awaiting {
            debug!(
                target: "status_trace",
                session = %id,
                from = ?SessionStatus::AwaitingInput,
                to = ?SessionStatus::Idle,
                cause,
                "status changed by a prompt clear"
            );
        }
    }

    /// [`Self::update`], where `f` also answers an event to send right after
    /// the update's `SessionUpdated`, decided under the same record lock.
    /// Returns whether the registry holds `id`.
    pub fn update_then<F>(&self, id: &str, f: F) -> bool
    where
        F: FnOnce(&mut SessionRecord) -> Option<SessionEvent>,
    {
        self.update_inner(id, None, |record| Some(f(record)))
    }

    /// The shared body of [`Self::update_from`] and [`Self::update_if_changed`].
    fn update_from_if_changed<F>(&self, id: &str, origin: Option<UpdateOrigin>, f: F) -> bool
    where
        F: FnOnce(&mut SessionRecord) -> bool,
    {
        self.update_inner(id, origin, |record| f(record).then_some(None))
    }

    /// Whether `id` going from `was` to `now` ends its turn with no stop line
    /// to replace a provisional line: from `Working` or `AwaitingInput`, a
    /// stop or an error always does, an `Idle` only while the turn pipeline
    /// runs no driver for it. `AwaitingInput` is still the same turn.
    fn turn_ended_without_stop_line(
        &self,
        id: &str,
        was: SessionStatus,
        now: SessionStatus,
    ) -> bool {
        if !matches!(was, SessionStatus::Working | SessionStatus::AwaitingInput) {
            return false;
        }
        match now {
            SessionStatus::Stopped | SessionStatus::Error => true,
            SessionStatus::Idle => !self.stop_line_is_due(id),
            _ => false,
        }
    }

    /// The body of every update: `f` answers `None` when it changed nothing,
    /// else the event, if any, to send after the `SessionUpdated`.
    fn update_inner<F>(&self, id: &str, origin: Option<UpdateOrigin>, f: F) -> bool
    where
        F: FnOnce(&mut SessionRecord) -> Option<Option<SessionEvent>>,
    {
        let Some(arc) = self.get(id) else {
            return false;
        };
        let (snap, entered_error, status_change, follow_up) = {
            let mut guard = lock(&arc);
            let was_error = guard.status == SessionStatus::Error;
            let was_status = guard.status;
            let Some(mut follow_up) = f(&mut guard) else {
                return true;
            };
            let mut status_change = None;
            if guard.status != was_status {
                let at = Utc::now();
                guard.status_since = Some(at);
                guard.status_seq = guard.status_seq.saturating_add(1);
                status_change = Some((at, was_status, guard.status));
                let alert = settle_turn_end(&mut guard, id);
                follow_up = follow_up.or(alert);
                if self.turn_ended_without_stop_line(id, was_status, guard.status) {
                    guard.drop_provisional_line();
                }
            }
            let entered_error = !was_error && guard.status == SessionStatus::Error;
            // No client has heard of a pending record: the change rides in
            // the snapshot its publish sends.
            let snap = guard.announced.then(|| guard.snapshot());
            (snap, entered_error, status_change, follow_up)
        };
        // Record the change in the status-change log, outside the record lock
        // and never failing the update: the Dashboard's activity track reads
        // it long after the session, and the daemon, is gone.
        if let (Some(dirs), Some((at, _, status))) = (self.dirs.as_ref(), status_change) {
            activity_log::append(
                &dirs.activity_dir(),
                &activity_log::session_key(id),
                at,
                status,
            );
        }
        if let Some((_, from, to)) = status_change {
            debug!(
                target: "status_trace",
                session = %id,
                from = ?from,
                to = ?to,
                "session record stamped a status change"
            );
        }
        // Mirror the record into its sidecar so an abandoned session can show
        // "what was this doing right before the daemon died?" and a live-tracer
        // reattach can restore a session that was still waiting for input. The
        // sync re-reads the record instead of using `snap`, inside the
        // session's sidecar gate that every write of its sidecar takes, so
        // the last writer always writes the newest values.
        self.sync_sidecar(id);
        self.broadcast_update(snap, origin);
        if let Some(event) = follow_up {
            self.emit_scoped(id, event);
        }
        if entered_error {
            self.fan_out_attention(id.to_owned(), protocol::AttentionReason::Error);
        }
        true
    }

    /// Send an update's `SessionUpdated`, unless it has no snapshot because
    /// its record is still pending.
    fn broadcast_update(&self, snap: Option<SessionSnapshot>, origin: Option<UpdateOrigin>) {
        if let Some(snap) = snap {
            let _ = self
                .events
                .send(SessionEvent::Updated(Box::new(snap), origin));
        }
    }

    /// Tell every client session `session_id` wants attention for `reason`,
    /// or, while the record is pending, hold it for its publish.
    pub fn fan_out_attention(&self, session_id: String, reason: protocol::AttentionReason) {
        let id = session_id.clone();
        self.emit_scoped(&id, SessionEvent::Attention { session_id, reason });
    }
}

/// Whether a held `reason` attention still holds for `rec` at its publish.
/// A prompt's attention is sent once, while the session still waits: a wait
/// the screen raised holds no `pending_input`, so the status alone decides.
fn held_attention_due(
    rec: &SessionRecord,
    reason: protocol::AttentionReason,
    prompt_sent: &mut bool,
) -> bool {
    match reason {
        protocol::AttentionReason::AwaitingInput => {
            let due = !*prompt_sent && rec.status == SessionStatus::AwaitingInput;
            *prompt_sent |= due;
            due
        }
        // An abandoned session's attention is an Error on a Stopped record.
        protocol::AttentionReason::Error => {
            rec.status == SessionStatus::Error
                || (rec.status == SessionStatus::Stopped && rec.is_abandoned)
        }
        protocol::AttentionReason::Stopped => rec.status == SessionStatus::Stopped,
    }
}

/// Send the events `rec` held while pending, in arrival order, keeping only
/// those still true now: a prompt's attention once while it waits, an Error
/// or Stopped attention while the status stands, the latest turn-end alert
/// while the session waits, and every notice. An agent's end is dropped,
/// since no client saw it start. Called under the record lock, right after
/// the first `SessionUpdated`.
fn replay_held_events(events: &broadcast::Sender<SessionEvent>, rec: &mut SessionRecord) {
    let held = std::mem::take(&mut rec.held_events);
    let latest_alert = held
        .iter()
        .rposition(|event| matches!(event, SessionEvent::WaitingAlert { .. }));
    let mut prompt_sent = false;
    for (at, event) in held.into_iter().enumerate() {
        let due = match &event {
            SessionEvent::Attention { reason, .. } => {
                held_attention_due(rec, *reason, &mut prompt_sent)
            }
            SessionEvent::WaitingAlert { .. } => {
                latest_alert == Some(at)
                    && matches!(
                        rec.status,
                        SessionStatus::Idle | SessionStatus::AwaitingInput
                    )
            }
            SessionEvent::AgentExited { session_id } => {
                debug!(%session_id, "agent end held while pending dropped at publish");
                false
            }
            _ => true,
        };
        if due {
            let _ = events.send(event);
        }
    }
}

/// Two-stage insert: caller patches the record (via `arc()`) and then calls
/// `publish()` to fire `SessionEvent::Updated`. Required when fields like
/// `scrollback_snapshot_req` need to be set by infrastructure that's only
/// available after the record is reachable in the registry — calling the
/// regular `insert()` would publish a half-wired snapshot first. Until then
/// no client hears of the record: the daemon's own readers see it in the
/// registry, but a client-facing listing skips it, an update to it is
/// applied without a broadcast, and every other event about it (attention,
/// turn-end alerts, notices, an agent's end) is held on the record. The
/// publish replays the held events still true after the first
/// `SessionUpdated`; a discard drops them.
pub struct PendingInsert<'a> {
    registry: &'a SessionRegistry,
    arc: Arc<Mutex<SessionRecord>>,
}

impl PendingInsert<'_> {
    pub fn arc(&self) -> &Arc<Mutex<SessionRecord>> {
        &self.arc
    }

    pub fn publish(self) {
        self.publish_from(None);
    }

    /// Takes the unpublished record back out of the registry. No client
    /// heard of it (no listing sent to a client holds it, and no update to
    /// it was broadcast), so nothing is broadcast, and the events it held
    /// are dropped unsent.
    pub fn discard(self) {
        let id = {
            let mut rec = lock(&self.arc);
            rec.held_events.clear();
            rec.id.clone()
        };
        write(&self.registry.by_id).remove(&id);
        lock(&self.registry.sidecar_gates).remove(&id);
        lock(&self.registry.scrollback_gates).remove(&id);
    }

    /// [`Self::publish`], its broadcast carrying `origin`, which the record
    /// keeps as its spawn origin.
    pub fn publish_from(self, origin: Option<UpdateOrigin>) {
        let (log_id, log_at, log_status) = {
            let rec = lock(&self.arc);
            let log_at = rec.status_since.unwrap_or_else(Utc::now);
            (rec.id.clone(), log_at, rec.status)
        };
        // Every insert — a spawn, an orphan, a reattached or an abandoned
        // session — reaches clients through here, so this is where the
        // status-change log learns the status it starts in. Written outside
        // the record lock and the publish lock, and never failing the insert.
        if let Some(dirs) = self.registry.dirs.as_ref() {
            activity_log::append(
                &dirs.activity_dir(),
                &activity_log::session_key(&log_id),
                log_at,
                log_status,
            );
        }
        if self.announce(origin) {
            // Put the new key in the sidecar, so the next start lists the
            // session where this run did. Through the sidecar gate, outside
            // the publish lock; a session without a sidecar writes nothing,
            // and a failed write logs and leaves the publish standing.
            self.registry.sync_sidecar(&log_id);
        }
    }

    /// Under the registry's publish lock: give the record its listing key
    /// (a recovered record keeps its own), mark it announced and send its
    /// first `SessionUpdated`, so keys go up in the order clients hear of
    /// sessions. The record lock is held across the send, so an update's
    /// newer snapshot never reaches clients ahead of this one, and the
    /// events the record held while pending follow it under the same locks.
    /// Answers whether the key is new.
    fn announce(&self, origin: Option<UpdateOrigin>) -> bool {
        let mut last = lock(&self.registry.publish);
        let mut rec = lock(&self.arc);
        rec.spawn_origin.clone_from(&origin);
        let fresh = rec.listed_at.is_none();
        let key = rec.listed_at.unwrap_or_else(|| next_listing_key(*last));
        rec.listed_at = Some(key);
        *last = Some(last.map_or(key, |last| last.max(key)));
        rec.announced = true;
        let _ = self
            .registry
            .events
            .send(SessionEvent::Updated(Box::new(rec.snapshot()), origin));
        replay_held_events(&self.registry.events, &mut rec);
        fresh
    }
}

pub fn new_id() -> String {
    Uuid::new_v4().to_string()
}

/// Build the persistence-bound tail from the in-memory `recent_actions`
/// list. Caps at `RECENT_ACTIONS_TAIL_ENTRIES` newest entries, then
/// further drops from the front until the total UTF-8 byte size fits in
/// `RECENT_ACTIONS_TAIL_BYTE_CAP`. Always returns the most recent
/// entries (FIFO eviction).
pub fn trim_recent_tail(actions: &[String]) -> Vec<String> {
    let start = actions.len().saturating_sub(RECENT_ACTIONS_TAIL_ENTRIES);
    let mut tail: Vec<String> = actions[start..].to_vec();
    while !tail.is_empty()
        && tail.iter().map(String::len).sum::<usize>() > RECENT_ACTIONS_TAIL_BYTE_CAP
    {
        tail.remove(0);
    }
    tail
}

/// Build the scrollback replay handed to a freshly-attaching client: the
/// persisted history plus a leading bracketed-paste enable when the child had
/// that mode on, so xterm's paste flag is correct even if the enable sequence
/// was trimmed from the ring. Returns `(bytes, truncated)`; empty when `dirs`
/// is `None` (no persistence owner).
///
/// Shared with the server's no-live-PTY fallback so every path that hands a
/// client its scrollback re-asserts the same mode — the prefix has to come from
/// wherever the replay is assembled, not just the lifecycle task.
pub fn build_replay_snapshot(
    dirs: Option<&Dirs>,
    session_id: &str,
    bp_enabled: bool,
) -> (Vec<u8>, bool) {
    let Some(dirs) = dirs else {
        return (Vec::new(), false);
    };
    let (bytes, truncated) = scrollback::load(dirs, session_id);
    let prefix = termstate::replay_prefix(bp_enabled);
    if prefix.is_empty() {
        return (bytes, truncated);
    }
    let mut prefixed = Vec::with_capacity(prefix.len() + bytes.len());
    prefixed.extend_from_slice(prefix);
    prefixed.extend_from_slice(&bytes);
    (prefixed, truncated)
}

pub fn push_recent_action(rec: &mut SessionRecord, action: String) {
    push_capped(&mut rec.recent_actions, action);
    rec.metrics.last_activity_at = Some(Utc::now());
}

/// Wires up the lifecycle task for a PTY session and returns the snapshot-
/// request sender the caller must store on the `SessionRecord`. The lifecycle
/// task is the only reader of the session's lifecycle queue:
///   - it forwards each PTY chunk to every client that has taken a snapshot,
///     then persists it to scrollback when `dirs.is_some()` and the session's
///     dir has not been deleted (its [`ScrollbackGate`])
///   - it handles snapshot requests atomically: reads the scrollback file and
///     registers the client's channel in the same `tokio::select!` arm, so the
///     returned `ScrollbackSnapshot.live` starts at the next chunk NOT in
///     `data` — no overlap, no gap. This lets a freshly-spawned per-client
///     forwarder pick up exactly where the persisted scrollback left off.
///   - on the queue's last item, the exit (or a closed queue, a lost
///     tracer), it closes every client's `live`, drops the snapshot requests
///     still queued (their `LoadScrollback` reads the now-final file) and
///     handles the exit (see [`handle_exit`]), so every chunk before the exit
///     has reached clients and scrollback before the session reads `Stopped`.
///
/// `dirs` is `Some` for normal spawns + reattaches so the orphan-meta sidecar
/// gets cleaned up on exit and scrollback gets persisted; pass `None` for
/// callers that don't own the persistence (no current caller does, but the
/// option is preserved for symmetry with the previous signature).
///
/// Callers must invoke `attach_lifecycle` AFTER `insert_pending` so the exit
/// handling's `registry.update` finds the session record. The returned
/// `snap_tx` should be patched onto the record's `scrollback_snapshot_req`
/// field before calling `PendingInsert::publish`.
pub fn attach_lifecycle(
    registry: &Arc<SessionRegistry>,
    session_id: String,
    pty: &Arc<PtyHandle>,
    dirs: Option<Dirs>,
) -> ScrollbackSnapshotReq {
    attach_lifecycle_inner(registry, session_id, pty, dirs, None)
}

/// [`attach_lifecycle`], which also sends `notice` how the session's exit
/// was handled, once [`handle_exit_with`] has run. An exit that comes before
/// anyone waits on the notice is kept in it. `notice` is dropped unsent when
/// the session's lifecycle queue was already taken.
pub(crate) fn attach_lifecycle_notifying(
    registry: &Arc<SessionRegistry>,
    session_id: String,
    pty: &Arc<PtyHandle>,
    dirs: Option<Dirs>,
    notice: oneshot::Sender<ExitFacts>,
) -> ScrollbackSnapshotReq {
    attach_lifecycle_inner(registry, session_id, pty, dirs, Some(notice))
}

fn attach_lifecycle_inner(
    registry: &Arc<SessionRegistry>,
    session_id: String,
    pty: &Arc<PtyHandle>,
    dirs: Option<Dirs>,
    notice: Option<oneshot::Sender<ExitFacts>>,
) -> ScrollbackSnapshotReq {
    let (snap_tx, mut snap_rx) = mpsc::unbounded_channel::<oneshot::Sender<ScrollbackSnapshot>>();
    let output = pty.take_lifecycle_output();
    let gate = registry.scrollback_gate(&session_id);
    let registry = Arc::clone(registry);
    tokio::spawn(async move {
        let Some(mut output) = output else {
            error!(
                %session_id,
                "pty lifecycle queue already taken; the session's output and exit reach no one"
            );
            return;
        };
        // Tracks whether snap_rx is still open. When all senders drop the
        // record's `scrollback_snapshot_req`, the receiver's `recv()` would
        // return None on every poll — without the guard the select! arm
        // would spin.
        let mut snap_open = true;
        // One sender per client snapshot. This task is the only reader of the
        // session's lossless lifecycle queue: it forwards each chunk here,
        // then persists it, so a client sees every chunk after its snapshot
        // in order. Dropped at the exit, which closes every client's `live`.
        let mut clients: Vec<mpsc::UnboundedSender<Vec<u8>>> = Vec::new();
        // Sticky bracketed-paste (DEC 2004) state, seeded from disk so it
        // survives across daemon restarts even when the scrollback ring has
        // trimmed the child's original `\e[?2004h`. Re-asserted as a prefix on
        // the replay snapshot below so a freshly-attached xterm's paste flag
        // matches the child. See `termstate` for the full rationale.
        let mut bp_tracker = BracketedPasteTracker::new(
            dirs.as_ref()
                .is_some_and(|d| termstate::load(d, &session_id)),
        );
        let exit = loop {
            tokio::select! {
                msg = output.recv() => {
                    match msg {
                        Some(LifecycleItem::Chunk(bytes)) => {
                            let over_cap = deliver_chunk(
                                &bytes,
                                &mut clients,
                                dirs.as_ref().map(|d| (d, &gate)),
                                &session_id,
                                &mut bp_tracker,
                            );
                            if over_cap {
                                gate.trim().await;
                            }
                        }
                        Some(LifecycleItem::Exited(exit)) => break exit,
                        // The reader is gone without reporting an exit.
                        None => break PtyExit::TracerLost,
                    }
                }
                req = snap_rx.recv(), if snap_open => {
                    match req {
                        Some(reply) => {
                            gate.flush();
                            let (data, truncated) = build_replay_snapshot(
                                dirs.as_ref(),
                                &session_id,
                                bp_tracker.enabled(),
                            );
                            // Exact by construction: only this task writes
                            // the scrollback file, between two chunks, so
                            // `data` holds every chunk it has read and none it
                            // has not. The client's sender joins `clients`
                            // before the task reads the next one, and the
                            // output queue is lossless, so every chunk still
                            // queued (sent during the file read) reaches
                            // scrollback, `live` and every other client
                            // together in the output arm.
                            let (tx, live) = mpsc::unbounded_channel::<Vec<u8>>();
                            clients.push(tx);
                            let _ = reply.send(ScrollbackSnapshot { data, truncated, live });
                        }
                        None => {
                            snap_open = false;
                        }
                    }
                }
            }
        };
        // Close every client's `live` and drop the snapshot requests still
        // queued: a `LoadScrollback` whose reply is dropped reads the file,
        // which holds every chunk by now.
        drop(clients);
        drop(snap_rx);
        gate.close_writer();
        let facts = handle_exit(&registry, &session_id, exit, dirs.as_ref());
        if let Some(notice) = notice {
            let _ = notice.send(facts);
        }
    });

    snap_tx
}

/// How [`handle_exit_with`] found a session at its exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExitFacts {
    /// The child exited by itself with `code`.
    Exited { code: i32 },
    /// The session was stopped (its pty released) before the exit came.
    StoppedFirst,
    /// The session was left abandoned: its tracer was lost, or the host is
    /// shutting down. The child's fate is unknown.
    Abandoned,
    /// The registry no longer held the session's record.
    RecordGone,
}

/// One PTY chunk on its way through `attach_lifecycle`'s task: every attached
/// client gets it first, so client output never waits on scrollback I/O, then
/// it is appended to scrollback (when `persist` is set) and the
/// bracketed-paste state is saved if the chunk changed it, both under the
/// session's scrollback gate, which skips them once the session's dir is
/// deleted. Clients whose `live` receiver is gone are dropped from `clients`.
/// Returns whether the scrollback file passed its cap, when the caller awaits
/// [`ScrollbackGate::trim`] before the next chunk.
fn deliver_chunk(
    bytes: &[u8],
    clients: &mut Vec<mpsc::UnboundedSender<Vec<u8>>>,
    persist: Option<(&Dirs, &ScrollbackGate)>,
    session_id: &str,
    bp_tracker: &mut BracketedPasteTracker,
) -> bool {
    clients.retain(|tx| tx.send(bytes.to_vec()).is_ok());
    let Some((d, gate)) = persist else {
        return false;
    };
    gate.write(d, session_id, |writer| {
        let over_cap = writer.write(bytes);
        if bp_tracker.observe(bytes) {
            termstate::save(d, session_id, bp_tracker.enabled());
        }
        over_cap
    })
    .unwrap_or(false)
}

/// The session's exit, handled by its lifecycle task once every chunk before
/// it is delivered: mark the session stopped, record how it ended in the
/// history, then drop its sidecar.
///
/// A tracer lost while the session still holds its pty leaves the session
/// abandoned instead: no exit code, sidecar kept for Resume, and an `Error`
/// attention. A session the user already stopped or parked has released its
/// pty, so its lost tracer ends it like any exit, and any exit after such a
/// stop is the kill's: it sets no exit code and asks for no attention.
///
/// An exit that arrives while the host is shutting down or logging off keeps
/// the session for the next start instead, whatever its tracer reports: no
/// history entry, the sidecar marked `ended_during_host_shutdown`, and no
/// attention. The next start records the session lost and auto-resumes it, as
/// it does after a reboot.
fn handle_exit(
    registry: &Arc<SessionRegistry>,
    session_id: &str,
    exit: PtyExit,
    dirs: Option<&Dirs>,
) -> ExitFacts {
    handle_exit_with(
        registry,
        session_id,
        exit,
        dirs,
        host_shutdown::in_progress(),
    )
}

/// [`handle_exit`] with the host's shutdown state passed in, so a test drives
/// both paths.
///
/// A shutdown or logoff kills the daemon and its tracers without warning, so
/// a session whose exit the daemon still sees during one keeps its sidecar
/// and writes no history entry: the next start records it lost and
/// auto-resumes it, as it does after a reboot. A Stop or a Park released the
/// pty before the kill, so a user's own stop during a shutdown stays a stop.
///
/// Answers how it found the session: gone from the registry, stopped first,
/// abandoned, or exited with its code.
pub(crate) fn handle_exit_with(
    registry: &Arc<SessionRegistry>,
    session_id: &str,
    exit: PtyExit,
    dirs: Option<&Dirs>,
    shutting_down: bool,
) -> ExitFacts {
    let code = exit.code();
    // A shutdown or logoff kills the tracers too, so an exit the daemon
    // still sees during one means the session was lost, not ended: keep its
    // sidecar with no entry, and the next start records the loss and
    // auto-resumes it. A Stop or a Park released the pty before the kill, so
    // the user's own stop still ends the session here.
    let kept_for_shutdown = shutting_down
        && dirs.is_some()
        && registry.get(session_id).is_some_and(|rec| {
            let rec = lock(&rec);
            rec.pty.is_some() && rec.headless.is_none()
        });
    // Record the end before the `Stopped` update goes out. A client that
    // reacts to that update by discarding the session writes its own
    // `StoppedByUser` entry, and `history::write_if_absent` keeps whichever
    // lands first — so an exit that loses that race is recorded as thrown
    // away by the user instead of as the exit it was. The update below
    // touches nothing the entry is built from (label, members, spawn_config,
    // started_at) and nothing else it reads.
    if let Some(dirs) = dirs {
        if kept_for_shutdown {
            // The kept session takes the final look a recorded end does, so a
            // conversation it created since the last poll still reaches its
            // sidecar and its discovery waiter is deregistered; no history
            // entry is written.
            crate::conversations::discovery::final_look(registry, dirs, session_id, Utc::now());
        } else {
            history::record_session_end(registry, dirs, session_id, history::end_for_exit(exit));
        }
    }
    let mut abandoned = false;
    let mut user_stopped = false;
    let held = registry.update_from(session_id, None, |rec| {
        abandoned = rec.pty.is_some() && (kept_for_shutdown || matches!(exit, PtyExit::TracerLost));
        // A Stop or a Park claims the session (stopped, pty taken) before the
        // kill, so this exit is the kill's: no code of its own, no attention.
        user_stopped = rec.pty.is_none() && rec.status == SessionStatus::Stopped;
        rec.status = SessionStatus::Stopped;
        // A stopped session has nothing left waiting on it.
        rec.clear_pending();
        rec.background = false;
        rec.pty = None;
        rec.input_notifier = None;
        rec.scrollback_snapshot_req = None;
        if abandoned {
            rec.exit_code = None;
            rec.is_abandoned = true;
            push_recent_action(
                rec,
                if kept_for_shutdown {
                    "abandoned: host shutting down".to_string()
                } else {
                    "abandoned: tracer lost".to_string()
                },
            );
        } else {
            if !user_stopped {
                rec.exit_code = Some(code);
            }
            push_recent_action(rec, format!("exited with code {code}"));
        }
    });
    if abandoned {
        if kept_for_shutdown {
            mark_ended_during_host_shutdown(dirs, session_id);
            info!(
                %session_id,
                "the host is shutting down; keeping the session for the next start"
            );
            return ExitFacts::Abandoned;
        }
        registry.fan_out_attention(session_id.to_owned(), protocol::AttentionReason::Error);
        return ExitFacts::Abandoned;
    }
    if !user_stopped {
        registry.fan_out_attention(session_id.to_owned(), protocol::AttentionReason::Stopped);
    }
    registry.delete_sidecar(session_id);
    if !held {
        ExitFacts::RecordGone
    } else if user_stopped {
        ExitFacts::StoppedFirst
    } else {
        ExitFacts::Exited { code }
    }
}

/// Mark `session_id`'s sidecar as one the host's shutdown ended, so the next
/// start records it lost whatever its tracer log ends with: a shell that
/// handles the signal may exit with a code of its own. Written after the
/// session update, whose own sidecar sync would otherwise put the old value
/// back.
fn mark_ended_during_host_shutdown(dirs: Option<&Dirs>, session_id: &str) {
    let Some(dirs) = dirs else {
        return;
    };
    let mut meta = match orphan::load_meta(dirs, session_id) {
        Ok(meta) => meta,
        Err(err) => {
            warn!(
                ?err,
                %session_id,
                "no sidecar to mark as ended during a host shutdown"
            );
            return;
        }
    };
    meta.ended_during_host_shutdown = true;
    if let Err(err) = orphan::write_meta(dirs, &meta) {
        warn!(
            ?err,
            %session_id,
            "failed to mark the session as ended during a host shutdown"
        );
    }
}

/// Build a [`SessionRecord`] from a sidecar [`OrphanMeta`] and surface it via
/// `insert` so all attached clients see the reattached session in their next
/// snapshot. The PTY/headless handles are `None` because we missed the spawn
/// moment — the underlying agent is still running but its stdio is detached
/// from us. Status is set conservatively to `Idle` until something proves
/// otherwise.
/// Resolve `(default_label, user_label, effective_label)` from an
/// on-disk sidecar. Legacy sidecars (pre-rename) carry only `label`;
/// treat that as the default with no user override. Newer sidecars
/// carry `default_label` + `user_label` explicitly.
fn resolve_labels_from_meta(meta: &OrphanMeta) -> (String, Option<String>, String) {
    let default_label = meta
        .default_label
        .clone()
        .unwrap_or_else(|| meta.label.clone());
    let user_label = meta.user_label.clone();
    let effective = user_label.clone().unwrap_or_else(|| default_label.clone());
    (default_label, user_label, effective)
}

/// The status count a record rebuilt from `meta` with `status` starts at: the
/// sidecar's count, plus one when `status` is not the stored one, since the
/// rebuild changed it.
fn restored_status_seq(meta: &OrphanMeta, status: SessionStatus) -> u64 {
    let changed = meta.status != Some(status);
    meta.status_seq.saturating_add(u64::from(changed))
}

fn appearance_from_meta(meta: &OrphanMeta) -> AppearanceOverrides {
    let mut appearance = meta.appearance.clone();
    if appearance.accent_color.is_none() {
        appearance.accent_color.clone_from(&meta.accent_color);
    }
    appearance
}

impl SessionRegistry {
    pub fn insert_orphan(&self, meta: &OrphanMeta) {
        let (default_label, user_label, label) = resolve_labels_from_meta(meta);
        let mut record = SessionRecord {
            subagents: Vec::new(),
            dispatch_links: crate::dispatch_runs::DispatchLinks::default(),
            id: meta.session_id.clone(),
            label,
            default_label,
            user_label,
            role: SessionRole::Normal,
            kind: meta.kind.clone(),
            members: meta.members.clone(),
            mode: meta.mode,
            started_at: meta.started_at,
            status: SessionStatus::Idle,
            status_since: Some(Utc::now()),
            status_seq: restored_status_seq(meta, SessionStatus::Idle),
            exit_code: None,
            metrics: SessionMetrics::default(),
            recent_actions: meta.recent_actions_tail.clone(),
            pty: None,
            headless: None,
            headless_stopping: None,
            workspace_id: meta.workspace_id.clone(),
            agent: meta.agent.clone().unwrap_or_else(default_agent),
            terminal_title: meta.terminal_title.clone(),
            program_name: meta.program_name.clone(),
            current_cwd: meta.current_cwd.clone(),
            appearance: appearance_from_meta(meta),
            spawn_config: meta.spawn_config.clone(),
            is_abandoned: false,
            is_inactive: false,
            worktree_paths: Vec::new(),
            last_prompt: meta.last_prompt.clone(),
            input_notifier: None,
            screen: None,
            scrollback_snapshot_req: None,
            spawn_origin: None,
            conversation_id: meta.conversation_id.clone(),
            background_copies: meta.background_copies.clone(),
            fork_origin: meta.fork_origin.clone(),
            agent_folder: meta.agent_folder.clone(),
            pending_input: None,
            last_hook_time: None,
            main_hook_time: None,
            pending_owner: crate::session::PromptOwner::Main,
            pending_raise: None,
            hook_driven: false,
            pin_handoff: false,
            turn_unconfirmed: false,
            background: false,
            turn_end: None,
            last_assistant_message: None,
            summary: self.restore_summary(&meta.session_id),
            busy_excluded: meta.busy_excluded,
            agent_in_shell: meta.agent_in_shell,
            shell_label: meta.shell_label.clone(),
            agent_exit_announced: false,
            applied_size: None,
            size_client: None,
            work: crate::background_work::BackgroundWork::default(),
            hook_agent: meta.hook_agent.clone(),
            hook_options: meta.hook_options.clone(),
            resumed_from: meta.resumed_from.clone(),
            announced: false,
            held_events: Vec::new(),
            // An older sidecar holds no key: its start stands in, so a
            // restart lists by start whatever order the recoveries finish.
            listed_at: meta.listed_at.or(Some(meta.started_at)),
            chat_answers: 0,
        };
        push_recent_action(&mut record, "reattached after daemon restart".to_string());
        self.insert(record);
    }

    /// Reattach a sidecar whose tracer process is still alive. Unlike
    /// `insert_orphan` this session has a real [`PtyHandle`] wired up to the
    /// tracer's pipe — input, output, resize, and kill all work as if the
    /// daemon had spawned it directly. Surfaced with `is_abandoned = false`
    /// and the same overall shape as a fresh spawn.
    ///
    /// The status comes from the sidecar when the session was waiting for
    /// input or sitting idle when the daemon went away, so it comes back that
    /// way with the stamp it had. Every other stored status is one the
    /// reattach has no evidence for, and starts at `Idle` stamped now. The
    /// status watcher then checks either against the replayed screen once its
    /// startup hold ends ([`crate::pty_state::watch`]): a spinner promotes it
    /// to `Working`, and an idle box clears a restored `AwaitingInput`.
    ///
    /// Returns a [`PendingInsert`] so the caller can patch
    /// `scrollback_snapshot_req` (produced by [`attach_lifecycle`]) onto the
    /// record before publishing the `SessionUpdated` snapshot.
    pub fn insert_reattached(&self, meta: &OrphanMeta, pty: Arc<PtyHandle>) -> PendingInsert<'_> {
        let (default_label, user_label, label) = resolve_labels_from_meta(meta);
        let (status, status_since) = match (meta.status, meta.status_since) {
            (
                Some(restored @ (SessionStatus::Idle | SessionStatus::AwaitingInput)),
                Some(since),
            ) => (restored, since),
            _ => (SessionStatus::Idle, Utc::now()),
        };
        // A prompt is only pending beside the status that waits on it.
        let pending_input = if status == SessionStatus::AwaitingInput {
            meta.pending_input.clone()
        } else {
            None
        };
        let mut record = SessionRecord {
            subagents: Vec::new(),
            dispatch_links: crate::dispatch_runs::DispatchLinks::default(),
            id: meta.session_id.clone(),
            label,
            default_label,
            user_label,
            role: SessionRole::Normal,
            kind: meta.kind.clone(),
            members: meta.members.clone(),
            mode: meta.mode,
            started_at: meta.started_at,
            status,
            status_since: Some(status_since),
            status_seq: restored_status_seq(meta, status),
            exit_code: None,
            metrics: SessionMetrics::default(),
            recent_actions: meta.recent_actions_tail.clone(),
            pty: Some(pty),
            headless: None,
            headless_stopping: None,
            workspace_id: meta.workspace_id.clone(),
            agent: meta.agent.clone().unwrap_or_else(default_agent),
            terminal_title: meta.terminal_title.clone(),
            program_name: meta.program_name.clone(),
            current_cwd: meta.current_cwd.clone(),
            appearance: appearance_from_meta(meta),
            spawn_config: meta.spawn_config.clone(),
            is_abandoned: false,
            is_inactive: false,
            worktree_paths: Vec::new(),
            last_prompt: meta.last_prompt.clone(),
            input_notifier: None,
            screen: None,
            scrollback_snapshot_req: None,
            spawn_origin: None,
            conversation_id: meta.conversation_id.clone(),
            background_copies: meta.background_copies.clone(),
            fork_origin: meta.fork_origin.clone(),
            agent_folder: meta.agent_folder.clone(),
            pending_input,
            last_hook_time: None,
            main_hook_time: None,
            pending_owner: crate::session::PromptOwner::Main,
            pending_raise: None,
            hook_driven: false,
            pin_handoff: false,
            turn_unconfirmed: false,
            background: false,
            turn_end: None,
            last_assistant_message: None,
            summary: self.restore_summary(&meta.session_id),
            busy_excluded: meta.busy_excluded,
            agent_in_shell: meta.agent_in_shell,
            shell_label: meta.shell_label.clone(),
            agent_exit_announced: false,
            applied_size: None,
            size_client: None,
            work: crate::background_work::BackgroundWork::default(),
            hook_agent: meta.hook_agent.clone(),
            hook_options: meta.hook_options.clone(),
            resumed_from: meta.resumed_from.clone(),
            announced: false,
            held_events: Vec::new(),
            // An older sidecar holds no key: its start stands in, so a
            // restart lists by start whatever order the recoveries finish.
            listed_at: meta.listed_at.or(Some(meta.started_at)),
            chat_answers: 0,
        };
        push_recent_action(
            &mut record,
            "reattached to live tracer after daemon restart".to_string(),
        );
        self.insert_pending(record)
    }

    /// Reattach a sidecar whose recorded pid is no longer alive: a daemon
    /// crash, a reboot or a killed process tree ended the session while no
    /// daemon watched it. Surfaced to clients with
    /// `is_abandoned = true` so the sidebar can offer Resume.
    pub fn insert_abandoned(&self, meta: &OrphanMeta) {
        let (default_label, user_label, label) = resolve_labels_from_meta(meta);
        let mut record = SessionRecord {
            subagents: Vec::new(),
            dispatch_links: crate::dispatch_runs::DispatchLinks::default(),
            id: meta.session_id.clone(),
            label,
            default_label,
            user_label,
            role: SessionRole::Normal,
            kind: meta.kind.clone(),
            members: meta.members.clone(),
            mode: meta.mode,
            started_at: meta.started_at,
            status: SessionStatus::Stopped,
            status_since: Some(Utc::now()),
            status_seq: restored_status_seq(meta, SessionStatus::Stopped),
            exit_code: None,
            metrics: SessionMetrics::default(),
            recent_actions: meta.recent_actions_tail.clone(),
            pty: None,
            headless: None,
            headless_stopping: None,
            workspace_id: meta.workspace_id.clone(),
            agent: meta.agent.clone().unwrap_or_else(default_agent),
            terminal_title: meta.terminal_title.clone(),
            program_name: meta.program_name.clone(),
            current_cwd: meta.current_cwd.clone(),
            appearance: appearance_from_meta(meta),
            spawn_config: meta.spawn_config.clone(),
            is_abandoned: true,
            is_inactive: false,
            worktree_paths: Vec::new(),
            last_prompt: meta.last_prompt.clone(),
            input_notifier: None,
            screen: None,
            scrollback_snapshot_req: None,
            spawn_origin: None,
            conversation_id: meta.conversation_id.clone(),
            background_copies: meta.background_copies.clone(),
            fork_origin: meta.fork_origin.clone(),
            agent_folder: meta.agent_folder.clone(),
            pending_input: None,
            last_hook_time: None,
            main_hook_time: None,
            pending_owner: crate::session::PromptOwner::Main,
            pending_raise: None,
            hook_driven: false,
            pin_handoff: false,
            turn_unconfirmed: false,
            background: false,
            turn_end: None,
            last_assistant_message: None,
            summary: self.restore_summary(&meta.session_id),
            busy_excluded: meta.busy_excluded,
            agent_in_shell: meta.agent_in_shell,
            shell_label: meta.shell_label.clone(),
            agent_exit_announced: false,
            applied_size: None,
            size_client: None,
            work: crate::background_work::BackgroundWork::default(),
            hook_agent: meta.hook_agent.clone(),
            hook_options: meta.hook_options.clone(),
            resumed_from: meta.resumed_from.clone(),
            announced: false,
            held_events: Vec::new(),
            // An older sidecar holds no key: its start stands in, so a
            // restart lists by start whatever order the recoveries finish.
            listed_at: meta.listed_at.or(Some(meta.started_at)),
            chat_answers: 0,
        };
        push_recent_action(
            &mut record,
            "abandoned: a daemon crash, a reboot or a killed process tree ended this session"
                .to_string(),
        );
        self.insert(record);
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::pty::PtyProducer;
    use crate::stream_state::RECENT_ACTIONS_CAP;

    /// The bound on these tests' waits: a hang guard a passing run never
    /// comes near, failing as "hung".
    const HANG_GUARD: std::time::Duration = std::time::Duration::from_secs(120);

    /// Scratch config dir for the replay-snapshot tests.
    fn scratch_dirs(tag: &str) -> Dirs {
        let root = std::env::temp_dir().join(format!("rt-session-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create scratch dir");
        Dirs {
            config: root.clone(),
            state_file: root.join("state.json"),
            handshake_file: root.join("daemon.json"),
            remote_config_file: root.join("remote.json"),
            sessions_dir: root.join("sessions"),
            worktrees_dir: root.join("worktrees"),
            binaries_dir: root.join("binaries"),
            bin_templates: None,
        }
    }

    /// The candidates are the raw id, then the conversations a fork copy left
    /// while the fork origin is keyed to that id; none without a raw id.
    #[test]
    fn conversation_candidates_follow_the_fork_origin_while_it_is_keyed() {
        let mut rec = record("s1");
        rec.fork_origin = Some(ForkOrigin {
            copy: "copy".to_owned(),
            earlier: vec!["orig".to_owned()],
        });
        assert_eq!(
            rec.conversation_candidates(),
            Vec::<String>::new(),
            "no raw id: no candidates"
        );
        rec.conversation_id = Some("copy".to_owned());
        assert_eq!(rec.conversation_candidates(), ["copy", "orig"]);
        rec.conversation_id = Some("cleared".to_owned());
        assert_eq!(
            rec.conversation_candidates(),
            ["cleared"],
            "an origin keyed to another id is off"
        );
    }

    /// A headless record with an empty history.
    fn record(id: &str) -> SessionRecord {
        SessionRecord {
            dispatch_links: crate::dispatch_runs::DispatchLinks::default(),
            subagents: Vec::new(),
            id: id.to_string(),
            label: id.to_string(),
            default_label: id.to_string(),
            user_label: None,
            role: SessionRole::Normal,
            kind: SessionKind::Standalone,
            members: Vec::new(),
            mode: SessionMode::Headless,
            started_at: Utc::now(),
            status: SessionStatus::Idle,
            status_since: Some(Utc::now()),
            status_seq: 0,
            exit_code: None,
            metrics: SessionMetrics::default(),
            recent_actions: Vec::new(),
            pty: None,
            headless: None,
            headless_stopping: None,
            workspace_id: None,
            agent: agent_registry::default_agent(),
            terminal_title: None,
            program_name: None,
            current_cwd: None,
            appearance: AppearanceOverrides::default(),
            spawn_config: None,
            is_abandoned: false,
            is_inactive: false,
            worktree_paths: Vec::new(),
            last_prompt: None,
            input_notifier: None,
            screen: None,
            scrollback_snapshot_req: None,
            spawn_origin: None,
            conversation_id: None,
            background_copies: Vec::new(),
            fork_origin: None,
            agent_folder: None,
            pending_input: None,
            last_hook_time: None,
            main_hook_time: None,
            pending_owner: crate::session::PromptOwner::Main,
            pending_raise: None,
            hook_driven: false,
            pin_handoff: false,
            turn_unconfirmed: false,
            background: false,
            turn_end: None,
            last_assistant_message: None,
            summary: None,
            busy_excluded: false,
            agent_in_shell: false,
            shell_label: None,
            agent_exit_announced: false,
            applied_size: None,
            size_client: None,
            work: crate::background_work::BackgroundWork::default(),
            hook_agent: None,
            hook_options: protocol::OptionValues::new(),
            resumed_from: Vec::new(),
            announced: false,
            held_events: Vec::new(),
            listed_at: None,
            chat_answers: 0,
        }
    }

    /// A stored config whose agent is Claude on the `DeepSeek` provider.
    fn deepseek_config(mode: SessionMode) -> SpawnConfig {
        SpawnConfig {
            target: protocol::SpawnTarget::Standalone {
                cwd: None,
                add_dirs: Vec::new(),
            },
            mode,
            dangerously_skip_permissions: false,
            agent: Some(protocol::AgentSelection {
                agent: agent_registry::default_agent(),
                options: protocol::OptionValues::from([(
                    "provider".to_owned(),
                    protocol::OptionValue::Text("deepseek".to_owned()),
                )]),
            }),
            extra_args: Vec::new(),
            extra_env: Vec::new(),
        }
    }

    /// Sessions published in start order list oldest first, ties by id,
    /// however the map happens to iterate, so a client's reload reproduces
    /// the list it built from live updates.
    #[test]
    fn snapshots_list_sessions_in_start_order() {
        let dirs = scratch_dirs("snapshot-order");
        let registry = SessionRegistry::new(dirs);
        let base = Utc::now();
        // Twelve sessions whose ids and start times disagree, published in
        // start order; `s03` and `s05` share a start time to pin the
        // tie-break.
        let mut starts = [
            ("s00", 50),
            ("s01", 10),
            ("s02", 70),
            ("s03", 30),
            ("s04", 20),
            ("s05", 30),
            ("s06", 60),
            ("s07", 0),
            ("s08", 40),
            ("s09", 90),
            ("s10", 80),
            ("s11", 100),
        ];
        starts.sort_by_key(|&(id, seconds)| (seconds, id));
        for (id, seconds) in starts {
            let mut rec = record(id);
            rec.started_at = base + chrono::TimeDelta::seconds(seconds);
            registry.insert(rec);
        }
        let expected = [
            "s07", "s01", "s04", "s03", "s05", "s08", "s00", "s06", "s02", "s10", "s09", "s11",
        ];
        let snapshots = registry.snapshots();
        let listed: Vec<&str> = snapshots
            .iter()
            .map(|snapshot| snapshot.id.as_str())
            .collect();
        assert_eq!(listed, expected, "snapshots() lists oldest first");
        let with_origins = registry.snapshots_with_spawn_origins();
        let listed: Vec<&str> = with_origins
            .iter()
            .map(|(snapshot, _)| snapshot.id.as_str())
            .collect();
        assert_eq!(listed, expected, "snapshots_with_spawn_origins() agrees");
        assert_eq!(
            ids(&registry.listed_snapshots()),
            expected,
            "listed_snapshots() agrees"
        );
        let listed: Vec<String> = registry
            .listed_snapshots_with_spawn_origins()
            .into_iter()
            .map(|(snapshot, _)| snapshot.id)
            .collect();
        assert_eq!(
            listed, expected,
            "listed_snapshots_with_spawn_origins() agrees"
        );
    }

    /// The ids `rows` lists, in order.
    fn ids(rows: &[SessionSnapshot]) -> Vec<&str> {
        rows.iter().map(|snapshot| snapshot.id.as_str()).collect()
    }

    /// The listing key `id`'s record holds.
    fn listed_at(registry: &SessionRegistry, id: &str) -> Option<DateTime<Utc>> {
        lock(&registry.get(id).expect("the session is in the registry")).listed_at
    }

    #[test]
    fn pending_record_is_not_in_the_client_listing() {
        let dirs = scratch_dirs("pending-listing");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1"));
        let pending = registry.insert_pending(record("s2"));

        assert_eq!(
            ids(&registry.listed_snapshots()),
            ["s1"],
            "a client is never listed a pending record"
        );
        let with_origins: Vec<String> = registry
            .listed_snapshots_with_spawn_origins()
            .into_iter()
            .map(|(snapshot, _)| snapshot.id)
            .collect();
        assert_eq!(with_origins, ["s1"], "nor in a resync's list");
        assert_eq!(
            ids(&registry.snapshots()),
            ["s1", "s2"],
            "the daemon's own readers still see it"
        );

        pending.publish();
        assert_eq!(ids(&registry.listed_snapshots()), ["s1", "s2"]);
        assert_eq!(ids(&registry.snapshots()), ["s1", "s2"]);
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn update_to_a_pending_record_broadcasts_nothing() {
        let dirs = scratch_dirs("pending-update");
        let registry = SessionRegistry::new(dirs.clone());
        let mut events = registry.subscribe();
        let pending = registry.insert_pending(record("s1"));

        registry.update("s1", |rec| rec.terminal_title = Some("wired".to_owned()));
        assert!(
            matches!(
                events.try_recv(),
                Err(broadcast::error::TryRecvError::Empty)
            ),
            "no client hears of a pending record's update"
        );

        pending.publish();
        let title = match events.try_recv() {
            Ok(SessionEvent::Updated(snapshot, _)) => Some(snapshot.terminal_title),
            _ => None,
        };
        assert_eq!(
            title.expect("the publish sends an update"),
            Some("wired".to_owned()),
            "the change rides in the first snapshot"
        );
        assert!(
            matches!(
                events.try_recv(),
                Err(broadcast::error::TryRecvError::Empty)
            ),
            "the publish sends exactly one update"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// Every event `events` holds, each as a short name, draining it.
    fn drained_kinds(events: &mut broadcast::Receiver<SessionEvent>) -> Vec<String> {
        let mut kinds = Vec::new();
        while let Ok(event) = events.try_recv() {
            kinds.push(match event {
                SessionEvent::Updated(..) => "updated".to_owned(),
                SessionEvent::Removed(_) => "removed".to_owned(),
                SessionEvent::Attention { reason, .. } => format!("attention:{reason:?}"),
                SessionEvent::AgentExited { .. } => "agent_exited".to_owned(),
                SessionEvent::Notice { .. } => "notice".to_owned(),
                SessionEvent::WaitingAlert { notification, .. } => format!("alert:{notification}"),
            });
        }
        kinds
    }

    /// Put `id`'s record in the registry's view of a waiting prompt.
    fn raise_prompt(registry: &SessionRegistry, id: &str) {
        registry.update(id, |rec| {
            rec.status = SessionStatus::AwaitingInput;
            rec.pending_input = Some(protocol::PendingInput::Other {
                message: "go on?".to_owned(),
            });
        });
    }

    /// A turn-end alert for `id` whose notification reads `text`.
    fn alert(id: &str, text: &str) -> SessionEvent {
        TurnAlert {
            kind: None,
            notification: text.to_owned(),
            source: protocol::SummarySource::Template,
        }
        .event(id)
    }

    #[test]
    fn an_attention_on_a_pending_record_waits_for_publish() {
        let dirs = scratch_dirs("pending-attention");
        let registry = SessionRegistry::new(dirs.clone());
        let mut events = registry.subscribe();
        let pending = registry.insert_pending(record("s1"));

        raise_prompt(&registry, "s1");
        registry.fan_out_attention("s1".to_owned(), protocol::AttentionReason::AwaitingInput);
        registry.fan_out_attention("s1".to_owned(), protocol::AttentionReason::AwaitingInput);
        assert!(
            drained_kinds(&mut events).is_empty(),
            "no client hears of a pending record's attention"
        );

        pending.publish();
        assert_eq!(
            drained_kinds(&mut events),
            ["updated", "attention:AwaitingInput"],
            "the prompt's attention follows the first update, once"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_screen_raised_prompt_held_while_pending_is_replayed() {
        let dirs = scratch_dirs("pending-screen-prompt");
        let registry = SessionRegistry::new(dirs.clone());
        let mut events = registry.subscribe();
        let pending = registry.insert_pending(record("s1"));

        // The screen raises a wait with nothing pending, as a trust dialog
        // shown before any hook does.
        registry.update("s1", |rec| rec.status = SessionStatus::AwaitingInput);
        registry.fan_out_attention("s1".to_owned(), protocol::AttentionReason::AwaitingInput);
        assert!(
            drained_kinds(&mut events).is_empty(),
            "the attention is held"
        );

        pending.publish();
        assert_eq!(
            drained_kinds(&mut events),
            ["updated", "attention:AwaitingInput"],
            "a wait the screen raised still reaches clients after the first update"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_waiting_alert_on_a_pending_record_follows_publish() {
        let dirs = scratch_dirs("pending-alert");
        let registry = SessionRegistry::new(dirs.clone());
        let mut events = registry.subscribe();
        let pending = registry.insert_pending(record("s1"));

        registry.update_then("s1", |rec| {
            rec.terminal_title = Some("one".to_owned());
            Some(alert("s1", "first"))
        });
        registry.update_then("s1", |rec| {
            rec.terminal_title = Some("two".to_owned());
            Some(alert("s1", "second"))
        });
        assert!(drained_kinds(&mut events).is_empty(), "the alerts are held");

        pending.publish();
        assert_eq!(
            drained_kinds(&mut events),
            ["updated", "alert:second"],
            "only the latest alert follows the first update"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_prompt_answered_before_publish_is_not_replayed() {
        let dirs = scratch_dirs("pending-answered");
        let registry = SessionRegistry::new(dirs.clone());
        let mut events = registry.subscribe();
        let pending = registry.insert_pending(record("s1"));

        raise_prompt(&registry, "s1");
        registry.fan_out_attention("s1".to_owned(), protocol::AttentionReason::AwaitingInput);
        registry.update("s1", |rec| {
            rec.status = SessionStatus::Working;
            rec.pending_input = None;
        });

        pending.publish();
        assert_eq!(
            drained_kinds(&mut events),
            ["updated"],
            "a prompt gone by the publish raises no attention"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn an_agent_exit_on_a_pending_record_is_dropped() {
        let dirs = scratch_dirs("pending-agent-exit");
        let registry = SessionRegistry::new(dirs.clone());
        let mut events = registry.subscribe();
        let pending = registry.insert_pending(record("s1"));

        registry.announce_agent_exited("s1");
        assert!(drained_kinds(&mut events).is_empty(), "the exit is held");

        pending.publish();
        assert_eq!(
            drained_kinds(&mut events),
            ["updated"],
            "no client saw the agent start, so none hears it end"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_discarded_pending_record_sends_its_held_events_nowhere() {
        let dirs = scratch_dirs("pending-discard-held");
        let registry = SessionRegistry::new(dirs.clone());
        let mut events = registry.subscribe();
        let pending = registry.insert_pending(record("s1"));

        raise_prompt(&registry, "s1");
        registry.fan_out_attention("s1".to_owned(), protocol::AttentionReason::AwaitingInput);
        registry.announce_notice("s1", protocol::SessionNoticeKind::WaitingInMain);
        registry.update_then("s1", |_| Some(alert("s1", "held")));

        pending.discard();
        assert!(
            drained_kinds(&mut events).is_empty(),
            "a discarded record's held events go nowhere"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn held_events_replay_in_arrival_order() {
        let dirs = scratch_dirs("pending-order");
        let registry = SessionRegistry::new(dirs.clone());
        let mut events = registry.subscribe();
        let pending = registry.insert_pending(record("s1"));

        registry.announce_notice("s1", protocol::SessionNoticeKind::WaitingInMain);
        registry.update("s1", |rec| rec.status = SessionStatus::Error);
        assert!(drained_kinds(&mut events).is_empty(), "both are held");

        pending.publish();
        assert_eq!(
            drained_kinds(&mut events),
            ["updated", "notice", "attention:Error"],
            "held events follow the first update in the order they arose"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_pending_record_that_stops_replays_its_stopped_attention() {
        let dirs = scratch_dirs("pending-stopped");
        let registry = SessionRegistry::new(dirs.clone());
        let mut events = registry.subscribe();
        let pending = registry.insert_pending(record("s1"));

        registry.update("s1", |rec| rec.status = SessionStatus::Stopped);
        registry.fan_out_attention("s1".to_owned(), protocol::AttentionReason::Stopped);
        assert!(drained_kinds(&mut events).is_empty(), "the stop is held");

        pending.publish();
        assert_eq!(
            drained_kinds(&mut events),
            ["updated", "attention:Stopped"],
            "an exit during the spawn reaches clients after its first update"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn removing_a_never_announced_record_sends_no_removed() {
        let dirs = scratch_dirs("pending-remove");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("listed"));
        let mut events = registry.subscribe();
        let _pending = registry.insert_pending(record("s1"));

        registry.remove("s1");
        assert!(
            drained_kinds(&mut events).is_empty(),
            "no client heard of the record, so none hears it go"
        );

        registry.remove("listed");
        assert_eq!(
            drained_kinds(&mut events),
            ["removed"],
            "an announced record's removal is still sent"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn listing_follows_publish_order_not_start_order() {
        let dirs = scratch_dirs("publish-order");
        let registry = SessionRegistry::new(dirs.clone());
        let mut later_start = record("a");
        later_start.started_at = Utc::now() + chrono::TimeDelta::seconds(60);
        let earlier_start = record("b");

        registry.insert(later_start);
        registry.insert(earlier_start);

        assert_eq!(
            ids(&registry.listed_snapshots()),
            ["a", "b"],
            "the session clients heard of first lists first"
        );
        assert_eq!(ids(&registry.snapshots()), ["a", "b"]);
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn listing_key_increases_when_the_clock_steps_back() {
        let dirs = scratch_dirs("clock-step");
        let registry = SessionRegistry::new(dirs.clone());
        // A recovered key an hour ahead stands for a clock that stepped back
        // since the previous run handed it out.
        let ahead = Utc::now() + chrono::TimeDelta::hours(1);
        let mut recovered = record("z-recovered");
        recovered.listed_at = Some(ahead);

        registry.insert(recovered);
        registry.insert(record("a-fresh"));

        assert_eq!(
            listed_at(&registry, "z-recovered"),
            Some(ahead),
            "a recovered key is kept"
        );
        let fresh = listed_at(&registry, "a-fresh").expect("a publish hands out a key");
        assert!(fresh > ahead, "{fresh} is above the recovered {ahead}");
        assert_eq!(
            ids(&registry.listed_snapshots()),
            ["z-recovered", "a-fresh"]
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[tokio::test]
    async fn old_sidecar_without_listed_at_reads_as_none() {
        use crate::history::test_support::{fake_pty, scratch_dirs};
        let dirs = scratch_dirs("old-sidecar-listing");
        let since = DateTime::from_timestamp(1_700_000_000, 0).expect("a fixed stamp");
        // The fixture's literal JSON has no `listed_at`, as every older
        // sidecar; it started in 2024.
        write_sidecar_with_status(&dirs, "s9", "idle", since);
        let meta = crate::orphan::load_meta(&dirs, "s9").expect("load meta");
        assert_eq!(meta.listed_at, None, "an older sidecar holds no key");

        let registry = SessionRegistry::new(dirs.clone());
        let _fresh = registry.insert_pending(record("s0"));
        let (pty, _exit_tx) = fake_pty();
        let _old = registry.insert_reattached(&meta, pty);

        assert_eq!(
            ids(&registry.snapshots()),
            ["s9", "s0"],
            "a record from an older sidecar lists by its start"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn recovered_sessions_without_a_key_list_in_start_order() {
        let dirs = scratch_dirs("recovered-unkeyed");
        let registry = SessionRegistry::new(dirs.clone());
        let t1 = Utc::now() - chrono::TimeDelta::hours(2);
        let t2 = t1 + chrono::TimeDelta::minutes(5);
        // Two older sidecars, with no key: the earlier start is published
        // last, as a reattach that finished later would be.
        let mut earlier = standalone_meta();
        earlier.session_id = "z-earlier".to_owned();
        earlier.started_at = t1;
        let mut later = standalone_meta();
        later.session_id = "a-later".to_owned();
        later.started_at = t2;

        registry.insert_orphan(&later);
        registry.insert_orphan(&earlier);

        assert_eq!(
            ids(&registry.listed_snapshots()),
            ["z-earlier", "a-later"],
            "a restart over older sidecars lists by start"
        );
        assert_eq!(
            listed_at(&registry, "z-earlier"),
            Some(t1),
            "the key is the start, so nothing new is written to its sidecar"
        );
        assert_eq!(listed_at(&registry, "a-later"), Some(t2));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn recovered_sessions_keep_their_listed_order() {
        let dirs = scratch_dirs("recovered-order");
        let registry = SessionRegistry::new(dirs.clone());
        let t1 = Utc::now() - chrono::TimeDelta::hours(2);
        let t2 = t1 + chrono::TimeDelta::minutes(5);
        let mut second = standalone_meta();
        second.session_id = "a-second".to_owned();
        second.listed_at = Some(t2);
        let mut first = standalone_meta();
        first.session_id = "z-first".to_owned();
        first.listed_at = Some(t1);
        // Started after the other, so start order would list it last.
        first.started_at = second.started_at + chrono::TimeDelta::minutes(1);

        registry.insert_orphan(&second);
        registry.insert_orphan(&first);

        assert_eq!(
            ids(&registry.listed_snapshots()),
            ["z-first", "a-second"],
            "a restart lists in the previous run's order"
        );
        assert_eq!(listed_at(&registry, "z-first"), Some(t1));
        assert_eq!(listed_at(&registry, "a-second"), Some(t2));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn any_status_change_clears_a_held_turn_end() {
        let dirs = scratch_dirs("turn-end-choke");
        let registry = SessionRegistry::new(dirs.clone());
        for status in [
            SessionStatus::Idle,
            SessionStatus::AwaitingInput,
            SessionStatus::Stopped,
            SessionStatus::Error,
        ] {
            let mut rec = record("s1");
            rec.status = SessionStatus::Working;
            rec.turn_end = Some(TurnEnd {
                event_time: 2,
                background: true,
                alert: None,
                held_at: tokio::time::Instant::now(),
            });
            registry.insert(rec);
            registry.update("s1", |rec| rec.pending_input = None);
            let held = |registry: &SessionRegistry| {
                registry
                    .get("s1")
                    .is_some_and(|rec| lock(&rec).turn_end.is_some())
            };
            assert!(held(&registry), "an update that keeps the status keeps it");
            registry.update("s1", |rec| rec.status = status);
            assert!(!held(&registry), "{status:?} left it held");
            registry.remove("s1");
        }
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_deepseek_snapshot_carries_the_provider_chip() {
        let mut rec = record("s1");
        rec.spawn_config = Some(deepseek_config(SessionMode::Interactive));
        let snapshot = rec.snapshot();
        assert_eq!(snapshot.agent, Some(agent_registry::default_agent()));
        let texts: Vec<&str> = snapshot
            .agent_chips
            .iter()
            .map(|chip| chip.text.as_str())
            .collect();
        assert_eq!(texts, ["DeepSeek"], "the chip shows the choice's label");
        assert!(
            snapshot.agent_chips.iter().all(|chip| chip.tip.is_some()),
            "{:?}",
            snapshot.agent_chips
        );
    }

    #[test]
    fn a_record_without_a_spawn_config_shows_no_provider_chip() {
        assert_eq!(record("s1").snapshot().agent_chips, []);
    }

    #[test]
    fn a_shell_snapshot_has_no_agent_and_no_chips() {
        let mut rec = record("s1");
        rec.mode = SessionMode::PlainShell;
        rec.spawn_config = Some(deepseek_config(SessionMode::PlainShell));
        let snapshot = rec.snapshot();
        assert_eq!(snapshot.agent, None);
        assert_eq!(snapshot.agent_chips, []);
    }

    #[test]
    fn push_recent_action_keeps_the_cap_and_drops_the_oldest() {
        let mut rec = record("s1");
        for i in 0..=RECENT_ACTIONS_CAP {
            push_recent_action(&mut rec, format!("action {i}"));
        }
        assert_eq!(
            RECENT_ACTIONS_CAP, 200,
            "the clients' headless log draws 200 rows"
        );
        assert_eq!(rec.recent_actions.len(), RECENT_ACTIONS_CAP);
        assert_eq!(
            rec.recent_actions.first().map(String::as_str),
            Some("action 1"),
            "the oldest went"
        );
        assert_eq!(
            rec.recent_actions.last().map(String::as_str),
            Some("action 200")
        );
    }

    #[test]
    fn replay_snapshot_prefixes_bracketed_paste_when_enabled() {
        let dirs = scratch_dirs("replay-on");
        ScrollbackWriter::new(&dirs, "s1").write(b"history bytes");
        let (data, truncated) = build_replay_snapshot(Some(&dirs), "s1", true);
        assert!(!truncated);
        assert!(
            data.starts_with(b"\x1b[?2004h"),
            "replay must re-assert bracketed paste"
        );
        assert!(data.ends_with(b"history bytes"), "history must survive");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn replay_snapshot_is_unprefixed_when_disabled() {
        let dirs = scratch_dirs("replay-off");
        ScrollbackWriter::new(&dirs, "s1").write(b"history bytes");
        let (data, _) = build_replay_snapshot(Some(&dirs), "s1", false);
        assert_eq!(data, b"history bytes");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn replay_snapshot_without_dirs_is_empty() {
        assert_eq!(build_replay_snapshot(None, "s1", true), (Vec::new(), false));
    }

    #[test]
    fn trim_recent_tail_keeps_last_n_entries() {
        let actions: Vec<String> = (0..20).map(|i| format!("action {i}")).collect();
        let tail = trim_recent_tail(&actions);
        assert_eq!(tail.len(), RECENT_ACTIONS_TAIL_ENTRIES);
        // The newest entries should survive.
        assert_eq!(tail.last().map(String::as_str), Some("action 19"));
    }

    #[test]
    fn trim_recent_tail_drops_under_byte_cap() {
        // Single huge entry: must exceed the cap on its own.
        let huge = "x".repeat(RECENT_ACTIONS_TAIL_BYTE_CAP * 2);
        let actions = vec![huge.clone(), "small".to_string()];
        let tail = trim_recent_tail(&actions);
        // The huge one gets dropped to fit under the byte cap.
        assert_eq!(tail, vec!["small".to_string()]);
    }

    #[test]
    fn trim_recent_tail_empty_input_empty_output() {
        let tail = trim_recent_tail(&[]);
        assert_eq!(tail, [] as [std::string::String; 0]);
    }

    /// The attention reasons `events` holds, draining it.
    fn drained_attention(
        events: &mut broadcast::Receiver<SessionEvent>,
    ) -> Vec<protocol::AttentionReason> {
        let mut reasons = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let SessionEvent::Attention { reason, .. } = event {
                reasons.push(reason);
            }
        }
        reasons
    }

    #[test]
    fn dispatch_link_sets_background_in_the_snapshot_only() {
        use crate::history::test_support::{record, scratch_dirs};
        let dirs = scratch_dirs("dispatch-link");
        let registry = SessionRegistry::new(dirs.clone());
        let mut linked = record("s1", protocol::SessionMode::Interactive);
        linked.conversation_id = Some("c1".to_owned());
        registry.insert(linked);
        let arc = registry.get("s1").expect("s1 is registered");
        assert!(!lock(&arc).snapshot().background, "no run links c1 yet");

        registry.dispatch_links().link("c1");
        let guard = lock(&arc);
        assert!(guard.snapshot().background, "a live run links c1");
        assert!(!guard.background, "the record's own flag is never written");
        drop(guard);

        registry.dispatch_links().unlink("c1");
        assert!(!lock(&arc).snapshot().background, "the run went");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn update_into_error_fans_out_error_attention_once() {
        use crate::history::test_support::{record, scratch_dirs};
        let dirs = scratch_dirs("error-attention");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", protocol::SessionMode::Headless));
        let mut events = registry.subscribe();

        registry.update("s1", |rec| rec.status = SessionStatus::Error);
        assert_eq!(
            drained_attention(&mut events),
            [protocol::AttentionReason::Error]
        );

        registry.update("s1", |rec| rec.status = SessionStatus::Error);
        assert!(drained_attention(&mut events).is_empty(), "already Error");

        registry.update("s1", |rec| rec.status = SessionStatus::Working);
        registry.update("s1", |rec| rec.status = SessionStatus::Error);
        assert_eq!(
            drained_attention(&mut events),
            [protocol::AttentionReason::Error]
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn status_change_stamps_status_since() {
        use crate::history::test_support::{record, scratch_dirs};
        let dirs = scratch_dirs("status-since-stamp");
        let registry = SessionRegistry::new(dirs.clone());
        let before = Utc::now() - chrono::Duration::seconds(60);
        let mut rec = record("s1", SessionMode::Headless);
        rec.status_since = Some(before);
        registry.insert(rec);

        registry.update("s1", |rec| rec.status = SessionStatus::Working);

        let snapshots = registry.snapshots();
        let since = snapshots.first().and_then(|s| s.status_since);
        assert!(
            since.is_some_and(|t| t > before),
            "a status change stamps a fresh time: {since:?}"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn appends_follow_status_changes() {
        use crate::history::test_support::{record, scratch_dirs};
        let dirs = scratch_dirs("activity-appends");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", SessionMode::Headless));
        let key = activity_log::session_key("s1");
        let inserted = registry.snapshots()[0]
            .status_since
            .expect("an insert stamps a status time");

        registry.update("s1", |rec| rec.status = SessionStatus::Working);
        let working_at = registry.snapshots()[0]
            .status_since
            .expect("a status change stamps a fresh time");
        registry.update("s1", |rec| rec.status = SessionStatus::Idle);
        let idle_at = registry.snapshots()[0]
            .status_since
            .expect("a status change stamps a fresh time");
        registry.update("s1", |rec| rec.status = SessionStatus::Idle);

        assert_eq!(
            activity_log::read_lines(&dirs.activity_dir(), &key),
            vec![
                (inserted, SessionStatus::Idle),
                (working_at, SessionStatus::Working),
                (idle_at, SessionStatus::Idle),
            ],
            "one line per status change, stamped as the record was, and none \
             for an update that leaves the status alone"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn same_status_update_keeps_status_since() {
        use crate::history::test_support::{record, scratch_dirs};
        let dirs = scratch_dirs("status-since-keep");
        let registry = SessionRegistry::new(dirs.clone());
        let stamped = DateTime::from_timestamp(1_700_000_000, 0).expect("a fixed stamp");
        let mut rec = record("s1", SessionMode::Headless);
        rec.status = SessionStatus::Working;
        rec.status_since = Some(stamped);
        registry.insert(rec);

        registry.update("s1", |rec| rec.exit_code = Some(0));
        registry.update("s1", |rec| rec.status = SessionStatus::Working);

        let snapshots = registry.snapshots();
        assert_eq!(
            snapshots.first().and_then(|s| s.status_since),
            Some(stamped),
            "an update that leaves the status alone keeps the stamp"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn new_record_has_status_since() {
        use crate::history::test_support::scratch_dirs;
        let dirs = scratch_dirs("status-since-new");
        let registry = SessionRegistry::new(dirs.clone());
        let meta = crate::orphan::meta_from_record(
            "s1".to_string(),
            1,
            "s1".to_string(),
            SessionKind::Standalone,
            SessionMode::Interactive,
            Vec::new(),
            Utc::now(),
            None,
            None,
            Some(agent_registry::default_agent()),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("build meta");
        registry.insert_orphan(&meta);

        let snapshots = registry.snapshots();
        assert_eq!(snapshots.len(), 1);
        assert!(
            snapshots[0].status_since.is_some(),
            "every record-creation path stamps one"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// The `status_seq` of every `SessionUpdated` snapshot `events` holds.
    fn updated_seqs(events: &mut broadcast::Receiver<SessionEvent>) -> Vec<u64> {
        let mut seqs = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let SessionEvent::Updated(snap, _) = event {
                seqs.push(snap.status_seq);
            }
        }
        seqs
    }

    #[test]
    fn status_change_bumps_status_seq() {
        use crate::history::test_support::{record, scratch_dirs};
        let dirs = scratch_dirs("status-seq-bump");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", SessionMode::Headless));
        assert_eq!(
            registry.snapshots()[0].status_seq,
            0,
            "a new record starts at 0"
        );
        let mut events = registry.subscribe();

        registry.update("s1", |rec| rec.status = SessionStatus::Working);
        registry.update("s1", |rec| rec.status = SessionStatus::Working);
        registry.update("s1", |rec| rec.status = SessionStatus::Idle);

        assert_eq!(
            updated_seqs(&mut events),
            vec![1, 1, 2],
            "each status change adds one, in the update that carries it"
        );
        assert_eq!(registry.snapshots()[0].status_seq, 2);
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_background_or_pending_input_write_keeps_status_seq() {
        use crate::history::test_support::{record, scratch_dirs};
        let dirs = scratch_dirs("status-seq-keep");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", SessionMode::Headless));

        registry.update("s1", |rec| rec.background = true);
        registry.update("s1", |rec| {
            rec.pending_input = Some(PendingInput::Permission {
                tool_name: "Bash".to_owned(),
                summary: "cargo build".to_owned(),
            });
        });
        registry.update("s1", |rec| rec.exit_code = Some(0));

        assert_eq!(
            registry.snapshots()[0].status_seq,
            0,
            "only a status change moves the count"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// Reattach `s1` from a sidecar holding `status` and a status count of
    /// 5; answers the restored snapshot's count.
    fn reattached_status_seq(tag: &str, status: &str) -> u64 {
        use crate::history::test_support::{fake_pty, scratch_dirs};
        let dirs = scratch_dirs(tag);
        let since = DateTime::from_timestamp(1_700_000_000, 0).expect("a fixed stamp");
        write_sidecar_with_fields(&dirs, "s1", status, since, r#", "status_seq": 5"#);
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        registry.insert_reattached(&meta, pty).publish();
        let snapshots = registry.snapshots();
        let _ = std::fs::remove_dir_all(&dirs.config);
        assert_eq!(snapshots.len(), 1);
        snapshots[0].status_seq
    }

    #[tokio::test]
    async fn reattach_restores_status_seq() {
        assert_eq!(
            reattached_status_seq("status-seq-restore", "awaiting_input"),
            5,
            "a restored status keeps its count"
        );
    }

    #[tokio::test]
    async fn reattach_coercion_bumps_status_seq() {
        assert_eq!(
            reattached_status_seq("status-seq-coerce", "working"),
            6,
            "a status the reattach turns into Idle is a change"
        );
    }

    /// Write a sidecar for `id` the way a daemon that synced its status
    /// leaves it. The fixture is literal JSON: it pins the on-disk shape
    /// rather than the struct this build happens to serialize.
    fn write_sidecar_with_status(dirs: &Dirs, id: &str, status: &str, since: DateTime<Utc>) {
        write_sidecar_with_fields(dirs, id, status, since, "");
    }

    /// [`write_sidecar_with_status`] with `extra` (comma-led JSON members)
    /// appended to the object.
    fn write_sidecar_with_fields(
        dirs: &Dirs,
        id: &str,
        status: &str,
        since: DateTime<Utc>,
        extra: &str,
    ) {
        let dir = dirs.sessions_dir.join(id);
        std::fs::create_dir_all(&dir).expect("create session dir");
        let since = since.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let json = format!(
            r#"{{"on_disk_version": 2, "session_id": "{id}", "pid": 1234, "label": "{id}",
                "kind": "standalone", "mode": "interactive", "members": [],
                "started_at": "2024-01-01T00:00:00Z",
                "status": "{status}", "status_since": "{since}"{extra}}}"#
        );
        std::fs::write(dir.join("meta.json"), json).expect("write meta.json");
    }

    const PENDING_BASH: &str = r#", "pending_input": {"kind": "permission", "tool_name": "Bash", "summary": "cargo build"}"#;

    /// Reattach `s1` from a sidecar holding `status` and a pending Bash
    /// prompt; answers the restored snapshot's pending input.
    fn reattach_with_pending(tag: &str, status: &str) -> Option<PendingInput> {
        use crate::history::test_support::{fake_pty, scratch_dirs};
        let dirs = scratch_dirs(tag);
        let since = DateTime::from_timestamp(1_700_000_000, 0).expect("a fixed stamp");
        write_sidecar_with_fields(&dirs, "s1", status, since, PENDING_BASH);
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        registry.insert_reattached(&meta, pty).publish();
        let snapshots = registry.snapshots();
        let _ = std::fs::remove_dir_all(&dirs.config);
        assert_eq!(snapshots.len(), 1);
        snapshots[0].pending_input.clone()
    }

    #[tokio::test]
    async fn reattach_restores_pending_input_with_awaiting_input() {
        assert_eq!(
            reattach_with_pending("reattach-pending-awaiting", "awaiting_input"),
            Some(PendingInput::Permission {
                tool_name: "Bash".to_owned(),
                summary: "cargo build".to_owned(),
            }),
            "a restored prompt keeps what it was asking"
        );
    }

    #[tokio::test]
    async fn reattach_drops_pending_input_when_not_awaiting_input() {
        for status in ["idle", "working"] {
            assert_eq!(
                reattach_with_pending(&format!("reattach-pending-{status}"), status),
                None,
                "a {status} session restores no prompt"
            );
        }
    }

    /// The exit watcher's history write must land before the `Stopped` update
    /// reaches clients: a client that reacts to that update by discarding the
    /// session writes its own `StoppedByUser` entry, and only the first write
    /// survives. The test parks the history write on the write lock and
    /// waits for the writer to reach it: no `Stopped` update is out while it
    /// waits, and the entry is on disk once the update is observed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[expect(
        clippy::await_holding_lock,
        reason = "holding the history write lock across the wait is this test's mechanism: \
                  it parks the writer so the check cannot race the write it is looking for"
    )]
    async fn exit_end_is_recorded_before_stopped_broadcast() {
        use crate::history::test_support::{
            fake_pty, hold_history_write_lock, insert_live, record, scratch_dirs, wait_for_entry,
            wait_for_writer_at_lock, writers_at_lock,
        };
        use crate::pty::PtyExit;
        use protocol::SessionEnd;
        use tokio::sync::broadcast::error::TryRecvError;

        let dirs = scratch_dirs("exit-end-before-broadcast");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        let mut events = registry.subscribe();

        let guard = hold_history_write_lock();
        let seen = writers_at_lock();
        let _ = exit_tx.send(PtyExit::Code(0));
        wait_for_writer_at_lock(seen).await;
        loop {
            match events.try_recv() {
                Ok(SessionEvent::Updated(snap, _)) => assert_ne!(
                    snap.status,
                    SessionStatus::Stopped,
                    "no Stopped update reaches clients while the history write is parked"
                ),
                Ok(_) => {}
                Err(err) => {
                    assert_eq!(err, TryRecvError::Empty, "the session-event stream failed");
                    break;
                }
            }
        }
        drop(guard);

        tokio::time::timeout(HANG_GUARD, next_stopped(&mut events))
            .await
            .expect("hung: no Stopped update after the exit");
        let entry = crate::history::read_one(&dirs, "s1")
            .expect("the history entry exists when the Stopped update is observed");
        assert_eq!(entry.end, SessionEnd::Exited { code: 0 });
        let entry = wait_for_entry(&dirs, "s1").await;
        assert_eq!(entry.end, SessionEnd::Exited { code: 0 });
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// Wait for the next update that reports the session `Stopped`.
    async fn next_stopped(events: &mut broadcast::Receiver<SessionEvent>) {
        loop {
            match events.recv().await {
                Ok(SessionEvent::Updated(snap, _)) if snap.status == SessionStatus::Stopped => {
                    return;
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
            }
        }
    }

    /// A session that exits while a hook prompt is pending stops with no
    /// prompt left on it: a stopped session has nothing to answer.
    #[tokio::test]
    async fn an_exited_session_drops_its_pending_input() {
        use crate::history::test_support::{fake_pty, insert_live, record, scratch_dirs};
        use crate::pty::PtyExit;

        let dirs = scratch_dirs("exit-drops-pending");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, exit_tx) = fake_pty();
        let mut rec = record("s1", SessionMode::Interactive);
        rec.status = SessionStatus::AwaitingInput;
        rec.pending_input = Some(PendingInput::Permission {
            tool_name: "Bash".to_owned(),
            summary: "cargo build".to_owned(),
        });
        rec.hook_driven = true;
        rec.background = true;
        insert_live(&registry, &dirs, rec, &pty);
        let mut events = registry.subscribe();

        exit_tx.send(PtyExit::Code(0)).expect("report the exit");
        tokio::time::timeout(HANG_GUARD, next_stopped(&mut events))
            .await
            .expect("hung: no Stopped update after the exit");

        let rec = registry.get("s1").expect("the session is still listed");
        let record = crate::sync::lock(&rec);
        assert_eq!(record.status, SessionStatus::Stopped);
        assert_eq!(record.pending_input, None, "the prompt left with the exit");
        assert!(!record.background, "no background work outlives the exit");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A Stop claims the session (status stopped, pty taken) before the
    /// kill; the child's exit that follows is the kill's, so it sets no exit
    /// code and asks for no attention.
    #[tokio::test]
    async fn a_user_stop_sends_no_attention_and_no_exit_code() {
        use crate::history::test_support::{
            fake_pty, insert_live, record, scratch_dirs, sidecar_gone, write_meta_for,
        };
        use crate::pty::PtyExit;

        let dirs = scratch_dirs("user-stop-quiet");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        write_meta_for(&dirs, "s1");
        let mut events = registry.subscribe();
        registry.update("s1", |rec| {
            rec.status = SessionStatus::Stopped;
            rec.pty = None;
        });

        exit_tx.send(PtyExit::Code(1)).expect("report the exit");
        sidecar_gone(&dirs, "s1").await;

        assert!(
            !drained_attention(&mut events).contains(&protocol::AttentionReason::Stopped),
            "a user stop asks for no attention"
        );
        let rec = registry.get("s1").expect("the session is still listed");
        assert_eq!(crate::sync::lock(&rec).exit_code, None);
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A child that exits on its own still reports its code and asks for
    /// attention.
    #[tokio::test]
    async fn a_self_exit_still_reports_its_code() {
        use crate::history::test_support::{
            fake_pty, insert_live, record, scratch_dirs, sidecar_gone, write_meta_for,
        };
        use crate::pty::PtyExit;

        let dirs = scratch_dirs("self-exit-reports");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        write_meta_for(&dirs, "s1");
        let mut events = registry.subscribe();

        exit_tx.send(PtyExit::Code(1)).expect("report the exit");
        sidecar_gone(&dirs, "s1").await;

        assert!(
            drained_attention(&mut events).contains(&protocol::AttentionReason::Stopped),
            "a self-exit asks for attention"
        );
        let rec = registry.get("s1").expect("the session is still listed");
        assert_eq!(crate::sync::lock(&rec).exit_code, Some(1));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A session that ends while the host shuts down is kept for the next
    /// start: no history entry, so that start records the loss itself and
    /// auto-resumes the session, as it does after a reboot.
    #[tokio::test]
    async fn an_exit_during_host_shutdown_keeps_the_sidecar_and_writes_no_entry() {
        use crate::history::STATUS_CONTROL_C_EXIT;
        use crate::history::test_support::{
            fake_pty, insert_live, record, scratch_dirs, write_meta_for,
        };
        use crate::pty::PtyExit;

        let dirs = scratch_dirs("shutdown-keeps-sidecar");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        write_meta_for(&dirs, "s1");

        handle_exit_with(
            &registry,
            "s1",
            PtyExit::Code(STATUS_CONTROL_C_EXIT),
            Some(&dirs),
            true,
        );

        assert!(
            crate::orphan::load_meta(&dirs, "s1").is_ok(),
            "the sidecar is kept for the next start"
        );
        assert!(
            crate::history::read_one(&dirs, "s1").is_none(),
            "the next start records the loss, not this exit"
        );
        let rec = registry.get("s1").expect("the session is still listed");
        let rec = crate::sync::lock(&rec);
        assert!(rec.is_abandoned, "the session is left abandoned");
        assert_eq!(rec.exit_code, None, "a shutdown exit carries no code");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A tracer lost while the host shuts down is the same loss: no entry,
    /// so the next start records it and auto-resumes the session.
    #[tokio::test]
    async fn a_lost_tracer_during_host_shutdown_writes_no_entry() {
        use crate::history::test_support::{
            fake_pty, insert_live, record, scratch_dirs, write_meta_for,
        };
        use crate::pty::PtyExit;

        let dirs = scratch_dirs("shutdown-lost-tracer");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        write_meta_for(&dirs, "s1");

        handle_exit_with(&registry, "s1", PtyExit::TracerLost, Some(&dirs), true);

        assert!(
            crate::orphan::load_meta(&dirs, "s1").is_ok(),
            "the sidecar is kept for the next start"
        );
        assert!(
            crate::history::read_one(&dirs, "s1").is_none(),
            "the next start records the loss, not this exit"
        );
        let rec = registry.get("s1").expect("the session is still listed");
        let rec = crate::sync::lock(&rec);
        assert!(rec.is_abandoned, "the session is left abandoned");
        assert_eq!(rec.exit_code, None, "a lost tracer carries no code");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// The kept session still gets the final look a recorded end takes: a
    /// conversation it created since the last poll reaches its sidecar, and
    /// its discovery waiter is deregistered.
    #[tokio::test]
    async fn a_shutdown_exit_takes_a_final_look_for_the_conversation() {
        use crate::conversations::discovery::{self, Baseline, Waiter};
        use crate::history::test_support::{
            fake_pty, insert_live, record, scratch_dirs, write_meta_for,
        };
        use crate::pty::PtyExit;

        let agent: &'static agent_api::test_agent::TestAgent = Box::leak(Box::new(
            agent_api::test_agent::TestAgent::new(agent_api::ConversationPlan::DiscoverAfterLaunch),
        ));
        let folder = r"D:\shutdown-final-look";
        let baseline = Baseline {
            ids: std::collections::HashSet::new(),
            plugin: agent,
            rows: agent_api::ResolvedRows::default(),
            folder: std::path::PathBuf::from(folder),
            launched_at: Utc::now() - chrono::TimeDelta::minutes(1),
        };
        let dirs = scratch_dirs("shutdown-final-look");
        let registry = SessionRegistry::new(dirs.clone());
        discovery::register(&registry, Waiter::new("s1".to_owned(), baseline));
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        write_meta_for(&dirs, "s1");
        // The conversation the session created since discovery's last poll.
        agent.set_found(
            folder,
            vec![agent_api::FoundConversation {
                id: "c-shutdown".to_owned(),
                last_active: Utc::now(),
                title: None,
            }],
        );

        handle_exit_with(&registry, "s1", PtyExit::TracerLost, Some(&dirs), true);

        let meta = crate::orphan::load_meta(&dirs, "s1").expect("the sidecar is kept");
        assert_eq!(
            meta.conversation_id.as_deref(),
            Some("c-shutdown"),
            "the final look found the conversation the last poll missed"
        );
        assert!(
            registry.discovery().waiter("s1").is_none(),
            "the waiter is deregistered"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// With no shutdown under way the exit is recorded and its sidecar
    /// deleted as before, whatever the code: a Ctrl-C status while the OS
    /// runs is a session the user ended, not one to resume.
    #[tokio::test]
    async fn an_exit_with_no_host_shutdown_is_an_ordinary_exit() {
        use crate::history::STATUS_CONTROL_C_EXIT;
        use crate::history::test_support::{
            fake_pty, insert_live, record, scratch_dirs, sidecar_gone, write_meta_for,
        };
        use crate::pty::PtyExit;
        use protocol::SessionEnd;

        let dirs = scratch_dirs("no-shutdown-ordinary-exit");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        write_meta_for(&dirs, "s1");
        let mut events = registry.subscribe();

        handle_exit_with(
            &registry,
            "s1",
            PtyExit::Code(STATUS_CONTROL_C_EXIT),
            Some(&dirs),
            false,
        );

        let entry = crate::history::read_one(&dirs, "s1").expect("the exit is recorded");
        assert_eq!(
            entry.end,
            SessionEnd::Exited {
                code: STATUS_CONTROL_C_EXIT
            }
        );
        // An ordinary exit drops its sidecar.
        sidecar_gone(&dirs, "s1").await;
        assert!(
            drained_attention(&mut events).contains(&protocol::AttentionReason::Stopped),
            "an ordinary exit asks for attention"
        );
        let rec = registry.get("s1").expect("the session is still listed");
        let rec = crate::sync::lock(&rec);
        assert!(!rec.is_abandoned, "nothing is left to resume");
        assert_eq!(rec.exit_code, Some(STATUS_CONTROL_C_EXIT));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A Stop records its own entry and claims the session (status stopped,
    /// pty taken) before the kill; the exit that follows during a shutdown
    /// is the kill's, so the stop stays a stop and is never left abandoned
    /// to resume.
    #[tokio::test]
    async fn a_user_stop_during_host_shutdown_stays_a_stop() {
        use crate::history::test_support::{
            fake_pty, insert_live, record, scratch_dirs, sidecar_gone, write_meta_for,
        };
        use crate::pty::PtyExit;
        use protocol::SessionEnd;

        let dirs = scratch_dirs("shutdown-user-stop");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        write_meta_for(&dirs, "s1");
        // What `stop_session` writes before the kill, so it wins over the
        // exit watcher's later end for the same session.
        crate::history::record_session_end(&registry, &dirs, "s1", SessionEnd::StoppedByUser);
        registry.update("s1", |rec| {
            rec.status = SessionStatus::Stopped;
            rec.pty = None;
        });

        handle_exit_with(&registry, "s1", PtyExit::Code(1), Some(&dirs), true);

        // A stop during a shutdown still drops its sidecar.
        sidecar_gone(&dirs, "s1").await;
        let entry = crate::history::read_one(&dirs, "s1").expect("the stop is recorded");
        assert_eq!(
            entry.end,
            SessionEnd::StoppedByUser,
            "the user's stop stays the recorded end"
        );
        let rec = registry.get("s1").expect("the session is still listed");
        let rec = crate::sync::lock(&rec);
        assert!(!rec.is_abandoned, "a stop leaves nothing to resume");
        assert_eq!(rec.exit_code, None, "a stop sets no exit code");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// Every chunk the reader sent before the exit is in scrollback by the
    /// time the session reads `Stopped`. The chunks and the exit go out
    /// without yielding, so on this current-thread runtime nothing else runs
    /// until the test drives it; more chunks than tokio's cooperative budget
    /// of 128 make a lifecycle task that yields mid-queue show.
    #[tokio::test]
    async fn no_output_trails_the_exit() {
        use crate::history::test_support::{fake_pty, insert_live, record, scratch_dirs};
        use crate::pty::PtyExit;
        const SENT: usize = 200;
        let dirs = scratch_dirs("no-output-trails-exit");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        let mut expected = Vec::new();
        tokio::task::unconstrained(async {
            for seq in 0..SENT {
                let chunk = format!("<{seq}>").into_bytes();
                expected.extend_from_slice(&chunk);
                exit_tx.chunk(chunk).await;
            }
            exit_tx.finish(PtyExit::Code(0)).await;
        })
        .await;

        let stopped = || {
            registry
                .get("s1")
                .is_some_and(|rec| crate::sync::lock(&rec).status == SessionStatus::Stopped)
        };
        let mut yields = 0_u32;
        while !stopped() {
            assert!(yields < 1_000_000, "hung: the exit was never handled");
            tokio::task::yield_now().await;
            yields += 1;
        }
        let (persisted, _) = scrollback::load(&dirs, "s1");
        let _ = std::fs::remove_dir_all(&dirs.config);
        assert_eq!(
            String::from_utf8_lossy(&persisted),
            String::from_utf8_lossy(&expected),
            "the scrollback when the session first reads Stopped"
        );
    }

    /// A reader that ends without reporting an exit leaves the session
    /// abandoned, and the exit is handled once: one `Error` attention.
    #[tokio::test]
    async fn a_reader_that_ends_without_an_exit_abandons_the_session_once() {
        use crate::history::test_support::{
            fake_pty, insert_live, record, scratch_dirs, write_meta_for,
        };
        let dirs = scratch_dirs("reader-ends-without-exit");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        write_meta_for(&dirs, "s1");
        let mut events = registry.subscribe();

        drop(exit_tx);
        let abandoned = || {
            registry
                .get("s1")
                .is_some_and(|rec| crate::sync::lock(&rec).is_abandoned)
        };
        let mut waits = 0_u32;
        while !abandoned() {
            assert!(waits < 30_000, "hung: the session was never abandoned");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            waits += 1;
        }
        // The update and its attention go out in one poll with no await
        // between them, so every attention is out once the update shows.
        let reasons = drained_attention(&mut events);
        let _ = std::fs::remove_dir_all(&dirs.config);
        assert_eq!(reasons, vec![protocol::AttentionReason::Error]);
    }

    /// Every status change must reach the sidecar, in the same read-modify-
    /// write that carries the recent-actions tail.
    #[tokio::test]
    async fn status_change_is_synced_to_sidecar() {
        use crate::history::test_support::{
            fake_pty, insert_live, record, scratch_dirs, write_meta_for,
        };
        let dirs = scratch_dirs("status-synced-to-sidecar");
        write_meta_for(&dirs, "s1");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );

        registry.update("s1", |rec| rec.status = SessionStatus::AwaitingInput);
        let stamped = registry
            .snapshots()
            .first()
            .and_then(|s| s.status_since)
            .expect("a status change stamps one");
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        assert_eq!(meta.status, Some(SessionStatus::AwaitingInput));
        assert_eq!(meta.status_since, Some(stamped));

        registry.update("s1", |rec| rec.exit_code = Some(0));
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        assert_eq!(
            meta.status_since,
            Some(stamped),
            "an update that leaves the status alone leaves the stored stamp alone"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A title, cwd, rename or appearance change and a status change each
    /// reach the sidecar through the one record sync, so neither can put back
    /// a stale copy of the other's field: the sidecar ends holding the latest
    /// status and stamp alongside the latest title, cwd, labels and look.
    #[test]
    fn title_and_status_updates_both_reach_the_sidecar() {
        use crate::history::test_support::{record, scratch_dirs, write_meta_for};
        let dirs = scratch_dirs("sidecar-title-and-status");
        write_meta_for(&dirs, "s1");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", SessionMode::Interactive));

        registry.update("s1", |rec| rec.status = SessionStatus::AwaitingInput);
        registry.update("s1", |rec| rec.terminal_title = Some("build".to_string()));
        registry.update("s1", |rec| rec.current_cwd = Some("C:\\work".to_string()));
        registry.update("s1", |rec| {
            rec.user_label = Some("mine".to_string());
            rec.label = "mine".to_string();
        });
        registry.update("s1", |rec| {
            rec.appearance.accent_color = Some("#38bdf8".to_string());
        });

        let snap = registry.snapshots().pop().expect("the session");
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        assert_eq!(meta.status, Some(SessionStatus::AwaitingInput));
        assert_eq!(meta.status_since, snap.status_since);
        assert_eq!(meta.terminal_title.as_deref(), Some("build"));
        assert_eq!(meta.current_cwd.as_deref(), Some("C:\\work"));
        assert_eq!(meta.user_label.as_deref(), Some("mine"));
        assert_eq!(meta.label, "mine");
        assert_eq!(meta.appearance.accent_color.as_deref(), Some("#38bdf8"));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// The title of spinner frame `frame`.
    fn spinner_title(frame: u32) -> String {
        let glyph = char::from_u32(0x2800 + frame).expect("a braille glyph");
        format!("{glyph} Fix it")
    }

    #[test]
    fn a_run_of_title_frames_writes_the_sidecar_once() {
        use crate::history::test_support::{record, scratch_dirs, write_meta_for};
        let dirs = scratch_dirs("sidecar-title-frames");
        write_meta_for(&dirs, "s1");
        let registry = SessionRegistry::new(dirs.clone());
        let mut working = record("s1", SessionMode::Interactive);
        working.status = SessionStatus::Working;
        registry.insert(working);
        let mut events = registry.subscribe();

        let mut stored = std::collections::BTreeSet::new();
        for frame in 1..=20 {
            let title = spinner_title(frame);
            registry.update("s1", |rec| rec.terminal_title = Some(title.clone()));
            let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
            stored.insert(meta.terminal_title);
            let sent =
                std::iter::from_fn(|| events.try_recv().ok()).find_map(|event| match event {
                    SessionEvent::Updated(snapshot, _) => Some(snapshot.terminal_title),
                    _ => None,
                });
            assert_eq!(sent, Some(Some(title)), "frame {frame} reaches the clients");
        }
        assert_eq!(
            stored.into_iter().collect::<Vec<_>>(),
            [Some(spinner_title(1))]
        );

        let idle = "\u{2733} Fix it";
        registry.update("s1", |rec| rec.terminal_title = Some(idle.to_owned()));
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        assert_eq!(meta.terminal_title.as_deref(), Some(idle));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_status_change_after_skipped_frames_writes_the_newest_title() {
        use crate::history::test_support::{record, scratch_dirs, write_meta_for};
        let dirs = scratch_dirs("sidecar-frames-then-status");
        write_meta_for(&dirs, "s1");
        let registry = SessionRegistry::new(dirs.clone());
        let mut working = record("s1", SessionMode::Interactive);
        working.status = SessionStatus::Working;
        registry.insert(working);

        for frame in 1..=3 {
            registry.update("s1", |rec| rec.terminal_title = Some(spinner_title(frame)));
        }
        registry.update("s1", |rec| rec.status = SessionStatus::AwaitingInput);

        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        assert_eq!(meta.status, Some(SessionStatus::AwaitingInput));
        assert_eq!(meta.terminal_title, Some(spinner_title(3)));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A standalone interactive session's sidecar.
    fn standalone_meta() -> OrphanMeta {
        crate::orphan::meta_from_record(
            "s1".to_string(),
            1,
            "s1".to_string(),
            SessionKind::Standalone,
            SessionMode::Interactive,
            Vec::new(),
            Utc::now(),
            None,
            None,
            Some(agent_registry::default_agent()),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("build meta")
    }

    #[test]
    fn an_excluded_record_snapshot_carries_the_busy_flag() {
        let mut rec = record("s1");
        assert!(!rec.snapshot().busy_excluded, "a record starts counted");
        rec.busy_excluded = true;
        assert!(rec.snapshot().busy_excluded);
    }

    #[test]
    fn an_idle_snapshot_with_background_work_is_labelled_background() {
        use crate::history::test_support::fake_pty;
        let (pty, _exit) = fake_pty();
        let mut rec = record("s1");
        rec.pty = Some(pty);
        assert_eq!(rec.snapshot().status_label, protocol::StatusLabel::Idle);
        rec.background = true;
        assert_eq!(
            rec.snapshot().status_label,
            protocol::StatusLabel::Background
        );
    }

    #[test]
    fn a_record_with_subagents_snapshots_them_and_its_sidecar_carries_none() {
        use crate::history::test_support::{record, scratch_dirs, write_meta_for};
        let dirs = scratch_dirs("sidecar-subagents");
        write_meta_for(&dirs, "s1");
        let list = vec![
            SubagentSnapshot {
                agent_id: "a1".to_owned(),
                depth: 1,
                state: protocol::AgentState::Running,
                ..SubagentSnapshot::default()
            },
            SubagentSnapshot {
                agent_id: "a2".to_owned(),
                parent_agent_id: Some("a1".to_owned()),
                depth: 2,
                ..SubagentSnapshot::default()
            },
        ];
        let mut rec = record("s1", SessionMode::Interactive);
        rec.subagents.clone_from(&list);
        assert_eq!(
            rec.snapshot().subagents,
            list,
            "the snapshot carries the list"
        );

        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(rec);
        registry.sync_sidecar("s1");
        let path = dirs.sessions_dir.join("s1").join("meta.json");
        let bytes = std::fs::read(&path).expect("read the sidecar");
        let sidecar: serde_json::Value = serde_json::from_slice(&bytes).expect("a JSON sidecar");
        assert!(
            sidecar.get("subagents").is_none(),
            "the sidecar carries no list: {sidecar}"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn setting_busy_excluded_on_the_record_reaches_the_sidecar() {
        use crate::history::test_support::{record, scratch_dirs, write_meta_for};
        let dirs = scratch_dirs("sidecar-busy-excluded");
        write_meta_for(&dirs, "s1");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", SessionMode::Interactive));

        registry.update("s1", |rec| rec.busy_excluded = true);
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        assert!(meta.busy_excluded, "the flag is mirrored into the sidecar");

        registry.update("s1", |rec| rec.busy_excluded = false);
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        assert!(!meta.busy_excluded, "clearing it is mirrored too");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A sidecar for `s1` whose session does not count as busy.
    fn excluded_meta() -> OrphanMeta {
        let mut meta = standalone_meta();
        meta.busy_excluded = true;
        meta
    }

    fn assert_keeps_busy_excluded(registry: &SessionRegistry) {
        let arc = registry.get("s1").expect("the inserted session");
        assert!(lock(&arc).busy_excluded, "the sidecar's flag is restored");
    }

    #[tokio::test]
    async fn resumed_from_survives_each_insert() {
        type Insert = fn(&SessionRegistry, &OrphanMeta);
        use crate::history::test_support::{fake_pty, scratch_dirs};
        let dirs = scratch_dirs("resumed-from-inserts");
        let lineage = vec!["older".to_string(), "newer".to_string()];
        let mut meta = standalone_meta();
        meta.resumed_from.clone_from(&lineage);
        crate::orphan::write_meta(&dirs, &meta).expect("write the sidecar");
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load the sidecar");

        let inserted: [(&str, Insert); 3] = [
            ("orphan", |registry, meta| registry.insert_orphan(meta)),
            ("abandoned", |registry, meta| {
                registry.insert_abandoned(meta);
            }),
            ("reattached", |registry, meta| {
                let (pty, _exit) = fake_pty();
                registry.insert_reattached(meta, pty).publish();
            }),
        ];
        for (name, insert) in inserted {
            let registry = SessionRegistry::new(dirs.clone());
            insert(&registry, &meta);
            let snapshots = registry.snapshots();
            assert_eq!(snapshots[0].resumed_from, lineage, "the {name} insert");
        }
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[tokio::test]
    async fn background_copies_survive_each_insert() {
        use crate::history::test_support::{fake_pty, scratch_dirs};
        let dirs = scratch_dirs("background-copies-inserts");
        let copies = vec!["copy-1".to_string(), "copy-2".to_string()];
        let mut meta = standalone_meta();
        meta.background_copies.clone_from(&copies);
        let of = |registry: &SessionRegistry| {
            let arc = registry.get("s1").expect("the inserted session");
            lock(&arc).background_copies.clone()
        };

        let orphan = SessionRegistry::new(dirs.clone());
        orphan.insert_orphan(&meta);
        assert_eq!(of(&orphan), copies, "the orphan insert");
        let abandoned = SessionRegistry::new(dirs.clone());
        abandoned.insert_abandoned(&meta);
        assert_eq!(of(&abandoned), copies, "the abandoned insert");
        let reattached = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        reattached.insert_reattached(&meta, pty).publish();
        assert_eq!(of(&reattached), copies, "the reattached insert");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_sidecar_sync_keeps_resumed_from() {
        use crate::history::test_support::{record, scratch_dirs, write_meta_for};
        let dirs = scratch_dirs("sidecar-resumed-from");
        write_meta_for(&dirs, "s1");
        let bare = std::fs::read_to_string(dirs.sessions_dir.join("s1").join("meta.json"))
            .expect("read the sidecar");
        assert!(!bare.contains("resumed_from"), "absent when empty: {bare}");
        let mut meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        meta.resumed_from = vec!["older".to_string()];
        crate::orphan::write_meta(&dirs, &meta).expect("write the sidecar");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", SessionMode::Interactive));

        registry.update("s1", |rec| rec.busy_excluded = true);

        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        assert!(meta.busy_excluded, "the sync rewrote the sidecar");
        assert_eq!(meta.resumed_from, ["older"], "and kept the lineage");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_sidecar_sync_keeps_start_sha() {
        use crate::history::test_support::{record, scratch_dirs, write_meta_for};
        let dirs = scratch_dirs("sidecar-start-sha");
        write_meta_for(&dirs, "s1");
        let mut meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        meta.members = vec![protocol::SessionMember {
            repo_id: "r1".to_owned(),
            repo_name: "App".to_owned(),
            branch: "main".to_owned(),
            worktree_path: r"X:\wt\app".to_owned(),
            start_sha: Some("0123abcd".to_owned()),
        }];
        crate::orphan::write_meta(&dirs, &meta).expect("write the sidecar");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", SessionMode::Interactive));

        registry.update("s1", |rec| rec.busy_excluded = true);

        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        assert!(meta.busy_excluded, "the sync rewrote the sidecar");
        assert_eq!(
            meta.members[0].start_sha.as_deref(),
            Some("0123abcd"),
            "and kept the member's start sha"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn abandoned_insert_keeps_busy_excluded() {
        use crate::history::test_support::scratch_dirs;
        let dirs = scratch_dirs("abandoned-busy-excluded");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert_abandoned(&excluded_meta());
        assert_keeps_busy_excluded(&registry);
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn orphan_insert_keeps_busy_excluded() {
        use crate::history::test_support::scratch_dirs;
        let dirs = scratch_dirs("orphan-busy-excluded");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert_orphan(&excluded_meta());
        assert_keeps_busy_excluded(&registry);
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[tokio::test]
    async fn reattached_insert_keeps_busy_excluded() {
        use crate::history::test_support::{fake_pty, scratch_dirs};
        let dirs = scratch_dirs("reattached-busy-excluded");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        registry.insert_reattached(&excluded_meta(), pty).publish();
        assert_keeps_busy_excluded(&registry);
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A plain shell record whose program is the shell `pwsh`.
    fn pwsh_shell(id: &str) -> SessionRecord {
        let mut rec = crate::history::test_support::record(id, protocol::SessionMode::PlainShell);
        rec.program_name = Some("pwsh".to_owned());
        rec
    }

    fn agent_tag() -> String {
        agent_registry::plugin(&default_agent())
            .expect("the default agent is registered")
            .descriptor()
            .tag
            .clone()
    }

    /// A plain shell the screen saw an agent in reports an interactive agent
    /// session, its leaf naming the agent.
    #[test]
    fn promoted_shell_snapshot_reports_interactive_with_agent() {
        let mut rec = pwsh_shell("s1");
        assert_eq!(rec.agent_shown_in_plain_shell(), ShownAgent::Promoted);
        assert!(rec.agent_in_shell);
        assert_eq!(rec.shell_label.as_deref(), Some("pwsh"));
        assert_eq!(rec.hook_agent, Some(default_agent()));
        assert_eq!(
            rec.mode,
            SessionMode::PlainShell,
            "the record stays a shell"
        );
        let snap = rec.snapshot();
        assert_eq!(snap.mode, SessionMode::Interactive);
        assert_eq!(snap.agent, Some(default_agent()));
        assert_eq!(snap.program_name, Some(agent_tag()));
    }

    /// A plain shell no agent was seen in reports a plain shell with no agent.
    #[test]
    fn plain_shell_snapshot_without_promotion_is_unchanged() {
        let rec = pwsh_shell("s1");
        let snap = rec.snapshot();
        assert_eq!(snap.mode, SessionMode::PlainShell);
        assert_eq!(snap.agent, None);
        assert_eq!(
            snap.agent_chips.len(),
            0,
            "a plain shell shows no agent chips"
        );
        assert_eq!(snap.program_name.as_deref(), Some("pwsh"));
    }

    /// The history entry of a promoted shell records the plain shell its
    /// record still is.
    #[test]
    fn history_entry_of_promoted_shell_stays_plain() {
        let mut rec = pwsh_shell("s1");
        rec.agent_shown_in_plain_shell();
        let entry = crate::history::entry_from_record(
            &rec,
            protocol::SessionEnd::Exited { code: 0 },
            Utc::now(),
        );
        assert_eq!(entry.mode, SessionMode::PlainShell);
        assert_eq!(entry.agent, None);
    }

    /// A recovered shell reloaded from its sidecar, through every insert a
    /// restart uses, keeps the agent its hooks map with.
    #[tokio::test]
    async fn a_reloaded_shell_sidecar_keeps_its_hook_agent() {
        use crate::history::test_support::{fake_pty, scratch_dirs};
        let dirs = scratch_dirs("reloaded-shell-hook-agent");
        let mut meta = standalone_meta();
        meta.mode = SessionMode::PlainShell;
        meta.hook_agent = Some(agent_registry::default_agent());
        let hook_agent_of = |registry: &SessionRegistry| {
            let arc = registry.get("s1").expect("the inserted session");
            let record = lock(&arc);
            (record.hook_agent.clone(), record.hook_plugin_agent())
        };
        let expected = (
            Some(agent_registry::default_agent()),
            Some(agent_registry::default_agent()),
        );

        let orphan = SessionRegistry::new(dirs.clone());
        orphan.insert_orphan(&meta);
        assert_eq!(hook_agent_of(&orphan), expected, "orphan insert");
        let abandoned = SessionRegistry::new(dirs.clone());
        abandoned.insert_abandoned(&meta);
        assert_eq!(hook_agent_of(&abandoned), expected, "abandoned insert");
        let reattached = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        reattached.insert_reattached(&meta, pty).publish();
        assert_eq!(hook_agent_of(&reattached), expected, "reattached insert");

        meta.hook_agent = None;
        let without = SessionRegistry::new(dirs.clone());
        without.insert_orphan(&meta);
        assert_eq!(
            hook_agent_of(&without),
            (None, None),
            "a shell sidecar without one maps no hook event"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A recovered shell reloaded from its sidecar, through every insert a
    /// restart uses, keeps the options its hooks map with.
    #[tokio::test]
    async fn a_reloaded_shell_sidecar_keeps_its_hook_options() {
        use crate::history::test_support::{fake_pty, scratch_dirs};
        let dirs = scratch_dirs("reloaded-shell-hook-options");
        let mut meta = standalone_meta();
        meta.mode = SessionMode::PlainShell;
        meta.hook_agent = Some(agent_registry::default_agent());
        meta.hook_options = protocol::OptionValues::from([(
            "mode".to_owned(),
            protocol::OptionValue::Text("fast".to_owned()),
        )]);
        let hook_options_of = |registry: &SessionRegistry| {
            let arc = registry.get("s1").expect("the inserted session");
            let record = lock(&arc);
            record.hook_options.clone()
        };
        let expected = meta.hook_options.clone();

        let orphan = SessionRegistry::new(dirs.clone());
        orphan.insert_orphan(&meta);
        assert_eq!(hook_options_of(&orphan), expected, "orphan insert");
        let abandoned = SessionRegistry::new(dirs.clone());
        abandoned.insert_abandoned(&meta);
        assert_eq!(hook_options_of(&abandoned), expected, "abandoned insert");
        let reattached = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        reattached.insert_reattached(&meta, pty).publish();
        assert_eq!(hook_options_of(&reattached), expected, "reattached insert");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A model's ring line `text`, covering reports up to `at`.
    fn ring_line(text: &str, at: DateTime<Utc>) -> protocol::SummaryLine {
        protocol::SummaryLine {
            text: text.to_owned(),
            at,
            source: protocol::SummarySource::Model,
            provisional: false,
        }
    }

    /// A saved summary whose ring holds two recent lines, newest first.
    fn saved_summary() -> protocol::SessionSummary {
        let now = Utc::now();
        protocol::SessionSummary {
            kind: Some(protocol::AlertKind::NeedsAnswer),
            headline: "Asks which branch".to_owned(),
            lines: vec![
                ring_line("newer", now - chrono::TimeDelta::minutes(1)),
                ring_line("older", now - chrono::TimeDelta::minutes(5)),
            ],
            updated_at: now,
            source: protocol::SummarySource::Model,
        }
    }

    /// Dirs holding `standalone_meta`'s sidecar and `summary` as its
    /// `summary.json`.
    fn dirs_with_summary(tag: &str, summary: &protocol::SessionSummary) -> Dirs {
        let dirs = crate::history::test_support::scratch_dirs(tag);
        crate::orphan::write_meta(&dirs, &standalone_meta()).expect("write meta");
        crate::orphan::write_summary(&dirs, "s1", summary).expect("write summary");
        dirs
    }

    fn summary_of(registry: &SessionRegistry) -> Option<protocol::SessionSummary> {
        let arc = registry.get("s1").expect("the inserted session");
        lock(&arc).summary.clone()
    }

    #[test]
    fn the_ring_keeps_twelve_lines_and_two_hours_newest_first() {
        let mut rec = record("s1");
        let now = Utc::now();
        rec.push_summary_line(None, "old".to_owned(), ring_line("stale", now), now);
        let later = now + chrono::TimeDelta::hours(3);
        for n in 0..14 {
            let at = later + chrono::TimeDelta::seconds(n);
            rec.push_summary_line(None, format!("h{n}"), ring_line(&format!("l{n}"), at), at);
        }
        let summary = rec.summary.expect("a summary");
        let texts: Vec<&str> = summary
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect();
        let expected: Vec<String> = (2..14).rev().map(|n| format!("l{n}")).collect();
        assert_eq!(
            texts, expected,
            "the newest twelve, newest first, none stale"
        );
        assert_eq!(summary.headline, "h13");
    }

    #[test]
    fn the_snapshot_carries_the_newest_two_lines() {
        let mut rec = record("s1");
        let now = Utc::now();
        for (n, text) in ["a", "b", "c"].iter().enumerate() {
            let at = now + chrono::TimeDelta::seconds(i64::try_from(n).expect("small"));
            rec.push_summary_line(None, "h".to_owned(), ring_line(text, at), at);
        }
        let snapshot = rec.snapshot().summary.expect("a summary");
        let texts: Vec<&str> = snapshot
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect();
        assert_eq!(texts, ["c", "b"]);
        assert_eq!(rec.summary.expect("the ring").lines.len(), 3);
    }

    #[test]
    fn a_provisional_push_leaves_the_summary_kind_and_headline() {
        let mut rec = record("s1");
        let saved = saved_summary();
        rec.summary = Some(saved.clone());
        let later = saved.updated_at + chrono::TimeDelta::minutes(3);
        let mut first = ring_line("working on it", later);
        first.source = protocol::SummarySource::Template;
        rec.push_provisional_line(first, later);
        rec.push_provisional_line(ring_line("still on it", later), later);

        let summary = rec.summary.as_ref().expect("a summary");
        assert_eq!(summary.kind, saved.kind);
        assert_eq!(summary.headline, saved.headline);
        assert_eq!(summary.source, saved.source);
        assert_eq!(summary.updated_at, saved.updated_at);
        let texts: Vec<&str> = summary
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect();
        assert_eq!(
            texts,
            ["still on it", "newer", "older"],
            "the second provisional line replaced the first"
        );
        assert!(summary.lines[0].provisional);
        assert_eq!(rec.stop_line_stamp(), Some(saved.updated_at));
    }

    #[test]
    fn a_provisional_line_is_not_written_to_summary_json() {
        let saved = saved_summary();
        let dirs = dirs_with_summary("ring-provisional", &saved);
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert_orphan(&standalone_meta());
        registry.update("s1", |rec| {
            rec.push_provisional_line(ring_line("working on it", Utc::now()), Utc::now());
        });
        registry.sync_summary("s1");
        let written = crate::orphan::load_summary(&dirs, "s1").expect("the saved ring");
        assert_eq!(written, saved, "the provisional line is left out");

        let alone = crate::history::test_support::scratch_dirs("ring-provisional-alone");
        crate::orphan::write_meta(&alone, &standalone_meta()).expect("write meta");
        let registry = SessionRegistry::new(alone.clone());
        registry.insert_orphan(&standalone_meta());
        registry.update("s1", |rec| {
            rec.push_provisional_line(ring_line("working on it", Utc::now()), Utc::now());
        });
        registry.sync_summary("s1");
        assert!(
            !crate::paths::session_summary_file(&alone, "s1").exists(),
            "a ring of only a provisional line writes no file"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
        let _ = std::fs::remove_dir_all(&alone.config);
    }

    #[test]
    fn a_provisional_line_is_dropped_when_the_session_leaves_working_without_a_stop() {
        let front = |registry: &SessionRegistry| {
            summary_of(registry).map(|summary| (summary.lines[0].text.clone(), summary.lines.len()))
        };
        let working_with_provisional = |registry: &SessionRegistry| {
            registry.update("s1", |rec| {
                rec.status = SessionStatus::Working;
                rec.push_summary_line(
                    None,
                    "h".to_owned(),
                    ring_line("stop", Utc::now()),
                    Utc::now(),
                );
                rec.push_provisional_line(ring_line("working", Utc::now()), Utc::now());
            });
        };
        let registry = SessionRegistry::new(crate::history::test_support::scratch_dirs(
            "ring-drop-provisional",
        ));
        let mut rec = record("s1");
        rec.mode = SessionMode::Interactive;
        registry.insert(rec);

        working_with_provisional(&registry);
        registry.update("s1", |rec| rec.status = SessionStatus::AwaitingInput);
        assert_eq!(
            front(&registry),
            Some(("working".to_owned(), 2)),
            "a prompt is still the same turn"
        );
        registry.update("s1", |rec| rec.status = SessionStatus::Working);
        registry.update("s1", |rec| rec.status = SessionStatus::Idle);
        assert_eq!(
            front(&registry),
            Some(("stop".to_owned(), 1)),
            "idle with no stop line on its way"
        );

        working_with_provisional(&registry);
        registry.set_stop_line_due(Box::new(|_| true));
        registry.update("s1", |rec| rec.status = SessionStatus::Idle);
        assert_eq!(
            front(&registry).map(|(text, _)| text),
            Some("working".to_owned()),
            "the coming stop line replaces it instead"
        );

        working_with_provisional(&registry);
        registry.update("s1", |rec| rec.status = SessionStatus::Stopped);
        assert_eq!(
            front(&registry).map(|(text, _)| text),
            Some("stop".to_owned()),
            "a stop always drops it"
        );
        working_with_provisional(&registry);
        registry.update("s1", |rec| rec.status = SessionStatus::Error);
        assert_eq!(
            front(&registry).map(|(text, _)| text),
            Some("stop".to_owned()),
            "an error always drops it"
        );
    }

    #[test]
    fn a_provisional_line_is_dropped_when_a_turn_ends_from_awaiting_input() {
        let front = |registry: &SessionRegistry| {
            summary_of(registry).map(|summary| summary.lines[0].text.clone())
        };
        let asking_with_provisional = |registry: &SessionRegistry| {
            registry.update("s1", |rec| {
                rec.status = SessionStatus::Working;
                rec.push_summary_line(
                    None,
                    "h".to_owned(),
                    ring_line("stop", Utc::now()),
                    Utc::now(),
                );
                rec.push_provisional_line(ring_line("working", Utc::now()), Utc::now());
            });
            registry.update("s1", |rec| rec.status = SessionStatus::AwaitingInput);
        };
        let registry = SessionRegistry::new(crate::history::test_support::scratch_dirs(
            "ring-drop-provisional-asking",
        ));
        let mut rec = record("s1");
        rec.mode = SessionMode::Interactive;
        registry.insert(rec);

        asking_with_provisional(&registry);
        assert_eq!(
            front(&registry).as_deref(),
            Some("working"),
            "a prompt keeps it"
        );
        registry.update("s1", |rec| rec.status = SessionStatus::Stopped);
        assert_eq!(front(&registry).as_deref(), Some("stop"), "a stop drops it");

        asking_with_provisional(&registry);
        registry.update("s1", |rec| rec.status = SessionStatus::Error);
        assert_eq!(
            front(&registry).as_deref(),
            Some("stop"),
            "an error drops it"
        );

        asking_with_provisional(&registry);
        registry.update("s1", |rec| rec.status = SessionStatus::Idle);
        assert_eq!(
            front(&registry).as_deref(),
            Some("stop"),
            "idle with no stop line on its way drops it"
        );

        asking_with_provisional(&registry);
        registry.set_stop_line_due(Box::new(|_| true));
        registry.update("s1", |rec| rec.status = SessionStatus::Idle);
        assert_eq!(
            front(&registry).as_deref(),
            Some("working"),
            "the coming stop line replaces it instead"
        );
    }

    #[tokio::test]
    async fn the_ring_survives_a_reattach() {
        let saved = saved_summary();
        let dirs = dirs_with_summary("ring-reattach", &saved);
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = crate::history::test_support::fake_pty();
        registry
            .insert_reattached(&standalone_meta(), pty)
            .publish();
        assert_eq!(summary_of(&registry), Some(saved));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn the_ring_is_restored_for_an_orphan() {
        let saved = saved_summary();
        let dirs = dirs_with_summary("ring-orphan", &saved);
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert_orphan(&standalone_meta());
        assert_eq!(summary_of(&registry), Some(saved));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn the_ring_is_restored_for_an_abandoned_session() {
        let mut saved = saved_summary();
        saved
            .lines
            .push(ring_line("stale", Utc::now() - chrono::TimeDelta::hours(3)));
        let dirs = dirs_with_summary("ring-abandoned", &saved);
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert_abandoned(&standalone_meta());
        saved.lines.pop();
        assert_eq!(summary_of(&registry), Some(saved), "pruned on restore");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_corrupt_summary_file_restores_an_empty_ring() {
        let dirs = dirs_with_summary("ring-corrupt", &saved_summary());
        std::fs::write(
            crate::paths::session_summary_file(&dirs, "s1"),
            b"{not json",
        )
        .expect("corrupt the summary");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert_orphan(&standalone_meta());
        assert!(
            registry.get("s1").is_some(),
            "the session is still restored"
        );
        assert_eq!(summary_of(&registry), None);
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn delete_sidecar_removes_the_summary_file() {
        let dirs = dirs_with_summary("ring-delete", &saved_summary());
        let file = crate::paths::session_summary_file(&dirs, "s1");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert_orphan(&standalone_meta());
        registry.delete_sidecar("s1");
        assert!(!file.exists(), "the summary goes with the sidecar");
        registry.sync_summary("s1");
        assert!(!file.exists(), "no write brings it back");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn no_summary_file_is_written_without_meta_json() {
        let dirs = crate::history::test_support::scratch_dirs("ring-no-meta");
        let registry = SessionRegistry::new(dirs.clone());
        let mut rec = record("s1");
        rec.summary = Some(saved_summary());
        registry.insert(rec);
        registry.sync_summary("s1");
        assert!(
            !dirs.sessions_dir.join("s1").exists(),
            "no session dir is made for the summary"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    fn meta_file(dirs: &Dirs, id: &str) -> std::path::PathBuf {
        dirs.sessions_dir.join(id).join("meta.json")
    }

    /// Syncs parked behind the session's sidecar gate while the record moves
    /// on must write the record as it is when they run, not as it was when
    /// they were asked for: each reads the record afresh inside the gate.
    #[test]
    fn syncs_parked_behind_the_gate_write_the_latest_record() {
        use crate::history::test_support::{record, scratch_dirs, write_meta_for};
        let dirs = scratch_dirs("sidecar-gate");
        write_meta_for(&dirs, "s1");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", SessionMode::Interactive));
        let older = DateTime::from_timestamp(1_600_000_000, 0).expect("a fixed stamp");
        let newer = DateTime::from_timestamp(1_700_000_000, 0).expect("a fixed stamp");
        let rec = registry.get("s1").expect("the record");
        {
            let mut guard = lock(&rec);
            guard.status = SessionStatus::Working;
            guard.status_since = Some(older);
            guard.terminal_title = Some("old".to_string());
        }

        let gate = registry.hold_sidecar_sync("s1");
        let held = lock(&gate);
        let syncs: Vec<_> = (0..2)
            .map(|_| {
                let registry = Arc::clone(&registry);
                std::thread::spawn(move || registry.sync_sidecar("s1"))
            })
            .collect();
        // The map's handle, the test's and one per parked sync.
        wait_until_gate_is_shared(&gate, 4);
        {
            let mut guard = lock(&rec);
            guard.status = SessionStatus::AwaitingInput;
            guard.status_since = Some(newer);
            guard.terminal_title = Some("new".to_string());
        }
        drop(held);
        for sync in syncs {
            sync.join().expect("a sync thread");
        }

        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        assert_eq!(meta.status, Some(SessionStatus::AwaitingInput));
        assert_eq!(meta.status_since, Some(newer));
        assert_eq!(meta.terminal_title.as_deref(), Some("new"));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// Block until `gate` has `handles` owners: every writer and the delete
    /// clone the gate just before they lock it, so a count this high means
    /// that many of them are at the gate.
    fn wait_until_gate_is_shared(gate: &Arc<Mutex<SidecarGate>>, handles: usize) {
        let deadline = std::time::Instant::now() + HANG_GUARD;
        while Arc::strong_count(gate) < handles {
            assert!(
                std::time::Instant::now() < deadline,
                "hung: only {} of {handles} handles reached the gate",
                Arc::strong_count(gate)
            );
            std::thread::yield_now();
        }
    }

    /// A delete that lands while a sync is part-way through its read-modify-
    /// write waits for it, so the sync cannot put the sidecar back after it:
    /// the next daemon start would read it as an abandoned session.
    #[test]
    fn a_sync_racing_the_delete_leaves_no_sidecar() {
        use crate::history::test_support::{record, scratch_dirs, write_meta_for};
        let dirs = scratch_dirs("sidecar-delete-race");
        write_meta_for(&dirs, "s1");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", SessionMode::Interactive));

        // Stand in for a sync that has read the sidecar and not yet written.
        let gate = registry.hold_sidecar_sync("s1");
        let held = lock(&gate);
        let read = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        let deleter = {
            let registry = Arc::clone(&registry);
            std::thread::spawn(move || registry.delete_sidecar("s1"))
        };
        // The map's handle, the test's and the delete's.
        wait_until_gate_is_shared(&gate, 3);
        assert!(
            meta_file(&dirs, "s1").exists(),
            "the delete waits for the write in flight"
        );
        crate::orphan::write_meta(&dirs, &read).expect("the in-flight write lands");
        drop(held);
        deleter.join().expect("the delete thread");
        assert!(!meta_file(&dirs, "s1").exists(), "the delete ran after it");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// The gates map keeps no entry for a session the registry has let go:
    /// not after `remove`, not after a discarded pending insert, not for a
    /// write that finds its record gone, and not for a delete of an unknown
    /// id.
    /// A spawn that fails after `insert_pending` takes its record back out,
    /// and leaves no scrollback gate behind.
    #[test]
    fn a_failed_pending_insert_leaves_no_scrollback_gate() {
        use crate::history::test_support::{record, scratch_dirs};
        let dirs = scratch_dirs("failed-insert-scrollback-gate");
        let registry = SessionRegistry::new(dirs.clone());

        let pending = registry.insert_pending(record("s1", SessionMode::Interactive));
        assert!(
            registry.has_scrollback_gate("s1"),
            "the insert made the gate"
        );
        pending.discard();

        let _ = std::fs::remove_dir_all(&dirs.config);
        assert!(
            !registry.has_scrollback_gate("s1"),
            "a discarded insert drops its scrollback gate"
        );
    }

    /// A discard that loses the race with another discard of the same session
    /// finds the record still listed but its gate already dropped by
    /// `remove`; it deletes the dir and makes no new gate.
    #[test]
    fn a_second_discard_of_a_removed_session_creates_no_gate() {
        use crate::history::test_support::{record, scratch_dirs};
        let dirs = scratch_dirs("second-discard-no-gate");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", SessionMode::Interactive));
        let session_dir = dirs.sessions_dir.join("s1");
        std::fs::create_dir_all(&session_dir).expect("create the session dir");
        // The first discard's `remove` has dropped the gate, the record
        // lookup of the second has already succeeded.
        lock(&registry.scrollback_gates).remove("s1");

        registry.delete_session_dir("s1");

        let dir_left = session_dir.exists();
        let _ = std::fs::remove_dir_all(&dirs.config);
        assert!(!dir_left, "the second discard still deletes the dir");
        assert!(
            !registry.has_scrollback_gate("s1"),
            "the second discard makes no gate"
        );
    }

    #[test]
    fn sidecar_gates_do_not_outlive_their_sessions() {
        use crate::history::test_support::{record, scratch_dirs, write_meta_for};
        let dirs = scratch_dirs("sidecar-gate-cleanup");
        let registry = SessionRegistry::new(dirs.clone());

        write_meta_for(&dirs, "s1");
        registry.insert(record("s1", SessionMode::Interactive));
        registry.update("s1", |rec| rec.status = SessionStatus::AwaitingInput);
        assert!(registry.has_sidecar_gate("s1"), "a write made the gate");
        registry.remove("s1");
        assert!(!registry.has_sidecar_gate("s1"), "remove drops it");

        let pending = registry.insert_pending(record("s2", SessionMode::Interactive));
        registry.sync_sidecar("s2");
        assert!(registry.has_sidecar_gate("s2"));
        pending.discard();
        assert!(!registry.has_sidecar_gate("s2"), "a discard drops it");

        // A late writer that lost the race with `remove` makes a fresh gate.
        registry.sync_sidecar("s1");
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        registry.write_sidecar(&meta);
        assert!(
            !registry.has_sidecar_gate("s1"),
            "a write that finds its record gone drops the gate it made"
        );

        registry.delete_sidecar("s1");
        assert!(
            !registry.has_sidecar_gate("s1"),
            "a delete of an unknown id makes no gate"
        );
        assert!(
            !meta_file(&dirs, "s1").exists(),
            "and still deletes the file"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A child that exits at once can end its session before the spawn
    /// writes the sidecar; that late write must not leave a sidecar behind.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_spawn_write_after_the_session_ended_writes_nothing() {
        use crate::history::test_support::sidecar_gone;
        use crate::history::test_support::{
            fake_pty, insert_live, record, scratch_dirs, write_meta_for,
        };
        use crate::pty::PtyExit;
        let dirs = scratch_dirs("sidecar-write-after-exit");
        write_meta_for(&dirs, "s1");
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, exit_tx) = fake_pty();
        insert_live(
            &registry,
            &dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );

        let _ = exit_tx.send(PtyExit::Code(0));
        // The exit deletes the sidecar.
        sidecar_gone(&dirs, "s1").await;

        registry.write_sidecar(&meta);
        assert!(
            !meta_file(&dirs, "s1").exists(),
            "an ended session's sidecar stays deleted"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// Title, cwd and status updates racing on three threads must leave the
    /// sidecar matching the record: every write of the sidecar reads the
    /// record afresh inside the session's sidecar gate, so the last writer
    /// always writes the newest value of every field. A stress loop, not a
    /// forced interleaving: a regression fails it often, not every run.
    #[test]
    fn racing_title_cwd_and_status_updates_leave_sidecar_at_latest() {
        use crate::history::test_support::{record, scratch_dirs, write_meta_for};
        const ROUNDS: usize = 100;
        let dirs = scratch_dirs("sidecar-race");
        write_meta_for(&dirs, "s1");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("s1", SessionMode::Interactive));

        let titles = {
            let registry = Arc::clone(&registry);
            std::thread::spawn(move || {
                for i in 0..ROUNDS {
                    registry.update("s1", |rec| rec.terminal_title = Some(format!("t{i}")));
                }
            })
        };
        let cwds = {
            let registry = Arc::clone(&registry);
            std::thread::spawn(move || {
                for i in 0..ROUNDS {
                    registry.update("s1", |rec| rec.current_cwd = Some(format!("c{i}")));
                }
            })
        };
        let statuses = {
            let registry = Arc::clone(&registry);
            std::thread::spawn(move || {
                for i in 0..ROUNDS {
                    registry.update("s1", |rec| {
                        rec.status = if i % 2 == 0 {
                            SessionStatus::Working
                        } else {
                            SessionStatus::AwaitingInput
                        };
                    });
                }
            })
        };
        for handle in [titles, cwds, statuses] {
            handle.join().expect("an updater thread");
        }

        let snap = registry.snapshots().pop().expect("the session");
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        assert_eq!(meta.status, Some(SessionStatus::AwaitingInput));
        assert_eq!(meta.status_since, snap.status_since);
        let last = ROUNDS - 1;
        assert_eq!(meta.terminal_title, Some(format!("t{last}")));
        assert_eq!(meta.current_cwd, Some(format!("c{last}")));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[tokio::test]
    async fn reattach_restores_awaiting_input_since() {
        use crate::history::test_support::{fake_pty, scratch_dirs};
        let dirs = scratch_dirs("reattach-awaiting-input");
        let since = DateTime::from_timestamp(1_700_000_000, 0).expect("a fixed stamp");
        write_sidecar_with_status(&dirs, "s1", "awaiting_input", since);
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        registry.insert_reattached(&meta, pty).publish();

        let snapshots = registry.snapshots();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(
            snapshots[0].status,
            SessionStatus::AwaitingInput,
            "a session waiting for input comes back waiting"
        );
        assert_eq!(
            snapshots[0].status_since,
            Some(since),
            "with the stamp it had before the restart"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[tokio::test]
    async fn reattach_does_not_restore_working() {
        use crate::history::test_support::{fake_pty, scratch_dirs};
        let dirs = scratch_dirs("reattach-working");
        let since = DateTime::from_timestamp(1_700_000_000, 0).expect("a fixed stamp");
        write_sidecar_with_status(&dirs, "s1", "working", since);
        let meta = crate::orphan::load_meta(&dirs, "s1").expect("load meta");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, _exit_tx) = fake_pty();
        registry.insert_reattached(&meta, pty).publish();

        let snapshots = registry.snapshots();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(
            snapshots[0].status,
            SessionStatus::Idle,
            "only a waiting or idle session is restored as it was"
        );
        let since = snapshots[0].status_since.expect("a fresh stamp");
        assert!(
            since > Utc::now() - chrono::Duration::minutes(1),
            "a status that cannot be resumed is stamped now: {since:?}"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[derive(Debug)]
    struct NoopKiller;

    impl portable_pty::ChildKiller for NoopKiller {
        fn kill(&mut self) -> std::io::Result<()> {
            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
            Box::new(NoopKiller)
        }
    }

    /// A live session whose output the test feeds, wired to
    /// `attach_lifecycle` the way a spawn is.
    struct FedSession {
        dirs: Dirs,
        registry: Arc<SessionRegistry>,
        _pty: Arc<PtyHandle>,
        output: Arc<PtyProducer>,
        snap_tx: ScrollbackSnapshotReq,
    }

    fn fed_session(tag: &str) -> FedSession {
        let dirs = scratch_dirs(tag);
        let registry = SessionRegistry::new(dirs.clone());
        let (producer, lifecycle_output) = PtyProducer::channel(256);
        let (input_tx, _) = mpsc::unbounded_channel();
        let (resize_tx, _) = mpsc::unbounded_channel();
        let pty = Arc::new(PtyHandle::from_parts(crate::pty::PtyHandleParts {
            output: producer.output(),
            lifecycle_output,
            input_tx,
            resize_tx,
            killer: Box::new(NoopKiller),
            pid: None,
        }));
        let snap_tx = attach_lifecycle(&registry, "s".to_owned(), &pty, Some(dirs.clone()));
        FedSession {
            dirs,
            registry,
            _pty: pty,
            output: Arc::new(producer),
            snap_tx,
        }
    }

    /// Receives from `live` until it has handed over `want` bytes; `None`
    /// when it closes or stays silent past the hang guard.
    async fn receive_bytes(
        live: &mut mpsc::UnboundedReceiver<Vec<u8>>,
        want: usize,
    ) -> Option<Vec<u8>> {
        let mut got = Vec::new();
        while got.len() < want {
            let chunk = tokio::time::timeout(HANG_GUARD, live.recv())
                .await
                .ok()
                .flatten()?;
            got.extend_from_slice(&chunk);
        }
        Some(got)
    }

    /// Output past the cap trims the file through the lifecycle path, and a
    /// snapshot taken after it holds exactly the file's bytes, starting at a
    /// line.
    #[tokio::test]
    async fn snapshot_after_a_trim_is_exact_and_starts_at_a_line() {
        const SENT: usize = 2_200;
        let session = fed_session("snapshot-after-trim");
        let mut attached = take_snapshot(&session.snap_tx)
            .await
            .expect("a first snapshot")
            .live;
        let mut expected = Vec::new();
        for seq in 0..SENT {
            // 998-byte lines, so a raw trim offset lands mid-line.
            let chunk = format!("{seq:06} {}\n", "x".repeat(990)).into_bytes();
            expected.extend_from_slice(&chunk);
            session.output.send(chunk).await;
        }
        // The attached client has every chunk, so the lifecycle task has
        // persisted them all; the snapshot below waits on any trim in flight.
        let received = receive_bytes(&mut attached, expected.len()).await;
        let snapshot = take_snapshot(&session.snap_tx)
            .await
            .expect("a snapshot after the trim");
        let (file, _) = scrollback::load(&session.dirs, "s");
        let _ = std::fs::remove_dir_all(&session.dirs.config);

        assert_eq!(
            received.as_deref(),
            Some(expected.as_slice()),
            "the client got every chunk"
        );
        assert!(snapshot.truncated, "the ring was trimmed");
        assert!(
            snapshot.data == file,
            "the snapshot equals the file's bytes"
        );
        assert!(
            expected.ends_with(&snapshot.data),
            "the snapshot is the newest output"
        );
        let cut = expected.len() - snapshot.data.len();
        assert!(cut > 0, "the trim dropped bytes");
        assert_eq!(expected[cut - 1], b'\n', "the snapshot starts at a line");
    }

    /// Deleting the session's dir after output was written drops the gate's
    /// writer, closing its open file, and the dir goes.
    #[tokio::test]
    async fn discard_closes_the_scrollback_handle() {
        let session = fed_session("discard-closes-handle");
        let mut attached = take_snapshot(&session.snap_tx)
            .await
            .expect("a first snapshot")
            .live;
        session.output.send(b"some output\n".to_vec()).await;
        // Delivered to the client in the same step that writes it.
        assert!(
            receive_bytes(&mut attached, 12).await.is_some(),
            "the chunk reached the client"
        );
        let session_dir = session.dirs.sessions_dir.join("s");
        let written = session_dir.join("scrollback.bin").exists();
        let gate = session.registry.scrollback_gate("s");
        let open_before = gate.has_open_writer();

        session.registry.delete_session_dir("s");

        let open_after = gate.has_open_writer();
        let dir_left = session_dir.exists();
        let _ = std::fs::remove_dir_all(&session.dirs.config);
        assert!(written, "the output was written");
        assert!(open_before, "the writer held the file open");
        assert!(!open_after, "the discard closed the writer's file");
        assert!(!dir_left, "the discard deleted the session's dir");
    }

    /// Asks the lifecycle task for a snapshot, failing as hung past the hang
    /// guard.
    async fn take_snapshot(snap_tx: &ScrollbackSnapshotReq) -> Result<ScrollbackSnapshot, String> {
        let (tx, rx) = oneshot::channel();
        snap_tx
            .send(tx)
            .map_err(|_| "the lifecycle task is gone".to_owned())?;
        tokio::time::timeout(HANG_GUARD, rx)
            .await
            .map_err(|_| "hung: no snapshot".to_owned())?
            .map_err(|_| "the lifecycle task dropped the snapshot reply".to_owned())
    }

    /// A thread broadcasting `<0>`, `<1>`, … on the session's output, one
    /// chunk per millisecond, until `finish`.
    struct NumberedSender {
        stop: Arc<std::sync::atomic::AtomicBool>,
        sent: Arc<std::sync::atomic::AtomicU64>,
        handle: std::thread::JoinHandle<()>,
    }

    impl NumberedSender {
        fn start(output: &Arc<PtyProducer>) -> Self {
            use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
            use std::time::{Duration, Instant};
            let stop = Arc::new(AtomicBool::new(false));
            let sent = Arc::new(AtomicU64::new(0));
            let handle = {
                let stop = Arc::clone(&stop);
                let sent = Arc::clone(&sent);
                let output = output.clone();
                std::thread::spawn(move || {
                    let mut seq: u64 = 0;
                    while !stop.load(Ordering::Relaxed) {
                        output.blocking_send(format!("<{seq}>").into_bytes());
                        seq += 1;
                        sent.fetch_add(1, Ordering::Release);
                        let started = Instant::now();
                        while started.elapsed() < Duration::from_micros(1000) {
                            std::hint::spin_loop();
                        }
                    }
                })
            };
            Self { stop, sent, handle }
        }

        /// The number of chunks broadcast so far.
        fn sent(&self) -> u64 {
            self.sent.load(std::sync::atomic::Ordering::Acquire)
        }

        /// Stops the thread and reports the chunks it sent, or `None` when it
        /// panicked.
        fn finish(self) -> Option<u64> {
            let Self { stop, sent, handle } = self;
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            handle.join().ok()?;
            Some(sent.load(std::sync::atomic::Ordering::Acquire))
        }
    }

    /// The number in the last `<n>` of a numbered chunk or replay.
    fn last_seq(data: &[u8]) -> Option<u64> {
        let text = String::from_utf8_lossy(data);
        let start = text.rfind('<')?;
        let end = text[start..].find('>')? + start;
        text[start + 1..end].parse().ok()
    }

    /// A chunk broadcast while a snapshot is being taken reaches the client:
    /// it is in the reply's `data` or in its `live` receiver, never in
    /// neither. A sender thread broadcasts numbered chunks 1 ms apart, and
    /// every snapshot's first live chunk must follow its data's last.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_chunk_sent_while_a_snapshot_is_taken_reaches_the_client() {
        let session = fed_session("snapshot-race");
        let sender = NumberedSender::start(&session.output);
        let lost = async {
            let mut lost_total = 0_u64;
            for _ in 0..400 {
                let snap = take_snapshot(&session.snap_tx).await?;
                let mut live = snap.live;
                let first = tokio::time::timeout(HANG_GUARD, live.recv())
                    .await
                    .map_err(|_| "hung: no live chunk".to_owned())?
                    .ok_or("the live receiver closed")?;
                let first_seq = last_seq(&first).ok_or("a live chunk without a sequence number")?;
                let expected = last_seq(&snap.data).map_or(0, |n| n + 1);
                lost_total += first_seq.saturating_sub(expected);
            }
            Ok::<u64, String>(lost_total)
        }
        .await;
        let sender_ok = sender.finish().is_some();
        let _ = std::fs::remove_dir_all(&session.dirs.config);

        assert!(sender_ok, "the sender thread panicked");
        let lost_total = lost.expect("every snapshot and its first live chunk");
        assert_eq!(
            lost_total, 0,
            "{lost_total} chunks sent while snapshots were taken reached neither their data nor their live receiver"
        );
    }

    /// A client already attached misses no chunk while other clients take
    /// snapshots: its live receiver, kept from a first snapshot, holds a
    /// contiguous run of sequence numbers ending at the sender's last chunk,
    /// after at least 200 snapshots were taken while at least 50 chunks were
    /// sent.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_attached_client_misses_no_chunk_when_another_client_takes_a_snapshot() {
        let session = fed_session("attached-client");
        let sender = NumberedSender::start(&session.output);
        let attached = async {
            let attached = take_snapshot(&session.snap_tx).await?.live;
            let start = sender.sent();
            let waited = tokio::time::timeout(HANG_GUARD, async {
                let mut taken = 0_u64;
                while taken < 200 || sender.sent() < start + 50 {
                    drop(take_snapshot(&session.snap_tx).await?);
                    taken += 1;
                    if taken >= 200 && sender.sent() < start + 50 {
                        tokio::task::yield_now().await;
                    }
                }
                Ok::<(), String>(())
            })
            .await
            .map_err(|_| "hung: fewer than 50 chunks sent while snapshots were taken".to_owned())?;
            waited?;
            Ok::<_, String>(attached)
        }
        .await;
        let total = sender.finish();
        let _ = std::fs::remove_dir_all(&session.dirs.config);

        let total = total.expect("the sender thread panicked");
        assert!(total > 0, "the sender sent nothing");
        let mut attached = attached.expect("every snapshot");
        let seqs = async {
            let mut seqs = Vec::new();
            loop {
                let chunk = tokio::time::timeout(HANG_GUARD, attached.recv())
                    .await
                    .map_err(|_| {
                        format!(
                            "hung: the attached client stopped receiving before chunk {}",
                            total - 1
                        )
                    })?
                    .ok_or_else(|| "the attached receiver closed".to_owned())?;
                let seq = last_seq(&chunk);
                seqs.push(seq);
                if seq == Some(total - 1) {
                    break;
                }
            }
            Ok::<_, String>(seqs)
        }
        .await
        .expect("the attached client's chunks");
        let gaps: Vec<(Option<u64>, Option<u64>)> = seqs
            .windows(2)
            .filter(|pair| pair[0].map(|n| n + 1) != pair[1])
            .map(|pair| (pair[0], pair[1]))
            .collect();
        assert!(
            seqs.len() > 1,
            "the attached client received {} chunks",
            seqs.len()
        );
        assert!(
            gaps.is_empty(),
            "{} gaps in the attached client's {} chunks, first: {:?}",
            gaps.len(),
            seqs.len(),
            gaps.first()
        );
    }

    /// An attached client gets every chunk the session sends while its
    /// lifecycle task is held, however many: the task is the only path from
    /// the PTY to clients, and nothing re-sends what it skips. The test runs
    /// on a current-thread runtime, so the lifecycle task runs only when the
    /// test awaits; sending twice the broadcast's capacity, where a send waits
    /// only on a full lifecycle queue, holds it the way a busy worker or a
    /// starved thread does in the daemon.
    #[tokio::test]
    async fn an_attached_client_gets_every_chunk_sent_while_the_lifecycle_task_is_held() {
        // Twice the 256 chunks `fed_session`'s broadcast holds.
        const SENT: u64 = 512;
        let session = fed_session("held-lifecycle");
        let mut attached = take_snapshot(&session.snap_tx)
            .await
            .expect("a first snapshot")
            .live;

        for seq in 0..SENT {
            session.output.send(format!("<{seq}>").into_bytes()).await;
        }

        let mut first_wrong = None;
        for expected in 0..SENT {
            let chunk = tokio::time::timeout(HANG_GUARD, attached.recv())
                .await
                .ok()
                .flatten();
            let got = chunk.as_deref().and_then(last_seq);
            if got != Some(expected) {
                first_wrong = Some((expected, got));
                break;
            }
        }
        let _ = std::fs::remove_dir_all(&session.dirs.config);
        assert_eq!(
            first_wrong, None,
            "(expected chunk, chunk received) at the first chunk the attached client missed of {SENT} sent while its lifecycle task was held"
        );
    }

    /// A full lifecycle queue makes the reader wait instead of dropping a
    /// chunk: with the lifecycle task held, `LIFECYCLE_OUTPUT_CAPACITY` sends
    /// complete at once and the next one does not, then completes once the
    /// task runs, and the attached client gets every chunk in order. Each send
    /// is polled once by hand, outside tokio's cooperative budget, so the
    /// current-thread runtime never runs the lifecycle task in between.
    #[tokio::test]
    async fn a_full_lifecycle_queue_makes_the_reader_wait() {
        use crate::pty::LIFECYCLE_OUTPUT_CAPACITY;
        use std::future::Future;
        use std::task::{Context, Waker};
        let session = fed_session("full-lifecycle-queue");
        let mut attached = take_snapshot(&session.snap_tx)
            .await
            .expect("a first snapshot")
            .live;
        let capacity = u64::try_from(LIFECYCLE_OUTPUT_CAPACITY).expect("the capacity fits u64");
        let mut cx = Context::from_waker(Waker::noop());

        let mut held_sends = 0_u64;
        for seq in 0..capacity {
            let send = std::pin::pin!(tokio::task::unconstrained(
                session.output.send(format!("<{seq}>").into_bytes())
            ));
            if send.poll(&mut cx).is_pending() {
                break;
            }
            held_sends += 1;
        }
        let mut next = Box::pin(tokio::task::unconstrained(
            session.output.send(format!("<{capacity}>").into_bytes()),
        ));
        let next_waited = next.as_mut().poll(&mut cx).is_pending();
        let next_completed = !next_waited || tokio::time::timeout(HANG_GUARD, next).await.is_ok();

        let mut first_wrong = None;
        for expected in 0..=capacity {
            let chunk = tokio::time::timeout(HANG_GUARD, attached.recv())
                .await
                .ok()
                .flatten();
            let got = chunk.as_deref().and_then(last_seq);
            if got != Some(expected) {
                first_wrong = Some((expected, got));
                break;
            }
        }
        let _ = std::fs::remove_dir_all(&session.dirs.config);
        assert_eq!(
            held_sends, capacity,
            "sends that completed at once while the lifecycle task was held"
        );
        assert!(
            next_waited,
            "the send past a full lifecycle queue completed without waiting"
        );
        assert!(
            next_completed,
            "hung: the waiting send never completed once the lifecycle task ran"
        );
        assert_eq!(
            first_wrong, None,
            "(expected chunk, chunk received) at the first chunk the attached client missed"
        );
    }

    /// A snapshot is answered while output arrives faster than the lifecycle
    /// task persists it: a client attaching to a busy session gets its
    /// scrollback and its live feed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_snapshot_is_answered_while_output_arrives_faster_than_it_is_persisted() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let session = fed_session("flooded");
        let stop = Arc::new(AtomicBool::new(false));
        let flood = {
            let stop = Arc::clone(&stop);
            let output = session.output.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    output.blocking_send(b"x".to_vec());
                    let sent = std::time::Instant::now();
                    while sent.elapsed() < std::time::Duration::from_micros(100) {
                        std::hint::spin_loop();
                    }
                }
            })
        };
        let flowing = async {
            let mut attached = take_snapshot(&session.snap_tx).await?.live;
            tokio::time::timeout(HANG_GUARD, attached.recv())
                .await
                .map_err(|_| "hung: no live chunk".to_owned())?
                .ok_or("the live receiver closed")?;
            Ok::<_, String>(attached)
        }
        .await;
        let snap = match flowing {
            Ok(_attached) => take_snapshot(&session.snap_tx).await,
            Err(err) => Err(format!("before the flood was flowing: {err}")),
        };
        stop.store(true, Ordering::Relaxed);
        let flood_ok = flood.join().is_ok();
        let _ = std::fs::remove_dir_all(&session.dirs.config);
        assert!(flood_ok, "the flood thread panicked");
        assert!(snap.is_ok(), "{:?}", snap.err());
    }

    /// A client's live receiver ends at the session's exit: the lifecycle
    /// task stops on the exit at the end of its queue and drops the client's
    /// sender, so the per-client forwarder finishes.
    #[tokio::test]
    async fn a_client_live_receiver_closes_at_the_exit() {
        use crate::history::test_support::fake_pty;
        let dirs = scratch_dirs("live-closes");
        let registry = SessionRegistry::new(dirs.clone());
        let (pty, exit_tx) = fake_pty();
        let snap_tx = attach_lifecycle(&registry, "s".to_owned(), &pty, Some(dirs.clone()));
        let (tx, rx) = oneshot::channel();
        snap_tx.send(tx).expect("the lifecycle task is alive");
        let snap = tokio::time::timeout(HANG_GUARD, rx)
            .await
            .expect("hung: no snapshot")
            .expect("a snapshot reply");
        let mut live = snap.live;

        exit_tx.finish(PtyExit::Code(0)).await;
        drop(pty);

        let end = tokio::time::timeout(HANG_GUARD, live.recv())
            .await
            .expect("hung: the live receiver never ended");
        assert!(end.is_none(), "no output after the session's exit: {end:?}");
        let _ = std::fs::remove_dir_all(&dirs.config);
    }
}
