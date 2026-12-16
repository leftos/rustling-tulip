//! The spawn dialog's form: target, runtime and the agent's Main fields,
//! Open in, worktree new or existing, branch and base branch, the
//! Advanced section (the agent's Advanced fields, extra
//! environment variables), the "Share this worktree?"
//! confirm and the keyboard focus ring. `spawn_view` renders it and forwards
//! input; the daemon requests it needs come back as messages.

mod helpers;
mod inbound;
mod open;
mod options;
mod submit;
mod targets;
#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect and panic; failure messages aid debugging"
)]
mod tests;
mod worktree;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use protocol::env_rows::{self, Reference, is_secret_key};
use protocol::{
    AgentDescriptor, AgentId, ClientMessage, EnvName, EnvScope, OptionValues, PinnedMemberWorktree,
    RepoEntry, RootWorktreeEntry, RootWorktreeStatus, SessionMode, SessionSnapshot, SpawnConfig,
    SpawnRequest, SpawnTarget, SuggestTarget, TabEntry, WorkspaceEntry, WorktreeInfo,
    WorktreeLaunchTarget,
};

use crate::agent_options::AgentOptions;
use crate::combobox::{ComboRow, Combobox};
use crate::spawn_preview::{Preview, ReuseChoice};
use crate::spawns::OpenIn;
use crate::target::HostKey;
use helpers::{branch_from_group_path, branch_from_worktree_path, initial_target};
pub(crate) use helpers::{current_tab_open_in, human_relative_time, human_size};

/// How long a branch-name suggestion is waited for before the field stops
/// showing that one is on the way.
pub(crate) const SUGGESTION_TIMEOUT: Duration = Duration::from_secs(10);

/// A repo or a workspace to spawn into, on the host that registered it: two
/// hosts' ids can coincide, so the host is part of every key a target makes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Target {
    Repo { host: HostKey, id: String },
    Workspace { host: HostKey, id: String },
}

impl Target {
    /// Repo `id` on `host`.
    pub(crate) fn repo(host: &HostKey, id: &str) -> Self {
        Self::Repo {
            host: host.clone(),
            id: id.to_owned(),
        }
    }

    /// Workspace `id` on `host`.
    pub(crate) fn workspace(host: &HostKey, id: &str) -> Self {
        Self::Workspace {
            host: host.clone(),
            id: id.to_owned(),
        }
    }

    /// The host that registered the repo or workspace.
    pub(crate) fn host(&self) -> &HostKey {
        match self {
            Self::Repo { host, .. } | Self::Workspace { host, .. } => host,
        }
    }

    fn suggest(&self) -> SuggestTarget {
        match self {
            Self::Repo { id, .. } => SuggestTarget::Repo {
                repo_id: id.clone(),
            },
            Self::Workspace { id, .. } => SuggestTarget::Workspace {
                workspace_id: id.clone(),
            },
        }
    }

    /// The repo or workspace on `host` a stored spawn target names; `None`
    /// for a standalone one.
    pub(crate) fn from_spawn(host: &HostKey, target: &SpawnTarget) -> Option<Self> {
        match target {
            SpawnTarget::Single { repo_id, .. } => Some(Self::repo(host, repo_id)),
            SpawnTarget::Workspace { workspace_id, .. } => {
                Some(Self::workspace(host, workspace_id))
            }
            SpawnTarget::Standalone { .. } => None,
        }
    }

    /// The target on `host` that a suggestion reply from `host` names, if
    /// it is one.
    pub(crate) fn from_suggest(host: &HostKey, target: &SuggestTarget) -> Option<Self> {
        match target {
            SuggestTarget::Repo { repo_id } => Some(Self::repo(host, repo_id)),
            SuggestTarget::Workspace { workspace_id } => Some(Self::workspace(host, workspace_id)),
            SuggestTarget::Unknown => None,
        }
    }

    /// The target's part of a control selector: This PC's targets keep the
    /// bare id, a remote host's add `@` and the host's key.
    fn selector_part(&self) -> String {
        let (kind, id) = match self {
            Self::Repo { id, .. } => ("repo", id),
            Self::Workspace { id, .. } => ("workspace", id),
        };
        match self.host() {
            HostKey::Local => format!("{kind}-{id}"),
            HostKey::Remote(key) => format!("{kind}-{id}@{key}"),
        }
    }
}

/// Branch names the daemon suggested, per target, for the life of the
/// process; a manual edit, Random and a submit drop the target's entry.
#[derive(Debug, Default)]
pub(crate) struct BranchCache(HashMap<Target, String>);

