//! [`ClientMessage`]: every message a client sends to the daemon.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    AgentId, AppearanceOverrides, AutoSwitchStrategy, ChatAnswerKind, CleanupAction, ClientKind,
    ContainerRef, CostsCounted, FollowSource, GateSlotKind, HostArrangement, HostRebind,
    InitLayoutKind, KeepAwakeMode, LaunchPresetSource, MergeLayout, OptionValues, PaneDropEdge,
    PaneFollow, PresetTarget, PromptChoice, PushRegistration, RearrangeLayout, RecoverItem,
    RetryWorktreeTarget, Secret, SpawnRequest, SplitDirection, SplitPlace, StatTarget,
    SubagentListing, SuggestTarget, SummarizerSettings, TabEntry, TranscriptSource,
    VscodeWorkspaceSuggestion, default_true,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Always the first message after WS upgrade. Fails the connection if the
    /// token does not match. `auth_token` is the daemon's `daemon.json` token
    /// on a loopback connection; on a tailnet connection the daemon
    /// never compares it to that token, and the value is instead the device's
    /// own token, checked against the host's approved devices. The daemon
    /// negotiates a wire version from the
    /// union of `protocol_version` (scalar back-compat) and `protocol_versions`
    /// (new clients advertise every version they can speak). Sending both is
    /// the supported pattern; older peers that only know about the scalar
    /// still decode via `#[serde(default)]` on the vec.
    Hello {
        protocol_version: u32,
        #[serde(default)]
        protocol_versions: Vec<u32>,
        auth_token: String,
        /// Stable per-install client identity. The daemon keys each client's
        /// tab/pane layout on this. `None` (older clients) falls back to a
        /// shared legacy layout so they keep working. `#[serde(default)]` keeps
        /// this additive — no protocol bump.
        #[serde(default)]
        client_id: Option<String>,
        /// Human-readable label for this client (e.g. the machine hostname),
        /// shown in another client's "clone layout" chooser. Optional.
        #[serde(default)]
        client_name: Option<String>,
        /// The client build's version ([`crate::BUILD_VERSION`]), so the host can
        /// tell how old the client is. Absent from a client that has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_version: Option<String>,
        /// What kind of program this is ([`ClientKind`]). Absent from a
        /// command-line tool and from an older client.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_kind: Option<ClientKind>,
        /// What this client can be asked to do, as the `CLIENT_FEATURE_*`
        /// strings it implements. Empty from an older client.
        #[serde(default)]
        client_features: Vec<String>,
    },
    ListRepos,
    AddRepo {
        path: String,
        name: Option<String>,
    },
    RemoveRepo {
        repo_id: String,
    },
    ListWorkspaces,
    UpsertWorkspace {
        /// `None` to create, `Some(id)` to update.
        id: Option<String>,
        name: String,
        member_repo_ids: Vec<String>,
        #[serde(default)]
        linked_vscode_workspace: Option<String>,
    },
    /// Materialize a workspace from a previously emitted
    /// [`crate::DaemonMessage::VscodeWorkspaceSuggestion`]. Auto-registers any folders
    /// whose `matched_repo_id` is `None` using the leaf directory as the name.
    AcceptVscodeWorkspaceSuggestion {
        suggestion: VscodeWorkspaceSuggestion,
        watch: bool,
    },
    /// Parse a `.code-workspace` file at `path`, resolve folder paths, and
    /// match against registered repos. The daemon replies with
    /// [`crate::DaemonMessage::VscodeWorkspaceParsed`] on success or
    /// [`crate::DaemonMessage::Error`] on I/O or parse failure.
    ParseVscodeWorkspace {
        path: String,
    },
    /// Scan a directory for `.code-workspace` files. The daemon replies with
    /// [`crate::DaemonMessage::VscodeWorkspacesScanned`]. Used by shell cwd actions
    /// so the UI can offer "Add workspace" only when the cwd actually has a
    /// VS Code workspace file.
    ScanVscodeWorkspaces {
        path: String,
    },
    RemoveWorkspace {
        workspace_id: String,
    },
    /// Resolve which branches exist in each member repo of a workspace
    /// without spawning anything. Used to render the spawn preview UI.
    PreviewWorkspaceSpawn {
        workspace_id: String,
        branch_name: String,
        base_branch: Option<String>,
        /// Echoed on the [`crate::DaemonMessage::WorkspaceSpawnPreview`] reply, and on the
        /// [`crate::DaemonMessage::Error`] sent to the requester when the preview fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Single-repo counterpart of [`ClientMessage::PreviewWorkspaceSpawn`]:
    /// resolve where a spawn would fork from, and whether it would land on an
    /// existing worktree, without creating anything. Replied with
    /// [`crate::DaemonMessage::SpawnPreview`].
    PreviewSpawn {
        repo_id: String,
        branch_name: String,
        base_branch: Option<String>,
        use_worktree: bool,
        /// Echoed on the [`crate::DaemonMessage::SpawnPreview`] reply, and on the
        /// [`crate::DaemonMessage::Error`] sent to the requester when the preview fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Run `git fetch --prune` for a repo so subsequent previews compare
    /// against current remote refs. Advisory and non-blocking: the daemon
    /// answers [`crate::DaemonMessage::RepoFetched`] when it settles, and a failure
    /// never blocks spawning.
    FetchRepo {
        repo_id: String,
    },
    ListSessions,
    SpawnSession(SpawnRequest),
    /// Clone an existing session: daemon reads its stored [`crate::SpawnConfig`]
    /// and spawns a new session with the same agent, mode, target, model,
    /// permission mode, sandbox, skip-perms flag, and extra env vars. The
    /// new session gets a freshly generated label and no initial prompt.
    /// A Duplicate is a fresh process with the same config; a Restart or a
    /// Resume (`same_checkout`) continues the source's agent conversation
    /// while its transcript exists.
    ///
    /// A duplicate of a *worktree* session lands on a fresh branch the daemon
    /// picks (and refuses any leftover under that name) rather than the
    /// source's branch, so the clone gets its own checkout instead of
    /// competing for the directory the source holds. In-place duplicates keep
    /// the source's branch. See [`crate::SpawnConfig::to_duplicate_request`].
    ///
    /// A Duplicate gets that fresh branch; a Restart or a Resume sets
    /// `same_checkout` and reruns on the source's own branch and worktree.
    DuplicateSession {
        session_id: String,
        /// Echoed on the requester's [`crate::DaemonMessage::SessionUpdated`] for
        /// the duplicate, as for [`SpawnRequest::request_id`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// True when the new session takes the source's
        /// [`crate::SessionSnapshot::busy_excluded`]: a Restart or a Resume. False
        /// (and absent) for a Duplicate, which starts counted.
        #[serde(default)]
        carry_busy_excluded: bool,
        /// Rerun in the source's own checkout (same branch and worktree)
        /// instead of a fresh branch: Restart of an exited session and Resume
        /// of a parked one, whose source no longer holds the checkout.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        same_checkout: bool,
    },
    /// Resume a session that is not running; the daemon picks how by its
    /// state. A parked or stopped session is rerun as a Restart is (a
    /// [`ClientMessage::DuplicateSession`] with `carry_busy_excluded` and
    /// `same_checkout`), and the client still places the new session and
    /// discards the original; an abandoned one is resumed in place as
    /// [`ClientMessage::ResumeAbandoned`] does. Success is the new session's
    /// [`crate::DaemonMessage::SessionUpdated`] echoing `request_id`; a refusal is a
    /// [`crate::DaemonMessage::Error`] or [`crate::DaemonMessage::ActionFailed`] carrying
    /// it. Sent only to a daemon listing [`crate::FEATURE_RESUME_SESSION`].
    ResumeSession {
        session_id: String,
        /// Echoed on the requester's [`crate::DaemonMessage::SessionUpdated`] for
        /// the new session and on a refusal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Launch `target`'s stored last spawn config again, as the daemon replays
    /// it: a worktree config on a fresh branch name, a folder that is no git
    /// repository in place. Journalled by `request_id` like `SpawnSession`.
    LaunchLast {
        target: ContainerRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Start an interactive session in `target` from its last agent and
    /// options, never bypassing permission prompts, in a worktree on a fresh
    /// branch name (a folder that is no git repository in place), with
    /// `initial_prompt` as its first prompt. Journalled by `request_id` like
    /// `SpawnSession`. A daemon lists [`crate::FEATURE_NEW_SESSION`] in
    /// `Welcome.features` when it handles it.
    NewSession {
        target: ContainerRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initial_prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Fetch the persisted [`crate::SpawnConfig`] for a session so the spawn
    /// dialog can pre-fill all fields with the source's values. Replied
    /// with [`crate::DaemonMessage::SpawnConfigReply`].
    GetSpawnConfig {
        session_id: String,
    },
    /// Set or clear the user-provided label override for a session.
    /// `label = Some(text)` pins a custom name; `label = None` (or an
    /// empty string after trim) restores the daemon-generated default
    /// (`<repo>:<branch>` for single, `<workspace>:<branch>` for
    /// workspace). Persisted on the orphan sidecar so the override
    /// survives reattach.
    RenameSession {
        session_id: String,
        label: Option<String>,
    },
    /// Set whether a session counts as busy
    /// ([`crate::SessionSnapshot::busy_excluded`]). `excluded` is the absolute new
    /// value, not a toggle. Persisted on the orphan sidecar; answered with a
    /// broadcast [`crate::DaemonMessage::SessionUpdated`].
    SetSessionBusyExcluded {
        session_id: String,
        excluded: bool,
    },
    /// Set appearance defaults inherited by sessions launched from this repo.
    SetRepoAppearance {
        repo_id: String,
        appearance: AppearanceOverrides,
    },
    /// Set appearance defaults inherited by sessions launched from this
    /// workspace.
    SetWorkspaceAppearance {
        workspace_id: String,
        appearance: AppearanceOverrides,
    },
    /// Set session-level appearance overrides. `None` fields inherit from the
    /// owning repo/workspace, then the app default.
    SetSessionAppearance {
        session_id: String,
        appearance: AppearanceOverrides,
        /// Echoed on the requester's [`crate::DaemonMessage::SessionUpdated`] for
        /// the change, or on the [`crate::DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    Attach {
        session_id: String,
    },
    Detach {
        session_id: String,
    },
    SendInput {
        session_id: String,
        data_b64: String,
        /// True for bytes the client's terminal sent on its own: replies to the
        /// child's queries, mouse-wheel reports and the arrow keys the wheel
        /// sends on an alternate screen. They never answer a hook prompt.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        automatic: bool,
    },
    /// Upload a file into a session's folder: the daemon decodes `data_b64`
    /// (standard base64, as [`ClientMessage::SendInput`] carries) into a
    /// `rt-uploads` folder under the session's own folder and answers
    /// [`crate::DaemonMessage::FileUploaded`] with the saved path, or a
    /// [`crate::DaemonMessage::Error`] carrying `request_id`. A file over
    /// [`crate::UPLOAD_MAX_BYTES`] is refused with the `too_large` code. Advertised
    /// by the `upload_file` feature.
    UploadFile {
        /// Client-assigned request id, echoed on the answer.
        request_id: String,
        session_id: String,
        /// The file's name: only its last path component survives, with a
        /// fixed character set and a timestamp of the daemon's own.
        name: String,
        /// The file's bytes, standard base64.
        data_b64: String,
    },
    /// Ask the host to update itself to the newest official release; the
    /// request names no file, version or path. Answered by
    /// [`crate::DaemonMessage::RemoteUpdateStarted`] or an `Error` with this
    /// `request_id`.
    RemoteUpdate {
        /// Client-assigned request id, echoed on the answer.
        request_id: String,
    },
    /// Cancel the host update counting down as `update_id`
    /// ([`crate::DaemonMessage::HostUpdateScheduled`]). Local-only: refused on a
    /// tailnet connection. A cancel in time aborts the update: every local
    /// connection is sent [`crate::DaemonMessage::HostUpdateCanceled`] and the
    /// requester an `Error` with code `update_canceled`. A cancel after the
    /// countdown ended is refused with `busy`; an unknown or already
    /// cancelled id with `not_found`. Neither refusal carries a `request_id`.
    CancelHostUpdate {
        /// The daemon's id for the update, from `HostUpdateScheduled`.
        update_id: String,
    },
    /// Ask the host to tell each client connected to it to update itself: a
    /// native client that advertises `update_yourself` gets
    /// [`crate::DaemonMessage::UpdateYourself`], a phone gets
    /// [`crate::DaemonMessage::ReloadApp`]. Answered by
    /// [`crate::DaemonMessage::ConnectedClientsNotified`]. A tailnet connection may
    /// ask it when the daemon lists `client_update_remote`.
    UpdateConnectedClients {
        /// Client-assigned request id, echoed on the answer.
        request_id: Option<String>,
    },
    Resize {
        session_id: String,
        cols: u16,
        rows: u16,
        /// True when the sending pane had keyboard or pointer input in the
        /// last few seconds, or when this client just resized the pane (its
        /// window, a split divider, the sidebar, or its own font change):
        /// the daemon always applies a claimed size. An unclaimed one
        /// applies to a session no client has sized yet, or when it comes
        /// from the client whose size the daemon last applied.
        #[serde(default)]
        claim: bool,
    },
    StopSession {
        session_id: String,
        /// Legacy field kept for wire compatibility. Stop only terminates the
        /// process and retains the stopped session record; use
        /// [`ClientMessage::DiscardSession`] to remove the session record or
        /// delete worktrees.
        cleanup: Vec<CleanupAction>,
    },
    /// Stop a live dispatch run: the daemon marks it `Stopping`, writes the
    /// run's stop marker and kills its child's process tree. Success shows as
    /// [`crate::DaemonMessage::DispatchRunUpdated`] (`Stopping`) and then
    /// [`crate::DaemonMessage::DispatchRunRemoved`]; a failure is
    /// [`crate::DaemonMessage::ActionFailed`] with `request_id` echoed to the
    /// requester only. A Stop for a run already stopping does nothing.
    StopDispatchRun {
        run_id: String,
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Replay an abandoned session: read its stored [`crate::SpawnConfig`] and
    /// `last_prompt` from the sidecar, spawn a fresh session, and delete
    /// the abandoned sidecar atomically. Surfaces an error if the
    /// sidecar is missing, has no spawn config (pre-B.1 sidecars), or
    /// the spawn itself fails.
    ResumeAbandoned {
        session_id: String,
    },
    /// User dismisses an abandoned session without resuming. The sidecar
    /// and session record are removed.
    DiscardAbandoned {
        session_id: String,
    },
    /// Park a stopped session in the sidebar: keep the session record in the
    /// registry (marked `is_inactive = true`) and retain its worktrees on
    /// disk so the user can resume work later. If the session is still
    /// running, kills it first. No-op if the session does not exist.
    ParkSession {
        session_id: String,
    },
    /// Remove a stopped or inactive session from the registry. Optionally
    /// removes its per-member worktrees from disk. Does not kill a running
    /// session — use `StopSession` for that. Covers the same surface as
    /// `DiscardAbandoned` but applies to any terminal-state session.
    DiscardSession {
        session_id: String,
        cleanup: Vec<CleanupAction>,
    },
    /// Compute what a discard would do to each member's branch, so the
    /// confirm dialog can name the outcome before the user commits to it.
    /// Purely a read: nothing is deleted, moved, or persisted. Answered with
    /// [`crate::DaemonMessage::DiscardPreview`]; an unknown session yields an empty
    /// member list rather than an error.
    PreviewDiscard {
        session_id: String,
    },
    /// List all non-main git worktrees for a registered repo. Returns a
    /// `Worktrees` reply keyed on `repo_id`. Each entry is marked with
    /// whether an active (non-stopped) session is currently using it.
    ListWorktrees {
        repo_id: String,
    },
    /// Ask the daemon for a `wt/<adjective>-<noun>` branch name that exists in
    /// no member repo's local or remote refs. Answered with
    /// [`crate::DaemonMessage::BranchNameSuggestion`], which echoes `request_id` so a
    /// client with two waits for one target can match the reply to its own; a
    /// request that set none gets none back. A failed suggestion is answered
    /// with [`crate::DaemonMessage::Error`] carrying the same `request_id`.
    SuggestBranchName {
        target: SuggestTarget,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Resume every session currently in the abandoned bucket. The daemon
    /// iterates and re-spawns each one; per-session failures (missing
    /// spawn config, spawn error) are surfaced as `Error` messages but
    /// don't abort the bulk operation.
    ResumeAllAbandoned,
    /// List branches in a registered repo.
    ListBranches {
        repo_id: String,
    },
    /// Recent commits for a repo. `branch` defaults to current. `offset`
    /// (default 0) maps to `git log --skip`, so the source-control sidebar
    /// can request successive batches for "load more" pagination. When
    /// `worktree_path` is `Some`, `git log` runs at that worktree (so its
    /// HEAD position is honored) instead of the registered repo's main tree.
    ListCommits {
        repo_id: String,
        branch: Option<String>,
        limit: u32,
        #[serde(default)]
        offset: u32,
        /// Optional session worktree path. When omitted the daemon uses the
        /// registered repo path.
        #[serde(default)]
        worktree_path: Option<String>,
        /// Echoed on the [`crate::DaemonMessage::Error`] sent to the requester when this read fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Full detail (subject, body, parents, file list) for one commit.
    GetCommit {
        repo_id: String,
        sha: String,
        /// Echoed on the [`crate::DaemonMessage::Error`] sent to the requester when this read fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Unified diff for a single file. `against` is `None` for working-tree
    /// vs index, `Some("HEAD")` for index vs HEAD, or a sha for that commit.
    /// When `worktree_path` is `Some`, the diff is computed in that worktree
    /// so its on-disk file content (and HEAD) are honored.
    GetFileDiff {
        repo_id: String,
        path: String,
        against: Option<String>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Resolve the repo's `origin` remote URL and parse it into a forge link
    /// for "Open in GitHub" actions.
    GetRemoteUrl {
        repo_id: String,
        /// Echoed on the [`crate::DaemonMessage::Error`] sent to the requester when this read fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Working-tree status (changed files) for a single repo. Useful for the
    /// non-session-scoped repo view. Daemon replies with
    /// [`crate::DaemonMessage::RepoStatus`], which splits results into staged
    /// (index vs HEAD) and unstaged (worktree vs index) buckets so the UI
    /// can render VSCode-style STAGED + CHANGES sections. When
    /// `worktree_path` is `Some`, status is computed against that worktree
    /// instead of the registered repo's main tree.
    RepoStatus {
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        /// Echoed on the [`crate::DaemonMessage::Error`] sent to the requester when this read fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stage one or more paths in `repo_id` (`git add -- <path>`...). On
    /// success the daemon broadcasts a fresh [`crate::DaemonMessage::RepoStatus`]
    /// to every connected client. Failure surfaces as
    /// [`crate::DaemonMessage::GitWriteError`]. `worktree_path = Some(...)` targets
    /// a session worktree instead of the registered repo's main tree.
    StageFiles {
        repo_id: String,
        paths: Vec<String>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Unstage one or more paths (`git restore --staged -- <path>`...).
    /// Same response shape as [`StageFiles`].
    UnstageFiles {
        repo_id: String,
        paths: Vec<String>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Commit the current index. The daemon shells out to
    /// `git commit -m <message>` with no `--amend`, no `--no-verify`. On
    /// success it broadcasts the fresh status and replies with
    /// [`crate::DaemonMessage::CommitOk`]; on failure it emits
    /// [`crate::DaemonMessage::GitWriteError`] with the operation tag `"commit"`.
    CommitRepo {
        repo_id: String,
        message: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Discard unstaged worktree changes for the named paths
    /// (`git restore -- <path>`...). Index entries are untouched; callers
    /// should unstage first if they want a fully clean reset for a file.
    /// On success the daemon broadcasts a fresh [`crate::DaemonMessage::RepoStatus`];
    /// failures surface as [`crate::DaemonMessage::GitWriteError`] with
    /// `operation = "discard"`.
    DiscardChanges {
        repo_id: String,
        paths: Vec<String>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Push a new stash. Empty `message` is allowed — git falls back to its
    /// default "WIP on <branch>" subject. Always run with `-u` so untracked
    /// files come along. Daemon broadcasts a refreshed `RepoStatus` and a
    /// fresh [`crate::DaemonMessage::Stashes`] snapshot for `repo_id` on success.
    StashPush {
        repo_id: String,
        message: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Request the current stash list. Daemon replies with
    /// [`crate::DaemonMessage::Stashes`].
    ListStashes {
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        /// Echoed on the [`crate::DaemonMessage::Error`] sent to the requester when this read fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// `git stash pop <stash_id>` — apply and drop. Broadcasts fresh
    /// `RepoStatus` + `Stashes` on success.
    StashPop {
        repo_id: String,
        stash_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// `git stash apply <stash_id>` — apply without dropping.
    StashApply {
        repo_id: String,
        stash_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// `git stash drop <stash_id>` — drop without applying.
    StashDrop {
        repo_id: String,
        stash_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Open (or focus, if one already exists) a diff tab for the given
    /// (repo, path, against) triple. The daemon broadcasts a `TabUpdated`
    /// when a new tab is created, then replies with
    /// [`crate::DaemonMessage::DiffTabOpened`] so the requesting client knows
    /// which tab id to activate.
    OpenDiffTab {
        /// Client-assigned request id, echoed back on
        /// [`crate::DaemonMessage::DiffTabOpened`].
        id: String,
        repo_id: String,
        path: String,
        against: Option<String>,
        #[serde(default)]
        worktree_path: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        /// A foreign diff tab is stored without checking `repo_id`, since the
        /// repo is registered on that other daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    /// Open (or focus, if one already exists) a viewer tab for the given
    /// path. The daemon broadcasts a `TabUpdated` when a new tab is
    /// created, then replies with [`crate::DaemonMessage::ViewerTabOpened`] so the
    /// requesting client knows which tab id to activate. Only an empty or
    /// blank path is refused: the path is the client's own, and whether it
    /// still exists is the view's business.
    OpenViewerTab {
        /// Client-assigned request id, echoed back on
        /// [`crate::DaemonMessage::ViewerTabOpened`] and on a refusal's
        /// `request_id`.
        id: String,
        path: String,
    },
    /// Open (or focus, if one already exists) a follow tab for `source` on
    /// `host`. The daemon broadcasts a `TabUpdated` when a new tab is
    /// created, then replies with [`crate::DaemonMessage::FollowTabOpened`] so the
    /// requesting client knows which tab id to activate. A source this build
    /// does not know, or a file source with an empty or blank session id or
    /// path, is refused: whether the file exists is the follow's business.
    OpenFollowTab {
        /// Client-assigned request id, echoed back on
        /// [`crate::DaemonMessage::FollowTabOpened`] and on a refusal's
        /// `request_id`.
        id: String,
        source: FollowSource,
        /// The host key of the session's or gate run's daemon; `None` is this
        /// daemon. A foreign follow tab is stored without checking the
        /// session or the run, since it lives on that other daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// The command of the gate run on `host` a gate log source names,
        /// which this daemon cannot look up: it names the new tab. Ignored
        /// for any other follow, one of this daemon's own gates included.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Open (or focus, if one already exists) the Dashboard tab. The daemon
    /// replies with [`crate::DaemonMessage::DashboardTabOpened`].
    OpenDashboardTab {
        /// Client-assigned request id, echoed back on
        /// [`crate::DaemonMessage::DashboardTabOpened`] and on a refusal's
        /// `request_id`.
        id: String,
    },
    /// Open (or focus, if one already exists) the Costs tab. The daemon
    /// replies with [`crate::DaemonMessage::CostsTabOpened`].
    OpenCostsTab {
        /// Client-assigned request id, echoed back on
        /// [`crate::DaemonMessage::CostsTabOpened`] and on a refusal's
        /// `request_id`.
        id: String,
    },
    /// Open (or focus, if one already exists) the Plan tab. The daemon
    /// replies with [`crate::DaemonMessage::PlanTabOpened`]. Sent only to a daemon
    /// that lists [`crate::FEATURE_PLAN_BOARD`].
    OpenPlanTab {
        /// Client-assigned request id, echoed back on
        /// [`crate::DaemonMessage::PlanTabOpened`] and on a refusal's
        /// `request_id`.
        id: String,
    },
    /// Change the summarizer's settings. Success is the
    /// [`crate::DaemonMessage::SummarizerStatus`] broadcast; a refusal is an `Error`
    /// carrying the `request_id`.
    SetSummarizerSettings {
        settings: SummarizerSettings,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Store a provider's summarizer key, or delete it when `key` is `None`.
    /// The key redacts itself in `Debug` and is never logged.
    SetSummarizerKey {
        provider: String,
        #[serde(default)]
        key: Option<Secret>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Summarize a fixed sample with the current settings. The daemon
    /// answers the requester alone with [`crate::DaemonMessage::SummaryTest`] or an
    /// `Error`, each carrying the `request_id`.
    TestSummary {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Start (`on: true`) or stop receiving [`crate::DaemonMessage::DashboardFacts`]
    /// and [`crate::DaemonMessage::ActivityTracks`].
    WatchDashboard {
        on: bool,
    },
    /// Start (`on: true`) or stop receiving [`crate::DaemonMessage::Perf`] on this
    /// connection. A second `on: true` is the same one subscription. Sent
    /// only to a daemon that lists [`crate::FEATURE_PERF_MONITOR`].
    WatchPerf {
        on: bool,
    },
    /// Start (`on: true`) or stop receiving [`crate::DaemonMessage::PlanBoard`] on
    /// this connection. A second `on: true` is the same one subscription. Sent
    /// only to a daemon that lists [`crate::FEATURE_PLAN_BOARD`].
    WatchPlan {
        on: bool,
    },
    /// Ask for one session's summary ring, first prompt and recent work,
    /// answered with [`crate::DaemonMessage::SessionDetail`].
    GetSessionDetail {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for one session's rendered screen and how its screen rules read
    /// it, answered with [`crate::DaemonMessage::ScreenDump`]. Host-only: a tailnet
    /// connection gets `Error "screen dump is local-only"`.
    DumpScreen {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Send every phone registered for relay push one push its notification
    /// extension cannot open, so the phone shows the relay's fallback alert;
    /// answered with [`crate::DaemonMessage::FallbackPushSent`]. Sent only to a
    /// daemon that lists [`crate::FEATURE_FALLBACK_PUSH`]. Host-only: a tailnet
    /// connection gets `Error "fallback push is local-only"`.
    SendFallbackPush {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Answer a session's pending prompt from the Dashboard. Refused with an
    /// `Error` carrying the `request_id` when the prompt changed since.
    AnswerPrompt {
        session_id: String,
        /// The snapshot's `status_since` the answer was chosen against.
        since: DateTime<Utc>,
        choice: PromptChoice,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Fetch the OLD and NEW file contents that back a Monaco diff view.
    /// Single round-trip (atomic snapshot) — see
    /// [`crate::DaemonMessage::FileSnapshot`].
    GetFileSnapshot {
        /// Client-assigned request id, echoed back on the response so the
        /// caller can drop stale replies.
        id: String,
        repo_id: String,
        path: String,
        against: Option<String>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Download a file from the repo root (or one of its session worktrees).
    /// `path` is relative to that root; the daemon refuses `..`, absolute
    /// paths and anything resolving outside the root. A `worktree_path` must
    /// be the registered path, a folder `git worktree list` names for the
    /// repo, or a folder under the worktrees root; the daemon checks it on
    /// each request and uses its own spelling of it. The daemon answers
    /// with [`crate::DaemonMessage::FileFetchStarted`], then
    /// [`crate::DaemonMessage::FileChunk`]s, then [`crate::DaemonMessage::FileFetchDone`],
    /// or [`crate::DaemonMessage::FileFetchError`] at any point.
    FetchFile {
        /// Client-assigned transfer id, echoed on every response.
        id: String,
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        path: String,
    },
    /// Download a folder of the repo root (or one of its session worktrees)
    /// as one zstd-compressed tar archive. `path` is relative to that root,
    /// and `""` or `"."` names the root itself; the daemon refuses `..`,
    /// absolute or prefixed paths, anything resolving outside the root, a
    /// `worktree_path` that is the worktrees root itself, and a target that
    /// is not a folder. A `worktree_path` must be the registered path, a
    /// folder `git worktree list` names for the repo, or a folder under the
    /// worktrees root; the daemon checks it on each request and uses its own
    /// spelling of it. It walks the folder following no link: links,
    /// entries that are neither files nor folders, names that are not
    /// Unicode, `.git` and the ignored folders (`node_modules`, `target`,
    /// `.venv`, caches, at any depth) are left out. A folder over 20 000
    /// files or 512 MiB is refused. Every refusal is one
    /// [`crate::DaemonMessage::FileFetchError`] sent before anything else. Otherwise
    /// the daemon answers with [`crate::DaemonMessage::FolderFetchStarted`], then
    /// [`crate::DaemonMessage::FileChunk`]s carrying the archive, then
    /// [`crate::DaemonMessage::FileFetchDone`], or a [`crate::DaemonMessage::FileFetchError`]
    /// at any point. `id` shares the connection's id space with
    /// [`ClientMessage::FetchFile`]: an id still active is refused.
    FetchFolder {
        /// Client-assigned transfer id, echoed on every response.
        id: String,
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        path: String,
    },
    /// Say what `path` names, resolved as [`ClientMessage::FetchFolder`]
    /// resolves it (`""` and `"."` are the root): the daemon answers with
    /// [`crate::DaemonMessage::PathStat`]. A refused path, one resolving outside the
    /// root included, answers [`crate::PathKind::Missing`] exactly as a missing one
    /// does.
    StatPath {
        /// Client-assigned request id, echoed on the answer.
        id: String,
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        path: String,
    },
    /// Download the file at `path`, an absolute path on the host: any file
    /// the daemon's user can read, every link in the path followed to its
    /// target. A relative path, a network or device path by its text, a path
    /// that does not exist (a dangling link included) and anything that is
    /// not a regular file are refused. Answered exactly as
    /// [`ClientMessage::FetchFile`] is, and `id` shares its id space: an id
    /// still active is refused. Sent only to a daemon listing
    /// [`crate::FEATURE_HOST_PATHS`].
    FetchHostFile {
        /// Client-assigned transfer id, echoed on every response.
        id: String,
        path: String,
    },
    /// Download the folder at `path`, an absolute path on the host, as one
    /// zstd-compressed tar archive: links in `path` are followed to the
    /// folder, which is then walked and packed exactly as
    /// [`ClientMessage::FetchFolder`] walks its folder (no link followed,
    /// the same left-out entries and limits). A target that is not a folder
    /// and a filesystem root (`C:\`, `/`) are refused. Answered exactly as
    /// `FetchFolder` is, and `id` shares its id space. Sent only to a daemon
    /// listing [`crate::FEATURE_HOST_PATHS`].
    FetchHostFolder {
        /// Client-assigned transfer id, echoed on every response.
        id: String,
        path: String,
    },
    /// Say what `path`, an absolute path on the host resolved as
    /// [`ClientMessage::FetchHostFile`] resolves it, names: the daemon
    /// answers with [`crate::DaemonMessage::PathStat`]. A refused path answers
    /// [`crate::PathKind::Missing`] exactly as a missing one does, as
    /// [`ClientMessage::StatPath`] does. Sent only to a daemon listing
    /// [`crate::FEATURE_HOST_PATHS`].
    StatHostPath {
        /// Client-assigned request id, echoed on the answer.
        id: String,
        path: String,
    },
    /// Say what each of `targets` names, in order, in one answer: the
    /// daemon answers with one [`crate::DaemonMessage::PathStats`] holding an entry
    /// per target, in the request's order. Each target is answered as its
    /// one-path message ([`ClientMessage::StatPath`],
    /// [`ClientMessage::StatHostPath`]) would be, and a target of a type the
    /// daemon does not know answers [`crate::PathKind::Missing`]. A request of more
    /// than [`crate::MAX_STAT_TARGETS`] targets answers every entry
    /// [`crate::PathKind::Missing`]. Sent only to a daemon listing
    /// [`crate::FEATURE_STAT_BATCH`].
    StatPaths {
        /// Client-assigned request id, echoed on the answer.
        id: String,
        targets: Vec<StatTarget>,
    },
    /// Ask the host for its OS, its user's home folder and its roots: the
    /// daemon answers with [`crate::DaemonMessage::HostInfo`]. Sent only to a
    /// daemon listing [`crate::FEATURE_HOST_BROWSE`].
    GetHostInfo {
        /// Client-assigned request id, echoed on the answer.
        id: String,
    },
    /// List one page of the folder at `path`, an absolute path on the host
    /// resolved as [`ClientMessage::FetchHostFile`] resolves it (a
    /// filesystem root included): the daemon answers with
    /// [`crate::DaemonMessage::DirListing`]. Entries come folders first, then by
    /// name case-insensitively. `cursor` is the `next_cursor` of the page
    /// before (none for the first page); `limit` is the most entries one
    /// page holds (none or 0: 1000; at most 3000). Sent only to a daemon
    /// listing [`crate::FEATURE_HOST_BROWSE`].
    ListDir {
        /// Client-assigned request id, echoed on the answer.
        id: String,
        path: String,
        #[serde(default)]
        cursor: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    /// List the folders this session's link paths may lie in: the daemon
    /// answers with [`crate::DaemonMessage::SessionFolders`]. A hint for choosing
    /// which `repo_id` and `worktree_path` to fetch with: the check at fetch
    /// time is the boundary, and a client may ask about any session.
    ListSessionFolders {
        /// Client-assigned request id, echoed on the answer.
        id: String,
        session_id: String,
    },
    /// Stop the [`ClientMessage::FetchFile`] or [`ClientMessage::FetchFolder`]
    /// transfer with this id. Once the daemon sees the cancel it queues
    /// nothing more for it, but messages already queued may still arrive:
    /// up to four, plus one being sent. An unknown id is ignored.
    CancelFetch {
        id: String,
    },
    /// Follow the file at `path` (absolute, or relative to the session's
    /// working folder): the daemon sends [`crate::DaemonMessage::FileTail`]s, the
    /// last 64 KiB first, then new bytes as they arrive. A missing file is
    /// followed once it appears. Any file the daemon's user can read may be
    /// followed, symlinks followed to their target, and a connection may
    /// follow any number of files. An empty path, a path naming a network or
    /// device path by its text (`\\server\share`, `\\?\`, `\\.\`), a drive-
    /// or root-relative path, a path climbing above its root,
    /// a path over 1024 characters or 64 components, a link whose target
    /// does not resolve, a relative path for a session with no folder and an
    /// unknown session are refused with an `Error` carrying `request_id`.
    /// Every follow's first `FileTail` carries `reset`, a repeat for the same
    /// session and path, which restarts that follow, included. Advertised by
    /// the `file_tail` feature.
    TailFile {
        session_id: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stop the [`ClientMessage::TailFile`] follow of `path` in this session.
    /// The daemon reads no more of the file, but [`crate::DaemonMessage::FileTail`]s
    /// already queued for it may still arrive: a client that has stopped a
    /// follow ignores them, and one that follows the path again drops
    /// whatever arrives before the new follow's first message, which carries
    /// `reset`. An unknown follow is ignored.
    UntailFile {
        session_id: String,
        path: String,
    },
    /// Follow the log of a gate run, as [`Self::TailFile`] follows a file:
    /// its last 64 KiB first, then new bytes, as
    /// [`crate::DaemonMessage::GateLogTail`]s. The daemon takes the log path
    /// from its own gate state and the gate's journal, never from the client;
    /// a run neither holds is refused with an `Error` carrying `request_id`. A repeat
    /// for the same run restarts the follow. Advertised by the
    /// `gate_log_tail` feature.
    TailGateLog {
        /// The run's gate's process id.
        pid: u32,
        /// When the run's gate took its slot, or, for a run asked for before
        /// it took one, when its process started.
        started: DateTime<Utc>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stop the [`ClientMessage::TailGateLog`] follow of the gate run with
    /// this pid and start. The daemon reads no more of the log, but
    /// [`crate::DaemonMessage::GateLogTail`]s already queued for it may still
    /// arrive: a client that has stopped a follow ignores them, and one that
    /// follows the run again drops whatever arrives before the new follow's
    /// first message, which carries `reset`. An unknown follow is ignored.
    UntailGateLog {
        pid: u32,
        started: DateTime<Utc>,
    },
    /// View the log of a gate run, named and looked up as for
    /// [`Self::TailGateLog`] and refused as there. Once the log is read to
    /// its end the daemon sends its newest lines
    /// ([`crate::DaemonMessage::GateLogLines`], with `reset`) and its outline
    /// ([`crate::DaemonMessage::GateLogOutline`]), then what changes. A repeat
    /// for the same run restarts the view. A run can have a follow and a view
    /// at once. Advertised by the `gate_log_view` feature.
    ViewGateLog {
        /// The run's gate's process id.
        pid: u32,
        /// When the run's gate took its slot, or, for a run asked for before
        /// it took one, when its process started.
        started: DateTime<Utc>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stop the [`ClientMessage::ViewGateLog`] view of the gate run with this
    /// pid and start. Messages already queued for it may still arrive: a
    /// client that has stopped a view ignores them, and one that views the run
    /// again drops every line and outline it did not ask for that arrives
    /// before the new view's `reset`. What carries a `request_id` is told by
    /// the id alone: while the log is missing or cannot be read, the new view
    /// answers requests before any `reset`. An unknown view is ignored.
    UnviewGateLog {
        pid: u32,
        started: DateTime<Utc>,
    },
    /// Ask for the lines numbered `first..first + count` of a gate log this
    /// connection views, answered by a [`crate::DaemonMessage::GateLogLines`]
    /// with this `request_id`: the first of them that fit in a message, and
    /// none past the log's end. Asked before the log was found, it is answered
    /// once the log is read. A run this connection does not view, and a log
    /// that cannot be read, get an `Error` with the `request_id`. A request
    /// still waiting when the view is stopped or restarted, or the connection
    /// ends, gets no answer.
    ReadGateLogLines {
        pid: u32,
        started: DateTime<Utc>,
        first: u64,
        count: u32,
        request_id: String,
    },
    /// Search a gate log this connection views for the lines that hold
    /// `query` without regard to case, from the line numbered `from` on,
    /// answered by a [`crate::DaemonMessage::GateLogMatches`] with this
    /// `request_id`. Each round of the view takes only the newest search
    /// waiting: an older one is dropped and never answered, so a client keeps
    /// only its newest `request_id`. Refused as
    /// [`Self::ReadGateLogLines`] is. Advertised by the `gate_log_view`
    /// feature.
    FindInGateLog {
        pid: u32,
        started: DateTime<Utc>,
        /// The text looked for; an empty one matches nothing.
        query: String,
        /// The number of the first line to search, 0 for all.
        #[serde(default)]
        from: u64,
        request_id: String,
    },
    /// Request the persisted scrollback for a session, replayed on attach.
    /// The daemon answers with [`crate::DaemonMessage::Scrollback`].
    LoadScrollback {
        session_id: String,
        /// Chosen by the client so it can tell the reply to this request apart
        /// from replies to its earlier ones: the daemon echoes it on the
        /// [`crate::DaemonMessage::Scrollback`] it sends back to the requester only.
        /// An echoed id also guarantees that reply is queued before any
        /// `PtyOutput` from the forwarder this request starts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Exit the daemon process. Once its teardown is done the daemon replies
    /// [`crate::DaemonMessage::ShutdownAck`] to the sender, then closes the
    /// connection; a client waits for the ack or the close, whichever comes
    /// first. Issued by the desktop apps' exit confirmation and by Restart.
    ///
    /// `drain = true` (default): every live session is stopped cleanly via
    /// `stop_session` and its sidecar deleted. Used for "quit and stop
    /// everything".
    ///
    /// `drain = false`: sessions are not stopped. Their sidecars stay on
    /// disk and the daemon exits without the worktree-remove cleanup. A
    /// tracer-backed session keeps running under its `rt-tracer` after the
    /// daemon exits; the next daemon start reattaches it through the
    /// tracer's pipe, or, when the tracer is gone or unreachable, lists it
    /// as abandoned for the user to Resume.
    Shutdown {
        #[serde(default = "default_true")]
        drain: bool,
    },
    /// Update [`crate::RepoEntry::default_use_worktree`]. Daemon replies with the
    /// fresh `Repos` snapshot so every connected client refreshes its UI.
    SetRepoWorktreeDefault {
        repo_id: String,
        value: bool,
    },
    /// Update [`crate::WorkspaceEntry::default_use_worktree`]. Daemon replies with
    /// the fresh `Workspaces` snapshot.
    SetWorkspaceWorktreeDefault {
        workspace_id: String,
        value: bool,
    },
    /// Override the worktrees root path. `path = None` clears the user
    /// override and reverts to the env-or-default location (see the
    /// daemon's `resolve_worktrees_dir`). Takes effect immediately for
    /// *new* sessions; already-spawned sessions keep their existing
    /// worktree paths. The daemon validates the path is creatable +
    /// writable, persists it on `PersistedState`, then broadcasts
    /// [`crate::DaemonMessage::WorktreesRootChanged`] to every connected client.
    SetWorktreesRoot {
        path: Option<String>,
    },
    /// Retired with LAN access: it stays decodable, and the daemon answers it
    /// on every connection with an `Error` naming Tailscale remote access
    /// ([`ClientMessage::ConfigureRemote`]). It writes and binds nothing.
    ConfigureLan {
        enabled: bool,
        port: u16,
    },
    /// Turn opt-in remote (Tailscale) access on or off, and optionally move
    /// its port; `port: None` keeps the configured one. The daemon persists
    /// the switch to `remote.json`, starts, stops or restarts the tailnet
    /// listener at once, and broadcasts [`crate::DaemonMessage::RemoteStatus`] to
    /// every connected client. Turning it on in a bad state (Tailscale not
    /// installed, HTTPS disabled, a tagged host) still persists the switch;
    /// the status says why the listener is down. Host-only: a tailnet
    /// connection gets an `Error` and nothing changes.
    ConfigureRemote {
        enabled: bool,
        #[serde(default)]
        port: Option<u16>,
    },
    /// The two-way form of [`ClientMessage::SetKeepAwakeMode`]: `true`
    /// selects [`KeepAwakeMode::Always`], `false` [`KeepAwakeMode::Off`].
    SetKeepAwake {
        enabled: bool,
    },
    /// Choose when the daemon asks the OS not to idle-sleep the machine (the
    /// display still sleeps on its own timer). The daemon persists the mode
    /// in `state.json` — so it applies with no window open — re-evaluates the
    /// hold immediately, then broadcasts [`crate::DaemonMessage::KeepAwakeStatus`]
    /// to every connected client. An [`KeepAwakeMode::Unknown`] mode is
    /// refused and changes nothing.
    SetKeepAwakeMode {
        mode: KeepAwakeMode,
    },
    /// Switch the daemon's log filter between its default level and the
    /// detailed one. The daemon persists the choice in `state.json`, reloads
    /// the filter at once, then broadcasts [`crate::DaemonMessage::DetailedLogging`]
    /// to every connected client. A daemon started with `RUST_LOG` set keeps
    /// that filter: the choice is still persisted, but never takes effect.
    SetDetailedLogging {
        enabled: bool,
    },
    /// Set the command the host launches `agent` with for interactive spawns:
    /// `program` replaces the agent's own and `args` follow its argv; a blank
    /// pair restores the default. The daemon persists it in `state.json`,
    /// then broadcasts [`crate::DaemonMessage::AgentCommands`]. A control character,
    /// an unclosed quote in `args` or a flag the agent sets itself is refused
    /// with an `Error` and changes nothing.
    SetAgentCommand {
        agent: AgentId,
        #[serde(default)]
        program: String,
        #[serde(default)]
        args: String,
        /// Echoed only on the [`crate::DaemonMessage::Error`] that refuses the
        /// command; the broadcast that answers a stored one carries none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the host's default shell: `id` is a [`crate::ShellChoice::id`], and
    /// `command` is the command line for `custom` (dropped for any other id).
    /// `auto`, an id the daemon does not know, and `custom` with a blank
    /// command all store Automatic. The daemon persists it in `state.json`,
    /// then broadcasts [`crate::DaemonMessage::DefaultShell`]. A control character or
    /// an unclosed quote in `command` is refused with an `Error` and changes
    /// nothing.
    SetDefaultShell {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        /// Echoed only on the [`crate::DaemonMessage::Error`] that refuses the
        /// command; the broadcast that answers a stored one carries none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the host's finished-subagent listing: how many a session lists at
    /// most and how long each stays. The daemon clamps both (a cap of at most
    /// 50; a window of 1 to 1440 minutes), persists them in `state.json`, then
    /// broadcasts [`crate::DaemonMessage::SubagentListing`]. A failed save is refused
    /// with an `Error` and changes nothing.
    SetSubagentListing {
        listing: SubagentListing,
        /// Echoed only on the [`crate::DaemonMessage::Error`] that refuses the
        /// command; the broadcast that answers a stored one carries none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for the host's default-shell choices; the daemon detects them and
    /// answers this client alone with [`crate::DaemonMessage::ShellChoices`].
    ListShellChoices,
    /// Ask how far `agent`'s user settings file holds the daemon's hooks; the
    /// daemon reads the file and answers this client alone with
    /// [`crate::DaemonMessage::AgentUserHooks`].
    GetAgentUserHooks {
        agent: AgentId,
        /// Echoed on the [`crate::DaemonMessage::AgentUserHooks`] that answers it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Install (`enabled`) or remove the daemon's hooks in `agent`'s user
    /// settings file. The daemon answers this client alone with
    /// [`crate::DaemonMessage::AgentUserHooks`]: the state after the write, or the
    /// state before it with `error` set when the edit failed.
    SetAgentUserHooks {
        agent: AgentId,
        enabled: bool,
        /// Echoed on the [`crate::DaemonMessage::AgentUserHooks`] that answers it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the values `agent`'s Settings page holds, which clients use as the
    /// spawn dialog's defaults. The daemon validates them against the agent's
    /// option schema, persists them in `state.json`, then broadcasts
    /// [`crate::DaemonMessage::AgentSettings`]. An unknown agent or a value the
    /// schema refuses is answered with an `Error` and changes nothing.
    SetAgentSettings {
        agent: AgentId,
        options: OptionValues,
        /// Echoed only on the [`crate::DaemonMessage::Error`] that refuses the
        /// values; the broadcast that answers stored ones carries none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Retired with LAN pairing: it stays decodable, and the daemon answers it
    /// on every connection with the same `Error` as
    /// [`ClientMessage::ConfigureLan`].
    StartPairing,
    /// Retired with LAN pairing: it stays decodable, and the daemon answers it
    /// on every connection with the same `Error` as
    /// [`ClientMessage::ConfigureLan`].
    CancelPairing,
    /// An unpaired tailnet device asks the owner to approve it. The daemon
    /// answers with [`crate::DaemonMessage::DevicePairPending`] carrying the request
    /// id. The device's identity comes from the connection's `whois` peer,
    /// never from this message.
    DevicePairRequest,
    /// An unpaired device cancels its own waiting request.
    DevicePairCancel,
    /// An unpaired device redeems the one-time code the owner approved for
    /// its request `request_id`; the daemon answers with
    /// [`crate::DaemonMessage::DeviceToken`] once. `code` never prints in `{:?}`.
    DevicePairRedeem {
        request_id: String,
        code: Secret,
    },
    /// The owner's local client asks for the waiting requests. Answered with
    /// [`crate::DaemonMessage::PendingDevices`]. Host-only.
    ListPendingDevices,
    /// The owner approves the waiting request `request_id`, which mints that
    /// request's one-time code ([`crate::DaemonMessage::DevicePairCode`]). Host-only.
    ApproveDevice {
        request_id: String,
    },
    /// The owner declines the waiting request `request_id`. Host-only.
    DenyDevice {
        request_id: String,
    },
    /// Mint a one-time code for a device nobody is at the PC to approve, for
    /// `rustling-tulipd pair` to print. Host-only.
    MintDevicePairCode,
    /// The owner lists the approved devices. Answered with
    /// [`crate::DaemonMessage::Devices`]. Host-only.
    ListDevices,
    /// The owner blocks the approved device `device_id`: its live tailnet
    /// connections end, and it cannot pair again until it is forgotten.
    /// Answered with [`crate::DaemonMessage::Devices`]. Host-only.
    RevokeDevice {
        device_id: String,
    },
    /// The owner forgets the device `device_id`: its live tailnet
    /// connections end and its record goes, block included, so it may ask
    /// to pair again. Answered with [`crate::DaemonMessage::Devices`]; an unknown id
    /// changes nothing. Host-only.
    ForgetDevice {
        device_id: String,
    },
    // Push
    /// Asks for this device's push state and the daemon's VAPID public key,
    /// answered by [`crate::DaemonMessage::PushStatus`]. Tailnet devices only; a
    /// daemon that serves push makes its VAPID key pair on the first ask.
    GetPushStatus {
        request_id: String,
    },
    /// Registers (or replaces) this device's one push subscription and its
    /// Needs you and Finished switches; answered by `PushStatus`.
    RegisterPush {
        registration: PushRegistration,
        needs_you: bool,
        finished: bool,
        /// Whether this subscription is held while the owner is at the desk:
        /// its Needs you push arrives when the owner leaves, if the session
        /// still needs the user, and its Finished push is dropped then. On
        /// unless the phone turns it off.
        #[serde(default = "default_true")]
        hold_at_desk: bool,
        /// How many seconds a Finished push waits after the session goes
        /// idle, so a quick next turn drops it; `None` is the daemon's
        /// default of 5 s. A registration without it keeps the grace the
        /// daemon stored before; the daemon stores at most 600.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finished_grace_secs: Option<u32>,
        request_id: String,
    },
    /// Removes this device's push subscription; answered by `PushStatus`.
    UnregisterPush {
        request_id: String,
    },
    /// Reports whether the owner is at the desk on this connection: `active`
    /// while the client's window is focused and its own machine has taken
    /// keyboard or mouse input in the last 180 seconds. Sent on connect and
    /// whenever that answer changes, to a daemon listing
    /// [`crate::FEATURE_CLIENT_PRESENCE`]; the daemon answers nothing, and the
    /// connection stops counting when it closes. While any connection reports
    /// `active`, a push to a subscription with `hold_at_desk` on is held: its
    /// Needs you push arrives when the owner leaves, if the session still
    /// needs the user, and its Finished push is dropped.
    ReportPresence {
        active: bool,
    },
    /// Scan the current worktrees root and report every `wt.<branch>/`
    /// group found under it, cross-referenced against the live and
    /// abandoned session registries. Daemon replies with
    /// [`crate::DaemonMessage::WorktreesRootSnapshot`].
    InspectWorktreesRoot,
    /// Delete a worktree group on disk. `path` is the absolute path of
    /// the `wt.<branch>/` directory as reported by
    /// [`crate::DaemonMessage::WorktreesRootSnapshot`]. The daemon refuses to
    /// delete a group whose status is `Active` (a session is using it
    /// right now); the client must stop the session first. For each
    /// member directory the daemon tries `git -C <repo> worktree remove
    /// --force <member>` first; if the originating repo is gone or the
    /// command fails, it falls back to `fs::remove_dir_all` and (where
    /// possible) prunes the originating repo's stale worktree refs.
    /// Daemon emits a fresh `WorktreesRootSnapshot` on success.
    DeleteWorktreeAt {
        path: String,
    },
    /// User chose "Kill processes & retry" from the
    /// [`crate::DaemonMessage::WorktreeCleanupFailed`] modal. Daemon attempts a
    /// Restart Manager graceful shutdown of the listed pids first (so an
    /// editor with unsaved buffers can prompt to save), then hard-kills
    /// any survivors and re-runs the robust worktree cleanup against
    /// each [`RetryWorktreeTarget`]. On still-stuck members the daemon
    /// emits another `WorktreeCleanupFailed` so the user can iterate.
    RetryWorktreeCleanup {
        /// Echoes the session id from the original failure for UI
        /// correlation. The session itself is already gone from the
        /// registry by this point — the id is purely a key.
        session_id: String,
        kill_pids: Vec<u32>,
        targets: Vec<RetryWorktreeTarget>,
    },
    /// Request the full tab list. Also delivered automatically after
    /// [`crate::DaemonMessage::Welcome`].
    ListTabs,
    /// Create a new tab containing a single pane, optionally seeded with a
    /// session. Daemon replies with [`crate::DaemonMessage::TabUpdated`], or with
    /// [`crate::DaemonMessage::Error`] carrying `request_id` when it refuses.
    CreateTab {
        name: Option<String>,
        initial_session_id: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// What the pane follows instead of a session; refused alongside
        /// `initial_session_id`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow: Option<PaneFollow>,
        /// Echoed on the [`crate::DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Close a tab. The underlying sessions are NOT stopped — only the tab's
    /// layout entry is removed.
    CloseTab {
        tab_id: String,
    },
    /// Restore a previously closed tab snapshot at its prior index. Used by
    /// the desktop undo shelf; preserves pane ids, tab id, tab name, and tab
    /// content exactly as they existed before close. Fails if the tab id is
    /// already live.
    RestoreTab {
        tab: TabEntry,
        /// Desired insertion index. Values past the end append.
        index: usize,
    },
    /// Replace an existing live tab with a previously captured snapshot.
    /// Used by pane/layout undo when the tab itself remains open.
    RestoreTabSnapshot {
        tab: TabEntry,
    },
    RenameTab {
        tab_id: String,
        name: String,
    },
    /// Full reorder of the tab list. The set of ids must match the current
    /// set; mismatches are rejected.
    ReorderTabs {
        ordered_ids: Vec<String>,
        /// Echoed on the [`crate::DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Reply to [`crate::DaemonMessage::LayoutInitRequired`]: the client picked how to
    /// seed its brand-new per-client layout. The daemon creates the layout for
    /// the connection's `client_id` and then sends [`crate::DaemonMessage::Tabs`].
    InitLayout {
        kind: InitLayoutKind,
    },
    /// Manual ordering of the sidebar's top-level containers as a single
    /// flat list mixing workspaces and repos. Anything not present in the
    /// list falls back to alphabetical at the end (defensive — handles new
    /// items registered after the order was last persisted).
    ReorderContainers {
        ordered: Vec<ContainerRef>,
    },
    /// Set the display order of sessions within a single sidebar container.
    /// `container_id` is the workspace id, repo id, or tab id whose session
    /// list the user reordered. Stale ids in `ordered_ids` (e.g. from a
    /// session that was stopped since the drag) are silently ignored on
    /// merge. Falls back to incoming order for any session not in the list.
    ReorderSessions {
        container_id: String,
        ordered_ids: Vec<String>,
    },
    /// Split an existing pane in two along `direction`. The newly allocated
    /// pane occupies `place`; the existing pane occupies the other side. A
    /// refused split is answered with [`crate::DaemonMessage::Error`] carrying
    /// `request_id`.
    SplitPane {
        tab_id: String,
        pane_id: String,
        direction: SplitDirection,
        place: SplitPlace,
        /// The user asked for this split by hand (a header button, a menu row,
        /// a leaf dropped on a pane edge): the split is the arrangement, so the
        /// tab keeps the sizes it has from now on instead of following its
        /// picked layout. Automatic placement leaves it false, so the tab is
        /// still rebuilt from its pick.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        touch: bool,
        new_session_id: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// What the new pane follows instead of a session; refused alongside
        /// `new_session_id`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow: Option<PaneFollow>,
        /// Echoed on the [`crate::DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Close a pane. If it was the only pane in the tab, the tab is removed.
    /// Otherwise the parent split collapses to the remaining sibling. A
    /// refused close is answered with [`crate::DaemonMessage::Error`] carrying
    /// `request_id`.
    ClosePane {
        tab_id: String,
        pane_id: String,
        /// Echoed on the [`crate::DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Update a single split's ratio. `split_path` is a sequence of 0/1
    /// indices (0 = first child, 1 = second child) descending from the tab
    /// root. The value is clamped to 0.05..=0.95 by the daemon.
    SetPaneRatio {
        tab_id: String,
        split_path: Vec<u8>,
        ratio: f32,
    },
    /// Move a pane to a new location (same tab if `src_tab_id == dst_tab_id`,
    /// otherwise cross-tab). For non-replace edges, the source pane is removed
    /// from its current position (with the parent split collapsing if needed)
    /// and inserted at `edge` of the destination pane. For same-tab
    /// `replace`, the two pane session bindings are swapped so both grid
    /// positions remain intact. A refused move is rolled back and answered
    /// with [`crate::DaemonMessage::Error`] carrying `request_id`; a move of a pane
    /// onto itself is a silent no-op.
    MovePane {
        src_tab_id: String,
        src_pane_id: String,
        dst_tab_id: String,
        dst_pane_id: String,
        edge: PaneDropEdge,
        /// Set by an edge or centre drop on a pane: the destination tab counts
        /// as arranged by hand, so later pane changes no longer rebuild its
        /// picked layout. A pill drop leaves it false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        touch: bool,
        /// Echoed on the [`crate::DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Exchange the sessions of two panes, in one tab or across two. Both
    /// panes keep their ids and both tabs keep their topology; both tabs are
    /// treated as arranged by hand. A swap of a pane with itself is a silent
    /// no-op; an unknown tab or pane, or a diff tab, is refused and changes
    /// nothing. A refused swap is answered with [`crate::DaemonMessage::Error`]
    /// carrying `request_id`.
    SwapPanes {
        src_tab_id: String,
        src_pane_id: String,
        dst_tab_id: String,
        dst_pane_id: String,
        /// Echoed on the [`crate::DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the session a pane references without changing topology. `None`
    /// turns the pane into an empty placeholder. A session clears the pane's
    /// follow; a follow clears its session; both at once is refused with
    /// [`crate::DaemonMessage::Error`].
    ReplacePaneSession {
        tab_id: String,
        pane_id: String,
        session_id: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// What the pane follows instead of a session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow: Option<PaneFollow>,
    },
    /// Rebuild a tab's grid using `layout`. Pane identities (and their
    /// `session_id` bindings) are preserved — only the surrounding split
    /// tree changes. Used by the "Rearrange panes" UI to flip a tab's
    /// layout between horizontal / vertical / balanced / grid without
    /// re-spawning anything.
    RearrangeTab {
        tab_id: String,
        layout: RearrangeLayout,
    },
    /// Combine multiple existing tabs into a single new tab, removing the
    /// originals. Panes are collected in the order `tab_ids` is given. A
    /// refused merge is answered with [`crate::DaemonMessage::Error`] carrying
    /// `request_id`.
    MergeTabs {
        tab_ids: Vec<String>,
        name: Option<String>,
        layout: MergeLayout,
        /// Echoed on the [`crate::DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Move a set of panes out of `source_tab_id` into a new tab. Panes are
    /// collected in the order `pane_ids` is given. `layout` controls how the
    /// new tab arranges them; `None` (older clients) keeps the historical
    /// horizontal tiling. `Some(_)` builds the grid via the same path as
    /// [`ClientMessage::RearrangeTab`], so the new tab can be a true grid.
    /// A refused extract is answered with [`crate::DaemonMessage::Error`] carrying
    /// `request_id`.
    ExtractToNewTab {
        source_tab_id: String,
        pane_ids: Vec<String>,
        name: Option<String>,
        #[serde(default)]
        layout: Option<RearrangeLayout>,
        /// Echoed on the [`crate::DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Close, in this client's layout only, the panes showing sessions of
    /// another daemon: each pane whose `host` equals `host` and whose
    /// `session_id` is in `session_ids`, or every pane of `host` when `all` is
    /// set. Each client's host keys are its own, so another client's layout
    /// keeps its panes of the same key. A closed pane goes the way a removed
    /// local session's pane goes: its sibling fills the space, an emptied tab
    /// is removed and a tab still on its picked layout is rebuilt. Idempotent:
    /// no matching pane changes nothing, writes nothing and sends nothing.
    ForgetHostSessions {
        host: String,
        session_ids: Vec<String>,
        #[serde(default)]
        all: bool,
        /// Echoed on a [`crate::DaemonMessage::Error`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Show each successor in place of the session it replaced, in this
    /// client's layout only: each pane whose `host` equals `host` and whose
    /// `session_id` is a rebind's `old_id` takes its `new_id`. Each client's
    /// host keys are its own, so another client's layout keeps its panes of
    /// the same key. Sent only to This PC, whose layouts hold the panes of
    /// remote hosts. A layout that changed gets its usual
    /// [`crate::DaemonMessage::TabUpdated`]; no matching pane changes nothing, writes
    /// nothing and sends nothing. A refusal is an [`crate::DaemonMessage::Error`]
    /// with code `tab_refused`.
    RebindHostSessions {
        host: String,
        rebinds: Vec<HostRebind>,
        /// Echoed on a [`crate::DaemonMessage::Error`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Move this client's panes of one host to another, in the requester's
    /// layout only: each pane whose `host` equals `from` and whose `session_id`
    /// is in `session_ids` takes host `to` (`None` is This PC). Sent only to This
    /// PC, whose layouts hold the panes of remote hosts, when two host keys reach
    /// one daemon. The host is compared when the daemon applies it, so a pane
    /// re-bound since the client sent it is left alone. A changed tab gets its
    /// usual [`crate::DaemonMessage::TabUpdated`]; no matching pane changes nothing and
    /// sends nothing. A refusal is an [`crate::DaemonMessage::Error`] with code
    /// `tab_refused`.
    RehostPanes {
        from: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
        session_ids: Vec<String>,
        /// Echoed on a [`crate::DaemonMessage::Error`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Close, in this client's layout only, every pane showing a session of
    /// `host`: each pane whose `session_id` is a session of `host`. A pane
    /// following a dispatch run or a subagent is not a session and stays. Each
    /// client's host keys are its own, so another client's layout keeps its
    /// panes of the same key. A closed pane goes the way a removed local
    /// session's pane goes: its sibling fills the space, an emptied tab is
    /// removed and a tab still on its picked layout is rebuilt, so a change
    /// gets its usual [`crate::DaemonMessage::TabUpdated`] or
    /// [`crate::DaemonMessage::TabRemoved`]. Sent only to This PC, whose layouts hold
    /// the panes of remote hosts. A refusal is an [`crate::DaemonMessage::Error`]
    /// with this `request_id`.
    UnbindHostPanes {
        /// The host whose sessions go unbound; `None` is This PC.
        host: Option<String>,
        /// Echoed on a [`crate::DaemonMessage::Error`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Add tabs at the end of this client's tab list holding sessions of
    /// `host`, built by `arrangement`, each answered by a
    /// [`crate::DaemonMessage::TabUpdated`]. A session a pane of this client already
    /// shows is skipped. Sent only to This PC, whose layouts hold the panes of
    /// remote hosts. A refusal is an [`crate::DaemonMessage::Error`] with this
    /// `request_id`.
    BindHostSessions {
        /// The host whose sessions are bound; `None` is This PC.
        host: Option<String>,
        session_ids: Vec<String>,
        arrangement: HostArrangement,
        /// Echoed on a [`crate::DaemonMessage::Error`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask a host's daemon for its own hostname and every other client's
    /// non-empty layout on it, the choices a "follow the host's layout" bind
    /// offers. The host's own layout is the one whose `name` equals
    /// `host_name`, and none when either is `None`. Answered by
    /// [`crate::DaemonMessage::HostLayouts`] with this `request_id`, or by a
    /// [`crate::DaemonMessage::Error`] carrying it. Sent only to a daemon that lists
    /// [`crate::FEATURE_HOST_LAYOUTS`].
    ListHostLayouts {
        /// Echoed on the answer, or on a [`crate::DaemonMessage::Error`] refusing it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Request the list of presets available for a repo or workspace. The
    /// daemon reads `.rustling-tulip/presets.json` from the target repo (or
    /// from each member repo of a workspace) and replies with
    /// [`crate::DaemonMessage::Presets`] carrying this `request_id`, or with an
    /// [`crate::DaemonMessage::Error`] carrying it when the list cannot be read.
    ListPresets {
        target: PresetTarget,
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Batch-spawn N sessions from a preset. The daemon expands the prompt
    /// source into raw prompts, renders templates with `variable_values`,
    /// and spawns sessions sequentially with `preset.stagger_ms` between
    /// them. Progress streams back as [`crate::DaemonMessage::PresetLaunchProgress`].
    LaunchPreset {
        /// Client-assigned id for this preset-launch job. Older clients may
        /// omit it; the daemon normalizes an empty id to a generated one.
        #[serde(default)]
        job_id: String,
        target: PresetTarget,
        preset_id: String,
        source: LaunchPresetSource,
        /// Name → value pairs for every `prompt_at_launch` variable the
        /// preset declares (plus any user-supplied overrides for the
        /// silently-resolved ones).
        #[serde(default)]
        variable_values: Vec<(String, String)>,
        /// Override `preset.default_use_worktree` (and the repo fallback)
        /// for this launch.
        #[serde(default)]
        use_worktree_override: Option<bool>,
        /// Override `preset.tab_grouping.max_panes_per_tab` for this launch
        /// only. `None` = keep the preset's value.
        #[serde(default)]
        max_panes_per_tab_override: Option<u32>,
    },
    /// Request cancellation for an in-flight preset launch. The daemon stops
    /// before the next session spawn; already-created sessions and tabs stay.
    CancelPresetLaunch {
        job_id: String,
    },
    /// Resolve a preset's prompt source into the list of prompts that would
    /// be launched, without spawning anything. Used by the launch dialog to
    /// preview file/folder sources before the user commits. Daemon replies
    /// with [`crate::DaemonMessage::PresetPreview`] on success or
    /// [`crate::DaemonMessage::PresetPreviewError`] on failure (e.g. folder does
    /// not exist).
    PreviewPreset {
        /// Client-assigned request id, echoed back on the response so the
        /// caller can drop stale replies from rapid stage navigation.
        id: String,
        target: PresetTarget,
        preset_id: String,
        source: LaunchPresetSource,
        #[serde(default)]
        variable_values: Vec<(String, String)>,
    },
    /// Resolve any `Script`-kind variables in a preset by running them and
    /// capturing their output. The dialog calls this after the user reviews
    /// the rendered commands and clicks Launch; the resolved values are
    /// then forwarded to [`ClientMessage::LaunchPreset`] as plain
    /// `variable_values` entries so the daemon doesn't re-spawn the
    /// scripts. Daemon replies with [`crate::DaemonMessage::PresetScriptsResolved`]
    /// or [`crate::DaemonMessage::PresetScriptsError`].
    ResolvePresetScripts {
        /// Client-assigned request id, echoed back on the response.
        id: String,
        target: PresetTarget,
        preset_id: String,
        /// User-supplied values for non-script variables. These feed into
        /// `{var_name}` substitution in the scripts' args.
        #[serde(default)]
        variable_values: Vec<(String, String)>,
    },
    /// Ask for the ended-session history. The daemon replies with
    /// [`crate::DaemonMessage::SessionHistory`] carrying this `request_id`.
    ListSessionHistory {
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Recover ended sessions from the history, in order. The daemon replies
    /// once, to the requester only, with [`crate::DaemonMessage::RecoverResult`];
    /// the new sessions arrive through the usual `session_updated` broadcasts.
    RecoverSessions {
        #[serde(default)]
        request_id: Option<String>,
        items: Vec<RecoverItem>,
    },
    /// Ask for the names of the environment variables the daemon can read
    /// for an `${env:NAME}` reference. The daemon replies to the requester
    /// only with [`crate::DaemonMessage::EnvNames`] carrying this `request_id`; the
    /// reply carries names, never values.
    ListEnvNames {
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Load a session's chat for this connection: the whole conversation as
    /// it stands, answered with [`crate::DaemonMessage::Chat`] carrying this
    /// `request_id`, then the later rows as [`crate::DaemonMessage::ChatAppend`].
    LoadChat {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stop mirroring a session's chat for this connection. The daemon keeps
    /// reading it while another connection has it loaded.
    UnloadChat {
        session_id: String,
    },
    /// Follow a source's transcript for this connection: the log as it
    /// stands, answered with [`crate::DaemonMessage::Transcript`] carrying this
    /// `request_id`, then the later entries as
    /// [`crate::DaemonMessage::TranscriptAppend`].
    FollowTranscript {
        source: TranscriptSource,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stop following a source's transcript for this connection.
    UnfollowTranscript {
        source: TranscriptSource,
    },
    /// Send text to the session's agent from the chat composer, during a turn
    /// too. A refusal is answered with [`crate::DaemonMessage::Error`] carrying this
    /// `request_id`, and a delivered message, once typed with its Enter
    /// pressed, with [`crate::DaemonMessage::ChatSent`] carrying it (a daemon
    /// listing [`crate::FEATURE_CHAT_SENT`]).
    ChatSend {
        session_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Answer the prompt card `prompt_id` shows. A refusal is answered with
    /// [`crate::DaemonMessage::Error`] carrying this `request_id`.
    ChatAnswer {
        session_id: String,
        prompt_id: String,
        answer: ChatAnswerKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Pull the draft in the session's terminal prompt box into the chat:
    /// the daemon reads the whole draft, clears the box, and answers the
    /// requester alone with [`crate::DaemonMessage::ChatDraft`] carrying this
    /// `request_id`. A refusal before any key is answered with
    /// [`crate::DaemonMessage::Error`] carrying it.
    ChatPullDraft {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Send the draft in the session's terminal prompt box as it stands, with
    /// one Enter. A refusal is answered with [`crate::DaemonMessage::Error`]
    /// carrying this `request_id`.
    ChatSendDraft {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Clear the draft in the session's terminal prompt box without reading
    /// it out: the daemon empties the box with the agent's line clears.
    /// Nothing answers a clear that emptied the box; a refusal, or a clear
    /// that left part of the draft, is answered with [`crate::DaemonMessage::Error`]
    /// carrying this `request_id`.
    ChatClearDraft {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Search the session's folder for the files whose path matches `query`,
    /// for a chat composer's `@` mention: answered to the requester alone
    /// with [`crate::DaemonMessage::FileMatches`] carrying this `request_id`.
    /// `limit` is the client's cap on the matches returned, absent or zero
    /// counting as every match there is, and no answer carries more than 50.
    /// The folder is the session's first member worktree, else its cwd, the
    /// one an `UploadFile` saves into.
    SearchFiles {
        session_id: String,
        query: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// List the commands and skills the session's agent can invoke, for a
    /// chat composer's `/` catalog: answered to the requester alone with
    /// [`crate::DaemonMessage::Catalog`] carrying this `request_id`. The catalog is
    /// read on the session's own host, from its member worktrees (else its
    /// cwd) and the daemon user's home.
    ListCatalog {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for the whole text of the result of tool call `tool_id` (a chat
    /// tool entry's id) in the session's transcript: answered to the
    /// requester alone with [`crate::DaemonMessage::ToolResult`] carrying this
    /// `request_id`. Sent only to a daemon that lists [`crate::FEATURE_CHAT_TOOL_RESULT`].
    GetToolResult {
        session_id: String,
        tool_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for the Linear issues a client saw identified in terminal text:
    /// answered to every client with [`crate::DaemonMessage::LinearIssues`], since
    /// the cache is shared. `request_id` is echoed only on an
    /// [`crate::DaemonMessage::Error`]. Sent only to a daemon that lists
    /// [`crate::FEATURE_LINEAR_LINKS`].
    GetLinearIssues {
        identifiers: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for one team's backlog issues on the Plan board. Answered to the
    /// requester alone with [`crate::DaemonMessage::PlanBacklog`] carrying the
    /// `request_id`, or an `Error` echoing it. Sent only to a daemon that
    /// lists [`crate::FEATURE_PLAN_BOARD`].
    GetPlanBacklog {
        team_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for one issue's whole detail for the Plan tab's docked pane.
    /// Answered to the requester alone with [`crate::DaemonMessage::PlanIssueDetail`]
    /// carrying the `request_id`, or an `Error` echoing it. Sent only to a
    /// daemon that lists [`crate::FEATURE_PLAN_BOARD`].
    GetPlanIssue {
        identifier: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Save the Linear team key a repo's issues are read from, or forget it
    /// when `team_key` is `None` (the daemon then infers the team). Success is
    /// a fresh [`crate::DaemonMessage::PlanBoard`] to every watcher, and a refusal is
    /// an `Error` echoing the `request_id`. Sent only to a daemon that lists
    /// [`crate::FEATURE_PLAN_BOARD`].
    SetRepoLinearTeam {
        repo_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Save the host's Linear API key in its secret store, replacing any
    /// saved before, or delete it when `key` is `None`. Local-only. Success
    /// is the [`crate::DaemonMessage::LinearStatus`] broadcast; a refusal is an
    /// `Error` carrying the `request_id` and code `linear_refused`. The key
    /// redacts itself in `Debug` and is never logged. Sent only to a daemon
    /// that lists [`crate::FEATURE_LINEAR_SETTINGS`].
    SetLinearKey {
        #[serde(default)]
        key: Option<Secret>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Turn Linear on or off for the host. Success is the
    /// [`crate::DaemonMessage::LinearStatus`] broadcast. Sent only to a daemon that
    /// lists [`crate::FEATURE_LINEAR_SETTINGS`].
    SetLinearEnabled {
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Check the key the host would use now against Linear, whatever the
    /// switch. The daemon answers the requester alone with
    /// [`crate::DaemonMessage::LinearTest`] carrying the `request_id`. Sent only to
    /// a daemon that lists [`crate::FEATURE_LINEAR_SETTINGS`].
    TestLinear {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Load a session's summary for this connection: every stretch line as
    /// it stands, answered with [`crate::DaemonMessage::Summary`] carrying this
    /// `request_id`, then the changed lines as
    /// [`crate::DaemonMessage::SummaryAppend`].
    LoadSummary {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stop sending a session's summary to this connection. The daemon keeps
    /// reading the session while a connection has its chat or summary
    /// loaded.
    UnloadSummary {
        session_id: String,
    },
    /// Ask for the host's accounts. Answered to the requester alone with
    /// [`crate::DaemonMessage::Accounts`], which echoes `request_id`. Read-only:
    /// served on any connection origin.
    ListAccounts {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Switch the host agent's login to account `number`. Answered to the
    /// requester alone with [`crate::DaemonMessage::Accounts`] after the switch,
    /// or with [`crate::DaemonMessage::Error`] and an `account_*` code; both echo
    /// `request_id`. Served on any connection origin.
    SwitchAccount {
        number: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Add the host agent's current login to the account store, or refresh
    /// the stored account it already is. Answered like
    /// [`ClientMessage::SwitchAccount`]. Local only.
    /// A tailnet connection is refused with `Error { code: local_only }`,
    /// which does not echo `request_id`.
    AddCurrentLogin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Remove account `number` from the store. Answered like
    /// [`ClientMessage::SwitchAccount`]. Local only.
    /// A tailnet connection is refused with `Error { code: local_only }`,
    /// which does not echo `request_id`.
    RemoveAccount {
        number: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set account `number`'s alias; `None` or a blank alias removes it.
    /// Answered like [`ClientMessage::SwitchAccount`]. Local only.
    /// A tailnet connection is refused with `Error { code: local_only }`,
    /// which does not echo `request_id`.
    SetAccountAlias {
        number: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alias: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Allow or forbid account `number` to spend its prepaid credits when the
    /// auto-switch engine falls back to paid usage. Answered like
    /// [`ClientMessage::SwitchAccount`]. Local only.
    /// A tailnet connection is refused with `Error { code: local_only }`,
    /// which does not echo `request_id`.
    SetAccountMaySpendCredits {
        number: u32,
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the store's rotation order; `order` names every account once.
    /// Answered like [`ClientMessage::SwitchAccount`]. Local only.
    /// A tailnet connection is refused with `Error { code: local_only }`,
    /// which does not echo `request_id`.
    SetAccountOrder {
        order: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Turn auto-switch on or off, set the usage at which it switches away
    /// (`threshold_pct`, in percent), or both; a field left out keeps its
    /// value. Answered like [`ClientMessage::SwitchAccount`]; a request
    /// that sets neither field, or a threshold the host refuses, is answered
    /// `Error { code: account_refused }`. Served on any connection origin.
    SetAutoSwitch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threshold_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set auto-switch's rules: the hysteresis, in percentage points
    /// (`hysteresis_pct`), the least time between two switches
    /// (`cooldown_secs`), how the engine picks its target (`strategy`), the
    /// span the fleet forecast reads usage rise over, in minutes
    /// (`rate_window_minutes`), and whether sessions started from then on go
    /// on under another account after a switch without asking first
    /// (`continue_across_accounts`); a field left out keeps its value. Answered
    /// like [`ClientMessage::SwitchAccount`]; a request that sets no field,
    /// or a rule the host refuses, is answered
    /// `Error { code: account_refused }`. Served on any connection origin.
    SetAutoSwitchRules {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hysteresis_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cooldown_secs: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strategy: Option<AutoSwitchStrategy>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rate_window_minutes: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        continue_across_accounts: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Start a daemon-driven login: the daemon runs the agent's own login in
    /// a terminal session of its own, and adds the account it ends with to
    /// the store. With `account`, it signs that saved account in again and
    /// refuses a sign-in that ends as another; without, it is a login of any
    /// account. At most one runs at a time.
    /// Answered at once, to the requester only: `AccountLogin` `started`
    /// echoing `request_id`, or `Error` with an `account_*` code
    /// (`account_busy` while a login runs, `account_draining` while the
    /// daemon shuts down). Every connection then hears the run as
    /// [`crate::DaemonMessage::AccountLogin`]. Local-only: a tailnet connection is
    /// answered `Error { code: local_only }`.
    StartAccountLogin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Cancel the running account login. Answered, to the requester only,
    /// by the run's terminal `AccountLogin` echoing `request_id`, or by
    /// `Error`: `account_refused` when no login runs, `account_busy` while
    /// it is starting or finishing. Local-only, as
    /// [`ClientMessage::StartAccountLogin`].
    CancelAccountLogin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the slot count of the host's `kind` gate pool, 1 to 64; `None`
    /// clears it back to the gate's formula. Answered to the requester with
    /// [`crate::DaemonMessage::GateSlotCountSet`], or with `Error`:
    /// `invalid_request` for a count outside 1 to 64, `gate_write_failed`
    /// when the write fails; each echoes `request_id`. Local-only: a tailnet
    /// connection is answered `Error { code: local_only }`, which does not
    /// echo `request_id`. Sent only to a daemon that lists
    /// [`crate::FEATURE_GATE_STATE`].
    SetGateSlotCount {
        kind: GateSlotKind,
        #[serde(default)]
        count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for the host's recent gate runs. Answered to the requester with
    /// [`crate::DaemonMessage::GateHistory`] echoing `request_id`. Sent only to a
    /// daemon that lists [`crate::FEATURE_GATE_STATE`].
    GateHistory {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for the host's costs report. Answered to the requester with
    /// [`crate::DaemonMessage::Costs`] echoing `request_id`. Sent only to a daemon
    /// that lists [`crate::FEATURE_COSTS`].
    GetCosts {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// What another host's report already counted, per identity: this
        /// host leaves out the identity's share for every hour inside one of
        /// its spans, and its subscription when `subscription` is set.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skip: Vec<CostsCounted>,
    },
}
