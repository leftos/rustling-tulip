//! A repo's git worktrees, and the folders under a host's worktrees root: what they hold, what
//! can launch in one, and what stopped a cleanup.

use serde::{Deserialize, Serialize};

use crate::PinnedMemberWorktree;

/// One entry in the `Worktrees` reply: a non-main git worktree for a repo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeInfo {
    /// Short branch name (e.g. `wt/brave-fox`, `feature/foo`). Empty for a
    /// worktree in detached-HEAD state.
    pub branch: String,
    /// Absolute path to the worktree directory on disk.
    pub path: String,
    /// Whether a session is using this worktree, and if so whether it's still
    /// running. `Active` entries are still launchable — a second agent in a
    /// live tree is allowed behind a confirm — but the picker flags them.
    pub status: RootWorktreeStatus,
    /// Absolute path of the group folder this worktree belongs to (a marked
    /// `wt.<slug>/<name>/` folder, or `wt.<slug>/` in older layouts), when
    /// it lives under the RT worktrees root. `None` for worktrees created
    /// outside RT, which are listed and launchable but carry no group metadata.
    #[serde(default)]
    pub group_path: Option<String>,
    /// Bytes used by the whole group. `None` when `group_path` is `None` or
    /// the size walk failed.
    #[serde(default)]
    pub size_bytes: Option<u64>,
    /// Most recent modified time (unix seconds) across the group. `None` under
    /// the same conditions as `size_bytes`.
    #[serde(default)]
    pub last_modified_unix: Option<i64>,
}

/// Status of one `wt.<branch>/` group as discovered by
/// [`crate::ClientMessage::InspectWorktreesRoot`].
///
/// New variants must default-deserialize through `#[serde(other)] Unknown`
/// so a client speaking an older protocol still decodes the snapshot
/// (containing message keeps decoding, single entry's status renders as
/// "Unknown" in the UI).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RootWorktreeStatus {
    /// At least one live (non-stopped, non-abandoned) session is using a
    /// member of this group. Deletion is refused.
    Active,
    /// A session record references this group but is currently stopped
    /// or abandoned. Safe to delete after explicit user confirm — the
    /// session can be Resumed before deletion if the user changes their
    /// mind.
    Detached,
    /// No session in the registry references this group. Safe to delete
    /// without further consequences. This is the bucket that the bulk
    /// "Delete all stale" action targets.
    Stale,
    /// Forward-compat absorber for clients that decode a newer status
    /// kind we don't recognize yet. Treat as "Detached" for the purpose
    /// of bulk-delete safety.
    #[serde(other)]
    Unknown,
}

/// One member within a `wt.<branch>/` group: the on-disk worktree path
/// plus the originating repo's working-tree path (resolved from the
/// member's `.git` gitfile), used by the daemon to invoke
/// `git -C <repo> worktree remove`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RootWorktreeMember {
    pub worktree_path: String,
    /// Absolute path of the originating repo's working tree. `None` when
    /// the gitfile inside the worktree is unreadable, points at a
    /// non-existent repo, or has been corrupted. Deletion falls back to
    /// plain `fs::remove_dir_all` in that case.
    pub repo_path: Option<String>,
    /// Best-effort display name (leaf component of `repo_path` when
    /// known; otherwise leaf component of `worktree_path`).
    pub repo_name_hint: String,
}

/// How a `wt.<branch>/` group maps back onto something spawnable. Resolved by
/// the daemon from each member's originating repo, so the client can offer
/// "launch a session here" without re-deriving the mapping itself.
///
/// New variants must default-deserialize through `#[serde(other)] Unknown` so
/// a client speaking an older protocol still decodes the snapshot; an
/// unrecognized target renders as "launch unavailable" rather than breaking
/// the whole modal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorktreeLaunchTarget {
    /// Single-member group whose originating repo is registered.
    Single {
        repo_id: String,
        /// Branch checked out in the member worktree. `None` for a detached
        /// HEAD; clients fall back to the group's branch slug for labelling.
        branch: Option<String>,
        /// The worktree directory to pin the spawn to.
        worktree_path: String,
    },
    /// Multi-member group whose members are all repos of one workspace.
    Workspace {
        workspace_id: String,
        /// Branch checked out in the first member worktree; see
        /// [`WorktreeLaunchTarget::Single::branch`].
        branch: Option<String>,
        /// Members of that workspace this group has worktrees for. Workspace
        /// members missing here get a fresh worktree at the derived path.
        members: Vec<PinnedMemberWorktree>,
    },
    #[serde(other)]
    Unknown,
}