impl BranchCache {
    fn get(&self, target: &Target) -> Option<&str> {
        self.0.get(target).map(String::as_str)
    }

    pub(crate) fn insert(&mut self, target: Target, name: String) {
        self.0.insert(target, name);
    }

    pub(crate) fn remove(&mut self, target: &Target) {
        self.0.remove(target);
    }
}

/// What runs in the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Runtime {
    Agent(AgentId),
    PlainShell,
}

impl Runtime {
    fn selector_part(&self) -> &str {
        match self {
            Self::Agent(agent) => &agent.0,
            Self::PlainShell => "plain-shell",
        }
    }
}

/// The agent field `id`'s selector: `spawn-opt-` and the id with `_` as
/// `-`. A field's controls add their own part after it.
pub(crate) fn field_selector(id: &str) -> String {
    format!("spawn-opt-{}", id.replace('_', "-"))
}

/// The agent a stored spawn names; `None` for a plain shell.
fn config_agent(config: &SpawnConfig) -> Option<AgentId> {
    config
        .agent
        .as_ref()
        .map(|selection| selection.agent.clone())
}

/// The options a stored agent spawn of `agent` ran with; `None` for a
/// plain shell or a spawn of another agent.
fn stored_options<'a>(config: &'a SpawnConfig, agent: &AgentId) -> Option<&'a OptionValues> {
    config
        .agent
        .as_ref()
        .filter(|selection| config.mode != SessionMode::PlainShell && &selection.agent == agent)
        .map(|selection| &selection.options)
}

/// One extra environment variable, as typed, and how its value is kept.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct EnvRow {
    pub key: String,
    pub value: String,
    /// The row's Secret toggle: a literal value is saved in Windows
    /// Credential Manager at spawn. It follows the key's name pattern
    /// ([`is_secret_key`]) until the user touches it.
    pub secret: bool,
    /// The user pressed the Secret toggle or Replace, so the key no longer
    /// sets the toggle.
    pub secret_touched: bool,
    /// The user revealed the masked value.
    pub revealed: bool,
    /// Where the value came from: a prefilled `${secret:…}` value shows as
    /// a read-only saved secret until Replace.
    pub origin: EnvOrigin,
}

/// Where an env row's value came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum EnvOrigin {
    /// Typed in the dialog, or emptied by Replace.
    #[default]
    Typed,
    /// Copied from a stored spawn config (a Shift-duplicate's prefill).
    Prefill,
}

impl EnvRow {
    /// A row holding `key` and `value`, its Secret toggle following the key.
    pub(crate) fn new(key: &str, value: &str) -> Self {
        Self {
            key: key.to_owned(),
            value: value.to_owned(),
            secret: is_secret_key(key.trim()),
            ..Self::default()
        }
    }

    /// A prefilled row: as [`Self::new`], and a saved secret when `value`
    /// is a `${secret:…}` reference.
    pub(crate) fn prefilled(key: &str, value: &str) -> Self {
        Self {
            origin: EnvOrigin::Prefill,
            ..Self::new(key, value)
        }
    }

    /// The value is an exact `${secret:…}` reference, typed or prefilled:
    /// a value sealed on the host the row came from.
    fn is_secret_reference(&self) -> bool {
        matches!(env_rows::reference(&self.value), Some(Reference::Secret(_)))
    }

    /// The value is an exact `${env:…}` or `${secret:…}` reference.
    fn is_reference(&self) -> bool {
        env_rows::reference(&self.value).is_some()
    }

    /// The value is a non-empty literal, which the Secret toggle applies to.
    fn is_literal(&self) -> bool {
        !self.value.is_empty() && !self.is_reference()
    }

    /// A prefilled `${secret:…}` reference, a value saved earlier. A
    /// reference the user typed stays an editable row.
    pub(crate) fn is_saved_secret(&self) -> bool {
        self.origin == EnvOrigin::Prefill
            && matches!(env_rows::reference(&self.value), Some(Reference::Secret(_)))
    }
}

/// The line under an env row saying where its literal value is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnvRowNote {
    /// The Secret toggle is on: the value goes to Credential Manager.
    Saved,
    /// The toggle is off, but the key's name still has the daemon save the
    /// value securely.
    PatternKeepsSecret,
}

/// The env section's line after a target move to another host dropped its
/// `${secret:…}` rows: they were sealed on `host_label`.
pub(crate) fn secret_rows_dropped_note(host_label: &str) -> String {
    format!("Secret rows were removed: they are sealed on {host_label}.")
}

pub(crate) const ENV_SAVED_NOTE: &str =
    "Saved in the host's secure store; only a reference is kept.";
