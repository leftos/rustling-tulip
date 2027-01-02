//! [`DaemonMessage`]: every message the daemon sends to a client.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    AccountEventKind, AccountLoginState, AccountSnapshot, ActivitySegment, AgentCommandEntry,
    AgentDescriptor, AgentId, AlertKind, AttentionReason, AutoSwitchState, CatalogEntry, ChatEntry,
    ChatScreen, ClonableLayout, ConnectionOrigin, ContainerRef, CostsReport, DayTotals, DeviceInfo,
    DevicePairOutcome, DirEntry, DispatchRunSnapshot, EnvName, FileMatch, GateCommandSummary,
    GateHistoryRun, GateLogFailure, GateLogLine, GateLogProgram, GateLogStage, GateSlotKind,
    GateState, GitCommit, GitCommitDetail, GitFileChange, GitRemoteUrl, GitStash, HostLayout,
    HostOsKind, KeepAwakeMode, LinearIssue, LinearKeyState, MemberBranchFate, MemberSpawnPreview,
    OptionValues, PairingEndReason, PathKind, PathStatEntry, PendingDevice, PerfSample, PlanBoard,
    PlanIssue, PlanIssueDetail, PresetEntry, PresetLaunchJobSnapshot, PresetTarget, RecentWork,
    RecoverItemResult, RemoteState, RepoEntry, RootWorktreeEntry, ScreenExplanation,
    ScriptCommandPreview, Secret, SessionFacts, SessionFolder, SessionHistoryItem,
    SessionNoticeKind, SessionSnapshot, ShellChoice, SpawnConfig, StretchLine, SubagentListing,
    SuggestTarget, SummarizerKey, SummarizerProvider, SummarizerSettings, SummaryLine,
    SummarySource, SummaryTestResult, TabEntry, TranscriptSource, UserHooksWire,
    VscodeWorkspaceSuggestion, WorkShell, WorkSubagent, WorkspaceEntry, WorktreeCleanupFailure,
    WorktreeInfo, default_true,
};