/// One `wt.<branch>/` group under the worktrees root.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RootWorktreeEntry {
    /// Absolute path of the group directory itself: a marked
    /// `wt.<branch>/<name>/` folder, or the `wt.<branch>/` directory for
    /// older layouts. This is the address `DeleteWorktreeAt` operates on.
    pub path: String,
    /// Display label: the repo or workspace name a marked group folder was
    /// created for, or for older layouts the "anchor" (common-ancestor
    /// prefix of member repo parents, sanitized). Pure display field.
    pub anchor: String,
    /// Branch slug (`<wt.>` prefix already stripped).
    pub branch_slug: String,
    /// One entry per member worktree in the group.
    /// A single-repo session has one member; a workspace session has
    /// one per workspace member.
    pub members: Vec<RootWorktreeMember>,
    pub status: RootWorktreeStatus,
    /// Session id referencing this group, if any. For Active and
    /// Detached statuses this points at the owning session. None for
    /// Stale.
    pub session_id: Option<String>,
    /// Total bytes used by all member directories under this group.
    /// Best-effort: `None` if the walk fails (permission errors, etc.).
    pub size_bytes: Option<u64>,
    /// Most recent modified timestamp (unix seconds) across the group's
    /// member directories. `None` if no readable metadata.
    pub last_modified_unix: Option<i64>,
    /// What a "launch a session here" would spawn, or `None` when the group
    /// can't be mapped onto a registered repo or workspace.
    #[serde(default)]
    pub launch: Option<WorktreeLaunchTarget>,
    /// Why `launch` is `None`, phrased for a disabled button's tooltip.
    #[serde(default)]
    pub launch_blocked_reason: Option<String>,
}

/// One process holding open handles inside a worktree directory that
/// `discard_session` failed to remove. Populated by the daemon's
/// Restart Manager probe on Windows; empty list on other platforms.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeLockingProcess {
    pub pid: u32,
    /// Friendly process name (typically the exe leaf, e.g. `node.exe`).
    pub name: String,
    /// Full command line joined with spaces. `None` when the process
    /// exited between the lock probe and the cmdline enrichment.
    #[serde(default)]
    pub cmdline: Option<String>,
}

/// One member worktree that survived every cleanup attempt during
/// `discard_session` (or its retry). Surfaced inside
/// [`crate::DaemonMessage::WorktreeCleanupFailed`] so the frontend modal can
/// show the path, why it failed, and which processes are blocking it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeCleanupFailure {
    /// Absolute path of the member worktree dir that's still on disk.
    pub member_path: String,
    /// Absolute path of the originating repo. Sent so the retry handler
    /// can re-run `git worktree remove` without the frontend needing to
    /// look up which repo owns the worktree.
    pub repo_path: String,
    /// Concatenated error chain from the final cleanup attempt
    /// (e.g. `git worktree remove (retry): ...; fs::remove_dir_all: ...`).
    pub reason: String,
    /// Processes holding open handles inside `member_path`. Empty if
    /// the Restart Manager probe didn't return anything or the daemon
    /// is running on a non-Windows host.
    #[serde(default)]
    pub locking_processes: Vec<WorktreeLockingProcess>,
}

/// One cleanup target inside a [`crate::ClientMessage::RetryWorktreeCleanup`]
/// request. The daemon validates `member_path` is under the configured
/// worktrees root before touching anything (defence against a
/// confused-deputy attack via a crafted message).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RetryWorktreeTarget {
    pub member_path: String,
    pub repo_path: String,
}