pub(crate) const ENV_PATTERN_KEEPS_SECRET: &str =
    "Still saved securely: the name looks like a secret.";

impl EnvRowNote {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Saved => ENV_SAVED_NOTE,
            Self::PatternKeepsSecret => ENV_PATTERN_KEEPS_SECRET,
        }
    }

    /// Drawn as a warning rather than a muted note.
    pub(crate) fn is_warning(self) -> bool {
        self == Self::PatternKeepsSecret
    }
}

/// Why an environment variable row blocks Spawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnvProblem {
    /// The key is not a variable name, or a value has no key.
    InvalidKey,
    /// An earlier row has the same key.
    Duplicate,
}

impl EnvProblem {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::InvalidKey => "Key must match [A-Za-z_][A-Za-z0-9_]*",
            Self::Duplicate => "Duplicate key",
        }
    }
}

/// Whether `key` matches `[A-Za-z_][A-Za-z0-9_]*`.
fn valid_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Where the session opens, as the dialog offers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OpenChoice {
    CurrentTab,
    NewTab,
    Tab(String),
}

/// A tab the dialog can name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabChoice {
    pub id: String,
    pub name: String,
}

/// The tabs Open in offers: the active tab when it can hold panes, and
/// every other tab that can.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TabChoices {
    pub current: Option<TabChoice>,
    pub others: Vec<TabChoice>,
}

impl TabChoices {
    pub(crate) fn from_tabs(tabs: &[TabEntry], active: Option<&str>) -> Self {
        let choice = |tab: &TabEntry| TabChoice {
            id: tab.id.clone(),
            name: tab.name.clone(),
        };
        let grids = tabs.iter().filter(|tab| tab.grid().is_some());
        let (current, others): (Vec<&TabEntry>, Vec<&TabEntry>) =
            grids.partition(|tab| Some(tab.id.as_str()) == active);
        Self {
            current: current.first().map(|tab| choice(tab)),
            others: others.into_iter().map(choice).collect(),
        }
    }
}

/// New worktree, or one already on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorktreeMode {
    New,
    Existing,
}

/// A text field with a list under it: a branch list, or the variable-name
/// list under an env row's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListField {
    Branch,
    Base,
    EnvValue(usize),
}

impl ListField {
    pub(crate) fn control(self) -> Control {
        match self {
            Self::Branch => Control::Branch,
            Self::Base => Control::Base,
            Self::EnvValue(index) => Control::EnvValue(index),
        }
    }

    /// The field a control is, if it has a list.
    pub(crate) fn of(control: &Control) -> Option<Self> {
        match control {
            Control::Branch => Some(Self::Branch),
            Control::Base => Some(Self::Base),
            Control::EnvValue(index) => Some(Self::EnvValue(*index)),
            _ => None,
        }
    }
}

/// The rows an env row's value field offers from `names`: each name usable
/// in a reference (a valid key) that contains the filter, case-insensitively
/// (every such name for an empty filter). The filter is the field's text
/// without a leading `${env:`, `${` or `$`, or a trailing `}`.
pub(crate) fn env_name_rows(value: &str, names: &[EnvName]) -> Vec<ComboRow> {
    let needle = env_name_filter(value).to_lowercase();
    names
        .iter()
        .filter(|entry| valid_env_key(&entry.name))
        .filter(|entry| entry.name.to_lowercase().contains(&needle))
        .map(|entry| ComboRow::EnvName {
            name: entry.name.clone(),
            reference: format!("${{env:{}}}", entry.name),
            scopes: scopes_label(&entry.scopes),
        })
        .collect()
}

/// The part of an env value the name list filters by.
fn env_name_filter(value: &str) -> &str {
    let trimmed = value.trim();
    let rest = ["${env:", "${", "$"]
        .iter()
        .find_map(|prefix| trimmed.strip_prefix(prefix))
        .unwrap_or(trimmed);
    rest.strip_suffix('}').unwrap_or(rest)
}