/// Why a [`DaemonMessage::FileSnapshot`] carries no text. Set when the
/// daemon refuses to ship a side it judged non-text or over its size cap;
/// `old` and `new` are both empty in that case, so the client renders a
/// placeholder instead of a diff of garbage.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SnapshotUnavailable {
    /// A side is not text: a NUL byte in its first 8000 bytes, or bytes
    /// that are not valid UTF-8. Covers a PNG or an executable, and a file
    /// the worktree holds in a non-UTF-8 code page.
    Binary,
    /// A side is larger than the daemon's snapshot cap. `bytes` is the
    /// larger of the two sides' sizes and `limit` the cap that rejected it.
    TooLarge { bytes: u64, limit: u64 },
    /// Forward-compat fallback: a reason the current build doesn't know.
    /// The client renders its generic "cannot display this file" text.
    /// Daemon never constructs this directly.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[expect(
    clippy::large_enum_variant,
    reason = "`SessionUpdated` carries the whole canonical `SessionSnapshot`, the \
              wire's session shape; boxing it would churn every daemon and client \
              match arm that reads the session"
)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonMessage {
    /// `protocol_version` is the negotiated wire version the daemon picked
    /// from the intersection of its `SUPPORTED_PROTOCOL_VERSIONS` and the
    /// client's advertised set. `supported_versions` echoes the daemon's full
    /// support list so the client can dim feature-gated UI when running
    /// against an older daemon. `features` names the capabilities this daemon
    /// has beyond the negotiated version (`FEATURE_*` constants); a client
    /// keeps strings it does not know and offers a capability only when it is
    /// listed. Absent (and never sent) when empty.
    Welcome {
        protocol_version: u32,
        #[serde(default)]
        supported_versions: Vec<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        features: Vec<String>,
        /// This daemon's stable id, kept across restarts
        /// ([`crate::FEATURE_DAEMON_ID`]). Absent from a daemon that has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        daemon_id: Option<String>,
        /// Where the daemon sees this connection come from, decided by the
        /// listener that accepted it, never by anything the client sent. A
        /// hint for the client's UI (it may disable host-only controls); the
        /// daemon's own checks never read it back. Absent from an older
        /// daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<ConnectionOrigin>,
        /// The daemon build's version ([`crate::BUILD_VERSION`]), so a client can
        /// tell how old the host is. Absent from an older daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        build_version: Option<String>,
    },
    /// Reply to [`crate::ClientMessage::ListAccounts`], sent to the requester only:
    /// every account the host knows and the auto-switch state. `auto` is
    /// `None` on a host that cannot run auto-switch, and carries
    /// `enabled: false` while it is off. `request_id`
    /// echoes the id the request set (`None` when it set none).
    Accounts {
        #[serde(default)]
        accounts: Vec<AccountSnapshot>,
        #[serde(default)]
        auto: Option<AutoSwitchState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Broadcast to every client when the accounts or the auto-switch state
    /// change; the same two fields as [`DaemonMessage::Accounts`].
    AccountsUpdated {
        #[serde(default)]
        accounts: Vec<AccountSnapshot>,
        #[serde(default)]
        auto: Option<AutoSwitchState>,
    },
    /// Broadcast to every client when something happens to the host's
    /// accounts, such as a switch. A daemon that sends it lists
    /// [`crate::FEATURE_ACCOUNT_EVENTS`].
    AccountEvent {
        event: AccountEventKind,
    },
    /// The host's gate slots, sent at the initial state and on change by a
    /// daemon that lists [`crate::FEATURE_GATE_STATE`]. `None` means no gate state.
    GateState {
        #[serde(default)]
        state: Option<Box<GateState>>,
    },
    /// One performance sample of the host machine's CPU and memory, sent
    /// each interval to a connection that sent
    /// [`crate::ClientMessage::WatchPerf`] `on: true`, by a daemon that lists
    /// [`crate::FEATURE_PERF_MONITOR`].
    Perf {
        sample: PerfSample,
    },
    /// Every live dispatch run, sent after `Welcome` beside `Sessions` and
    /// again to a connection whose stream lagged, by a daemon that lists
    /// [`crate::FEATURE_DISPATCH_RUNS`].
    DispatchRuns {
        runs: Vec<DispatchRunSnapshot>,
    },
    /// A dispatch run appeared or changed.
    DispatchRunUpdated {
        run: DispatchRunSnapshot,
    },
    /// A dispatch run ended: its live-run file went, or its process died.
    DispatchRunRemoved {
        run_id: String,
    },
    /// The answer to a [`crate::ClientMessage::SetGateSlotCount`] that was written,
    /// echoing its `kind`, `count` and `request_id`.
    GateSlotCountSet {
        kind: GateSlotKind,
        #[serde(default)]
        count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The answer to [`crate::ClientMessage::GateHistory`]: the recent runs, every
    /// open run (a run may be in both lists), and one summary row per
    /// repository, command and remote flag over the last seven days.
    GateHistory {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default)]
        runs: Vec<GateHistoryRun>,
        #[serde(default)]
        open: Vec<GateHistoryRun>,
        #[serde(default)]
        summary: Vec<GateCommandSummary>,
    },
    /// The answer to [`crate::ClientMessage::GetCosts`], echoing its `request_id`.
    /// `report` is `None` when this daemon keeps no costs (no accounts
    /// service, or an elevated daemon) or the report could not be built.
    Costs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report: Option<CostsReport>,
    },
    /// A daemon-driven account login's progress
    /// ([`crate::ClientMessage::StartAccountLogin`]): `started` once its terminal
    /// session (`session_id`) runs, then exactly one of `succeeded`,
    /// `failed` or `cancelled`, with `message` saying why when there is
    /// more to say. Broadcast to every client with `request_id` `None`; the
    /// requester of a start, or of a cancel, also gets its answer directly,
    /// echoing its `request_id`.
    AccountLogin {
        state: AccountLoginState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    AuthFailed {
        reason: String,
    },
    /// Acknowledgement that the daemon has finished its
    /// [`crate::ClientMessage::Shutdown`] teardown (`shutdown_all` complete; the
    /// daemon will exit imminently). Clients listening for this can close
    /// their window without waiting for the WebSocket itself to close —
    /// the daemon-side WS Close is wedged by the time the handler returns
    /// because of how axum drops the upgraded socket, and on Windows the
    /// TCP FIN can take several seconds to surface in `WebView2`.
    /// Additive on top of protocol v15 (no version bump): older clients
    /// route this through `InboundDaemonMessage::Unknown` and ignore it.
    ShutdownAck {},
    /// Per-member branch fate for a pending discard. Reply to
    /// [`crate::ClientMessage::PreviewDiscard`].
    DiscardPreview {
        session_id: String,
        members: Vec<MemberBranchFate>,
    },
    Repos {
        repos: Vec<RepoEntry>,
    },
    Workspaces {
        workspaces: Vec<WorkspaceEntry>,
    },
    VscodeWorkspaceSuggestion {
        repo_id: String,
        suggestion: VscodeWorkspaceSuggestion,
    },
    VscodeWorkspacesScanned {
        path: String,
        suggestions: Vec<VscodeWorkspaceSuggestion>,
    },
    Branches {
        repo_id: String,
        branches: Vec<String>,
        current: Option<String>,
        /// Remote-tracking branches as short names (`origin/main`), so the
        /// base-branch picker can offer a ref that is actually current
        /// rather than only long-stale local ones.
        #[serde(default)]
        remote_branches: Vec<String>,
    },
    /// Reply to [`crate::ClientMessage::ListWorktrees`]. Lists all non-main
    /// worktrees for the given repo, each annotated with whether an active
    /// session is currently using it.
    Worktrees {
        repo_id: String,
        worktrees: Vec<WorktreeInfo>,
    },
    /// Reply to [`crate::ClientMessage::SuggestBranchName`]: a branch name free in
    /// every member repo. `target` echoes the request so a client with several
    /// open spawn forms can route the reply to the one that asked, and
    /// `request_id` echoes the id that request set (`None` when it set none).
    BranchNameSuggestion {
        target: SuggestTarget,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Broadcast whenever the worktrees root changes — fired both in
    /// response to [`crate::ClientMessage::SetWorktreesRoot`] and at first
    /// `Welcome` so a freshly-connected client knows the current value
    /// without polling. `is_override` is true iff the active path came
    /// from the user setting (vs the env/default fallback).
    WorktreesRootChanged {
        root: String,
        is_override: bool,
    },
    /// Retired with LAN access: it stays decodable, and the daemon never
    /// sends it.
    LanStatus {
        enabled: bool,
        port: u16,
        fingerprint: Option<String>,
        addresses: Vec<String>,
    },
    /// Current keep-awake state. Broadcast in response to
    /// [`crate::ClientMessage::SetKeepAwakeMode`] and whenever the hold engages or
    /// releases as sessions change, and sent once at initial state so a
    /// freshly-connected client can render the Settings UI without polling.
    /// `mode` is the persisted user setting and `enabled` is `mode` other
    /// than [`KeepAwakeMode::Off`]; `active` is true iff the OS hold is
    /// currently engaged — a session meets the mode's condition.
    KeepAwakeStatus {
        enabled: bool,
        #[serde(default)]
        mode: KeepAwakeMode,
        active: bool,
    },
    /// Whether the daemon's log filter runs at the detailed level. Broadcast
    /// in response to [`crate::ClientMessage::SetDetailedLogging`] and sent once at
    /// initial state, so a freshly-connected client renders the switch
    /// without polling.
    DetailedLogging {
        enabled: bool,
    },
    /// Every registered agent's launch command, blank when unset. Sent once
    /// at initial state and broadcast after every
    /// [`crate::ClientMessage::SetAgentCommand`].
    AgentCommands {
        commands: Vec<AgentCommandEntry>,
    },
    /// The host's effective default shell: the stored choice, or `auto` when
    /// nothing is stored or the stored id is unknown. Sent once at initial
    /// state and broadcast after every [`crate::ClientMessage::SetDefaultShell`].
    DefaultShell {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
    },
    /// The host's finished-subagent listing rule, as stored. Sent once at
    /// initial state and broadcast after every
    /// [`crate::ClientMessage::SetSubagentListing`].
    SubagentListing {
        listing: SubagentListing,
    },
    /// The host's default-shell choices, in the order the Settings row lists
    /// them, Automatic first and Custom last. Sent only to the client that
    /// asked with [`crate::ClientMessage::ListShellChoices`].
    ShellChoices {
        choices: Vec<ShellChoice>,
    },
    /// How far `agent`'s user settings file holds the daemon's hooks. Sent
    /// only to the client that asked with
    /// [`crate::ClientMessage::GetAgentUserHooks`] or
    /// [`crate::ClientMessage::SetAgentUserHooks`]; after a failed Set it carries the
    /// file's current state and `error`.
    AgentUserHooks {
        agent: AgentId,
        #[serde(default)]
        state: UserHooksWire,
        /// The settings file the state was read from, as the daemon's host
        /// writes it; `None` when the state is `unsupported`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// Why the request failed, naming the file and the cause.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// The request's `request_id`, echoed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Every registered agent's descriptor, in the daemon's order. Sent once
    /// per connection, after `Welcome` and before `Sessions`.
    Agents {
        agents: Vec<AgentDescriptor>,
    },
    /// Every agent's Settings page values, keyed by agent. Sent after
    /// [`DaemonMessage::Agents`] at initial state and broadcast after every
    /// [`crate::ClientMessage::SetAgentSettings`].
    AgentSettings {
        settings: std::collections::BTreeMap<AgentId, OptionValues>,
    },
    /// Current remote (Tailscale) access status. Sent once at initial state
    /// and broadcast on every change: a [`crate::ClientMessage::ConfigureRemote`],
    /// or the tailnet listener's own state moving (Tailscale going down, a
    /// certificate loading, a rename). `enabled` is the persisted
    /// `remote.json` switch, `port` its configured port, and `state` what the
    /// listener is doing. It never carries a token.
    RemoteStatus {
        enabled: bool,
        port: u16,
        state: RemoteState,
    },
    /// How the daemon's start-up resume went: `resumed` sessions came back
    /// continuing their own conversation, and `left_in_recover` stayed for
    /// Recover because they could not be resumed. Sent at most once to each
    /// client in a daemon run: at initial state when the resume has already
    /// finished, or when it finishes for a client that connected while it
    /// ran. A start with nothing to resume sends none.
    ResumeReport {
        resumed: u32,
        left_in_recover: u32,
    },
    /// The agent of session `session_id`, which runs inside the session's
    /// shell, ended and left the shell in the pane. Sent to every client once
    /// per agent run: on the agent's `SessionEnd` hook, or once the shell's
    /// prompt is back on screen when no hook said so.
    AgentExited {
        session_id: String,
    },
    /// Something the daemon did, or would not do, to session `session_id`'s
    /// terminal on its own, for the client to tell the user. Sent to every
    /// client.
    SessionNotice {
        session_id: String,
        notice: SessionNoticeKind,
    },
    /// Retired with LAN pairing: it stays decodable, and the daemon never
    /// sends it.
    PairingStarted {
        code: String,
        ttl_secs: u32,
    },
    /// Retired with LAN pairing: it stays decodable, and the daemon never
    /// sends it.
    PairingEnded {
        reason: PairingEndReason,
    },
    /// Reply to [`crate::ClientMessage::InspectWorktreesRoot`]. Carries every
    /// `wt.<branch>/` group discovered under the current root, plus a
    /// snapshot of the root path itself so the client can reconcile
    /// against any concurrent root change.
    WorktreesRootSnapshot {
        root: String,
        is_override: bool,
        entries: Vec<RootWorktreeEntry>,
    },
    /// Emitted by `discard_session` (and by the retry handler) when one
    /// or more member worktrees survived every cleanup attempt — git
    /// remove failed, the retry failed, and `fs::remove_dir_all` also
    /// failed (the directory is wedged by open handles, almost always
    /// from grandchild processes the PTY kill didn't reach: dev servers,
    /// build subprocesses, the user's editor, etc.). The frontend shows
    /// the list of locking processes (Restart Manager API on Windows;
    /// empty list elsewhere) and offers Kill-and-retry / Open-in-Explorer
    /// / Ignore. See [`crate::ClientMessage::RetryWorktreeCleanup`].
    WorktreeCleanupFailed {
        session_id: String,
        /// Human-readable label for the discarded session (e.g. the
        /// branch name) so the modal can identify which session this is
        /// about without the frontend having to look it up.
        session_label: String,
        failures: Vec<WorktreeCleanupFailure>,
    },
    Sessions {
        sessions: Vec<SessionSnapshot>,
    },
    SessionUpdated {
        session: SessionSnapshot,
        /// The `request_id` of the spawn, duplicate or session appearance
        /// change this reply answers; only on the reply sent to the
        /// requester, never on a broadcast.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    SessionRemoved {
        session_id: String,
    },
    /// An in-place spawn (`SpawnTarget::Single { use_worktree: false }`) would
    /// switch a dirty working tree to a different branch. The daemon declines
    /// rather than touch uncommitted work, and asks the client how to proceed;
    /// the client confirms by resending the same spawn with a `checkout_strategy`
    /// of `Carry` or `Stash`.
    CheckoutConfirmRequired {
        repo_id: String,
        branch: String,
        /// Count of uncommitted (index + worktree) changes that would be
        /// affected, for the confirmation prompt.
        dirty_count: u32,
        /// The `request_id` of the spawn this prompt declines; only the
        /// requester receives the prompt. Absent from older daemons.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Reply to [`crate::ClientMessage::GetSpawnConfig`]. `config` is `None` when
    /// the session no longer exists or pre-dates spawn-config persistence
    /// (orphan sidecars written before v13). UIs that prefilled a dialog
    /// optimistically should fall back to Settings defaults in that case.
    /// The config's `extra_env` carries references, never secret values.
    SpawnConfigReply {
        session_id: String,
        config: Option<SpawnConfig>,
    },
    PtyOutput {
        session_id: String,
        data_b64: String,
    },
    Attention {
        session_id: String,
        reason: AttentionReason,
    },
    /// A one-shot alert for a waiting session, for clients to toast.
    WaitingAlert {
        session_id: String,
        #[serde(default)]
        kind: Option<AlertKind>,
        /// At most 100 characters, for the toast body.
        notification: String,
        source: SummarySource,
    },
    WorkspaceSpawnPreview {
        workspace_id: String,
        branch_name: String,
        per_member: Vec<MemberSpawnPreview>,
        /// The `request_id` of the [`crate::ClientMessage::PreviewWorkspaceSpawn`] this
        /// answers; absent when the request carried none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Reply to [`crate::ClientMessage::PreviewSpawn`].
    SpawnPreview {
        repo_id: String,
        branch_name: String,
        preview: MemberSpawnPreview,
        /// The `request_id` of the [`crate::ClientMessage::PreviewSpawn`] this
        /// answers; absent when the request carried none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Reply to [`crate::ClientMessage::FetchRepo`]. `error` carries git's message
    /// when the fetch failed; the client reports it as a freshness caveat
    /// rather than an error, since a stale comparison is still usable.
    RepoFetched {
        repo_id: String,
        error: Option<String>,
    },
    Commits {
        repo_id: String,
        commits: Vec<GitCommit>,
        /// Echoed from the request so the client can tell whether this is
        /// a fresh listing (`offset == 0`, replace local state) or an
        /// append for "load more" (`offset > 0`, push onto the existing
        /// list).
        #[serde(default)]
        offset: u32,
        /// Echoed from the request so the sidebar can route the response
        /// to the correct workspace section.
        #[serde(default)]
        worktree_path: Option<String>,
    },
    CommitDetail {
        repo_id: String,
        detail: GitCommitDetail,
    },
    FileDiff {
        repo_id: String,
        path: String,
        against: Option<String>,
        diff: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    RemoteUrl(GitRemoteUrl),
    RepoStatus {
        repo_id: String,
        /// Files with index-vs-HEAD differences (the "STAGED" bucket).
        /// `status` is the porcelain X column (`A`, `M`, `D`, `R`).
        index_changes: Vec<GitFileChange>,
        /// Files with worktree-vs-index differences (the "CHANGES" bucket).
        /// `status` is the porcelain Y column. Untracked files appear here
        /// with `status = "?"`.
        worktree_changes: Vec<GitFileChange>,
        /// `None` = registered repo's main tree; `Some(path)` = the session
        /// worktree the status was computed against. The sidebar uses this
        /// to route events to the correct workspace section.
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Successful response to [`crate::ClientMessage::CommitRepo`].
    CommitOk {
        repo_id: String,
        sha: String,
        short_sha: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Failure response to a stage/unstage/commit/discard/stash request.
    /// `operation` is one of `"stage"`, `"unstage"`, `"commit"`,
    /// `"discard"`, `"stash_push"`, `"stash_pop"`, `"stash_apply"`,
    /// `"stash_drop"` so the UI can attribute the error.
    GitWriteError {
        repo_id: String,
        operation: String,
        error: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Response to [`crate::ClientMessage::ListStashes`] and a broadcast after any
    /// successful stash push/pop/drop. Carries the full current stash list
    /// in `stash@{0}` → `stash@{N}` order (newest first).
    Stashes {
        repo_id: String,
        stashes: Vec<GitStash>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Response to [`crate::ClientMessage::OpenDiffTab`]. Carries the tab id (new
    /// or pre-existing) so the requesting client can activate it.
    DiffTabOpened {
        id: String,
        tab_id: String,
    },
    /// Response to [`crate::ClientMessage::OpenViewerTab`]. Carries the tab id (new
    /// or pre-existing) so the requesting client can activate it.
    ViewerTabOpened {
        id: String,
        tab_id: String,
    },
    /// Response to [`crate::ClientMessage::OpenFollowTab`]. Carries the tab id (new
    /// or pre-existing) so the requesting client can activate it.
    FollowTabOpened {
        id: String,
        tab_id: String,
    },
    /// Response to [`crate::ClientMessage::OpenDashboardTab`]. Carries the tab id
    /// (new or pre-existing) so the requesting client can activate it.
    DashboardTabOpened {
        id: String,
        tab_id: String,
    },
    /// Response to [`crate::ClientMessage::OpenCostsTab`]. Carries the tab id (new
    /// or pre-existing) so the requesting client can activate it.
    CostsTabOpened {
        id: String,
        tab_id: String,
    },
    /// Response to [`crate::ClientMessage::OpenPlanTab`]. Carries the tab id (new
    /// or pre-existing) so the requesting client can activate it.
    PlanTabOpened {
        id: String,
        tab_id: String,
    },
    /// The summarizer's settings, providers, key states and the day's spend.
    /// Sent on connect and on every change.
    SummarizerStatus {
        settings: SummarizerSettings,
        providers: Vec<SummarizerProvider>,
        keys: Vec<SummarizerKey>,
        spend_today_usd: f64,
        cap_reached: bool,
    },
    /// The answer to [`crate::ClientMessage::TestSummary`], to its requester alone.
    SummaryTest {
        result: SummaryTestResult,
        latency_ms: u64,
        cost_usd: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Every session's facts and the day's totals, to Dashboard watchers
    /// only (see [`crate::ClientMessage::WatchDashboard`]).
    DashboardFacts {
        facts: Vec<SessionFacts>,
        totals: DayTotals,
        /// When the issue cache last synced; `None` before the first sync.
        #[serde(default)]
        linear_synced_at: Option<DateTime<Utc>>,
    },
    /// The answer to [`crate::ClientMessage::DumpScreen`]: the session's grid as
    /// plain-text rows (trailing spaces trimmed) and its rules' trace over it.
    ScreenDump {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        cols: u16,
        rows: u16,
        #[serde(default)]
        grid: Vec<String>,
        #[serde(default)]
        title: Option<String>,
        /// The session's agent; `None` for a plain shell.
        #[serde(default)]
        agent: Option<AgentId>,
        #[serde(default)]
        explanation: ScreenExplanation,
    },
    /// The answer to [`crate::ClientMessage::SendFallbackPush`]: how many phones
    /// are registered for relay push (`phones`), and for how many of them the
    /// relay took the push (`sent`).
    FallbackPushSent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        phones: u32,
        sent: u32,
    },
    /// The answer to [`crate::ClientMessage::GetSessionDetail`].
    SessionDetail {
        session_id: String,
        /// The whole summary ring, newest first.
        #[serde(default)]
        lines: Vec<SummaryLine>,
        /// The session's first real user prompt, at most 2 KB.
        #[serde(default)]
        prompt: Option<String>,
        #[serde(default)]
        work: RecentWork,
        /// When the session started; `None` from a daemon that predates it.
        #[serde(default)]
        started_at: Option<DateTime<Utc>>,
        /// The worktree path of each of the session's members, in member
        /// order.
        #[serde(default)]
        worktrees: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The activity track's stretches over the last `hours` hours, to
    /// Dashboard watchers only.
    ActivityTracks {
        now: DateTime<Utc>,
        hours: u32,
        segments: Vec<ActivitySegment>,
    },
    /// Response to [`crate::ClientMessage::GetFileSnapshot`]. `old` + `new` are
    /// the file contents Monaco's `DiffEditor` needs to render. `language`
    /// is an extension-derived hint (e.g. `"typescript"`, `"rust"`); the
    /// client uses it to set Monaco's model language for syntax
    /// highlighting. `unavailable` is set when the daemon refused a side
    /// as binary or oversized, in which case `old` and `new` are both
    /// empty; absent for an ordinary text diff.
    FileSnapshot {
        id: String,
        repo_id: String,
        path: String,
        against: Option<String>,
        old: String,
        new: String,
        language: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unavailable: Option<SnapshotUnavailable>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Failure response to [`crate::ClientMessage::GetFileSnapshot`].
    FileSnapshotError {
        id: String,
        repo_id: String,
        path: String,
        against: Option<String>,
        error: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// First response to [`crate::ClientMessage::FetchFile`]. `resolved_path` is the
    /// canonical host path of the file, as display text; `size` is its
    /// length in bytes when the transfer began.
    FileFetchStarted {
        id: String,
        resolved_path: String,
        size: u64,
    },
    /// One piece of a [`crate::ClientMessage::FetchFile`] or
    /// [`crate::ClientMessage::FetchFolder`] transfer, base64-encoded. `seq` counts
    /// from 0; concatenating the chunks in order gives the file, or the
    /// folder's archive.
    FileChunk {
        id: String,
        seq: u64,
        data_b64: String,
    },
    /// The [`crate::ClientMessage::FetchFile`] or [`crate::ClientMessage::FetchFolder`]
    /// transfer finished; every chunk has been sent.
    FileFetchDone {
        id: String,
    },
    /// The [`crate::ClientMessage::FetchFile`] or [`crate::ClientMessage::FetchFolder`]
    /// transfer failed (refused path, directory for a file, file for a
    /// folder, a folder over its limits, unreadable file). No further
    /// messages for `id` follow.
    FileFetchError {
        id: String,
        error: String,
    },
    /// First response to an accepted [`crate::ClientMessage::FetchFolder`].
    /// `resolved_path` is the canonical host path of the folder, as display
    /// text; `files` and `bytes` count the files the archive holds and their
    /// total size uncompressed, as the walk found them. A file that shrinks
    /// or goes after the walk sends less, never more.
    FolderFetchStarted {
        id: String,
        resolved_path: String,
        files: u64,
        bytes: u64,
    },
    /// The answer to [`crate::ClientMessage::StatPath`]: what the path names, its
    /// size in bytes for a file (0 for anything else), and when it last
    /// changed.
    PathStat {
        id: String,
        kind: PathKind,
        size: u64,
        /// When it last changed, in milliseconds since the Unix epoch (UTC),
        /// when the host can say; absent from a host that cannot, and from a
        /// missing or refused path.
        #[serde(default)]
        modified: Option<i64>,
    },
    /// The answer to [`crate::ClientMessage::StatPaths`]: one entry per target, in
    /// the request's order.
    PathStats {
        id: String,
        stats: Vec<PathStatEntry>,
    },
    /// The answer to [`crate::ClientMessage::GetHostInfo`]: the host's OS, its
    /// user's home folder (none when the host cannot say) and its roots
    /// (each drive on Windows, as `C:\`; `/` elsewhere), as display text.
    HostInfo {
        id: String,
        os: HostOsKind,
        home: Option<String>,
        roots: Vec<String>,
    },
    /// The answer to [`crate::ClientMessage::ListDir`]: one page of the folder's
    /// entries, in order. `path` is the path exactly as the client sent it,
    /// so it can be sent again for the next page or a subfolder.
    /// `next_cursor` is sent back for the next page; none ends the listing.
    /// `error` says why the folder could not be listed (with no entries).
    DirListing {
        id: String,
        path: String,
        entries: Vec<DirEntry>,
        #[serde(default)]
        next_cursor: Option<String>,
        #[serde(default)]
        error: Option<String>,
    },
    /// The answer to [`crate::ClientMessage::ListSessionFolders`]: a workspace's
    /// member worktrees, registered paths and git worktrees, in member order,
    /// or for a shell the repo holding its working directory. A hint: the
    /// check at fetch time is the boundary. `error` carries an unknown
    /// session, or the reason a repo's worktrees could not be read, with the
    /// folders that did read.
    SessionFolders {
        id: String,
        folders: Vec<SessionFolder>,
        #[serde(default)]
        error: Option<String>,
    },
    /// The answer to [`crate::ClientMessage::UploadFile`]: the file is saved at
    /// `path`, the absolute host path as display text.
    FileUploaded {
        request_id: String,
        session_id: String,
        path: String,
    },
    /// The host has launched the installer for `version`; it restarts
    /// shortly. The answer to [`crate::ClientMessage::RemoteUpdate`].
    RemoteUpdateStarted {
        request_id: String,
        version: String,
    },
    /// How the last update of this host ended, from what the updater
    /// recorded; sent to every connection after its `Welcome` while the
    /// daemon holds one.
    HostUpdateResult {
        /// The version replaced; `None` on a first install.
        #[serde(default)]
        from: Option<String>,
        /// The version the update installs.
        to: String,
        /// Whether the update is in place.
        ok: bool,
        /// The line that says what happened.
        message: String,
    },
    /// A host update was asked for and will go ahead in `seconds` unless a
    /// local connection sends [`crate::ClientMessage::CancelHostUpdate`] with this
    /// `update_id`. Sent only to local connections: to each one attached
    /// when the countdown starts, and with the seconds left to one that
    /// connects or lags during it. `update_id` is the daemon's own id,
    /// never the requester's `request_id`; `requested_by` is display text
    /// naming who asked.
    HostUpdateScheduled {
        update_id: String,
        requested_by: String,
        version: String,
        seconds: u32,
    },
    /// The countdown for `update_id` ended uncancelled: the update goes
    /// ahead now. Sent to local connections before the installer starts,
    /// so the app can quit first; the daemon waits a while for it to.
    HostUpdateLaunched {
        update_id: String,
    },
    /// The update counting down as `update_id` was cancelled and will not
    /// run. Sent only to local connections.
    HostUpdateCanceled {
        update_id: String,
    },
    /// The answer to [`crate::ClientMessage::UpdateConnectedClients`]: how many
    /// connections were told to update themselves (`native`), told to reload
    /// (`phones`), and left out because they cannot update themselves
    /// (`too_old`).
    ConnectedClientsNotified {
        request_id: Option<String>,
        native: u32,
        phones: u32,
        too_old: u32,
    },
    /// The host asked this client to update itself by the rule every update
    /// follows: fetch the newest official release itself and check its hash.
    /// `update_id` is the host's id for the request; `requested_by` is
    /// display text naming who asked. The client runs the countdown.
    UpdateYourself {
        update_id: String,
        requested_by: String,
    },
    /// The host offers a newer phone app: reload the page. Sent to each phone
    /// connection.
    ReloadApp,
    /// Bytes of a file followed by [`crate::ClientMessage::TailFile`], base64,
    /// at most 64 KiB a message. `path` is the path as the request named it;
    /// `offset` is the file offset of the first byte. `reset` marks a
    /// follow's first message (a restarted follow's included), and later
    /// means the file shrank, was replaced or rewritten, came back after
    /// going missing, or grew by more than 64 KiB since the last message
    /// (this data is then its last 64 KiB): the client drops what it holds,
    /// chunks that arrived before this one included, and starts over from
    /// this data.
    FileTail {
        session_id: String,
        path: String,
        data_b64: String,
        offset: u64,
        #[serde(default)]
        reset: bool,
    },
    /// Bytes of a gate run's log followed by
    /// [`crate::ClientMessage::TailGateLog`], base64, at most 64 KiB a
    /// message, read as [`Self::FileTail`] reads its file. `pid` and
    /// `started` name the run as the request named it; `offset` is the file
    /// offset of the first byte. `reset` marks a follow's first message (a
    /// restarted follow's included), and later means the log shrank, was
    /// replaced or rewritten, came back after going missing, or grew by more
    /// than 64 KiB since the last message (this data is then its last
    /// 64 KiB): the client drops what it holds, chunks that arrived before
    /// this one included, and starts over from this data.
    GateLogTail {
        pid: u32,
        started: DateTime<Utc>,
        data_b64: String,
        offset: u64,
        #[serde(default)]
        reset: bool,
    },
    /// The outline of a gate log viewed by
    /// [`crate::ClientMessage::ViewGateLog`], whole each time: sent after the
    /// view's first lines and after every `reset`, then at most once a second
    /// while it changes. `pid` and `started` name the run as the request
    /// named it.
    GateLogOutline {
        pid: u32,
        started: DateTime<Utc>,
        /// The time of the log's first stamped line, which every time in
        /// milliseconds counts from; `None` while the log has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        begun_at: Option<DateTime<Utc>>,
        /// The run's stages, in the order it first entered them.
        stages: Vec<GateLogStage>,
        /// The first failures, in the log's order.
        failures: Vec<GateLogFailure>,
        /// Whether the log holds more failures than are listed.
        more_failures: bool,
        /// The programs that used the most CPU, the busiest first.
        programs: Vec<GateLogProgram>,
    },
    /// Lines in a row of a gate log viewed by
    /// [`crate::ClientMessage::ViewGateLog`], at most 1,000 and 256 KiB of
    /// text. With a `request_id` they answer that
    /// [`crate::ClientMessage::ReadGateLogLines`]. Without one they are the
    /// newest of the lines that are new or changed, which replace the ones the
    /// client holds under their numbers.
    GateLogLines {
        pid: u32,
        started: DateTime<Utc>,
        /// The number of the first of `lines`, counted from 0.
        first: u64,
        lines: Vec<GateLogLine>,
        /// How many lines the log has.
        total: u64,
        /// The client drops every line and the outline it holds and starts
        /// over from this message: the first one a view sends unasked, and
        /// later one of a log that shrank, was replaced or rewritten, or came
        /// back after going missing. An answer to a request never carries it,
        /// and can come before the view's first while the log is missing.
        #[serde(default)]
        reset: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The lines of a viewed gate log that a
    /// [`crate::ClientMessage::FindInGateLog`] found, sent after what the
    /// view sent of the same read of the log. `pid` and `started` name the
    /// run as the request named it.
    GateLogMatches {
        pid: u32,
        started: DateTime<Utc>,
        request_id: String,
        /// The numbers of the matching lines at or after the search's
        /// `from`, in order, at most 1,000.
        lines: Vec<u64>,
        /// The number of the first line not searched: the log's line count
        /// when it was searched to its end, the last match's number + 1 when
        /// `more`. The search's `from` when nothing was searched (an empty
        /// query, or a log missing for now). Unasked lines whose `first` is
        /// below it replaced lines already searched.
        searched: u64,
        /// Whether the search stopped at 1,000 matches with lines left to
        /// search.
        more: bool,
    },
    /// Persisted scrollback bytes (raw PTY output for interactive sessions,
    /// raw stream-json lines for headless), base64-encoded. `truncated` is
    /// true when the on-disk ring buffer overflowed at some point and the
    /// caller should surface "earlier output discarded" to the user.
    Scrollback {
        session_id: String,
        data_b64: String,
        truncated: bool,
        /// The `request_id` of the [`crate::ClientMessage::LoadScrollback`] this
        /// reply answers; only the requester receives it. When set, this
        /// reply is queued before any `PtyOutput` from the forwarder that
        /// request starts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// True only when this reply came from a live snapshot, the
        /// connection's previous forwarder for the session has fully
        /// stopped, and a new forwarder starts after this reply: output the
        /// client held back before it is then already in the history. Known
        /// limit: under heavy output the lifecycle task's drain can lag, and
        /// the snapshot then misses chunks the old forwarder delivered.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        forwarder_restarted: bool,
    },
    /// Initial tab snapshot sent on connect.
    Tabs {
        tabs: Vec<TabEntry>,
    },
    /// Sent instead of [`DaemonMessage::Tabs`] when a client connects with a
    /// `client_id` the daemon has never seen. The client shows a first-connect
    /// chooser and replies with [`crate::ClientMessage::InitLayout`]; the daemon then
    /// creates the layout and sends `Tabs`. Clients that don't recognize this
    /// message (older builds) just won't render tabs until they send any tab
    /// mutation, which lazily creates an empty layout.
    LayoutInitRequired {
        /// Whether a pre-per-client global layout is available to adopt.
        has_legacy: bool,
        /// Count of currently-running sessions (for the "open all" option).
        active_session_count: u32,
        /// Other clients' non-empty layouts that can be cloned.
        clonable: Vec<ClonableLayout>,
    },
    /// Answer to [`crate::ClientMessage::ListHostLayouts`]: the daemon's own hostname
    /// and every other client's non-empty layout on it. The host's own layout
    /// is the one whose `name` equals `host_name`, and none when either is
    /// `None`.
    HostLayouts {
        /// The daemon's own hostname; `None` when it cannot be read.
        #[serde(default)]
        host_name: Option<String>,
        layouts: Vec<HostLayout>,
        /// Echoed from the [`crate::ClientMessage::ListHostLayouts`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Broadcast on any structural change to a single tab (create, rename,
    /// split, close pane, ratio adjustment, move, session-prune).
    TabUpdated {
        tab: TabEntry,
    },
    /// Broadcast when a tab is closed (explicit close or last pane removed).
    TabRemoved {
        tab_id: String,
    },
    /// Cheap broadcast for drag-reorder; avoids resending full `TabEntry`
    /// payloads.
    TabsReordered {
        ordered_ids: Vec<String>,
    },
    /// Manual sidebar-container order. Broadcast on initial connect (so
    /// new clients render in the persisted order) and after every
    /// successful `ReorderContainers`. An empty vec means "no manual
    /// order is set; client should fall back to alphabetical".
    ContainersReordered {
        ordered: Vec<ContainerRef>,
    },
    /// Broadcast after a successful `ReorderSessions` and replayed on
    /// initial connect for every container that has a stored order.
    SessionsReordered {
        container_id: String,
        ordered_ids: Vec<String>,
    },
    /// Response to [`crate::ClientMessage::ParseVscodeWorkspace`].
    VscodeWorkspaceParsed {
        suggestion: VscodeWorkspaceSuggestion,
    },
    /// Response to [`crate::ClientMessage::ListPresets`], echoing its `request_id`.
    Presets {
        target: PresetTarget,
        entries: Vec<PresetEntry>,
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Streamed updates while a `LaunchPreset` batch runs. UI uses
    /// `current_tab_id` to auto-switch into the freshly populated tab.
    PresetLaunchProgress {
        #[serde(default)]
        job_id: String,
        preset_id: String,
        total: u32,
        launched: u32,
        /// Most-recent tab the launcher is filling. `None` when the preset's
        /// `tab_grouping` is `None` (sessions go to sidebar only).
        #[serde(default)]
        current_tab_id: Option<String>,
        /// All tabs created during this launch so far, in creation order.
        #[serde(default)]
        tab_ids: Vec<String>,
    },
    /// Emitted when a batch fails partway. Sessions and tabs already
    /// created are kept; the user can decide what to do with them.
    PresetLaunchFailed {
        #[serde(default)]
        job_id: String,
        preset_id: String,
        error: String,
        #[serde(default)]
        partial_session_ids: Vec<String>,
        #[serde(default)]
        partial_tab_ids: Vec<String>,
    },
    /// Streamed snapshot of the daemon-visible preset launch job. Future UI
    /// progress and cancellation surfaces key off this job id.
    PresetLaunchJobUpdated {
        job: PresetLaunchJobSnapshot,
    },
    /// Response to [`crate::ClientMessage::PreviewPreset`]. Echoes the request `id`
    /// so the caller can correlate; carries the resolved prompts list.
    PresetPreview {
        id: String,
        prompts: Vec<String>,
    },
    /// Failure response to [`crate::ClientMessage::PreviewPreset`]. The dialog
    /// surfaces `error` to the user; `id` correlates against the in-flight
    /// request so stale responses can be dropped.
    PresetPreviewError {
        id: String,
        error: String,
    },
    /// Successful response to [`crate::ClientMessage::ResolvePresetScripts`].
    /// `values` carries the *full* resolved variable map (user inputs +
    /// script outputs), ready to be passed to `LaunchPreset` as-is.
    /// `executed_commands` lets the dialog confirm to the user which
    /// commands actually ran, even if their `args` contained env or var
    /// substitution that wasn't obvious in the unresolved form.
    PresetScriptsResolved {
        id: String,
        values: Vec<(String, String)>,
        executed_commands: Vec<ScriptCommandPreview>,
    },
    /// Failure response to [`crate::ClientMessage::ResolvePresetScripts`].
    /// `variable_name` names the variable whose resolution failed (a script
    /// variable or any other), so the dialog can mark it; it is absent when
    /// the failure came before any variable was resolved.
    PresetScriptsError {
        id: String,
        error: String,
        #[serde(default)]
        variable_name: Option<String>,
    },
    Error {
        message: String,
        /// The `request_id` of the spawn, duplicate, session appearance
        /// change or git read (`RepoStatus`, `ListStashes`, `ListCommits`,
        /// `GetCommit`, `GetRemoteUrl`), spawn preview (`PreviewSpawn`,
        /// `PreviewWorkspaceSpawn`), branch-name suggestion
        /// (`SuggestBranchName`), preset list (`ListPresets`), an upload
        /// (`UploadFile`), a host update (`RemoteUpdate`) or chat request
        /// (`LoadChat`, `LoadSummary`, `ChatSend`, `ChatAnswer`) that failed,
        /// on the reply to its requester.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// The failure's stable machine-readable code, one of
        /// [`crate::error_codes`]; a client keeps a code it does not know as an
        /// opaque string. `None` from a daemon that predates codes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    /// A user-requested action was refused or failed in a way that warrants a
    /// blocking modal rather than a transient toast — e.g. a worktree spawn
    /// that collided with an in-use worktree, or a "remove worktree" discard
    /// blocked because another live session still uses it. `title` is the
    /// modal heading, `detail` the explanation, and `hint` an optional
    /// actionable next step.
    ActionFailed {
        title: String,
        detail: String,
        #[serde(default)]
        hint: Option<String>,
        /// The `request_id` of the spawn, duplicate or session appearance
        /// change that failed, on the reply to its requester.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The ended-session history, newest end first. Sent to the requester of
    /// [`crate::ClientMessage::ListSessionHistory`] with its `request_id`, and
    /// broadcast with `request_id: null` whenever the history changes.
    SessionHistory {
        #[serde(default)]
        request_id: Option<String>,
        items: Vec<SessionHistoryItem>,
    },
    /// The outcome of [`crate::ClientMessage::RecoverSessions`], one result per item
    /// in request order, sent to the requester only.
    RecoverResult {
        #[serde(default)]
        request_id: Option<String>,
        results: Vec<RecoverItemResult>,
    },
    /// The answer to [`crate::ClientMessage::ListEnvNames`], sent to the requester
    /// only with its `request_id`: every variable set to a non-empty value in
    /// the daemon's environment, the user environment or the system
    /// environment, with the scopes it is set in. Names only, never values.
    EnvNames {
        names: Vec<EnvName>,
        #[serde(default)]
        request_id: Option<String>,
    },
    /// The asking device's pairing request is waiting for the owner, sent to
    /// that device with its request id.
    DevicePairPending {
        request_id: String,
        /// How long the request stays open for approval.
        expires_in_secs: u64,
    },
    /// How a device's pairing request ended, sent to the asking device.
    DevicePairDecided {
        request_id: String,
        outcome: DevicePairOutcome,
    },
    /// The issued token, sent once to the device that redeemed its code.
    /// `token` never prints in `{:?}`.
    DeviceToken {
        device_id: String,
        token: Secret,
    },
    /// A pairing step on the asking device failed; nothing was issued.
    DevicePairFailed {
        reason: String,
    },
    /// The waiting pairing requests, sent to the owner's local client.
    PendingDevices {
        requests: Vec<PendingDevice>,
    },
    /// The one-time code for a request the owner approved, or for a
    /// CLI-minted code when `request_id` is `None`; sent to the owner's local
    /// client. `code` never prints in `{:?}`.
    DevicePairCode {
        request_id: Option<String>,
        code: Secret,
        expires_in_secs: u64,
    },
    /// Every approved device, sent to the owner's local client.
    Devices {
        devices: Vec<DeviceInfo>,
    },
    /// This device's push state: the daemon's VAPID public key (base64url),
    /// `endpoint`, which no channel this daemon stores has, so it is always
    /// `None` (never printed in `{:?}`), and the two switches.
    PushStatus {
        vapid_public_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint: Option<Secret>,
        /// The registered APNs or FCM device token (`None` when none is
        /// registered; never printed in `{:?}`), which the native
        /// app compares with its current token to re-register.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_token: Option<Secret>,
        needs_you: bool,
        finished: bool,
        /// Whether this subscription is held while the owner is at the desk:
        /// its Needs you push arrives when the owner leaves, if the session
        /// still needs the user, and its Finished push is dropped then. True
        /// when nothing is registered.
        #[serde(default = "default_true")]
        hold_at_desk: bool,
        /// The stored Finished grace in seconds; `None` when none is stored
        /// or nothing is registered, which is the daemon's default of 5 s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finished_grace_secs: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The answer to [`crate::ClientMessage::LoadChat`], sent to the requester with
    /// its `request_id`: the session's chat as it stands. `hidden` counts the
    /// rows the display cap dropped in front of `entries`; `screen` is the
    /// composer and dialog as they are now.
    Chat {
        session_id: String,
        #[serde(default)]
        entries: Vec<ChatEntry>,
        #[serde(default)]
        hidden: u32,
        screen: ChatScreen,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// True when the daemon's mirror is still reading the transcript, so
        /// this reply is not yet the whole chat; the full chat follows
        /// without a `request_id`.
        #[serde(default)]
        catching_up: bool,
    },
    /// Chat rows that arrived after the load, sent to loaders only. An entry
    /// whose id is already known replaces it. `removed` names the entries
    /// that leave the chat: a live answer the transcript's answer, sent in
    /// the same message, takes the place of. An id in both lists moves to the
    /// end.
    ChatAppend {
        session_id: String,
        #[serde(default)]
        entries: Vec<ChatEntry>,
        #[serde(default)]
        removed: Vec<String>,
    },
    /// The answer to [`crate::ClientMessage::FollowTranscript`], sent to the
    /// requester with its `request_id`: the source's transcript as it stands.
    /// `hidden` counts the entries the cap dropped in front of `entries`.
    /// Sent unsolicited (`request_id` `None`) to followers when the source's
    /// log restarts, which replaces what they hold.
    Transcript {
        source: TranscriptSource,
        #[serde(default)]
        entries: Vec<ChatEntry>,
        #[serde(default)]
        hidden: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Transcript entries that arrived after the follow, sent to followers
    /// only. An entry whose id is already known replaces it. `ended` is true
    /// on the last append of a source that has ended.
    TranscriptAppend {
        source: TranscriptSource,
        #[serde(default)]
        entries: Vec<ChatEntry>,
        #[serde(default)]
        ended: bool,
    },
    /// The dialog or composer state changed, sent to loaders only.
    ChatScreenChanged {
        session_id: String,
        screen: ChatScreen,
    },
    /// The answer to [`crate::ClientMessage::ChatPullDraft`], sent to the requester
    /// alone with its `request_id`: the draft's `text` as the box held it,
    /// and whether the box last read empty (`cleared`). Once any key of the
    /// clear was typed the pull answers with this, never an `Error`; a draft
    /// left in the box, whole or in part, has `cleared` false.
    ChatDraft {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        text: String,
        cleared: bool,
    },
    /// The answer to [`crate::ClientMessage::ChatSend`] that carried a
    /// `request_id`, sent to the requester alone once the message was typed
    /// and its Enter pressed. A send without one gets no answer.
    ChatSent {
        session_id: String,
        request_id: String,
    },
    /// The answer to [`crate::ClientMessage::SearchFiles`], sent to the requester
    /// with its `request_id`: the session folder's files whose path matches
    /// the query, best first, each with the reference the session's agent
    /// reads it by. `truncated` says more files matched than `matches`
    /// carries. An unknown session, or one with no folder, is answered with
    /// no matches and `truncated` false.
    FileMatches {
        session_id: String,
        #[serde(default)]
        matches: Vec<FileMatch>,
        #[serde(default)]
        truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The answer to [`crate::ClientMessage::ListCatalog`], sent to the requester
    /// with its `request_id`: the commands and skills the session's agent can
    /// invoke, sorted by name. An unknown session, or one with no agent (a
    /// plain shell no agent was typed into), is answered with no entries.
    Catalog {
        session_id: String,
        #[serde(default)]
        entries: Vec<CatalogEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The answer to [`crate::ClientMessage::GetToolResult`], sent to the requester
    /// with its `request_id`: the tool result's text, which keeps at most
    /// [`crate::TOOL_RESULT_FULL_CAP`] bytes of the result, cut at a character
    /// boundary and closed with a line saying how much it left out ("… N more
    /// lines", or "… N more characters" for text of one line), with
    /// `truncated` set when it left anything out; `text` is `None` for an
    /// unknown session, one whose agent keeps no transcript, a tool id the
    /// transcript holds no result for, or a background script's dispatch
    /// receipt.
    ToolResult {
        session_id: String,
        tool_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default)]
        truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The host's Linear context, sent to every client at connect and again
    /// whenever any of it changes: `team_keys` are the workspace's team keys,
    /// which an identifier must carry to count; `workspace` is the
    /// workspace's `urlKey`, which issue URLs are built from; and
    /// `key_configured` says whether the daemon has a Linear API key. Sent
    /// only by a daemon that lists [`crate::FEATURE_LINEAR_LINKS`].
    LinearContext {
        #[serde(default)]
        team_keys: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<String>,
        #[serde(default)]
        key_configured: bool,
    },
    /// Linear issues fetched for the identifiers clients asked for, sent to
    /// every client since the cache is shared. An issue whose identifier is
    /// already known replaces it.
    LinearIssues {
        #[serde(default)]
        issues: Vec<LinearIssue>,
    },
    /// The host's Linear settings and connection status, sent to every
    /// client at connect and again whenever any of it changes: whether
    /// Linear is on, the state of the key in use, the workspace's name and
    /// team keys it reaches, and the display text of the last failed Linear
    /// request (cleared by the next success). Sent only by a daemon that
    /// lists [`crate::FEATURE_LINEAR_SETTINGS`].
    LinearStatus {
        enabled: bool,
        key: LinearKeyState,
        #[serde(default)]
        workspace_name: Option<String>,
        #[serde(default)]
        team_keys: Vec<String>,
        #[serde(default)]
        last_error: Option<String>,
        /// True when the key in use is the one saved in the secret store,
        /// false for `LINEAR_API_KEY` or no key.
        #[serde(default)]
        key_saved: bool,
    },
    /// The Plan board, sent to every watcher at once on subscribe and on each
    /// change. Sent only by a daemon that lists [`crate::FEATURE_PLAN_BOARD`].
    PlanBoard {
        board: PlanBoard,
    },
    /// The answer to [`crate::ClientMessage::GetPlanBacklog`] for one team, sent to
    /// the requester alone with its `request_id`: the team's backlog issues,
    /// when the daemon last read the board, and whether that read was stale.
    PlanBacklog {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        team_key: String,
        #[serde(default)]
        issues: Vec<PlanIssue>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fetched_at: Option<DateTime<Utc>>,
        #[serde(default)]
        stale: bool,
    },
    /// The answer to [`crate::ClientMessage::GetPlanIssue`], sent to the requester
    /// alone with its `request_id`: the issue's detail.
    PlanIssueDetail {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        detail: Box<PlanIssueDetail>,
    },
    /// The answer to [`crate::ClientMessage::TestLinear`], to the requester alone:
    /// exactly one of `workspace_name` (with the `team_keys` the key reaches)
    /// and `error` is set.
    LinearTest {
        #[serde(default)]
        workspace_name: Option<String>,
        #[serde(default)]
        team_keys: Vec<String>,
        #[serde(default)]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The answer to [`crate::ClientMessage::LoadSummary`], sent to the requester
    /// with its `request_id`: every stretch line of the session's chat as it
    /// stands. Sent unsolicited (`request_id` `None`) to summary loaders as a
    /// fresh start, after the transcript's first read and after the chat
    /// started over.
    Summary {
        session_id: String,
        #[serde(default)]
        lines: Vec<StretchLine>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The stretch lines that changed since the last summary message, sent to
    /// summary loaders only. A line whose id is already known replaces it.
    SummaryAppend {
        session_id: String,
        #[serde(default)]
        lines: Vec<StretchLine>,
    },
    /// The work still running beside the session's chat, for the strip over
    /// its composer: the running compaction, the subagents, the background shells
    /// and the earliest pending wakeup. Sent to chat and summary loaders only, once per
    /// loader: to a new loader right after its `Chat` or `Summary` reply, and
    /// to every loader when it changes. Empty lists, no compaction
    /// and no wakeup hide the strip.
    ChatWork {
        session_id: String,
        #[serde(default)]
        subagents: Vec<WorkSubagent>,
        #[serde(default)]
        shells: Vec<WorkShell>,
        /// When the earliest pending wakeup fires.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wakeup_at: Option<DateTime<Utc>>,
        /// When the compaction now running began; none while none runs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compacting_since: Option<DateTime<Utc>>,
        /// What the agent says it is doing now, in its own words; none when
        /// its screen does not say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activity: Option<String>,
    },
    /// The model the session's main agent answers with, as its transcript's
    /// newest main-thread reply names it. Sent to chat loaders only: to a new
    /// loader right after its `Chat` reply when a model is known, and to
    /// every loader when it or its effort changes. A conversation switch sends one with no
    /// model until the new conversation's first reply names one.
    ChatModel {
        session_id: String,
        /// The model's id, as the agent names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The model in the form a person reads, which the agent plugin
        /// formats; the id itself when the plugin knows no better one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// The effort the agent reports for the main agent, verbatim; none
        /// when the newest reply names none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        /// The text the chat sends to open the agent's own model switcher;
        /// none when the agent has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        switch_command: Option<String>,
    },
}
