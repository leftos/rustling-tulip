//! What a spawn would do, shown before it runs, and the target a branch name is suggested for.

use serde::{Deserialize, Serialize};

/// A single resolved script invocation. The dialog renders these in the
/// "Scripts to run" preview list and as a confirmation strip in the
/// post-resolution toast.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScriptCommandPreview {
    pub variable_name: String,
    pub cmd: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemberSpawnPreview {
    pub repo_id: String,
    pub repo_name: String,
    pub branch_exists: bool,
    /// Base branch *name* the daemon settled on — the caller's explicit
    /// value, else the repo's default. `None` when the target branch
    /// already exists and nothing will be created.
    pub effective_base: Option<String>,
    pub worktree_path: String,
    /// The ref actually handed to `git worktree add`. Differs from
    /// `effective_base` when the daemon upgraded a local branch name to its
    /// remote-tracking counterpart (`main` → `origin/main`).
    #[serde(default)]
    pub resolved_base_ref: Option<String>,
    /// Remote-tracking ref `effective_base` was compared against, when one
    /// exists.
    #[serde(default)]
    pub base_remote_ref: Option<String>,
    /// How many commits the *local* `effective_base` trails
    /// `base_remote_ref`. Non-zero means the local branch is stale; the UI
    /// surfaces it so forking from a long-untouched local ref stops being
    /// a silent surprise.
    #[serde(default)]
    pub base_behind_remote: Option<u32>,
    /// Whether a worktree directory already sits at `worktree_path`. When
    /// true the daemon binds to it as-is unless the client asks for
    /// [`WorktreeReusePolicy::RecreateFromBase`], and `effective_base` is
    /// therefore ignored.
    #[serde(default)]
    pub worktree_exists: bool,
    /// Abbreviated HEAD of the existing worktree, when there is one.
    #[serde(default)]
    pub existing_worktree_head: Option<String>,
    /// Whether the existing worktree has uncommitted changes. Recreating it
    /// would discard them, so the client must warn before offering that.
    #[serde(default)]
    pub existing_worktree_dirty: bool,
    /// How many commits the existing worktree's HEAD trails the resolved
    /// base. This is the number that catches "this branch forked from a
    /// main that has since moved N commits".
    #[serde(default)]
    pub existing_worktree_behind_base: Option<u32>,
    /// Abbreviated tip of a pre-existing branch when it exists but no
    /// worktree directory does — the leftover a discarded session leaves
    /// behind. A fresh worktree add attaches that branch at this tip
    /// unless the spawn asks for
    /// [`WorktreeReusePolicy::RecreateFromBase`].
    #[serde(default)]
    pub existing_branch_head: Option<String>,
    /// How many commits that branch-only leftover trails the resolved base.
    #[serde(default)]
    pub existing_branch_behind_base: Option<u32>,
}

/// What to do when a worktree directory already exists at the path a spawn
/// wants to use. Grows a catch-all so an older daemon decoding a newer
/// choice falls back to the non-destructive path.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeReusePolicy {
    /// Bind to the existing worktree untouched. The base branch is ignored —
    /// the worktree keeps whatever fork point it was created with.
    #[default]
    Reuse,
    /// Remove the existing worktree and re-add it from the resolved base.
    /// Destructive: uncommitted work in that worktree is lost.
    RecreateFromBase,
    /// Create a fresh branch and worktree, and refuse the spawn outright when
    /// either the worktree directory or the branch already exists — the
    /// leftover of a discarded session.
    ///
    /// Sent by callers that never showed a collision prompt (launch-last,
    /// presets) so a stale leftover is never attached silently. Not the serde
    /// default: an older client's omitted field still means [`Self::Reuse`].
    RefuseLeftover,
    #[serde(other)]
    Unknown,
}

/// Which repo or workspace a branch-name suggestion is for.
///
/// Echoed back on [`crate::DaemonMessage::BranchNameSuggestion`] so a client with
/// several open spawn forms can route the reply to the one that asked. A
/// client with two waits that share one target also sets `request_id` on the
/// request, and the reply echoes it; a request that set none gets none back.
#[derive(Debug, Clone, Hash, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SuggestTarget {
    Repo {
        repo_id: String,
    },
    Workspace {
        workspace_id: String,
    },
    #[serde(other)]
    Unknown,
}