/// `process`, `user` and `system` for the scopes a name is set in, joined by
/// ` · `.
fn scopes_label(scopes: &[EnvScope]) -> String {
    scopes
        .iter()
        .filter_map(|scope| match scope {
            EnvScope::Process => Some("process"),
            EnvScope::User => Some("user"),
            EnvScope::System => Some("system"),
            EnvScope::Unknown => None,
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// A focusable control of the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Control {
    Close,
    /// The Target dropdown's closed field, which opens its list.
    TargetField,
    /// A row of the Target dropdown's list, or a locked target's chip.
    Target(Target),
    Runtime(Runtime),
    OpenIn(OpenChoice),
    UseWorktree,
    Mode(WorktreeMode),
    Existing(String),
    Branch,
    Random,
    Base,
    AdvancedToggle,
    /// One choice of an agent's choice field: the field's id and the
    /// choice's selector part.
    FieldChoice {
        field: String,
        choice: String,
    },
    /// An agent's toggle field.
    FieldToggle(String),
    /// An agent's text or model field.
    FieldText(String),
    /// One of a model field's suggestions.
    FieldSuggestion {
        field: String,
        value: String,
    },
    /// The Extra arguments field.
    Args,
    EnvKey(usize),
    EnvValue(usize),
    /// A secret row's Show / Hide button beside its masked value.
    EnvReveal(usize),
    /// An env row's Secret toggle.
    EnvSecret(usize),
    /// A saved secret row's Replace button.
    EnvReplace(usize),
    EnvRemove(usize),
    EnvAdd,
    /// A workspace's Preview button.
    Preview,
    /// A collision notice's choice.
    Reuse(ReuseChoice),
    Cancel,
    Submit,
}

impl Control {
    /// The debug selector the control's element carries.
    pub(crate) fn selector(&self) -> String {
        match self {
            Self::Close => "spawn-close".to_owned(),
            Self::TargetField => "spawn-target".to_owned(),
            Self::Target(target) => format!("spawn-target-{}", target.selector_part()),
            Self::Runtime(runtime) => format!("spawn-agent-{}", runtime.selector_part()),
            Self::OpenIn(OpenChoice::CurrentTab) => "spawn-placement-current-tab".to_owned(),
            Self::OpenIn(OpenChoice::NewTab) => "spawn-placement-new-tab".to_owned(),
            Self::OpenIn(OpenChoice::Tab(id)) => format!("spawn-placement-tab-{id}"),
            Self::UseWorktree => "spawn-worktree".to_owned(),
            Self::Mode(WorktreeMode::New) => "spawn-worktree-mode-new".to_owned(),
            Self::Mode(WorktreeMode::Existing) => "spawn-worktree-mode-existing".to_owned(),
            Self::Existing(key) => format!("spawn-existing-{key}"),
            Self::Branch => "spawn-branch".to_owned(),
            Self::Random => "spawn-branch-random".to_owned(),
            Self::Base => "spawn-base-branch".to_owned(),
            Self::Preview => "spawn-preview".to_owned(),
            Self::Reuse(ReuseChoice::Reuse) => "spawn-collision-reuse".to_owned(),
            Self::Reuse(ReuseChoice::Recreate) => "spawn-collision-recreate".to_owned(),
            Self::Cancel => "spawn-cancel".to_owned(),
            Self::Submit => "spawn-submit".to_owned(),
            other => other.advanced_selector(),
        }
    }

    /// The selectors of the Advanced controls; `selector` answers for every
    /// other control.
    fn advanced_selector(&self) -> String {
        match self {
            Self::AdvancedToggle => "spawn-advanced".to_owned(),
            Self::FieldChoice { field, choice } => format!("{}-{choice}", field_selector(field)),
            Self::FieldToggle(field) | Self::FieldText(field) => field_selector(field),
            Self::FieldSuggestion { field, value } => {
                format!("{}-{}", field_selector(field), value.replace('_', "-"))
            }
            Self::Args => "spawn-args".to_owned(),
            Self::EnvKey(index) => format!("spawn-env-key-{index}"),
            Self::EnvValue(index) => format!("spawn-env-value-{index}"),
            Self::EnvReveal(index) => format!("spawn-env-value-{index}-reveal"),
            Self::EnvSecret(index) => format!("spawn-env-secret-{index}"),
            Self::EnvReplace(index) => format!("spawn-env-replace-{index}"),
            Self::EnvRemove(index) => format!("spawn-env-remove-{index}"),
            Self::EnvAdd => "spawn-env-add".to_owned(),
            _ => String::new(),
        }
    }
}

/// The two buttons of the "Share this worktree?" confirm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShareButton {
    Cancel,
    Launch,
}

impl ShareButton {
    pub(crate) fn selector(self) -> &'static str {
        match self {
            Self::Cancel => "spawn-share-worktree-cancel",
            Self::Launch => "spawn-share-worktree-ok",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Cancel => "Cancel",
            Self::Launch => "Launch anyway",
        }
    }
}

/// What a press or a key did to the dialog.
#[derive(Debug)]
pub(crate) enum Outcome {
    /// The dialog stays open; these go to the daemon.
    Stay(Vec<ClientMessage>),
    Close,
    /// The picked worktree is in use: the confirm opened.
    ConfirmShare,
    /// Spawn this and close.
    Spawn(Box<Submission>),
}

