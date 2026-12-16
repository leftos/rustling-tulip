//! The registered repos and workspaces, and the reference that names one of them.

use serde::{Deserialize, Serialize};

use crate::{AgentId, AppearanceOverrides, SpawnConfig, default_true};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub default_branch: Option<String>,
    /// Persistent UI preference: when a session is spawned against this repo,
    /// should the spawn dialog default to creating a worktree (`true`) or to
    /// running the session in the repo's main directory (`false`)? Defaults to
    /// `true` for backwards compatibility with state.json files that don't
    /// carry this field yet.
    #[serde(default = "default_true")]
    pub default_use_worktree: bool,
    /// Whether the folder is a git repository: true when its root holds
    /// `.git` (a folder or a file), so a repo with no commits counts as git.
    /// The daemon sets it when the repo is added and refreshes it before a
    /// client reads the list, so a folder that later gets `git init` turns
    /// into a repo without being added again. Reads `true` when absent, as in
    /// a `state.json` written before the field existed.
    #[serde(default = "default_true")]
    pub is_git: bool,
    /// Appearance defaults inherited by sessions spawned from this repo.
    #[serde(default)]
    pub appearance: AppearanceOverrides,
    /// Last agent spawned against this repo. Drives the spawn-dialog default
    /// so repeated launches don't force the user to re-pick. `None` for repos
    /// that have never been launched (or were last touched before this field
    /// existed, hence the serde default).
    #[serde(default)]
    pub last_agent: Option<AgentId>,
    /// Full spawn config captured from the last successful single-repo spawn
    /// against this repo. Drives "Launch last again" (double-click on the
    /// sidebar row, or the matching context-menu submenu). `None` for repos
    /// that have never been launched. Its `extra_env` carries references,
    /// never secret values.
    #[serde(default)]
    pub last_spawn_config: Option<SpawnConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceEntry {
    pub id: String,
    pub name: String,
    pub member_repo_ids: Vec<String>,
    /// If this workspace mirrors a VS Code `.code-workspace` file, the absolute
    /// path is recorded here so the daemon can re-sync members when the file
    /// changes. `None` for workspaces created manually.
    #[serde(default)]
    pub linked_vscode_workspace: Option<String>,
    /// True when the linked `.code-workspace` file is watched and the members
    /// are re-synced when it changes.
    #[serde(default)]
    pub watch_vscode_workspace: bool,
    /// Persistent UI preference; see [`RepoEntry::default_use_worktree`].
    #[serde(default = "default_true")]
    pub default_use_worktree: bool,
    /// Appearance defaults inherited by sessions spawned from this workspace.
    #[serde(default)]
    pub appearance: AppearanceOverrides,
    /// Full spawn config captured from the last successful workspace spawn.
    /// Drives "Launch last again" for the workspace row. `None` for
    /// workspaces that have never been launched. Its `extra_env` carries
    /// references, never secret values.
    #[serde(default)]
    pub last_spawn_config: Option<SpawnConfig>,
}

/// Tagged reference to either a repo or a workspace by id. Used by the
/// sidebar's manual container order (a single flat list mixing both
/// kinds — see [`crate::ClientMessage::ReorderContainers`]). The `kind` tag is
/// `snake_case` to match the rest of the wire vocabulary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum ContainerRef {
    Repo(String),
    Workspace(String),
}

/// Detected VS Code workspace alongside a registered repo that we may want to
/// mirror as a rustling-tulip [`WorkspaceEntry`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VscodeWorkspaceSuggestion {
    /// Absolute path to the `.code-workspace` file.
    pub source_path: String,
    /// Suggested workspace name (filename stem).
    pub suggested_name: String,
    /// Each folder entry resolved against the source file's directory.
    pub folders: Vec<VscodeWorkspaceFolder>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VscodeWorkspaceFolder {
    /// Resolved absolute path.
    pub path: String,
    /// Optional `name` field from the workspace file.
    pub name: Option<String>,
    /// Repo ID if a registered repo already matches this path; otherwise `None`
    /// (the client may register it on accept).
    pub matched_repo_id: Option<String>,
}