/// A submitted spawn: the request, where it opens, and the worktree
/// default to save when the checkbox changed.
#[derive(Debug)]
pub(crate) struct Submission {
    pub request: SpawnRequest,
    pub open_in: OpenIn,
    pub default_change: Option<ClientMessage>,
}

/// How an existing worktree or group pins the spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pin {
    Worktree(String),
    Group(Vec<PinnedMemberWorktree>),
}

/// An existing worktree (single repo) or worktree group (workspace).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExistingOption {
    pub key: String,
    name: String,
    status: RootWorktreeStatus,
    /// "stale" means something only for a worktree this app manages.
    stale_shown: bool,
    size_bytes: Option<u64>,
    modified_unix: Option<i64>,
    /// The branch the session is labelled with.
    branch_name: String,
    pin: Pin,
}

impl ExistingOption {
    fn from_worktree(info: &WorktreeInfo) -> Self {
        let named = !info.branch.is_empty();
        Self {
            key: info.path.clone(),
            name: if named {
                info.branch.clone()
            } else {
                "(detached HEAD)".to_owned()
            },
            status: info.status,
            stale_shown: info.group_path.is_some(),
            size_bytes: info.size_bytes,
            modified_unix: info.last_modified_unix,
            branch_name: if named {
                info.branch.clone()
            } else {
                info.group_path.as_deref().map_or_else(
                    || branch_from_worktree_path(&info.path),
                    branch_from_group_path,
                )
            },
            pin: Pin::Worktree(info.path.clone()),
        }
    }

    fn from_group(entry: &RootWorktreeEntry, workspace_id: &str) -> Option<Self> {
        let Some(WorktreeLaunchTarget::Workspace {
            workspace_id: id,
            branch,
            members,
        }) = &entry.launch
        else {
            return None;
        };
        if id != workspace_id {
            return None;
        }
        let name = branch.clone().unwrap_or_else(|| entry.branch_slug.clone());
        Some(Self {
            key: members
                .iter()
                .map(|m| m.path.as_str())
                .collect::<Vec<_>>()
                .join("|"),
            name: name.clone(),
            status: entry.status,
            stale_shown: true,
            size_bytes: entry.size_bytes,
            modified_unix: entry.last_modified_unix,
            branch_name: name,
            pin: Pin::Group(members.clone()),
        })
    }

    /// The name, then whether it is in use, its size and its age.
    pub(crate) fn label(&self, now_unix: i64) -> String {
        let mut meta: Vec<String> = Vec::new();
        match self.status {
            RootWorktreeStatus::Active => meta.push("in use".to_owned()),
            RootWorktreeStatus::Detached => meta.push("stopped session".to_owned()),
            RootWorktreeStatus::Stale if self.stale_shown => meta.push("stale".to_owned()),
            RootWorktreeStatus::Stale | RootWorktreeStatus::Unknown => {}
        }
        meta.extend(self.size_bytes.map(human_size));
        meta.extend(self.modified_unix.map(|t| human_relative_time(now_unix, t)));
        if meta.is_empty() {
            self.name.clone()
        } else {
            format!("{} — {}", self.name, meta.join(", "))
        }
    }

    fn is_active(&self) -> bool {
        self.status == RootWorktreeStatus::Active
    }
}

/// Where a lock fixes the dialog: its target, or its tab.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LockPlace {
    Target(Target),
    Tab(String),
}

/// A dialog held on one target or one tab, optionally pinned to an existing
/// worktree: the target or the placement cannot be changed while the dialog
/// is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lock {
    place: LockPlace,
    pin: Option<ExistingOption>,
    /// The worktrees manager's own share confirm already answered for the
    /// pin.
    share_confirmed: bool,
}

impl Lock {
    /// The lock a worktrees-root group of `host`'s launch asks for: its repo
    /// or workspace, pinned to its worktree or its members' worktrees.
    /// `None` when the group maps onto nothing this build can spawn.
    pub(crate) fn from_group(host: &HostKey, entry: &RootWorktreeEntry) -> Option<Self> {
        match entry.launch.as_ref()? {
            WorktreeLaunchTarget::Single {
                repo_id,
                branch,
                worktree_path,
            } => {
                let name = branch.clone().unwrap_or_else(|| entry.branch_slug.clone());
                let pin = ExistingOption {
                    key: worktree_path.clone(),
                    name: name.clone(),
                    status: entry.status,
                    stale_shown: true,
                    size_bytes: entry.size_bytes,
                    modified_unix: entry.last_modified_unix,
                    branch_name: name,
                    pin: Pin::Worktree(worktree_path.clone()),
                };
                Some(Self {
                    place: LockPlace::Target(Target::repo(host, repo_id)),
                    pin: Some(pin),
                    share_confirmed: false,
                })
            }
            WorktreeLaunchTarget::Workspace { workspace_id, .. } => Some(Self {
                place: LockPlace::Target(Target::workspace(host, workspace_id)),
                pin: ExistingOption::from_group(entry, workspace_id),
                share_confirmed: false,
            }),
            WorktreeLaunchTarget::Unknown => None,
        }
    }

    /// A lock on `target` alone, with no worktree pinned and the placement
    /// left free: the dialog a container menu or a Shift-duplicate opens.
    pub(crate) fn for_target(target: Target) -> Self {
        Self {
            place: LockPlace::Target(target),
            pin: None,
            share_confirmed: false,
        }
    }

    /// A lock on `tab_id` alone: the placement is fixed to that tab and the
    /// target stays free. The dialog a tab container's menu opens.
    pub(crate) fn for_tab(tab_id: String) -> Self {
        Self {
            place: LockPlace::Tab(tab_id),
            pin: None,
            share_confirmed: false,
        }
    }

    /// The target the lock holds, if it holds one.
    pub(crate) fn target(&self) -> Option<&Target> {
        match &self.place {
            LockPlace::Target(target) => Some(target),
            LockPlace::Tab(_) => None,
        }
    }

    /// The same lock, marked as one the worktrees manager's share confirm
    /// already answered for.
    pub(crate) fn share_confirmed(mut self) -> Self {
        self.share_confirmed = true;
        self
    }

    /// Why the lock's target can no longer take a spawn dialog, if it
    /// cannot: the repo or workspace it names left its host's registry,
    /// `repos` and `workspaces`.
    pub(crate) fn unregistered(
        &self,
        repos: &[RepoEntry],
        workspaces: &[WorkspaceEntry],
    ) -> Option<&'static str> {
        match &self.place {
            LockPlace::Target(Target::Repo { id, .. })
                if !repos.iter().any(|repo| &repo.id == id) =>
            {
                Some("the repo is no longer registered")
            }
            LockPlace::Target(Target::Workspace { id, .. })
                if !workspaces.iter().any(|workspace| &workspace.id == id) =>
            {
                Some("the workspace is no longer registered")
            }
            LockPlace::Tab(_) | LockPlace::Target(_) => None,
        }
    }
}

/// Whether two worktree keys name the same place: on Windows, paths compare
/// without regard to case or slash direction.
fn same_key(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        let normal = |key: &str| key.replace('\\', "/").to_lowercase();
        normal(a) == normal(b)
    } else {
        a == b
    }
}

/// The runtime, and whether the user has chosen it. With no agent, as
/// before the daemon lists one, the runtime is a plain shell.
#[derive(Debug, Clone)]
struct RuntimeChoice {
    agent: Option<AgentId>,
    plain_shell: bool,
    touched: Touched,
}

/// The Advanced section: whether it is open, and every value in it, kept
/// across runtime switches.
#[derive(Debug, Default)]
struct Advanced {
    open: bool,
    /// The user opened or closed it, so it no longer follows the values.
    chosen: bool,
    env: Vec<EnvRow>,
    /// A target move to another host dropped `${secret:…}` rows, sealed on
    /// that host; the env section's note says so until its next edit.
    secrets_dropped: Option<String>,
    /// The Extra arguments field's text, as typed; kept while the field is
    /// hidden, but sent only while it shows (see [`SpawnForm::extra_args`]).
    args: String,
}

/// The line under the Extra arguments field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArgsNote {
    /// The text does not split: it blocks Spawn.
    UnclosedQuote,
    /// The target's host does not list `spawn_extra_args`: the field is
    /// disabled and nothing is sent.
    HostTooOld,
}

impl ArgsNote {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::UnclosedQuote => "The extra arguments have an unclosed quote.",
            Self::HostTooOld => "This host is too old for extra arguments.",
        }
    }

    /// Whether it is a problem that blocks Spawn, not a remark.
    pub(crate) fn blocks_spawn(self) -> bool {
        matches!(self, Self::UnclosedQuote)
    }
}

/// `text` split into arguments by POSIX shell words, the rule the daemon
/// splits the launch command's extra arguments by; blank text is none.
pub(crate) fn split_extra_args(text: &str) -> Result<Vec<String>, ArgsNote> {
    shell_words::split(text).map_err(|_| ArgsNote::UnclosedQuote)
}

/// Which runtime defaults the user has overridden.
#[derive(Debug, Clone, Copy, Default)]
struct Touched {
    agent: bool,
    /// Plain shell or agent.
    shell_or_agent: bool,
}

/// One agent's options in the dialog, and the fields the user or a
/// duplicate's source set, which a target switch leaves.
#[derive(Debug)]
struct AgentChoice {
    options: AgentOptions,
    touched: BTreeSet<String>,
}

/// The branch name field.
#[derive(Debug, Default)]
struct BranchField {
    value: String,
    /// The value still follows suggestions and the worktree toggle.
    auto: bool,
    /// A suggestion is on the way until then.
    pending_until: Option<Instant>,
}

/// The base branch field.
#[derive(Debug, Default)]
struct BaseField {
    value: String,
    touched: bool,
}

/// The branches of the repo that drives the defaults.
#[derive(Debug, Default)]
struct Refs {
    known: Vec<String>,
    remote: Vec<String>,
    current: Option<String>,
    fetch_failed: bool,
}

/// The existing worktrees on offer and the one picked.
#[derive(Debug, Default)]
struct Existing {
    options: Vec<ExistingOption>,
    loaded: bool,
    selected: Option<String>,
    /// The worktree the dialog was opened pinned to, kept on offer when the
    /// list lacks it (git may have pruned it from its own list).
    pinned: Option<ExistingOption>,
}

/// The spawn dialog's state.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the dialog's flags are independent — a locked target, \
              the worktree toggle, the manager's share confirm and submitted — and each \
              reads on its own rather than as one lifecycle state"
)]
pub(crate) struct SpawnForm {
    /// Each connected host's registry, agents and agent settings.
    hosts: Vec<HostInputs>,
    target: Target,
    /// The target cannot be changed.
    locked: bool,
    /// The Target dropdown's list.
    target_list: TargetList,
    /// The tab the placement is fixed to, when a tab container's menu opened
    /// the dialog.
    tab_lock: Option<String>,
    runtime: RuntimeChoice,
    /// The target's host's agents, in its daemon's order.
    agents: Vec<AgentDescriptor>,
    /// Each of the target's host's agents' Settings page values.
    agent_settings: BTreeMap<AgentId, OptionValues>,
    /// Each listed agent's options, kept across runtime switches.
    options: BTreeMap<AgentId, AgentChoice>,
    tabs: TabChoices,
    open_in: OpenChoice,
    use_worktree: bool,
    /// The user changed the worktree checkbox since the target loaded.
    worktree_chosen: bool,
    mode: WorktreeMode,
    branch: BranchField,
    base: BaseField,
    /// The branch field's list, which offers a "Create branch" row.
    branch_list: Combobox,
    base_list: Combobox,
    /// The variable names the daemon can read for a reference, offered
    /// under an env row's value; empty until its reply arrives.
    env_names: Vec<EnvName>,
    /// The `ListEnvNames` request whose reply is this dialog's.
    env_names_request: String,
    /// The name list, shared by the env rows: one value field has focus.
    env_list: Combobox,
    /// The env row the name list is on.
    env_list_row: Option<usize>,
    refs: Refs,
    existing: Existing,
    /// Where a new worktree would fork from, and what to do on a collision.
    preview: Preview,
    advanced: Advanced,
    focus: Control,
    share: Option<ShareButton>,
    /// The manager's share confirm already answered for the pin, so a submit
    /// on it does not ask again.
    share_confirmed: bool,
    submitted: bool,
}

/// What a Shift-duplicate fills the dialog with, over the agent's Settings values:
/// the source session's stored spawn config, when the daemon had one, and
/// the Open-in choice the clicked Duplicate target names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Prefill {
    pub config: Option<SpawnConfig>,
    pub open_in: Option<OpenChoice>,
}

/// One connected host as the dialog sees it: its registry, its agents and
/// their Settings values.
#[derive(Debug, Clone)]
pub(crate) struct HostInputs {
    pub host: HostKey,
    /// The host's name, which a remote host's targets carry in the picker.
    pub label: String,
    pub repos: Vec<RepoEntry>,
    pub workspaces: Vec<WorkspaceEntry>,
    /// The host's agents, in its daemon's order: the runtimes besides a
    /// plain shell.
    pub agents: Vec<AgentDescriptor>,
    /// Each agent's Settings page values on the host, its options' first
    /// seed.
    pub agent_settings: BTreeMap<AgentId, OptionValues>,
    /// Whether the host is a remote host whose connection is not open: its
    /// targets are listed but cannot be picked.
    pub offline: bool,
    /// Whether the host's daemon takes a spawn's own extra arguments (it
    /// lists [`protocol::FEATURE_SPAWN_EXTRA_ARGS`]).
    pub extra_args: bool,
}

impl HostInputs {
    /// The host's targets, repos then workspaces, offline or not.
    fn all_targets(&self) -> impl Iterator<Item = Target> + '_ {
        let repos = self.repos.iter().map(|r| Target::repo(&self.host, &r.id));
        let workspaces = self
            .workspaces
            .iter()
            .map(|w| Target::workspace(&self.host, &w.id));
        repos.chain(workspaces)
    }

    /// The targets a spawn can go to: none while the host is offline.
    fn targets(&self) -> impl Iterator<Item = Target> + '_ {
        self.all_targets().filter(|_| !self.offline)
    }

    /// The host's first target: its first workspace, else its first repo;
    /// none while it is offline.
    fn first_target(&self) -> Option<Target> {
        if self.offline {
            return None;
        }
        self.workspaces
            .first()
            .map(|w| Target::workspace(&self.host, &w.id))
            .or_else(|| self.repos.first().map(|r| Target::repo(&self.host, &r.id)))
    }
}

/// The host `host` among `hosts`.
fn host_in<'a>(hosts: &'a [HostInputs], host: &HostKey) -> Option<&'a HostInputs> {
    hosts.iter().find(|inputs| &inputs.host == host)
}

/// The host `host` among `hosts` while it is online.
fn online_host_in<'a>(hosts: &'a [HostInputs], host: &HostKey) -> Option<&'a HostInputs> {
    host_in(hosts, host).filter(|inputs| !inputs.offline)
}

/// The Target dropdown's list: whether it shows, the target its highlight
/// is on, held as the target so a registry change that moves the rows never
/// moves the highlight to another one, and the text typed into its query
/// field, which only an open list holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TargetList {
    open: bool,
    highlight: Option<Target>,
    query: String,
}

/// One host's part of the grouped picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TargetGroup {
    pub host: HostKey,
    /// The host's name, which its header row shows.
    pub label: String,
    /// Whether its targets are drawn dimmed and cannot be picked.
    pub offline: bool,
    /// Its repos then its workspaces.
    pub targets: Vec<Target>,
}

impl TargetGroup {
    /// The muted line a group with no target shows in its place: that its
    /// host is offline, else that the host has no repo yet.
    pub(crate) fn no_repos_note(&self) -> String {
        if self.offline {
            format!("{} is offline", self.label)
        } else {
            format!("No repos on {} yet.", self.label)
        }
    }
}

/// What the dialog opens over.
pub(crate) struct FormInputs<'a> {
    /// Every connected host, This PC first.
    pub hosts: Vec<HostInputs>,
    /// The session in the focused pane, with the host of that pane.
    pub focused: Option<(HostKey, &'a SessionSnapshot)>,
    pub tabs: TabChoices,
    /// The target the dialog is held on, and the worktree it is pinned to.
    pub lock: Option<Lock>,
    /// The repo or workspace a jump selected in the sidebar, which the
    /// dialog opens on ahead of the focused session's ([`initial_target`]).
    pub preselected: Option<Target>,
}

/// A dialog's opening state: target, pinned worktree, share confirm, whether
/// the target is locked, and the tab the placement is locked to.
type OpeningLock = (Target, Option<ExistingOption>, bool, bool, Option<String>);

/// How a dialog opens, or `None` when a locked target left its host's
/// registry or there is nothing to spawn into.
fn opening_lock(
    preselected: Option<&Target>,
    focused: Option<(&HostKey, &SessionSnapshot)>,
    hosts: &[HostInputs],
    lock: Option<Lock>,
) -> Option<OpeningLock> {
    let Some(lock) = lock else {
        return Some((
            initial_target(preselected, focused, hosts)?,
            None,
            false,
            false,
            None,
        ));
    };
    if let Some(target) = lock.target() {
        let (repos, workspaces) = online_host_in(hosts, target.host())
            .map_or((&[][..], &[][..]), |h| (&h.repos[..], &h.workspaces[..]));
        if lock.unregistered(repos, workspaces).is_some() {
            return None;
        }
    }
    match lock.place {
        LockPlace::Target(target) => Some((target, lock.pin, lock.share_confirmed, true, None)),
        LockPlace::Tab(tab) => Some((
            initial_target(None, focused, hosts)?,
            None,
            false,
            false,
            Some(tab),
        )),
    }
}
