//! The spawn dialog's form: target, runtime and the agent's Main fields,
//! Open in, worktree new or existing, branch and base branch, the
//! Advanced section (the agent's Advanced fields, extra
//! environment variables), the "Share this worktree?"
//! confirm and the keyboard focus ring. `spawn_view` renders it and forwards
//! input; the daemon requests it needs come back as messages.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use protocol::env_rows::{self, Reference, is_secret_key};
use protocol::{
    AgentDescriptor, AgentId, AgentSelection, ClientMessage, DaemonMessage, EnvName, EnvScope,
    MemberSpawnPreview, OptionValue, OptionValues, PinnedMemberWorktree, RepoEntry,
    RootWorktreeEntry, RootWorktreeStatus, SessionMode, SessionSnapshot, SpawnConfig,
    SpawnPlacement, SpawnRequest, SpawnTarget, SuggestTarget, TabEntry, WorkspaceEntry,
    WorktreeInfo, WorktreeLaunchTarget, WorktreeReusePolicy,
};

use crate::agent_options::{AgentOptions, FieldEditor, FieldView};
use crate::combobox::{ComboRow, Combobox};
use crate::fuzzy::{self, Candidate, MatchKey};
use crate::runtime_icon::{RuntimeIcon, agent_icon};
use crate::spawn_preview::{Preview, PreviewKey, ReuseChoice};
use crate::spawns::OpenIn;
use crate::target::HostKey;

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
    "Saved in Windows Credential Manager; only a reference is kept.";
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

impl SpawnForm {
    /// The form over `inputs` and the requests its target needs, or `None`
    /// when there is nothing to spawn into or the locked target is not
    /// registered.
    pub(crate) fn open(
        inputs: FormInputs<'_>,
        cache: &mut BranchCache,
        now: Instant,
    ) -> Option<(Self, Vec<ClientMessage>)> {
        let focused = inputs
            .focused
            .as_ref()
            .map(|(host, session)| (host, *session));
        let (target, pin, share_confirmed, locked, tab_lock) = opening_lock(
            inputs.preselected.as_ref(),
            focused,
            &inputs.hosts,
            inputs.lock,
        )?;
        let open_in = if inputs.tabs.current.is_some() {
            OpenChoice::CurrentTab
        } else {
            OpenChoice::NewTab
        };
        let (agents, agent_settings) = host_in(&inputs.hosts, target.host())
            .map(|h| (h.agents.clone(), h.agent_settings.clone()))
            .unwrap_or_default();
        let mut form = Self {
            hosts: inputs.hosts,
            target: target.clone(),
            locked,
            target_list: TargetList::default(),
            tab_lock: None,
            runtime: RuntimeChoice {
                agent: None,
                plain_shell: false,
                touched: Touched::default(),
            },
            agents,
            agent_settings,
            options: BTreeMap::new(),
            tabs: inputs.tabs,
            open_in,
            use_worktree: true,
            worktree_chosen: false,
            mode: WorktreeMode::New,
            branch: BranchField::default(),
            base: BaseField::default(),
            branch_list: Combobox::new(true),
            base_list: Combobox::new(false),
            env_names: Vec::new(),
            env_names_request: crate::new_request_id(),
            env_list: Combobox::new(false),
            env_list_row: None,
            refs: Refs::default(),
            existing: Existing::default(),
            preview: Preview::default(),
            advanced: Advanced::default(),
            focus: Control::Branch,
            share: None,
            share_confirmed,
            submitted: false,
        };
        if let Some(tab) = tab_lock
            && form.offers_tab(&tab)
        {
            form.open_in = OpenChoice::Tab(tab.clone());
            form.tab_lock = Some(tab);
        }
        let mut messages = form.load_target(target, cache, now);
        messages.push(ClientMessage::ListEnvNames {
            request_id: Some(form.env_names_request.clone()),
        });
        form.focus = if form.controls().contains(&Control::Branch) {
            Control::Branch
        } else {
            Control::TargetField
        };
        if let Some(option) = pin {
            messages.extend(form.pin(option));
        }
        Some((form, messages))
    }

    /// Opens on the existing worktree `option`, picked and focused, and asks
    /// for the list it belongs to.
    fn pin(&mut self, option: ExistingOption) -> Vec<ClientMessage> {
        self.use_worktree = true;
        self.mode = WorktreeMode::Existing;
        self.existing.selected = Some(option.key.clone());
        self.focus = Control::Existing(option.key.clone());
        self.existing.pinned = Some(option);
        self.list_existing()
    }

    /// Whether the target cannot be changed.
    pub(crate) fn target_locked(&self) -> bool {
        self.locked
    }

    /// Fills the open dialog from a Shift-duplicate's `prefill`. It runs
    /// after the agent's Settings values and the target's own defaults, so what the
    /// source session ran with wins, and the runtime and run mode count as
    /// chosen.
    /// Returns the requests it needs: a branch suggestion when it turned the
    /// worktree on.
    pub(crate) fn apply_prefill(
        &mut self,
        prefill: &Prefill,
        cache: &BranchCache,
        now: Instant,
    ) -> Vec<ClientMessage> {
        if let Some(choice) = &prefill.open_in {
            self.choose_open_in(choice);
        }
        match &prefill.config {
            Some(config) => self.apply_config(config, cache, now),
            None => Vec::new(),
        }
    }

    /// Whether Open in offers the grid tab `id`: the active tab or another
    /// one.
    fn offers_tab(&self, id: &str) -> bool {
        self.tabs.current.as_ref().is_some_and(|tab| tab.id == id)
            || self.tabs.others.iter().any(|tab| tab.id == id)
    }

    /// Picks `choice`: a named tab that is the current one picks the
    /// current tab, and a tab Open in does not offer changes nothing.
    fn choose_open_in(&mut self, choice: &OpenChoice) {
        self.open_in = match choice {
            OpenChoice::Tab(id) if self.tabs.current.as_ref().is_some_and(|t| &t.id == id) => {
                OpenChoice::CurrentTab
            }
            OpenChoice::Tab(id) if !self.tabs.others.iter().any(|t| &t.id == id) => return,
            other => other.clone(),
        };
    }

    fn apply_config(
        &mut self,
        config: &SpawnConfig,
        cache: &BranchCache,
        now: Instant,
    ) -> Vec<ClientMessage> {
        let source = config_agent(config);
        let agent = self.listed_agent(source.clone());
        self.runtime = RuntimeChoice {
            agent: agent.clone(),
            plain_shell: config.mode == SessionMode::PlainShell,
            touched: Touched {
                agent: true,
                shell_or_agent: true,
            },
        };
        match (agent, &source) {
            (Some(agent), Some(source)) if &agent == source => {
                self.apply_source_options(config, &agent);
            }
            (Some(agent), Some(_)) => self.reset_options(&agent),
            // A plain shell ran no agent: every agent keeps the target's
            // values.
            (_, None) | (None, Some(_)) => {}
        }
        self.advanced.env = config
            .extra_env
            .iter()
            .map(|(key, value)| EnvRow::prefilled(key, value))
            .collect();
        self.advanced.args = shell_words::join(&config.extra_args);
        self.follow_advanced();
        if Target::from_spawn(self.target.host(), &config.target).as_ref() == Some(&self.target) {
            self.apply_branch_fields(&config.target, cache, now)
        } else {
            Vec::new()
        }
    }

    /// The options the source's `agent` ran with, seeded over the target's
    /// last spawn and the Settings values; the fields the source set count
    /// as set. A plain shell source ran no agent, so it leaves them.
    fn apply_source_options(&mut self, config: &SpawnConfig, agent: &AgentId) {
        let Some(stored) = stored_options(config, agent) else {
            return;
        };
        let Some(choice) = self.options.get_mut(agent) else {
            return;
        };
        choice.options.seed(stored);
        choice.touched.extend(stored.keys().cloned());
    }

    /// `agent`'s options back to its Settings values, every field held
    /// there, for a source whose own agent the daemon does not list.
    fn reset_options(&mut self, agent: &AgentId) {
        let Some(descriptor) = self.agents.iter().find(|d| &d.id == agent) else {
            return;
        };
        let options = AgentOptions::new(descriptor.clone(), self.agent_settings.get(agent));
        let touched = descriptor
            .fields
            .iter()
            .map(|field| field.id.clone())
            .collect();
        self.options
            .insert(agent.clone(), AgentChoice { options, touched });
    }

    /// Advanced opens on the chosen agent's Advanced values, extra
    /// arguments or the env rows, until the user opens or closes it.
    fn follow_advanced(&mut self) {
        if self.advanced.chosen {
            return;
        }
        let agent_set = self
            .chosen_agent()
            .is_some_and(|choice| choice.options.advanced_set());
        self.advanced.open = agent_set
            || !self.extra_args().is_empty()
            || !self.advanced.env.is_empty()
            || self.advanced.secrets_dropped.is_some();
    }

    /// The target moved to another host: the agents and their Settings
    /// values become that host's, a chosen agent it does not list falls
    /// back to the first it lists, and `${secret:…}` env rows go, since
    /// their values are sealed on the host the target left.
    fn follow_host(&mut self, from: &HostKey) {
        self.adopt_target_agents();
        let before = self.advanced.env.len();
        self.advanced.env.retain(|row| !row.is_secret_reference());
        if self.advanced.env.len() != before {
            self.advanced.secrets_dropped = Some(secret_rows_dropped_note(&self.host_label(from)));
            self.env_list.close();
            self.env_list_row = None;
        }
    }

    /// The target host's agents and their Settings values, adopted: each
    /// agent's options are reseeded, a chosen agent the host does not list
    /// falls back to the first it lists, and an untouched runtime takes the
    /// target's defaults, as it would on a target change.
    fn adopt_target_agents(&mut self) {
        let (agents, settings) = host_in(&self.hosts, self.target.host())
            .map(|h| (h.agents.clone(), h.agent_settings.clone()))
            .unwrap_or_default();
        self.agents = agents;
        self.agent_settings = settings;
        if self.runtime.touched.agent {
            self.runtime.agent = self.listed_agent(self.runtime.agent.clone());
        }
        self.apply_runtime_defaults();
    }

    /// `host` as the dialog's Target list names it.
    fn host_label(&self, host: &HostKey) -> String {
        host_in(&self.hosts, host).map_or_else(
            || crate::sidebar::host_label(host),
            |inputs| inputs.label.clone(),
        )
    }

    /// The env section's note after a host move dropped secret rows, until
    /// the next edit there.
    pub(crate) fn env_section_note(&self) -> Option<&str> {
        self.advanced.secrets_dropped.as_deref()
    }

    /// `agent` when the daemon lists it, else the first agent it lists.
    fn listed_agent(&self, agent: Option<AgentId>) -> Option<AgentId> {
        agent
            .filter(|agent| self.agents.iter().any(|d| &d.id == agent))
            .or_else(|| self.agents.first().map(|d| d.id.clone()))
    }

    /// Each agent field the user or a duplicate's source has not set,
    /// afresh: its Settings value, then the target's last spawn of the
    /// agent.
    fn reseed_options(&mut self, last: Option<&SpawnConfig>) {
        for descriptor in &self.agents {
            let mut options =
                AgentOptions::new(descriptor.clone(), self.agent_settings.get(&descriptor.id));
            if let Some(stored) = last.and_then(|config| stored_options(config, &descriptor.id)) {
                options.seed(stored);
            }
            let touched = match self.options.remove(&descriptor.id) {
                Some(old) => {
                    for id in &old.touched {
                        options.keep_field(id, &old.options);
                    }
                    old.touched
                }
                None => BTreeSet::new(),
            };
            self.options
                .insert(descriptor.id.clone(), AgentChoice { options, touched });
        }
    }

    /// The source's worktree toggle and base, held against the branch lists
    /// still on their way. The branch follows the daemon's duplicate rule
    /// (`SpawnConfig::to_duplicate_request`): a worktree duplicate runs on
    /// a fresh branch, so the field takes a suggestion as a fresh spawn's
    /// does; an in-place one keeps the source's branch.
    fn apply_branch_fields(
        &mut self,
        target: &SpawnTarget,
        cache: &BranchCache,
        now: Instant,
    ) -> Vec<ClientMessage> {
        if self.plain_single_target() {
            return Vec::new();
        }
        let (SpawnTarget::Single {
            branch_name,
            base_branch,
            use_worktree,
            ..
        }
        | SpawnTarget::Workspace {
            branch_name,
            base_branch,
            use_worktree,
            ..
        }) = target
        else {
            return Vec::new();
        };
        let had_worktree = self.use_worktree;
        self.use_worktree = *use_worktree;
        self.mode = WorktreeMode::New;
        if let Some(base) = base_branch {
            self.base = BaseField {
                value: base.clone(),
                touched: true,
            };
        }
        if *use_worktree {
            return if had_worktree {
                Vec::new()
            } else {
                self.seed_suggestion(cache, now).into_iter().collect()
            };
        }
        self.branch = if branch_name.trim().is_empty() {
            BranchField {
                value: self.in_place_default(),
                auto: true,
                pending_until: None,
            }
        } else {
            BranchField {
                value: branch_name.clone(),
                auto: false,
                pending_until: None,
            }
        };
        Vec::new()
    }

    /// Picks `target` and resets everything that belongs to the one before.
    fn load_target(
        &mut self,
        target: Target,
        cache: &mut BranchCache,
        now: Instant,
    ) -> Vec<ClientMessage> {
        let from = self.target.host().clone();
        let moved = target.host() != &from;
        self.target = target;
        if moved {
            self.follow_host(&from);
        }
        self.apply_runtime_defaults();
        self.use_worktree = self.entry_default_use_worktree();
        self.worktree_chosen = false;
        self.mode = WorktreeMode::New;
        self.existing = Existing::default();
        self.refs = Refs::default();
        self.branch_list.close();
        self.base_list.close();
        self.base = BaseField {
            value: self.default_base(),
            touched: false,
        };
        self.branch = BranchField {
            auto: true,
            ..BranchField::default()
        };
        let mut messages = Vec::new();
        if !self.plain_single_target() {
            if let Some(repo_id) = self.branches_repo_id() {
                messages.push(ClientMessage::ListBranches { repo_id });
            }
            if self.use_worktree {
                messages.extend(self.seed_suggestion(cache, now));
            } else {
                self.branch.value = self.in_place_default();
            }
            messages.extend(
                self.fetch_repo_ids()
                    .into_iter()
                    .map(|repo_id| ClientMessage::FetchRepo { repo_id }),
            );
        }
        if moved {
            messages.push(self.ask_env_names());
        }
        messages
    }

    /// Drops the env names the dialog holds and asks for its target host's
    /// under a fresh request, so a late reply from the host it left is not
    /// taken.
    fn ask_env_names(&mut self) -> ClientMessage {
        self.env_names.clear();
        self.env_names_request = crate::new_request_id();
        ClientMessage::ListEnvNames {
            request_id: Some(self.env_names_request.clone()),
        }
    }

    /// The cached suggestion, else an empty field and a request for one.
    fn seed_suggestion(&mut self, cache: &BranchCache, now: Instant) -> Option<ClientMessage> {
        if let Some(name) = cache.get(&self.target) {
            name.clone_into(&mut self.branch.value);
            None
        } else {
            self.branch.value.clear();
            self.request_suggestion(false, now)
        }
    }

    fn request_suggestion(&mut self, force: bool, now: Instant) -> Option<ClientMessage> {
        if !force && self.suggestion_pending(now) {
            return None;
        }
        self.branch.pending_until = Some(now + SUGGESTION_TIMEOUT);
        // The dialog's own replies carry no id, so every suggestion for its
        // target still reaches it.
        Some(ClientMessage::SuggestBranchName {
            target: self.target.suggest(),
            request_id: None,
        })
    }

    /// Whether a suggestion is still on the way at `now`.
    pub(crate) fn suggestion_pending(&self, now: Instant) -> bool {
        self.branch.pending_until.is_some_and(|until| now < until)
    }

    /// When the wait for a suggestion runs out.
    pub(crate) fn suggestion_deadline(&self) -> Option<Instant> {
        self.branch.pending_until
    }

    /// The target's defaults for the runtime, unless the user chose.
    fn apply_runtime_defaults(&mut self) {
        let (config, fallback) = match &self.target {
            Target::Repo { id, .. } => {
                let repo = self.repo(id);
                (
                    repo.and_then(|r| r.last_spawn_config.as_ref()),
                    repo.and_then(|r| r.last_agent.clone()),
                )
            }
            Target::Workspace { id, .. } => {
                let workspace = self.workspace(id);
                (
                    workspace.and_then(|w| w.last_spawn_config.as_ref()),
                    workspace
                        .and_then(|w| self.first_member(w))
                        .and_then(|r| r.last_agent.clone()),
                )
            }
        };
        let agent = self.listed_agent(config.and_then(config_agent).or(fallback));
        let plain_shell = is_plain_shell(config);
        let last = config.cloned();
        let touched = self.runtime.touched;
        if !touched.agent {
            self.runtime.agent = agent;
        }
        if !touched.shell_or_agent {
            self.runtime.plain_shell = plain_shell;
        }
        self.reseed_options(last.as_ref());
        self.follow_advanced();
    }

    /// The target's host's registry and agents.
    fn target_host(&self) -> Option<&HostInputs> {
        host_in(&self.hosts, self.target.host())
    }

    /// Repo `id` on the target's host.
    fn repo(&self, id: &str) -> Option<&RepoEntry> {
        self.target_host()?.repos.iter().find(|r| r.id == id)
    }

    /// Workspace `id` on the target's host.
    fn workspace(&self, id: &str) -> Option<&WorkspaceEntry> {
        self.target_host()?.workspaces.iter().find(|w| w.id == id)
    }

    /// A workspace's first registered member.
    fn first_member(&self, workspace: &WorkspaceEntry) -> Option<&RepoEntry> {
        workspace
            .member_repo_ids
            .iter()
            .find_map(|id| self.repo(id))
    }

    /// Whether the worktree and branch choices show: the one repo holds a git
    /// repository, or at least one member of the workspace does. A target the
    /// host does not list, and a member it does not list, keep them.
    pub(crate) fn git_choices_shown(&self) -> bool {
        match &self.target {
            Target::Repo { id, .. } => self.repo(id).is_none_or(|r| r.is_git),
            Target::Workspace { id, .. } => self.workspace(id).is_none_or(|w| {
                w.member_repo_ids
                    .iter()
                    .any(|id| self.repo(id).is_none_or(|r| r.is_git))
            }),
        }
    }

    /// Whether the target is one repo that is not a git repository: its
    /// spawn runs in place and asks the daemon for no branch.
    fn plain_single_target(&self) -> bool {
        matches!(self.target, Target::Repo { .. }) && !self.git_choices_shown()
    }

    /// The repo whose branches seed the fields: the repo, or a workspace's
    /// first git member, else its first member.
    fn defaults_repo(&self) -> Option<&RepoEntry> {
        match &self.target {
            Target::Repo { id, .. } => self.repo(id),
            Target::Workspace { id, .. } => self.workspace(id).and_then(|w| {
                w.member_repo_ids
                    .iter()
                    .find_map(|id| self.repo(id).filter(|r| r.is_git))
                    .or_else(|| self.first_member(w))
            }),
        }
    }

    fn branches_repo_id(&self) -> Option<String> {
        self.defaults_repo().map(|r| r.id.clone())
    }

    /// The repos fetched on open: the repo, or every workspace member.
    fn fetch_repo_ids(&self) -> Vec<String> {
        match &self.target {
            Target::Repo { id, .. } => vec![id.clone()],
            Target::Workspace { id, .. } => self
                .workspace(id)
                .map(|w| w.member_repo_ids.clone())
                .unwrap_or_default(),
        }
    }

    fn entry_default_use_worktree(&self) -> bool {
        match &self.target {
            Target::Repo { id, .. } => self.repo(id).is_none_or(|r| r.default_use_worktree),
            Target::Workspace { id, .. } => {
                self.workspace(id).is_none_or(|w| w.default_use_worktree)
            }
        }
    }

    /// The branch an in-place spawn runs on: the one checked out, else the
    /// repo's default. A workspace uses its first member's default.
    pub(crate) fn in_place_default(&self) -> String {
        let repo_default = self.defaults_repo().and_then(|r| r.default_branch.clone());
        let found = match self.target {
            Target::Repo { .. } => self
                .refs
                .current
                .clone()
                .or(repo_default)
                .or_else(|| self.refs.known.first().cloned()),
            Target::Workspace { .. } => repo_default,
        };
        found.unwrap_or_else(|| "main".to_owned())
    }

    /// The local branch a new worktree would fork from.
    fn local_default(&self) -> String {
        let repo_default = self.defaults_repo().and_then(|r| r.default_branch.clone());
        let found = match self.target {
            Target::Repo { .. } => repo_default
                .or_else(|| self.refs.current.clone())
                .or_else(|| self.refs.known.first().cloned()),
            Target::Workspace { .. } => repo_default,
        };
        found.unwrap_or_else(|| "main".to_owned())
    }

    /// The base branch the field starts on: the remote counterpart of the
    /// local default when there is one.
    pub(crate) fn default_base(&self) -> String {
        prefer_remote_base(&self.local_default(), &self.refs.remote)
    }

    /// Folds in a daemon reply from `host`; returns what to send in answer,
    /// or `None` when the message is not one the form follows and nothing
    /// changed. A reply about a repo or workspace counts only from the
    /// target's own host.
    pub(crate) fn on_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
    ) -> Option<Vec<ClientMessage>> {
        let own = host == self.target.host();
        match msg {
            DaemonMessage::Branches {
                repo_id,
                branches,
                current,
                remote_branches,
            } if own && Some(repo_id) == self.branches_repo_id().as_ref() => {
                self.refs.known.clone_from(branches);
                self.refs.remote.clone_from(remote_branches);
                self.refs.current.clone_from(current);
                self.reseed_from_refs();
            }
            DaemonMessage::RepoFetched { repo_id, error }
                if own && Some(repo_id) == self.branches_repo_id().as_ref() =>
            {
                self.refs.fetch_failed = error.is_some();
                if error.is_none() {
                    return Some(vec![ClientMessage::ListBranches {
                        repo_id: repo_id.clone(),
                    }]);
                }
            }
            DaemonMessage::Worktrees { repo_id, worktrees }
                if own
                    && self.listing_existing()
                    && matches!(&self.target, Target::Repo { id, .. } if id == repo_id) =>
            {
                let options = worktrees
                    .iter()
                    .map(ExistingOption::from_worktree)
                    .collect();
                self.set_existing(options);
            }
            DaemonMessage::WorktreesRootSnapshot { entries, .. }
                if own && self.listing_existing() && self.is_workspace() =>
            {
                let id = match &self.target {
                    Target::Workspace { id, .. } => id.clone(),
                    Target::Repo { .. } => return None,
                };
                let options = entries
                    .iter()
                    .filter_map(|entry| ExistingOption::from_group(entry, &id))
                    .collect();
                self.set_existing(options);
            }
            DaemonMessage::SpawnPreview {
                repo_id,
                branch_name,
                preview,
                request_id,
            } if own => {
                if !self
                    .preview
                    .on_repo_reply(repo_id, branch_name, preview, request_id.as_deref())
                {
                    return None;
                }
            }
            DaemonMessage::WorkspaceSpawnPreview {
                workspace_id,
                branch_name,
                per_member,
                request_id,
            } if own => {
                if !self.preview.on_workspace_reply(
                    workspace_id,
                    branch_name,
                    per_member,
                    request_id.as_deref(),
                ) {
                    return None;
                }
            }
            DaemonMessage::Error {
                request_id: Some(id),
                ..
            } => {
                if !self.preview.on_error(id) {
                    return None;
                }
            }
            DaemonMessage::EnvNames { names, request_id }
                if request_id.as_deref() == Some(self.env_names_request.as_str()) =>
            {
                self.env_names.clone_from(names);
            }
            _ => return None,
        }
        Some(Vec::new())
    }

    /// The preview the fields call for: none without a new worktree or a
    /// branch name.
    fn preview_key(&self) -> Option<PreviewKey> {
        let branch = self.branch.value.trim();
        if !self.use_worktree || self.mode == WorktreeMode::Existing || branch.is_empty() {
            return None;
        }
        let branch = branch.to_owned();
        let base = Some(self.base.value.trim())
            .filter(|base| !base.is_empty())
            .map(str::to_owned);
        Some(match &self.target {
            Target::Repo { host, id: repo_id } => PreviewKey::Repo {
                host: host.clone(),
                repo_id: repo_id.clone(),
                branch,
                base,
            },
            Target::Workspace {
                host,
                id: workspace_id,
            } => PreviewKey::Workspace {
                host: host.clone(),
                workspace_id: workspace_id.clone(),
                branch,
                base,
            },
        })
    }

    /// The preview follows the fields as they are at `now`; a change drops
    /// what is on show and resets the reuse choice.
    pub(crate) fn follow_preview(&mut self, now: Instant) {
        let key = self.preview_key();
        self.preview.follow(key, now);
    }

    /// When a repo's preview request goes out.
    pub(crate) fn preview_due(&self) -> Option<Instant> {
        self.preview.due()
    }

    /// A repo's preview request, once its debounce ran out at `now`.
    pub(crate) fn take_due_preview(&mut self, now: Instant) -> Option<ClientMessage> {
        self.preview.take_due(now)
    }

    /// Each member's preview on show; empty while there is none.
    pub(crate) fn preview_members(&self) -> &[MemberSpawnPreview] {
        if self.base_shown() {
            self.preview.members()
        } else {
            &[]
        }
    }

    /// The member whose worktree or branch is already there, while the
    /// preview shows one.
    pub(crate) fn collision(&self) -> Option<&MemberSpawnPreview> {
        self.preview.collision().filter(|_| self.base_shown())
    }

    pub(crate) fn reuse_choice(&self) -> ReuseChoice {
        self.preview.reuse()
    }

    /// Whether a workspace's Preview button can ask.
    pub(crate) fn preview_enabled(&self) -> bool {
        self.preview.can_request()
    }

    /// Whether the base branch field shows: a new worktree, on a target that
    /// offers a branch at all.
    fn base_shown(&self) -> bool {
        self.git_choices_shown() && self.use_worktree && !self.pinning()
    }

    /// New refs move the base (until edited) and an untouched in-place
    /// branch.
    fn reseed_from_refs(&mut self) {
        if !self.base.touched {
            self.base.value = self.default_base();
        }
        if self.branch.auto && !self.use_worktree {
            self.branch.value = self.in_place_default();
        }
    }

    fn listing_existing(&self) -> bool {
        self.use_worktree && self.mode == WorktreeMode::Existing
    }

    /// The list arrived. A pinned worktree it holds is picked in the list's
    /// spelling; one it lacks stays on offer, first.
    fn set_existing(&mut self, mut options: Vec<ExistingOption>) {
        let mut selected = self.existing.selected.take();
        if let Some(pinned) = &self.existing.pinned {
            match options.iter().find(|o| same_key(&o.key, &pinned.key)) {
                Some(listed) => {
                    if selected
                        .as_deref()
                        .is_some_and(|k| same_key(k, &listed.key))
                    {
                        selected = Some(listed.key.clone());
                    }
                    if let Control::Existing(key) = &self.focus
                        && same_key(key, &listed.key)
                    {
                        self.focus = Control::Existing(listed.key.clone());
                    }
                }
                None => options.insert(0, pinned.clone()),
            }
        }
        self.existing.selected = selected.filter(|key| options.iter().any(|o| &o.key == key));
        self.existing.options = options;
        self.existing.loaded = true;
    }

    /// A suggestion for `target` arrived: it fills the field while the
    /// field still follows suggestions.
    pub(crate) fn on_suggestion(&mut self, target: &Target, name: &str) {
        if *target != self.target {
            return;
        }
        self.branch.pending_until = None;
        if self.branch.auto && self.use_worktree {
            name.clone_into(&mut self.branch.value);
        }
    }

    /// The user typed in the branch field.
    pub(crate) fn edit_branch(&mut self, text: &str, cache: &mut BranchCache) {
        if text == self.branch.value {
            return;
        }
        self.branch.auto = false;
        cache.remove(&self.target);
        text.clone_into(&mut self.branch.value);
    }

    /// The user typed in the base branch field.
    pub(crate) fn edit_base(&mut self, text: &str) {
        if text == self.base.value {
            return;
        }
        self.base.touched = true;
        text.clone_into(&mut self.base.value);
    }

    /// Whether `field` has a list: the base always, the branch for a repo
    /// (a workspace's branch is a plain field), an env row's value while
    /// the row exists.
    pub(crate) fn has_list(&self, field: ListField) -> bool {
        match field {
            ListField::Branch => !self.is_workspace(),
            ListField::Base => true,
            ListField::EnvValue(index) => index < self.advanced.env.len(),
        }
    }

    /// The branches `field`'s list offers: the known ones for the branch;
    /// the remote ones, then the local ones, each once, for the base; none
    /// for an env value, whose list offers variable names.
    pub(crate) fn list_options(&self, field: ListField) -> Vec<String> {
        match field {
            ListField::EnvValue(_) => Vec::new(),
            ListField::Branch => self.refs.known.clone(),
            ListField::Base => {
                let mut options = self.refs.remote.clone();
                for branch in &self.refs.known {
                    if !options.contains(branch) {
                        options.push(branch.clone());
                    }
                }
                options
            }
        }
    }

    fn list_value(&self, field: ListField) -> String {
        match field {
            ListField::Branch => self.branch.value.clone(),
            ListField::Base => self.base.value.clone(),
            ListField::EnvValue(index) => self
                .advanced
                .env
                .get(index)
                .map(|row| row.value.clone())
                .unwrap_or_default(),
        }
    }

    fn combobox(&self, field: ListField) -> &Combobox {
        match field {
            ListField::Branch => &self.branch_list,
            ListField::Base => &self.base_list,
            ListField::EnvValue(_) => &self.env_list,
        }
    }

    fn combobox_mut(&mut self, field: ListField) -> &mut Combobox {
        match field {
            ListField::Branch => &mut self.branch_list,
            ListField::Base => &mut self.base_list,
            ListField::EnvValue(_) => &mut self.env_list,
        }
    }

    /// The rows `field`'s list offers for what the field holds. An env
    /// value's list offers the daemon's variable names, and only under the
    /// row the list is on.
    pub(crate) fn list_rows(&self, field: ListField) -> Vec<ComboRow> {
        if !self.has_list(field) {
            return Vec::new();
        }
        if let ListField::EnvValue(index) = field {
            if self.env_list_row != Some(index) {
                return Vec::new();
            }
            return env_name_rows(&self.list_value(field), &self.env_names);
        }
        let options = self.list_options(field);
        self.combobox(field).rows(&self.list_value(field), &options)
    }

    /// Whether `field`'s list shows: open, with a row to show.
    pub(crate) fn list_shown(&self, field: ListField) -> bool {
        self.combobox(field).is_open() && !self.list_rows(field).is_empty()
    }

    /// The highlighted row of `field`'s list.
    pub(crate) fn list_highlight(&self, field: ListField) -> usize {
        self.combobox(field).highlight(self.list_rows(field).len())
    }

    /// The branch checked out in the repo, marked in the lists.
    pub(crate) fn current_branch(&self) -> Option<&str> {
        self.refs.current.as_deref()
    }

    /// A click in `field` opens its list. An env value's list opens only on
    /// `$` or Down, so a click there opens nothing.
    pub(crate) fn open_list(&mut self, field: ListField) {
        if self.has_list(field) && !matches!(field, ListField::EnvValue(_)) {
            self.combobox_mut(field).open();
        }
    }

    /// An edit in `field` opens its list on the row of the branch it names
    /// exactly, else on the first row. An edit in an env value refilters
    /// the name list where it is open, and opens nothing.
    pub(crate) fn list_edited(&mut self, field: ListField) {
        if !self.has_list(field) {
            return;
        }
        if let ListField::EnvValue(index) = field {
            if self.env_list_row == Some(index) {
                let (rows, value) = (self.list_rows(field), self.list_value(field));
                self.env_list.refiltered(&rows, &value);
            }
            return;
        }
        let (value, options) = (self.list_value(field), self.list_options(field));
        self.combobox_mut(field).edited(&value, &options);
    }

    /// Closes `field`'s list; an env value closes the name list only when
    /// it is on that row.
    pub(crate) fn close_list(&mut self, field: ListField) {
        if let ListField::EnvValue(index) = field
            && self.env_list_row != Some(index)
        {
            return;
        }
        self.combobox_mut(field).close();
    }

    /// Up or Down (`down`) in `field`.
    pub(crate) fn list_nav(&mut self, field: ListField, down: bool) {
        if !self.has_list(field) {
            return;
        }
        if let ListField::EnvValue(index) = field {
            self.env_list_to(index);
            if down {
                let rows = self.list_rows(field);
                if !self.env_list.is_open() {
                    let value = self.list_value(field);
                    self.env_list.refiltered(&rows, &value);
                }
                self.env_list.down_in(rows.len());
            } else {
                self.env_list.up();
            }
            return;
        }
        let (value, options) = (self.list_value(field), self.list_options(field));
        let combo = self.combobox_mut(field);
        if down {
            combo.down(&value, &options);
        } else {
            combo.up();
        }
    }

    /// The pointer is over row `index`; returns whether that moved the
    /// highlight.
    pub(crate) fn hover_list(&mut self, field: ListField, index: usize) -> bool {
        self.combobox_mut(field).hover(index)
    }

    /// Esc in `field`: closes its list if it shows, and says whether it did.
    pub(crate) fn escape_list(&mut self, field: ListField) -> bool {
        if let ListField::EnvValue(_) = field {
            let count = self.list_rows(field).len();
            return self.env_list.escape_in(count);
        }
        let (value, options) = (self.list_value(field), self.list_options(field));
        self.has_list(field) && self.combobox_mut(field).escape(&value, &options)
    }

    /// Enter in `field`: commits the highlighted row if the list shows, and
    /// says whether it did.
    pub(crate) fn enter_list(&mut self, field: ListField, cache: &mut BranchCache) -> bool {
        if !self.has_list(field) {
            return false;
        }
        let picked = if let ListField::EnvValue(_) = field {
            let rows = self.list_rows(field);
            self.env_list.enter_in(rows)
        } else {
            let (value, options) = (self.list_value(field), self.list_options(field));
            self.combobox_mut(field).enter(&value, &options)
        };
        self.commit_list(field, picked, cache)
    }

    /// Row `index` of `field`'s list was pressed.
    pub(crate) fn pick_list(&mut self, field: ListField, index: usize, cache: &mut BranchCache) {
        let picked = if let ListField::EnvValue(_) = field {
            let rows = self.list_rows(field);
            self.env_list.pick_in(rows, index)
        } else {
            let (value, options) = (self.list_value(field), self.list_options(field));
            self.combobox_mut(field).pick(&value, &options, index)
        };
        self.commit_list(field, picked, cache);
    }

    fn commit_list(
        &mut self,
        field: ListField,
        picked: Option<String>,
        cache: &mut BranchCache,
    ) -> bool {
        let Some(text) = picked else {
            return false;
        };
        match field {
            ListField::Branch => self.edit_branch(&text, cache),
            ListField::Base => self.edit_base(&text),
            ListField::EnvValue(index) => self.edit_env_value(index, &text),
        }
        true
    }

    /// Replaces one host's registry, or adds the host. A target that went
    /// away snaps to the first target left on its host, else the first
    /// target of any host; `None` means none is left and the dialog must
    /// close.
    pub(crate) fn set_registry(
        &mut self,
        inputs: HostInputs,
        cache: &mut BranchCache,
        now: Instant,
    ) -> Option<Vec<ClientMessage>> {
        let host = inputs.host.clone();
        match self.hosts.iter_mut().find(|h| h.host == host) {
            Some(slot) => {
                slot.repos = inputs.repos;
                slot.workspaces = inputs.workspaces;
                slot.agents = inputs.agents;
                slot.agent_settings = inputs.agent_settings;
                slot.offline = inputs.offline;
            }
            None => self.hosts.push(inputs),
        }
        if host == *self.target.host() {
            self.adopt_target_agents();
        }
        self.target_list.highlight = self.resolved_highlight();
        let targets = self.targets();
        if targets.contains(&self.target) {
            return Some(Vec::new());
        }
        if self.locked {
            return None;
        }
        let first = targets
            .iter()
            .find(|target| target.host() == self.target.host())
            .or_else(|| targets.first())?
            .clone();
        Some(self.load_target(first, cache, now))
    }

    /// Marks the slot the dialog already holds for `host` offline or back
    /// online; returns whether the flag changed. A host the dialog does not
    /// list changes nothing, and no other part of the form moves: not the
    /// target, its lock, its repos, workspaces, agents, settings or fields.
    pub(crate) fn set_offline(&mut self, host: &HostKey, offline: bool) -> bool {
        match self.hosts.iter_mut().find(|h| &h.host == host) {
            Some(slot) if slot.offline != offline => {
                slot.offline = offline;
                true
            }
            _ => false,
        }
    }

    /// Replaces the tabs; a locked tab that went away drops its lock, and a
    /// choice whose tab went away falls back to the current tab, else a new
    /// one.
    pub(crate) fn set_tabs(&mut self, tabs: TabChoices) {
        self.tabs = tabs;
        if let Some(id) = self.tab_lock.clone() {
            if self.offers_tab(&id) {
                self.open_in = OpenChoice::Tab(id);
                return;
            }
            self.tab_lock = None;
        }
        let still_there = match &self.open_in {
            OpenChoice::CurrentTab => self.tabs.current.is_some(),
            OpenChoice::NewTab => true,
            OpenChoice::Tab(id) => self.tabs.others.iter().any(|t| &t.id == id),
        };
        if !still_there {
            self.open_in = if self.tabs.current.is_some() {
                OpenChoice::CurrentTab
            } else {
                OpenChoice::NewTab
            };
        }
    }

    /// Every target that can be picked: each online host's repos then its
    /// workspaces, This PC's first.
    pub(crate) fn targets(&self) -> Vec<Target> {
        self.hosts.iter().flat_map(HostInputs::targets).collect()
    }

    /// Whether the picker draws a header row per host: while it lists two
    /// or more hosts and is not held on one target.
    pub(crate) fn grouped(&self) -> bool {
        !self.locked && self.hosts.len() > 1
    }

    /// The picker's groups, one per host in the dialog's order, offline
    /// hosts included.
    pub(crate) fn target_groups(&self) -> Vec<TargetGroup> {
        self.hosts
            .iter()
            .map(|inputs| TargetGroup {
                host: inputs.host.clone(),
                label: inputs.label.clone(),
                offline: inputs.offline,
                targets: inputs.all_targets().collect(),
            })
            .collect()
    }

    /// The picker's groups narrowed to the targets the open list's query
    /// matches, each group's ranked best first by its targets' names, then
    /// (a remote host's) by its host's name; beside each group, how well
    /// each of its targets matched. With an empty query every group shows
    /// whole, in order; with one, a group with no match is left out.
    fn ranked_target_groups(&self) -> Vec<(TargetGroup, Vec<MatchKey>)> {
        let query = self.target_list.query.trim();
        self.target_groups()
            .into_iter()
            .filter_map(|mut group| {
                let names: Vec<String> = group
                    .targets
                    .iter()
                    .map(|target| self.target_name(target))
                    .collect();
                // This PC's name is no target's: only a remote host's
                // name finds its targets.
                let host = matches!(group.host, HostKey::Remote(_)).then_some(group.label.as_str());
                let candidates: Vec<Candidate<'_>> = names
                    .iter()
                    .map(|name| Candidate {
                        primary: name,
                        secondary: host,
                    })
                    .collect();
                let ranked = fuzzy::ranked(query, &candidates);
                if !query.is_empty() && ranked.is_empty() {
                    return None;
                }
                let (keys, targets) = ranked
                    .into_iter()
                    .filter_map(|(key, index)| group.targets.get(index).map(|t| (key, t.clone())))
                    .unzip();
                group.targets = targets;
                Some((group, keys))
            })
            .collect()
    }

    /// The picker's groups narrowed and ranked by the open list's query
    /// (see [`Self::ranked_target_groups`]).
    pub(crate) fn filtered_target_groups(&self) -> Vec<TargetGroup> {
        self.ranked_target_groups()
            .into_iter()
            .map(|(group, _)| group)
            .collect()
    }

    /// The best match that can be picked across every host, the first in
    /// the list's order among equal ones.
    fn best_filtered_target(&self) -> Option<Target> {
        self.ranked_target_groups()
            .into_iter()
            .filter(|(group, _)| !group.offline)
            .flat_map(|(group, keys)| keys.into_iter().zip(group.targets))
            .min_by_key(|(key, _)| *key)
            .map(|(_, target)| target)
    }

    /// The targets the open list offers to pick, in its order: those the
    /// query matches on online hosts. Every list index (the highlight's
    /// moves, a hovered row) counts in this list; with an empty query it is
    /// [`Self::targets`].
    pub(crate) fn filtered_targets(&self) -> Vec<Target> {
        self.filtered_target_groups()
            .into_iter()
            .filter(|group| !group.offline)
            .flat_map(|group| group.targets)
            .collect()
    }

    /// The text typed into the open list's query field; empty while it is
    /// closed.
    pub(crate) fn target_query(&self) -> &str {
        &self.target_list.query
    }

    /// The query field's text became `query`: the list narrows to its
    /// matches and the highlight moves to the best one that can be picked,
    /// on any host. The query is read trimmed: an edit that leaves the
    /// trimmed query as it was moves nothing, and a blank one is empty.
    pub(crate) fn edit_target_query(&mut self, query: &str) {
        if !self.target_list.open {
            return;
        }
        let changed = self.target_list.query.trim() != query.trim();
        query.clone_into(&mut self.target_list.query);
        if changed {
            self.target_list.highlight = self.best_filtered_target();
        }
    }

    /// A character typed on the closed Target field: the list opens with it
    /// as its query. Returns whether the list opened.
    pub(crate) fn open_target_list_with(&mut self, query: &str) -> bool {
        if self.target_list.open {
            return false;
        }
        self.open_target_list();
        if !self.target_list.open {
            return false;
        }
        self.edit_target_query(query);
        true
    }

    /// Whether `target` can be picked: not while the target is locked, nor
    /// on an offline host.
    pub(crate) fn target_enabled(&self, target: &Target) -> bool {
        !self.locked && self.targets().contains(target)
    }

    /// The host the dialog spawns on: its target's.
    pub(crate) fn host(&self) -> &HostKey {
        self.target.host()
    }

    /// The targets the picker shows: only the current one while locked.
    pub(crate) fn shown_targets(&self) -> Vec<Target> {
        if self.locked {
            vec![self.target.clone()]
        } else {
            self.targets()
        }
    }

    pub(crate) fn target(&self) -> &Target {
        &self.target
    }

    /// Whether the Target dropdown's list shows.
    pub(crate) fn target_list_open(&self) -> bool {
        self.target_list.open
    }

    /// The target the open list's highlight is on; `None` while it is
    /// closed.
    pub(crate) fn target_highlight(&self) -> Option<Target> {
        if !self.target_list.open {
            return None;
        }
        self.resolved_highlight()
    }

    /// The highlighted target while it is still listed; once it has left
    /// the list, the chosen target, else the first one that can be picked.
    /// `None` while the query matches nothing that can be picked.
    fn resolved_highlight(&self) -> Option<Target> {
        let targets = self.filtered_targets();
        [self.target_list.highlight.as_ref(), Some(&self.target)]
            .into_iter()
            .flatten()
            .find(|target| targets.contains(target))
            .cloned()
            .or_else(|| targets.into_iter().next())
    }

    /// Opens the list on the chosen target; a locked target has no list.
    fn open_target_list(&mut self) {
        if self.locked || self.targets().is_empty() {
            return;
        }
        self.target_list = TargetList {
            open: true,
            highlight: Some(self.target.clone()),
            query: String::new(),
        };
    }

    /// Closes the list, its query cleared; returns whether it was open.
    pub(crate) fn close_target_list(&mut self) -> bool {
        let was_open = self.target_list.open;
        self.target_list.open = false;
        self.target_list.query.clear();
        was_open
    }

    /// Up or Down (`down`) on the Target field: Down opens a closed list,
    /// and in an open one the highlight moves a row, stopping at either
    /// end. Only targets that can be picked are rows the highlight lands
    /// on, never a host header or an offline host's target, and only those
    /// the query matches.
    pub(crate) fn target_list_nav(&mut self, down: bool) {
        if !self.target_list.open {
            if down {
                self.open_target_list();
            }
            return;
        }
        let targets = self.filtered_targets();
        if targets.is_empty() {
            return;
        }
        let at = self
            .resolved_highlight()
            .and_then(|current| targets.iter().position(|t| *t == current))
            .unwrap_or(0);
        let next = if down {
            (at + 1).min(targets.len().saturating_sub(1))
        } else {
            at.saturating_sub(1)
        };
        self.target_list.highlight = targets.into_iter().nth(next);
    }

    /// The pointer is over `target`'s row; returns whether that moved the
    /// highlight. A target the list no longer offers (an edit narrowed it
    /// away since the row was drawn) moves nothing.
    pub(crate) fn hover_target(&mut self, target: &Target) -> bool {
        if !self.filtered_targets().contains(target) {
            return false;
        }
        let moved = self.target_list.highlight.as_ref() != Some(target);
        self.target_list.highlight = Some(target.clone());
        moved
    }

    /// Esc on the Target field: clears the open list's query when it holds
    /// one, the highlight going to the first target as after any edit,
    /// else closes the list if it shows. Says whether it did either, so Esc
    /// goes no further.
    pub(crate) fn escape_target_list(&mut self) -> bool {
        if self.target_list.open && !self.target_list.query.trim().is_empty() {
            self.edit_target_query("");
            return true;
        }
        self.close_target_list()
    }

    /// Enter while the list shows: picks the highlighted target, or does
    /// nothing while the query matches none. `None` while it is closed,
    /// leaving Enter to the dialog.
    pub(crate) fn enter_target_list(
        &mut self,
        cache: &mut BranchCache,
        now: Instant,
    ) -> Option<Vec<ClientMessage>> {
        if !self.target_list.open {
            return None;
        }
        let Some(target) = self.resolved_highlight() else {
            return Some(Vec::new());
        };
        Some(self.pick_target(&target, cache, now))
    }

    /// Picks `target` from the list: the list closes, the field keeps the
    /// focus, and another target that can be picked becomes the dialog's,
    /// with its host, agents, branches and suggestion.
    fn pick_target(
        &mut self,
        target: &Target,
        cache: &mut BranchCache,
        now: Instant,
    ) -> Vec<ClientMessage> {
        self.close_target_list();
        self.focus = Control::TargetField;
        if *target != self.target && self.target_enabled(target) {
            self.load_target(target.clone(), cache, now)
        } else {
            Vec::new()
        }
    }

    /// A target's picker label; outside a grouped picker, whose header
    /// names the host, a remote host's target ends in ` · ` and the host's
    /// name.
    pub(crate) fn target_label(&self, target: &Target) -> String {
        self.labelled(target, !self.grouped())
    }

    /// The closed Target field's label: the chosen target, a remote host's
    /// always ending in ` · ` and the host's name, as no header shows there.
    pub(crate) fn chosen_target_label(&self) -> String {
        self.labelled(&self.target, true)
    }

    /// `target`'s name, which the list's query matches: the repo's or
    /// workspace's name alone, without its kind tag, its repo count or its
    /// host.
    fn target_name(&self, target: &Target) -> String {
        let host = host_in(&self.hosts, target.host());
        match target {
            Target::Repo { id, .. } => host
                .and_then(|h| h.repos.iter().find(|r| &r.id == id))
                .map_or_else(|| id.clone(), |r| r.name.clone()),
            Target::Workspace { id, .. } => host
                .and_then(|h| h.workspaces.iter().find(|w| &w.id == id))
                .map_or_else(|| id.clone(), |w| w.name.clone()),
        }
    }

    /// `target`'s label, a remote host's ending in ` · ` and the host's name
    /// when `name_host`.
    fn labelled(&self, target: &Target, name_host: bool) -> String {
        let host = host_in(&self.hosts, target.host());
        let label = match target {
            Target::Repo { id, .. } => {
                let repo = host.and_then(|h| h.repos.iter().find(|r| &r.id == id));
                let name = repo.map_or(id.as_str(), |r| r.name.as_str());
                let tag = if repo.is_none_or(|r| r.is_git) {
                    "REPO"
                } else {
                    "DIR"
                };
                format!("[{tag}]  {name}")
            }
            Target::Workspace { id, .. } => {
                match host.and_then(|h| h.workspaces.iter().find(|w| &w.id == id)) {
                    Some(w) => format!("[WS]    {} ({} repos)", w.name, w.member_repo_ids.len()),
                    None => format!("[WS]    {id}"),
                }
            }
        };
        match (target.host(), host) {
            (HostKey::Remote(_), Some(host)) if name_host => {
                format!("{label} · {}", host.label)
            }
            _ => label,
        }
    }

    pub(crate) fn runtime(&self) -> Runtime {
        match &self.runtime.agent {
            Some(agent) if !self.runtime.plain_shell => Runtime::Agent(agent.clone()),
            _ => Runtime::PlainShell,
        }
    }

    /// Whether the session runs a plain shell: chosen, or no agent listed.
    fn plain_shell(&self) -> bool {
        self.runtime() == Runtime::PlainShell
    }

    /// The runtimes the dialog offers: the daemon's agents in its order,
    /// then a plain shell.
    pub(crate) fn runtimes(&self) -> Vec<Runtime> {
        self.agents
            .iter()
            .map(|descriptor| Runtime::Agent(descriptor.id.clone()))
            .chain([Runtime::PlainShell])
            .collect()
    }

    /// A runtime's label: its agent's tag, or "Plain shell".
    pub(crate) fn runtime_label(&self, runtime: &Runtime) -> String {
        match runtime {
            Runtime::Agent(agent) => self
                .agents
                .iter()
                .find(|descriptor| &descriptor.id == agent)
                .map_or_else(|| agent.0.clone(), |descriptor| descriptor.tag.clone()),
            Runtime::PlainShell => "Plain shell".to_owned(),
        }
    }

    /// A runtime's icon: its agent's, or the generic glyph for a plain
    /// shell, whose program the daemon picks.
    pub(crate) fn runtime_icon(&self, runtime: &Runtime) -> RuntimeIcon {
        match runtime {
            Runtime::Agent(agent) => agent_icon(
                self.agents
                    .iter()
                    .find(|descriptor| &descriptor.id == agent),
            ),
            Runtime::PlainShell => RuntimeIcon::Generic,
        }
    }

    fn select_runtime(&mut self, runtime: Runtime) {
        match runtime {
            Runtime::Agent(agent) => {
                self.runtime.agent = Some(agent);
                self.runtime.touched.agent = true;
                if self.runtime.plain_shell {
                    self.runtime.plain_shell = false;
                    self.runtime.touched.shell_or_agent = true;
                }
            }
            Runtime::PlainShell => {
                self.runtime.plain_shell = true;
                self.runtime.touched.shell_or_agent = true;
            }
        }
    }

    pub(crate) fn advanced_open(&self) -> bool {
        self.advanced.open
    }

    /// The chosen agent's options; `None` for a plain shell.
    fn chosen_agent(&self) -> Option<&AgentChoice> {
        match self.runtime() {
            Runtime::Agent(agent) => self.options.get(&agent),
            Runtime::PlainShell => None,
        }
    }

    /// The chosen agent's fields as the dialog draws them; none for a plain
    /// shell.
    pub(crate) fn option_fields(&self) -> Vec<FieldView> {
        self.chosen_agent()
            .map(|choice| choice.options.fields())
            .unwrap_or_default()
    }

    /// The value the chosen agent's field `id` shows; `None` when no such
    /// field shows.
    pub(crate) fn option_value(&self, id: &str) -> Option<OptionValue> {
        self.option_fields()
            .into_iter()
            .find(|field| field.id == id)
            .map(|field| field.value)
    }

    /// The user typed `text` in the agent's text or model field `id`.
    pub(crate) fn edit_option_text(&mut self, id: &str, text: &str) {
        self.set_option(id, OptionValue::Text(text.to_owned()));
    }

    /// Sets the chosen agent's field `id` to `value`, unless the field does
    /// not show or is disabled.
    fn set_option(&mut self, id: &str, value: OptionValue) {
        let open = self
            .option_fields()
            .iter()
            .any(|field| field.id == id && !field.disabled);
        let Runtime::Agent(agent) = self.runtime() else {
            return;
        };
        if let Some(choice) = self.options.get_mut(&agent).filter(|_| open) {
            choice.options.set(id, value);
            choice.touched.insert(id.to_owned());
        }
    }

    /// Picks the choice whose selector part is `selector` in field `id`.
    fn choose_option(&mut self, id: &str, selector: &str) {
        let value = self
            .option_fields()
            .into_iter()
            .find(|field| field.id == id)
            .and_then(|field| match field.editor {
                FieldEditor::Choice { choices, .. } => choices
                    .into_iter()
                    .find(|choice| choice.selector == selector)
                    .map(|choice| choice.value),
                _ => None,
            });
        if let Some(value) = value {
            self.set_option(id, value);
        }
    }

    /// Flips the toggle field `id`.
    fn toggle_option(&mut self, id: &str) {
        let on = self.option_value(id) == Some(OptionValue::Bool(true));
        self.set_option(id, OptionValue::Bool(!on));
    }

    /// The chosen choice of each choice field and each toggle that is on.
    pub(crate) fn chosen_options(&self) -> Vec<Control> {
        self.option_fields()
            .into_iter()
            .filter_map(|field| match field.editor {
                FieldEditor::Choice { choices, .. } => choices
                    .into_iter()
                    .find(|choice| choice.value == field.value)
                    .map(|choice| Control::FieldChoice {
                        field: field.id,
                        choice: choice.selector,
                    }),
                FieldEditor::Toggle => (field.value == OptionValue::Bool(true))
                    .then_some(Control::FieldToggle(field.id)),
                FieldEditor::Text { .. } | FieldEditor::Model { .. } | FieldEditor::Unknown => None,
            })
            .collect()
    }

    /// The controls of the agent fields placed at `placement` that can be
    /// changed, in the order they are drawn.
    fn field_controls(&self, placement: SpawnPlacement) -> Vec<Control> {
        self.option_fields()
            .iter()
            .filter(|field| field.placement == placement && !field.disabled)
            .flat_map(controls_of)
            .collect()
    }

    /// Whether the Extra arguments field shows: for an agent, not a plain
    /// shell (the dialog spawns an agent interactive only).
    pub(crate) fn args_shown(&self) -> bool {
        !self.plain_shell()
    }

    /// Whether the target's host takes a spawn's own extra arguments.
    pub(crate) fn args_supported(&self) -> bool {
        host_in(&self.hosts, self.target.host()).is_some_and(|host| host.extra_args)
    }

    pub(crate) fn args_text(&self) -> &str {
        &self.advanced.args
    }

    /// The user typed in the Extra arguments field.
    pub(crate) fn edit_args(&mut self, text: &str) {
        text.clone_into(&mut self.advanced.args);
    }

    /// The line under the shown Extra arguments field: the host is too old
    /// for them, or the text does not split. `None` while it is hidden.
    pub(crate) fn args_note(&self) -> Option<ArgsNote> {
        if !self.args_shown() {
            return None;
        }
        if !self.args_supported() {
            return Some(ArgsNote::HostTooOld);
        }
        split_extra_args(&self.advanced.args).err()
    }

    /// The arguments the spawn sends: the field's text split, while the
    /// field shows on a host that takes them; else none.
    fn extra_args(&self) -> Vec<String> {
        if !self.args_shown() || !self.args_supported() {
            return Vec::new();
        }
        split_extra_args(&self.advanced.args).unwrap_or_default()
    }

    pub(crate) fn env_rows(&self) -> &[EnvRow] {
        &self.advanced.env
    }

    /// The user typed in row `index`'s key field. Until the user touches
    /// the row's Secret toggle, it follows the key's name pattern.
    pub(crate) fn edit_env_key(&mut self, index: usize, text: &str) {
        self.advanced.secrets_dropped = None;
        if let Some(row) = self.advanced.env.get_mut(index) {
            text.clone_into(&mut row.key);
            let secret = is_secret_key(row.key.trim());
            if !row.secret_touched && row.secret != secret {
                row.secret = secret;
                row.revealed = false;
            }
        }
    }

    /// The user typed in row `index`'s value field. A `$` typed into an
    /// empty value opens the variable-name list under it.
    pub(crate) fn edit_env_value(&mut self, index: usize, text: &str) {
        self.advanced.secrets_dropped = None;
        let Some(row) = self.advanced.env.get_mut(index) else {
            return;
        };
        let opens = row.value.is_empty() && text == "$";
        text.clone_into(&mut row.value);
        if opens {
            self.env_list_to(index);
            self.env_list.open();
            let rows = self.list_rows(ListField::EnvValue(index));
            self.env_list.refiltered(&rows, text);
        }
    }

    /// Points the name list at env row `index`, closing it first when it
    /// was on another row.
    fn env_list_to(&mut self, index: usize) {
        if self.env_list_row != Some(index) {
            self.env_list.close();
            self.env_list_row = Some(index);
        }
    }

    /// What is wrong with row `index`: a key that is not a variable name, a
    /// value without a key, or a key an earlier row has. A row with neither
    /// key nor value is fine; it is dropped.
    pub(crate) fn env_problem(&self, index: usize) -> Option<EnvProblem> {
        let row = self.advanced.env.get(index)?;
        let key = row.key.trim();
        if key.is_empty() {
            return (!row.value.is_empty()).then_some(EnvProblem::InvalidKey);
        }
        if !valid_env_key(key) {
            return Some(EnvProblem::InvalidKey);
        }
        let mut earlier = self.advanced.env.iter().take(index);
        earlier
            .any(|other| other.key.trim() == key)
            .then_some(EnvProblem::Duplicate)
    }

    fn env_valid(&self) -> bool {
        (0..self.advanced.env.len()).all(|index| self.env_problem(index).is_none())
    }

    /// The line under env row `index` about where its value is kept, for a
    /// non-empty literal value only: [`EnvRowNote::Saved`] while its Secret
    /// toggle is on, [`EnvRowNote::PatternKeepsSecret`] when the user turned
    /// it off but the key's name still has the daemon save the value
    /// securely. A reference, or a plain row with the toggle off, has none.
    /// It never blocks Spawn.
    pub(crate) fn env_row_note(&self, index: usize) -> Option<EnvRowNote> {
        let row = self.advanced.env.get(index)?;
        if !row.is_literal() {
            return None;
        }
        if row.secret {
            Some(EnvRowNote::Saved)
        } else {
            is_secret_key(row.key.trim()).then_some(EnvRowNote::PatternKeepsSecret)
        }
    }

    /// Whether env row `index` shows its Secret toggle: not while its value
    /// is a reference.
    pub(crate) fn env_secret_shown(&self, index: usize) -> bool {
        self.advanced
            .env
            .get(index)
            .is_some_and(|row| !row.is_reference())
    }

    /// Whether env row `index` shows its Show / Hide button: a row whose
    /// Secret toggle is on and shows.
    pub(crate) fn env_reveal_shown(&self, index: usize) -> bool {
        self.advanced
            .env
            .get(index)
            .is_some_and(|row| row.secret && !row.is_reference())
    }

    /// Whether env row `index`'s value field draws dots for its text: a
    /// secret row the user has not revealed.
    pub(crate) fn env_value_masked(&self, index: usize) -> bool {
        self.env_reveal_shown(index)
            && self
                .advanced
                .env
                .get(index)
                .is_some_and(|row| !row.revealed)
    }

    /// Whether env row `index` was revealed: its Show / Hide button reads
    /// Hide.
    pub(crate) fn env_revealed(&self, index: usize) -> bool {
        self.advanced.env.get(index).is_some_and(|row| row.revealed)
    }

    /// The keys of the non-empty literal rows whose Secret toggle is on, for
    /// the daemon to save securely.
    fn secret_env_keys(&self) -> Vec<String> {
        self.advanced
            .env
            .iter()
            .filter(|row| row.secret && row.is_literal() && !row.key.trim().is_empty())
            .map(|row| row.key.trim().to_owned())
            .collect()
    }

    /// The Secret toggle on env row `index` was pressed: the key no longer
    /// sets it, and a row turned secret again starts masked.
    fn toggle_env_secret(&mut self, index: usize) {
        if let Some(row) = self.advanced.env.get_mut(index) {
            row.secret = !row.secret;
            row.secret_touched = true;
            row.revealed = false;
        }
    }

    /// Replace on a saved secret row: the value empties for typing a new
    /// secret, and the value field takes the focus.
    fn replace_env_secret(&mut self, index: usize) {
        let Some(row) = self.advanced.env.get_mut(index) else {
            return;
        };
        if !row.is_saved_secret() {
            return;
        }
        row.value.clear();
        row.origin = EnvOrigin::Typed;
        row.secret = true;
        row.secret_touched = true;
        row.revealed = false;
        self.focus = Control::EnvValue(index);
    }

    pub(crate) fn tabs(&self) -> &TabChoices {
        &self.tabs
    }

    pub(crate) fn open_in(&self) -> &OpenChoice {
        &self.open_in
    }

    /// The tab the placement is locked to, when a tab container's menu
    /// opened the dialog.
    pub(crate) fn open_in_locked(&self) -> Option<&str> {
        self.tab_lock.as_deref()
    }

    /// The name of the grid tab `id`, when the dialog knows it.
    pub(crate) fn tab_name(&self, id: &str) -> Option<&str> {
        self.tabs
            .current
            .as_ref()
            .filter(|tab| tab.id == id)
            .or_else(|| self.tabs.others.iter().find(|tab| tab.id == id))
            .map(|tab| tab.name.as_str())
    }

    pub(crate) fn is_workspace(&self) -> bool {
        matches!(self.target, Target::Workspace { .. })
    }

    pub(crate) fn use_worktree(&self) -> bool {
        self.use_worktree
    }

    fn toggle_use_worktree(&mut self, cache: &BranchCache, now: Instant) -> Vec<ClientMessage> {
        self.use_worktree = !self.use_worktree;
        self.worktree_chosen = true;
        let mut messages = Vec::new();
        let in_place = self.in_place_default();
        if self.branch.auto {
            if self.use_worktree && self.branch.value == in_place {
                messages.extend(self.seed_suggestion(cache, now));
            } else if !self.use_worktree
                && (self.branch.value.starts_with("wt/") || self.branch.value.is_empty())
            {
                self.branch.value = in_place;
            }
        }
        if self.listing_existing() {
            messages.extend(self.list_existing());
        }
        messages
    }

    pub(crate) fn mode(&self) -> WorktreeMode {
        self.mode
    }

    fn set_mode(&mut self, mode: WorktreeMode) -> Vec<ClientMessage> {
        if mode == self.mode {
            return Vec::new();
        }
        self.mode = mode;
        if self.listing_existing() {
            return self.list_existing();
        }
        Vec::new()
    }

    /// Asks for the existing worktrees afresh.
    fn list_existing(&mut self) -> Vec<ClientMessage> {
        self.existing.options = self.existing.pinned.iter().cloned().collect();
        self.existing.loaded = false;
        match &self.target {
            Target::Repo { id, .. } => vec![ClientMessage::ListWorktrees {
                repo_id: id.clone(),
            }],
            Target::Workspace { .. } => vec![ClientMessage::InspectWorktreesRoot],
        }
    }

    /// Whether the spawn pins an existing worktree.
    pub(crate) fn pinning(&self) -> bool {
        self.listing_existing()
    }

    pub(crate) fn existing_options(&self) -> &[ExistingOption] {
        &self.existing.options
    }

    pub(crate) fn existing_selected(&self) -> Option<&str> {
        self.existing.selected.as_deref()
    }

    fn selected_option(&self) -> Option<&ExistingOption> {
        let key = self.existing.selected.as_deref()?;
        self.existing.options.iter().find(|o| o.key == key)
    }

    /// The line shown in place of a pick while nothing is picked.
    pub(crate) fn existing_placeholder(&self) -> &'static str {
        let empty = self.existing.options.is_empty();
        match (self.is_workspace(), empty, self.existing.loaded) {
            (true, true, _) => "No worktree groups for this workspace",
            (true, false, _) => "Choose a worktree group…",
            (false, false, _) => "Choose a worktree…",
            (false, true, true) => "This repo has no worktrees",
            (false, true, false) => "Loading…",
        }
    }

    /// What the pick binds: the directory, or how many members it binds.
    pub(crate) fn existing_note(&self) -> Option<String> {
        let option = self.selected_option()?;
        match &option.pin {
            Pin::Worktree(path) => Some(format!("Runs in {path}")),
            Pin::Group(members) => {
                let total = match &self.target {
                    Target::Workspace { id, .. } => {
                        self.workspace(id).map_or(0, |w| w.member_repo_ids.len())
                    }
                    Target::Repo { .. } => 0,
                };
                let bound = members.len();
                let plural = if bound == 1 { "" } else { "s" };
                let created = total.saturating_sub(bound);
                Some(format!(
                    "{bound} member{plural} bound; {created} to be created"
                ))
            }
        }
    }

    /// The warning for a pick a session is running in.
    pub(crate) fn existing_warning(&self) -> Option<&'static str> {
        self.selected_option().filter(|o| o.is_active())?;
        Some(if self.is_workspace() {
            "A session is already running in this group. Launching puts a second agent in the same working trees."
        } else {
            "A session is already running in this worktree. Launching puts a second agent in the same working tree."
        })
    }

    pub(crate) fn branch(&self) -> &str {
        &self.branch.value
    }

    pub(crate) fn base(&self) -> &str {
        &self.base.value
    }

    /// The branch field's placeholder.
    pub(crate) fn branch_placeholder(&self, now: Instant) -> String {
        if !self.use_worktree {
            self.in_place_default()
        } else if self.suggestion_pending(now) {
            "Picking a branch name…".to_owned()
        } else {
            "Type a branch name".to_owned()
        }
    }

    /// Whether the remote could not be fetched.
    pub(crate) fn fetch_failed(&self) -> bool {
        self.refs.fetch_failed
    }

    /// Whether Spawn can go: a branch name or a picked worktree, no env row
    /// with a problem, and extra arguments that split. A folder spawn asks
    /// for neither of the first two.
    pub(crate) fn can_submit(&self) -> bool {
        let located = if !self.git_choices_shown() {
            true
        } else if self.pinning() {
            self.selected_option().is_some()
        } else {
            !self.branch.value.trim().is_empty()
        };
        located && self.env_valid() && !self.args_note().is_some_and(ArgsNote::blocks_spawn)
    }

    /// The focusable controls, in the order they are drawn.
    pub(crate) fn controls(&self) -> Vec<Control> {
        let mut ring = vec![Control::Close];
        if !self.locked {
            ring.push(Control::TargetField);
        }
        ring.extend(self.runtimes().into_iter().map(Control::Runtime));
        ring.extend(self.field_controls(SpawnPlacement::Main));
        if self.tab_lock.is_none() {
            if self.tabs.current.is_some() {
                ring.push(Control::OpenIn(OpenChoice::CurrentTab));
            }
            ring.push(Control::OpenIn(OpenChoice::NewTab));
            ring.extend(
                self.tabs
                    .others
                    .iter()
                    .map(|t| Control::OpenIn(OpenChoice::Tab(t.id.clone()))),
            );
        }
        ring.extend(self.worktree_controls());
        ring.extend(self.advanced_controls());
        ring.push(Control::Cancel);
        if self.can_submit() {
            ring.push(Control::Submit);
        }
        ring
    }

    /// The Advanced toggle, and while open its controls.
    fn advanced_controls(&self) -> Vec<Control> {
        let mut ring = vec![Control::AdvancedToggle];
        if !self.advanced.open {
            return ring;
        }
        ring.extend(self.field_controls(SpawnPlacement::Advanced));
        if self.args_shown() && self.args_supported() {
            ring.push(Control::Args);
        }
        for index in 0..self.advanced.env.len() {
            ring.extend(self.env_row_controls(index));
        }
        ring.push(Control::EnvAdd);
        ring
    }

    /// Env row `index`'s controls in Tab order: its key; its Replace button
    /// while it holds a saved secret, else its value, Show / Hide and Secret
    /// toggle where they show; its remove button.
    fn env_row_controls(&self, index: usize) -> Vec<Control> {
        let mut controls = vec![Control::EnvKey(index)];
        if self
            .advanced
            .env
            .get(index)
            .is_some_and(EnvRow::is_saved_secret)
        {
            controls.push(Control::EnvReplace(index));
        } else {
            controls.push(Control::EnvValue(index));
            if self.env_reveal_shown(index) {
                controls.push(Control::EnvReveal(index));
            }
            if self.env_secret_shown(index) {
                controls.push(Control::EnvSecret(index));
            }
        }
        controls.push(Control::EnvRemove(index));
        controls
    }

    /// The worktree and branch controls: a repo's checkbox leads, a
    /// workspace's branch field does.
    fn worktree_controls(&self) -> Vec<Control> {
        if !self.git_choices_shown() {
            return Vec::new();
        }
        let mut branch = Vec::new();
        if !self.pinning() {
            branch.push(Control::Branch);
            if self.use_worktree {
                branch.push(Control::Random);
            }
        }
        let mut worktree = vec![Control::UseWorktree];
        if self.use_worktree {
            worktree.push(Control::Mode(WorktreeMode::New));
            worktree.push(Control::Mode(WorktreeMode::Existing));
        }
        if self.pinning() {
            worktree.extend(
                self.existing
                    .options
                    .iter()
                    .map(|o| Control::Existing(o.key.clone())),
            );
        }
        let mut base = Vec::new();
        if self.base_shown() {
            base.push(Control::Base);
            if self.is_workspace() && self.preview_enabled() {
                base.push(Control::Preview);
            }
            if self.collision().is_some() {
                base.extend(ReuseChoice::ALL.map(Control::Reuse));
            }
        }
        if self.is_workspace() {
            branch.into_iter().chain(worktree).chain(base).collect()
        } else {
            worktree.into_iter().chain(branch).chain(base).collect()
        }
    }

    /// The focused control; one that is gone gives way to the first.
    pub(crate) fn focused(&self) -> Control {
        let ring = self.controls();
        if ring.contains(&self.focus) {
            self.focus.clone()
        } else {
            ring.into_iter().next().unwrap_or(Control::Close)
        }
    }

    pub(crate) fn set_focus(&mut self, control: Control) {
        self.focus = control;
    }

    /// Tab (`forward`) or Shift+Tab: the next or previous control, wrapping.
    pub(crate) fn move_focus(&mut self, forward: bool) {
        let ring = self.controls();
        let at = ring.iter().position(|c| *c == self.focus).unwrap_or(0);
        let len = ring.len();
        let next = if forward {
            (at + 1) % len
        } else {
            (at + len - 1) % len
        };
        if let Some(control) = ring.into_iter().nth(next) {
            self.focus = control;
        }
    }

    /// A click on `control`, or Space or Enter while it has the focus.
    pub(crate) fn press(
        &mut self,
        control: &Control,
        cache: &mut BranchCache,
        now: Instant,
    ) -> Outcome {
        self.focus = control.clone();
        let messages = match control {
            Control::Close | Control::Cancel => return Outcome::Close,
            Control::Submit => return self.submit(cache),
            Control::TargetField => {
                if !self.close_target_list() {
                    self.open_target_list();
                }
                Vec::new()
            }
            Control::Target(target) => self.pick_target(target, cache, now),
            Control::Runtime(runtime) => {
                self.select_runtime(runtime.clone());
                Vec::new()
            }
            Control::OpenIn(choice) => {
                self.open_in = choice.clone();
                Vec::new()
            }
            Control::UseWorktree => self.toggle_use_worktree(cache, now),
            Control::Mode(mode) => self.set_mode(*mode),
            Control::Existing(key) => {
                self.existing.selected = Some(key.clone());
                Vec::new()
            }
            Control::Random => self.random(cache, now),
            Control::Preview => self.preview.request().into_iter().collect(),
            Control::Reuse(choice) => {
                if self.collision().is_some() {
                    self.preview.choose(*choice);
                }
                Vec::new()
            }
            Control::Branch
            | Control::Base
            | Control::FieldText(_)
            | Control::Args
            | Control::EnvKey(_)
            | Control::EnvValue(_) => Vec::new(),
            Control::FieldChoice { .. }
            | Control::FieldToggle(_)
            | Control::FieldSuggestion { .. }
            | Control::AdvancedToggle
            | Control::EnvReveal(_)
            | Control::EnvSecret(_)
            | Control::EnvReplace(_)
            | Control::EnvRemove(_)
            | Control::EnvAdd => {
                self.press_option(control);
                Vec::new()
            }
        };
        Outcome::Stay(messages)
    }

    /// A press on an agent field's or an Advanced control.
    fn press_option(&mut self, control: &Control) {
        if matches!(
            control,
            Control::EnvAdd
                | Control::EnvRemove(_)
                | Control::EnvSecret(_)
                | Control::EnvReplace(_)
        ) {
            self.advanced.secrets_dropped = None;
        }
        match control {
            Control::FieldChoice { field, choice } => self.choose_option(field, choice),
            Control::FieldToggle(field) => self.toggle_option(field),
            Control::FieldSuggestion { field, value } => {
                self.set_option(field, OptionValue::Text(value.clone()));
            }
            Control::AdvancedToggle => {
                self.advanced.open = !self.advanced.open;
                self.advanced.chosen = true;
            }
            Control::EnvAdd => {
                self.advanced.env.push(EnvRow::default());
                self.focus = Control::EnvKey(self.advanced.env.len() - 1);
            }
            Control::EnvRemove(index) => {
                if *index < self.advanced.env.len() {
                    self.advanced.env.remove(*index);
                }
                self.env_list.close();
                self.env_list_row = None;
                self.focus = Control::EnvAdd;
            }
            Control::EnvSecret(index) => self.toggle_env_secret(*index),
            Control::EnvReveal(index) => {
                if let Some(row) = self.advanced.env.get_mut(*index) {
                    row.revealed = !row.revealed;
                }
            }
            Control::EnvReplace(index) => self.replace_env_secret(*index),
            _ => {}
        }
    }

    /// Random: forget the cached name and ask for another; the field keeps
    /// its value until the reply.
    fn random(&mut self, cache: &mut BranchCache, now: Instant) -> Vec<ClientMessage> {
        cache.remove(&self.target);
        self.branch.auto = true;
        self.request_suggestion(true, now).into_iter().collect()
    }

    /// Spawn, once: a picked worktree a session is running in asks first,
    /// unless the manager's share confirm already answered for it.
    pub(crate) fn submit(&mut self, cache: &mut BranchCache) -> Outcome {
        if self.submitted || !self.can_submit() {
            return Outcome::Stay(Vec::new());
        }
        if self.pinning()
            && !self.share_already_confirmed()
            && self
                .selected_option()
                .is_some_and(ExistingOption::is_active)
        {
            self.share = Some(ShareButton::Cancel);
            return Outcome::ConfirmShare;
        }
        self.send(cache)
    }

    /// Whether the manager's share confirm already answered for the picked
    /// worktree: only the pin it launched into, not one picked here.
    fn share_already_confirmed(&self) -> bool {
        self.share_confirmed
            && self
                .existing
                .selected
                .as_deref()
                .zip(self.existing.pinned.as_ref())
                .is_some_and(|(key, pin)| same_key(key, &pin.key))
    }

    fn send(&mut self, cache: &mut BranchCache) -> Outcome {
        self.submitted = true;
        cache.remove(&self.target);
        let (request, open_in, default_change) = self.build_request();
        Outcome::Spawn(Box::new(Submission {
            request,
            open_in,
            default_change,
        }))
    }

    /// Lets a refused spawn be submitted again: only the once-only guard
    /// clears, and every field keeps what it holds.
    pub(crate) fn reopen_submit(&mut self) {
        self.submitted = false;
    }

    /// The "Share this worktree?" confirm's focused button, while open.
    pub(crate) fn share_confirm(&self) -> Option<ShareButton> {
        self.share
    }

    pub(crate) fn toggle_share_focus(&mut self) {
        self.share = self.share.map(|button| match button {
            ShareButton::Cancel => ShareButton::Launch,
            ShareButton::Launch => ShareButton::Cancel,
        });
    }

    /// The confirm's answer: Launch anyway spawns, Cancel returns to the
    /// form.
    pub(crate) fn answer_share(&mut self, button: ShareButton, cache: &mut BranchCache) -> Outcome {
        if self.share.take().is_none() {
            return Outcome::Stay(Vec::new());
        }
        match button {
            ShareButton::Launch => self.send(cache),
            ShareButton::Cancel => Outcome::Stay(Vec::new()),
        }
    }

    /// The spawn the form describes, where it opens, and the worktree
    /// default to save when the checkbox differs from it.
    pub(crate) fn build_request(&self) -> (SpawnRequest, OpenIn, Option<ClientMessage>) {
        let mode = if self.plain_shell() {
            SessionMode::PlainShell
        } else {
            SessionMode::Interactive
        };
        let agent = self.agent_selection();
        let bypasses = agent.as_ref().is_some_and(|selection| {
            crate::agent_options::descriptor_for(&self.agents, &selection.agent)
                .is_some_and(|descriptor| descriptor.bypasses(&selection.options))
        });
        let request = SpawnRequest {
            label: None,
            target: self.spawn_target(),
            mode,
            initial_prompt: None,
            dangerously_skip_permissions: bypasses,
            agent,
            extra_args: self.extra_args(),
            extra_env: self.extra_env(),
            secret_env_keys: self.secret_env_keys(),
            prompt_injector: None,
            request_id: None,
            resume_conversation: None,
        };
        (request, self.placement(), self.worktree_default_change())
    }

    /// The agent and the options it sends; `None` for a plain shell.
    fn agent_selection(&self) -> Option<AgentSelection> {
        let Runtime::Agent(agent) = self.runtime() else {
            return None;
        };
        let options = self.options.get(&agent)?.options.wire_values();
        Some(AgentSelection { agent, options })
    }

    /// The env rows with a key, in order: the key trimmed, the value as
    /// typed.
    fn extra_env(&self) -> Vec<(String, String)> {
        self.advanced
            .env
            .iter()
            .filter(|row| !row.key.trim().is_empty())
            .map(|row| (row.key.trim().to_owned(), row.value.clone()))
            .collect()
    }

    fn spawn_target(&self) -> SpawnTarget {
        let plain = self.plain_single_target();
        let pick = self.selected_option().filter(|_| self.pinning() && !plain);
        let branch_name = if plain {
            String::new()
        } else {
            pick.map_or_else(
                || self.branch.value.trim().to_owned(),
                |o| o.branch_name.clone(),
            )
        };
        let use_worktree = self.use_worktree && !plain;
        let base = self.base.value.trim();
        let base_branch =
            (use_worktree && pick.is_none() && !base.is_empty()).then(|| base.to_owned());
        match &self.target {
            Target::Repo { id, .. } => SpawnTarget::Single {
                repo_id: id.clone(),
                branch_name,
                base_branch,
                use_worktree,
                checkout_strategy: None,
                worktree_reuse: self.reuse_policy(),
                existing_worktree: pick.and_then(|o| match &o.pin {
                    Pin::Worktree(path) => Some(path.clone()),
                    Pin::Group(_) => None,
                }),
            },
            Target::Workspace { id, .. } => SpawnTarget::Workspace {
                workspace_id: id.clone(),
                branch_name,
                base_branch,
                use_worktree,
                worktree_reuse: self.reuse_policy(),
                existing_worktrees: pick
                    .and_then(|o| match &o.pin {
                        Pin::Group(members) => Some(members.clone()),
                        Pin::Worktree(_) => None,
                    })
                    .unwrap_or_default(),
            },
        }
    }

    /// The collision choice while a collision shows, else Reuse.
    fn reuse_policy(&self) -> WorktreeReusePolicy {
        if self.collision().is_some() {
            self.preview.policy()
        } else {
            WorktreeReusePolicy::Reuse
        }
    }

    fn placement(&self) -> OpenIn {
        match &self.open_in {
            OpenChoice::CurrentTab => current_tab_open_in(&self.tabs),
            OpenChoice::NewTab => OpenIn::NewTab,
            OpenChoice::Tab(id) => OpenIn::Tab(id.clone()),
        }
    }

    fn worktree_default_change(&self) -> Option<ClientMessage> {
        // Only the user's own change to the checkbox is saved, never what
        // the target's default or a duplicate's prefill set.
        if !self.worktree_chosen {
            return None;
        }
        let value = self.use_worktree;
        // A pin turned the worktree on; the user did not choose it.
        if value && self.existing.pinned.is_some() {
            return None;
        }
        match &self.target {
            Target::Repo { id, .. } => self
                .repo(id)
                .filter(|r| r.default_use_worktree != value)
                .map(|r| ClientMessage::SetRepoWorktreeDefault {
                    repo_id: r.id.clone(),
                    value,
                }),
            Target::Workspace { id, .. } => self
                .workspace(id)
                .filter(|w| w.default_use_worktree != value)
                .map(|w| ClientMessage::SetWorkspaceWorktreeDefault {
                    workspace_id: w.id.clone(),
                    value,
                }),
        }
    }
}

/// The dialog's first target: the `preselected` target while its host is
/// online and still registers it, else the focused session's repo or
/// workspace on the focused pane's own host, else This PC's first
/// workspace, else its first repo, else the first target of the other hosts
/// in order.
pub(crate) fn initial_target(
    preselected: Option<&Target>,
    focused: Option<(&HostKey, &SessionSnapshot)>,
    hosts: &[HostInputs],
) -> Option<Target> {
    let registered = preselected.filter(|target| {
        online_host_in(hosts, target.host()).is_some_and(|inputs| match target {
            Target::Repo { id, .. } => inputs.repos.iter().any(|r| &r.id == id),
            Target::Workspace { id, .. } => inputs.workspaces.iter().any(|w| &w.id == id),
        })
    });
    if let Some(target) = registered {
        return Some(target.clone());
    }
    let from_session = focused.and_then(|(host, session)| {
        let inputs = online_host_in(hosts, host)?;
        if let Some(id) = session
            .workspace_id
            .as_deref()
            .filter(|id| inputs.workspaces.iter().any(|w| w.id == *id))
        {
            return Some(Target::workspace(host, id));
        }
        let repo_id = &session.members.first()?.repo_id;
        let registered = inputs.repos.iter().any(|r| &r.id == repo_id);
        registered.then(|| Target::repo(host, repo_id))
    });
    from_session
        .or_else(|| host_in(hosts, &HostKey::Local).and_then(HostInputs::first_target))
        .or_else(|| hosts.iter().find_map(HostInputs::first_target))
}

/// `field`'s controls in Tab order: each choice, the toggle, or the text
/// field and its suggestions; none for a kind this client does not know.
fn controls_of(field: &FieldView) -> Vec<Control> {
    match &field.editor {
        FieldEditor::Toggle => vec![Control::FieldToggle(field.id.clone())],
        FieldEditor::Choice { choices, .. } => choices
            .iter()
            .map(|choice| Control::FieldChoice {
                field: field.id.clone(),
                choice: choice.selector.clone(),
            })
            .collect(),
        FieldEditor::Text { .. } => vec![Control::FieldText(field.id.clone())],
        FieldEditor::Model { suggestions, .. } => [Control::FieldText(field.id.clone())]
            .into_iter()
            .chain(suggestions.iter().map(|value| Control::FieldSuggestion {
                field: field.id.clone(),
                value: value.clone(),
            }))
            .collect(),
        FieldEditor::Unknown => Vec::new(),
    }
}

fn is_plain_shell(config: Option<&SpawnConfig>) -> bool {
    config.is_some_and(|c| c.mode == SessionMode::PlainShell)
}

/// Where a spawn asked for the current tab opens: the tab on screen when it
/// can hold panes, else a tab of its own.
pub(crate) fn current_tab_open_in(tabs: &TabChoices) -> OpenIn {
    match &tabs.current {
        Some(current) => OpenIn::CurrentTab(current.id.clone()),
        None => OpenIn::NewTab,
    }
}

/// `origin/<default>` when the remote carries the local default (another
/// remote's copy when only that one does), else the local default.
pub(crate) fn prefer_remote_base(local_default: &str, remote_branches: &[String]) -> String {
    let candidates: Vec<&String> = remote_branches
        .iter()
        .filter(|r| r.split_once('/').map_or(r.as_str(), |(_, rest)| rest) == local_default)
        .collect();
    candidates
        .iter()
        .find(|r| r.starts_with("origin/"))
        .or_else(|| candidates.first())
        .map_or_else(|| local_default.to_owned(), |r| (*r).clone())
}

/// A label for a worktree whose branch is unknown: the group directory
/// without its `wt.` prefix, else the directory's name.
fn branch_from_worktree_path(path: &str) -> String {
    let leaf = path
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .unwrap_or_default();
    match leaf.strip_prefix("wt.") {
        Some(rest) => rest.to_owned(),
        None if leaf.is_empty() => "worktree".to_owned(),
        None => leaf.to_owned(),
    }
}

/// Branch label for an unnamed worktree in one of the daemon's groups: the
/// nearest `wt.<branch>` folder at or above `group_path` (a group folder is
/// `wt.<branch>/<name>`, or `wt.<branch>` itself in older layouts), else
/// the same label as [`branch_from_worktree_path`].
fn branch_from_group_path(group_path: &str) -> String {
    group_path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .rev()
        .find_map(|part| part.strip_prefix("wt."))
        .map_or_else(|| branch_from_worktree_path(group_path), str::to_owned)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a size shown to one decimal place"
)]
pub(crate) fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 {
        return format!("{kb:.1} KB");
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format!("{mb:.1} MB");
    }
    format!("{:.2} GB", mb / 1024.0)
}

pub(crate) fn human_relative_time(now_unix: i64, then_unix: i64) -> String {
    let delta = now_unix - then_unix;
    if delta < 60 {
        "just now".to_owned()
    } else if delta < 3600 {
        format!("{}m ago", delta / 60)
    } else if delta < 86400 {
        format!("{}h ago", delta / 3600)
    } else {
        format!("{}d ago", delta / 86400)
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect and panic; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wire(msg: &ClientMessage) -> serde_json::Value {
        serde_json::to_value(msg).expect("a message encodes")
    }

    fn has(sent: &[ClientMessage], msg: &ClientMessage) -> bool {
        sent.iter().any(|m| wire(m) == wire(msg))
    }

    fn same(sent: &[ClientMessage], expected: &[ClientMessage]) -> bool {
        sent.iter().map(wire).eq(expected.iter().map(wire))
    }

    fn repo(id: &str) -> RepoEntry {
        serde_json::from_value(json!({ "id": id, "name": id, "path": format!("C:/{id}") }))
            .expect("repo fixture")
    }

    fn workspace(id: &str, members: &[&str]) -> WorkspaceEntry {
        serde_json::from_value(json!({ "id": id, "name": id, "member_repo_ids": members }))
            .expect("workspace fixture")
    }

    fn config(kind: &str, mode: &str) -> SpawnConfig {
        serde_json::from_value(json!({
            "target": { "kind": "standalone" },
            "mode": mode,
            "dangerously_skip_permissions": false,
            "agent": (mode != "plain_shell").then(|| json!({ "agent": kind, "options": {} })),
        }))
        .expect("spawn config fixture")
    }

    fn claude_id() -> AgentId {
        AgentId("claude".to_owned())
    }

    fn text(value: &str) -> OptionValue {
        OptionValue::Text(value.to_owned())
    }

    /// The text option `id` that `request` carries.
    fn option_of(request: &SpawnRequest, id: &str) -> Option<String> {
        match request.agent.as_ref()?.options.get(id)? {
            OptionValue::Text(value) => Some(value.clone()),
            _ => None,
        }
    }

    /// The Claude permission mode `request` carries.
    fn mode_of(request: &SpawnRequest) -> Option<String> {
        option_of(request, "permission_mode")
    }

    /// The Claude model `request` carries.
    fn model_of(request: &SpawnRequest) -> Option<String> {
        option_of(request, "model")
    }

    /// The control of choice `choice` (its selector part) of field `field`.
    fn choice(field: &str, choice: &str) -> Control {
        Control::FieldChoice {
            field: field.to_owned(),
            choice: choice.to_owned(),
        }
    }

    /// Claude's Settings values `pairs`.
    fn claude_settings(pairs: &[(&str, &str)]) -> BTreeMap<AgentId, OptionValues> {
        BTreeMap::from([(
            claude_id(),
            pairs
                .iter()
                .map(|(id, value)| ((*id).to_owned(), text(value)))
                .collect(),
        )])
    }

    fn session_in(repo_id: Option<&str>, workspace_id: Option<&str>) -> SessionSnapshot {
        let members: Vec<_> = repo_id
            .map(|id| json!({ "repo_id": id, "repo_name": id, "branch": "main", "worktree_path": "" }))
            .into_iter()
            .collect();
        serde_json::from_value(json!({
            "id": "s1", "label": "s1", "kind": "single", "members": members,
            "workspace_id": workspace_id, "status": "idle", "mode": "interactive",
            "started_at": "2026-01-01T00:00:00Z", "exit_code": null,
            "metrics": { "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "last_activity_at": null },
            "recent_actions": [], "agent": "claude",
        }))
        .expect("session fixture")
    }

    fn tabs(current: Option<&str>, others: &[&str]) -> TabChoices {
        let choice = |id: &str| TabChoice {
            id: id.to_owned(),
            name: format!("{id} name"),
        };
        TabChoices {
            current: current.map(choice),
            others: others.iter().map(|id| choice(id)).collect(),
        }
    }

    struct Setup {
        repos: Vec<RepoEntry>,
        workspaces: Vec<WorkspaceEntry>,
        focused: Option<SessionSnapshot>,
        tabs: TabChoices,
        agents: Vec<AgentDescriptor>,
        agent_settings: BTreeMap<AgentId, OptionValues>,
        lock: Option<Lock>,
        /// The hosts connected beside This PC.
        others: Vec<HostInputs>,
    }

    /// This PC holding `repos` and `workspaces`, with every agent and no
    /// Settings values.
    fn this_pc(repos: Vec<RepoEntry>, workspaces: Vec<WorkspaceEntry>) -> HostInputs {
        HostInputs {
            host: HostKey::Local,
            label: "This PC".to_owned(),
            repos,
            workspaces,
            agents: agent_registry::descriptors(),
            agent_settings: BTreeMap::new(),
            offline: false,
            extra_args: true,
        }
    }

    impl Setup {
        fn repos(repos: Vec<RepoEntry>) -> Self {
            Self {
                repos,
                workspaces: Vec::new(),
                focused: None,
                tabs: tabs(Some("t1"), &[]),
                agents: agent_registry::descriptors(),
                agent_settings: BTreeMap::new(),
                lock: None,
                others: Vec::new(),
            }
        }

        /// This PC's inputs, then the other hosts'.
        fn hosts(&self) -> Vec<HostInputs> {
            let local = HostInputs {
                host: HostKey::Local,
                label: "This PC".to_owned(),
                repos: self.repos.clone(),
                workspaces: self.workspaces.clone(),
                agents: self.agents.clone(),
                agent_settings: self.agent_settings.clone(),
                offline: false,
                extra_args: true,
            };
            std::iter::once(local)
                .chain(self.others.iter().cloned())
                .collect()
        }

        /// The agents' Settings values the dialog opens over.
        fn settings(mut self, settings: BTreeMap<AgentId, OptionValues>) -> Self {
            self.agent_settings = settings;
            self
        }

        fn open(&self, cache: &mut BranchCache) -> (SpawnForm, Vec<ClientMessage>) {
            SpawnForm::open(
                FormInputs {
                    hosts: self.hosts(),
                    focused: self.focused.as_ref().map(|s| (HostKey::Local, s)),
                    tabs: self.tabs.clone(),
                    lock: self.lock.clone(),
                    preselected: None,
                },
                cache,
                Instant::now(),
            )
            .expect("something to spawn into")
        }
    }

    fn open_repo(repo: RepoEntry) -> SpawnForm {
        Setup::repos(vec![repo]).open(&mut BranchCache::default()).0
    }

    /// `repo(id)` as a folder that is not a git repository.
    fn plain(id: &str) -> RepoEntry {
        RepoEntry {
            is_git: false,
            ..repo(id)
        }
    }

    #[test]
    fn a_git_repo_shows_the_worktree_and_branch_choices() {
        assert!(open_repo(repo("r1")).git_choices_shown());
    }

    #[test]
    fn a_folder_hides_the_worktree_and_branch_choices() {
        assert!(!open_repo(plain("r3")).git_choices_shown());
    }

    #[test]
    fn a_repo_the_host_does_not_list_keeps_the_choices() {
        let mut form = open_repo(repo("r1"));
        form.hosts[0].repos.clear();
        assert!(form.git_choices_shown(), "nothing says it is a folder");
    }

    #[test]
    fn a_workspace_shows_the_choices_while_one_member_is_git() {
        let setup = Setup {
            repos: vec![plain("r3"), repo("r1")],
            workspaces: vec![workspace("w1", &["r3", "r1"]), workspace("w2", &["r3"])],
            focused: Some(session_in(Some("r3"), Some("w1"))),
            ..Setup::repos(Vec::new())
        };
        let mut cache = BranchCache::default();
        let (mut form, _) = setup.open(&mut cache);
        assert!(form.git_choices_shown(), "r1 is a git member");
        assert_eq!(
            form.defaults_repo().map(|r| r.id.clone()),
            Some("r1".to_owned()),
            "the first git member seeds the branch fields"
        );

        form.load_target(
            Target::workspace(&HostKey::Local, "w2"),
            &mut cache,
            Instant::now(),
        );
        assert!(!form.git_choices_shown(), "no member is a git repo");
    }

    #[test]
    fn a_folder_spawn_needs_no_branch_name() {
        let folder = open_repo(plain("r3"));
        assert_eq!(folder.branch(), "", "no branch is seeded for a folder");
        assert!(folder.can_submit(), "Spawn can go without one");

        let git = open_repo(repo("r1"));
        assert_eq!(git.branch(), "", "a git repo waits for its suggestion");
        assert!(!git.can_submit(), "and Spawn waits with it");
    }

    fn press(form: &mut SpawnForm, control: &Control) -> Outcome {
        form.press(control, &mut BranchCache::default(), Instant::now())
    }

    fn branches(
        repo_id: &str,
        current: Option<&str>,
        local: &[&str],
        remote: &[&str],
    ) -> DaemonMessage {
        DaemonMessage::Branches {
            repo_id: repo_id.to_owned(),
            branches: local.iter().map(|b| (*b).to_owned()).collect(),
            current: current.map(str::to_owned),
            remote_branches: remote.iter().map(|b| (*b).to_owned()).collect(),
        }
    }

    fn submission(outcome: Outcome) -> Submission {
        match outcome {
            Outcome::Spawn(submission) => *submission,
            other => panic!("expected a spawn, got {other:?}"),
        }
    }

    #[test]
    fn a_refused_spawn_can_be_submitted_again() {
        let mut form = open_repo(repo("r1"));
        form.edit_branch("feat", &mut BranchCache::default());
        submission(press(&mut form, &Control::Submit));
        assert!(
            matches!(press(&mut form, &Control::Submit), Outcome::Stay(sent) if sent.is_empty()),
            "a spawn goes once"
        );

        form.reopen_submit();

        let again = submission(press(&mut form, &Control::Submit));
        assert!(
            matches!(&again.request.target, SpawnTarget::Single { branch_name, .. } if branch_name == "feat"),
            "the fields kept what they held"
        );
    }

    fn worktree(path: &str, branch: &str, status: RootWorktreeStatus) -> WorktreeInfo {
        WorktreeInfo {
            branch: branch.to_owned(),
            path: path.to_owned(),
            status,
            group_path: None,
            size_bytes: None,
            last_modified_unix: None,
        }
    }

    #[test]
    fn initial_target_is_focused_panes_repo() {
        let repos = vec![repo("r1"), repo("r2")];
        let workspaces = vec![workspace("w1", &["r1", "r2"])];
        let hosts = [this_pc(repos, workspaces)];
        let focused = session_in(Some("r2"), None);
        assert_eq!(
            initial_target(None, Some((&HostKey::Local, &focused)), &hosts),
            Some(Target::repo(&HostKey::Local, "r2"))
        );
        let in_workspace = session_in(Some("r1"), Some("w1"));
        assert_eq!(
            initial_target(None, Some((&HostKey::Local, &in_workspace)), &hosts),
            Some(Target::workspace(&HostKey::Local, "w1")),
            "a workspace session preselects its workspace"
        );
    }

    #[test]
    fn initial_target_falls_back_to_first_workspace_then_repo() {
        let repos = vec![repo("r1"), repo("r2")];
        let workspaces = vec![workspace("w1", &["r1"]), workspace("w2", &["r2"])];
        let stranger = session_in(Some("gone"), None);
        assert_eq!(
            initial_target(
                None,
                Some((&HostKey::Local, &stranger)),
                &[this_pc(repos.clone(), workspaces)]
            ),
            Some(Target::workspace(&HostKey::Local, "w1")),
            "an unregistered repo falls back"
        );
        assert_eq!(
            initial_target(None, None, &[this_pc(repos, Vec::new())]),
            Some(Target::repo(&HostKey::Local, "r1"))
        );
        assert_eq!(
            initial_target(None, None, &[this_pc(Vec::new(), Vec::new())]),
            None
        );
    }

    #[test]
    fn a_preselected_target_wins_over_the_focused_session() {
        let hosts = [
            this_pc(vec![repo("r1"), repo("r2")], vec![workspace("w1", &["r1"])]),
            box_inputs(&["r9"], agent_registry::descriptors(), BTreeMap::new()),
        ];
        let focused = session_in(Some("r1"), None);
        let focused = Some((&HostKey::Local, &focused));
        for preselected in [
            Target::repo(&HostKey::Local, "r2"),
            Target::workspace(&HostKey::Local, "w1"),
            Target::repo(&box_host(), "r9"),
        ] {
            assert_eq!(
                initial_target(Some(&preselected), focused, &hosts),
                Some(preselected.clone())
            );
        }
        assert_eq!(
            initial_target(None, focused, &hosts),
            Some(Target::repo(&HostKey::Local, "r1")),
            "with no preselection, the focused session's repo"
        );
    }

    #[test]
    fn an_offline_or_unregistered_preselection_falls_back() {
        let mut offline = box_inputs(&["r9"], agent_registry::descriptors(), BTreeMap::new());
        offline.offline = true;
        let hosts = [this_pc(vec![repo("r1")], Vec::new()), offline];
        let focused = session_in(Some("r1"), None);
        let focused = Some((&HostKey::Local, &focused));
        let today = Some(Target::repo(&HostKey::Local, "r1"));
        for preselected in [
            Target::repo(&box_host(), "r9"),
            Target::repo(&HostKey::Local, "gone"),
            Target::workspace(&HostKey::Local, "gone"),
        ] {
            assert_eq!(
                initial_target(Some(&preselected), focused, &hosts),
                today,
                "{preselected:?} falls back to today's order"
            );
        }
    }

    #[test]
    fn a_lock_ignores_the_preselection() {
        let hosts = [this_pc(vec![repo("r1"), repo("r2")], Vec::new())];
        let preselected = Target::repo(&HostKey::Local, "r2");
        let pinned = Lock::for_target(Target::repo(&HostKey::Local, "r1"));
        let opened = opening_lock(Some(&preselected), None, &hosts, Some(pinned));
        assert_eq!(
            opened.map(|(target, ..)| target),
            Some(Target::repo(&HostKey::Local, "r1")),
            "a target lock wins"
        );
        let tab = Lock::for_tab("t1".to_owned());
        let opened = opening_lock(Some(&preselected), None, &hosts, Some(tab));
        assert_eq!(
            opened.map(|(target, ..)| target),
            Some(Target::repo(&HostKey::Local, "r1")),
            "a tab lock opens on today's order"
        );
        let opened = opening_lock(Some(&preselected), None, &hosts, None);
        assert_eq!(opened.map(|(target, ..)| target), Some(preselected));
    }

    /// The remote host the multi-host cases connect beside This PC.
    fn box_host() -> HostKey {
        HostKey::Remote("box".to_owned())
    }

    /// The remote host holding `repos`, listing `agents`, with Settings
    /// values `settings`.
    fn box_inputs(
        repos: &[&str],
        agents: Vec<AgentDescriptor>,
        settings: BTreeMap<AgentId, OptionValues>,
    ) -> HostInputs {
        HostInputs {
            host: box_host(),
            label: "box".to_owned(),
            repos: repos.iter().map(|id| repo(id)).collect(),
            workspaces: Vec::new(),
            agents,
            agent_settings: settings,
            offline: false,
            extra_args: true,
        }
    }

    #[test]
    fn initial_target_follows_the_focused_panes_host() {
        let hosts = [
            this_pc(vec![repo("r1")], Vec::new()),
            box_inputs(&["r1"], agent_registry::descriptors(), BTreeMap::new()),
        ];
        let focused = session_in(Some("r1"), None);
        assert_eq!(
            initial_target(None, Some((&box_host(), &focused)), &hosts),
            Some(Target::repo(&box_host(), "r1")),
            "the remote pane's repo, on the remote host, though This PC holds the same id"
        );
        assert_eq!(
            initial_target(None, Some((&HostKey::Local, &focused)), &hosts),
            Some(Target::repo(&HostKey::Local, "r1"))
        );
        let only_remote = [
            this_pc(Vec::new(), Vec::new()),
            box_inputs(&["r9"], agent_registry::descriptors(), BTreeMap::new()),
        ];
        assert_eq!(
            initial_target(None, None, &only_remote),
            Some(Target::repo(&box_host(), "r9")),
            "with no repo on This PC, the first target of another host"
        );
    }

    #[test]
    fn two_hosts_holding_one_repo_id_give_two_targets_and_two_cache_entries() {
        let mut setup = Setup::repos(vec![repo("r1")]);
        setup.others = vec![box_inputs(
            &["r1"],
            agent_registry::descriptors(),
            BTreeMap::new(),
        )];
        let (form, _) = setup.open(&mut BranchCache::default());
        let (local, remote) = (
            Target::repo(&HostKey::Local, "r1"),
            Target::repo(&box_host(), "r1"),
        );
        assert_eq!(form.targets(), [local.clone(), remote.clone()]);
        assert_ne!(
            Control::Target(local.clone()).selector(),
            Control::Target(remote.clone()).selector(),
            "each picker button has its own selector"
        );
        assert_eq!(form.target_label(&local), "[REPO]  r1");
        assert_eq!(
            form.target_label(&remote),
            "[REPO]  r1",
            "the group's header names the host"
        );
        let mut cache = BranchCache::default();
        cache.insert(local.clone(), "here".to_owned());
        cache.insert(remote.clone(), "there".to_owned());
        assert_eq!(cache.get(&local), Some("here"));
        assert_eq!(cache.get(&remote), Some("there"));
    }

    #[test]
    fn a_branches_reply_from_another_host_is_ignored() {
        let mut setup = Setup::repos(vec![repo("r1")]);
        setup.others = vec![box_inputs(
            &["r1"],
            agent_registry::descriptors(),
            BTreeMap::new(),
        )];
        let (mut form, _) = setup.open(&mut BranchCache::default());
        assert_eq!(form.host(), &HostKey::Local);
        let reply = branches("r1", Some("feature"), &["feature"], &[]);
        assert!(
            form.on_message(&box_host(), &reply).is_none(),
            "the remote host's r1 is not the dialog's r1"
        );
        assert_eq!(form.current_branch(), None);
        assert!(form.on_message(&HostKey::Local, &reply).is_some());
        assert_eq!(form.current_branch(), Some("feature"));
    }

    #[test]
    fn moving_the_target_to_another_host_takes_its_agents_and_drops_secret_rows() {
        let mut box_agent = agent_registry::descriptors()
            .into_iter()
            .next()
            .expect("the registry lists an agent");
        box_agent.id = AgentId("box-agent".to_owned());
        let remote_agents = vec![box_agent];
        let mut setup =
            Setup::repos(vec![repo("r1")]).settings(claude_settings(&[("model", "here-model")]));
        setup.others = vec![box_inputs(&["r2"], remote_agents.clone(), BTreeMap::new())];
        let (mut form, _) = setup.open(&mut BranchCache::default());
        press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
        press(&mut form, &Control::EnvAdd);
        form.edit_env_key(0, "PLAIN");
        form.edit_env_value(0, "1");
        press(&mut form, &Control::EnvAdd);
        form.edit_env_key(1, "TOKEN");
        form.edit_env_value(1, "${secret:0123456789abcdef0123456789abcdef}");
        assert_eq!(form.env_section_note(), None);

        press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));

        assert_eq!(form.host(), &box_host());
        let runtimes: Vec<Runtime> = remote_agents
            .iter()
            .map(|d| Runtime::Agent(d.id.clone()))
            .chain([Runtime::PlainShell])
            .collect();
        assert_eq!(form.runtimes(), runtimes, "the remote host's agents");
        assert_eq!(
            form.runtime(),
            Runtime::Agent(remote_agents[0].id.clone()),
            "an agent the remote host does not list falls back to its first"
        );
        let rows: Vec<(&str, &str)> = form
            .env_rows()
            .iter()
            .map(|row| (row.key.as_str(), row.value.as_str()))
            .collect();
        assert_eq!(rows, [("PLAIN", "1")], "the plain row stays");
        assert_eq!(
            form.env_section_note(),
            Some("Secret rows were removed: they are sealed on This PC.")
        );
        form.edit_env_value(0, "2");
        assert_eq!(form.env_section_note(), None, "gone after the next edit");

        press(&mut form, &Control::EnvAdd);
        form.edit_env_key(1, "TOKEN");
        form.edit_env_value(1, "${secret:0123456789abcdef0123456789abcdef}");
        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r1")),
        );

        assert_eq!(form.host(), &HostKey::Local);
        assert_eq!(
            form.env_section_note(),
            Some("Secret rows were removed: they are sealed on box."),
            "the note names the host the rows were sealed on"
        );
    }

    #[test]
    fn a_known_hosts_registry_refreshes_its_agents() {
        let mut box_agent = agent_registry::descriptors()
            .into_iter()
            .next()
            .expect("the registry lists an agent");
        box_agent.id = AgentId("box-agent".to_owned());
        let remote_agents = vec![box_agent];
        let remote_runtimes: Vec<Runtime> = remote_agents
            .iter()
            .map(|d| Runtime::Agent(d.id.clone()))
            .chain([Runtime::PlainShell])
            .collect();
        let mut setup = Setup::repos(vec![repo("r1")]);
        setup.others = vec![box_inputs(&["r2"], Vec::new(), BTreeMap::new())];
        let (mut form, _) = setup.open(&mut BranchCache::default());
        press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));
        assert_eq!(
            form.runtimes(),
            [Runtime::PlainShell],
            "the host listed none when the dialog opened"
        );

        let cache = &mut BranchCache::default();
        form.set_registry(
            box_inputs(&["r2"], remote_agents.clone(), BTreeMap::new()),
            cache,
            Instant::now(),
        )
        .expect("the target stays, so the dialog stays");
        assert_eq!(
            form.runtimes(),
            remote_runtimes,
            "the target's own host lists its agents now"
        );

        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r1")),
        );
        form.set_registry(
            box_inputs(&["r2"], Vec::new(), BTreeMap::new()),
            cache,
            Instant::now(),
        )
        .expect("the target stays, so the dialog stays");
        press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));
        assert_eq!(
            form.runtimes(),
            [Runtime::PlainShell],
            "the other host's refresh took its agents away"
        );

        form.set_registry(
            box_inputs(&["r2"], remote_agents.clone(), BTreeMap::new()),
            cache,
            Instant::now(),
        )
        .expect("the target stays, so the dialog stays");
        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r1")),
        );
        press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));
        assert_eq!(
            form.runtimes(),
            remote_runtimes,
            "a host that reconnects while it is not the target lists its agents once picked"
        );
    }

    #[test]
    fn set_offline_flips_only_the_flag() {
        let mut setup = Setup::repos(vec![repo("r1")]);
        setup.others = vec![box_inputs(&["r2"], Vec::new(), BTreeMap::new())];
        let (mut form, _) = setup.open(&mut BranchCache::default());
        press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));
        let target = form.target().clone();
        let slots = form.hosts.len();
        let agents = form.hosts[1].agents.clone();

        assert!(form.set_offline(&box_host(), true), "the flag changed");
        assert!(form.hosts[1].offline, "the host is marked offline");
        assert!(
            !form.set_offline(&box_host(), true),
            "a host already offline changes nothing"
        );
        assert_eq!(form.hosts.len(), slots, "no slot is added");
        assert_eq!(form.target(), &target, "the target stays");
        assert_eq!(form.hosts[1].agents, agents, "the host's agents stay");

        assert!(
            !form.set_offline(&HostKey::Remote("other".to_owned()), true),
            "an unknown host changes nothing"
        );
        assert_eq!(form.hosts.len(), slots, "and adds no slot");
        assert!(
            form.hosts
                .iter()
                .all(|h| h.host != HostKey::Remote("other".to_owned())),
            "the unknown host is still not listed"
        );
        assert!(
            form.set_offline(&box_host(), false),
            "and the flag flips back"
        );
    }

    #[test]
    fn a_refreshed_agent_can_be_spawned() {
        let mut box_agent = agent_registry::descriptors()
            .into_iter()
            .next()
            .expect("the registry lists an agent");
        box_agent.id = AgentId("box-agent".to_owned());
        let remote_agents = vec![box_agent];
        let agent_id = AgentId("box-agent".to_owned());
        let mut setup = Setup::repos(vec![repo("r1")]);
        setup.others = vec![box_inputs(&["r2"], Vec::new(), BTreeMap::new())];
        let (mut form, _) = setup.open(&mut BranchCache::default());
        press(&mut form, &Control::Target(Target::repo(&box_host(), "r2")));
        assert_eq!(form.runtime(), Runtime::PlainShell, "the host lists none");

        form.set_registry(
            box_inputs(&["r2"], remote_agents, BTreeMap::new()),
            &mut BranchCache::default(),
            Instant::now(),
        )
        .expect("the target stays, so the dialog stays");

        assert_eq!(
            form.runtime(),
            Runtime::Agent(agent_id.clone()),
            "an untouched runtime takes the first agent the host now lists"
        );
        assert!(
            !form.option_fields().is_empty(),
            "the agent's fields are listed"
        );
        assert_eq!(
            form.build_request()
                .0
                .agent
                .map(|selection| selection.agent),
            Some(agent_id.clone()),
            "the spawn names the agent"
        );

        press(
            &mut form,
            &Control::Runtime(Runtime::Agent(agent_id.clone())),
        );
        form.set_registry(
            box_inputs(&["r2"], Vec::new(), BTreeMap::new()),
            &mut BranchCache::default(),
            Instant::now(),
        )
        .expect("the target stays, so the dialog stays");
        assert_eq!(
            form.runtime(),
            Runtime::PlainShell,
            "a chosen agent the host no longer lists is not left chosen"
        );
    }

    #[test]
    fn runtime_defaults_to_last_spawn_then_last_agent_then_claude() {
        let mut from_config = repo("r1");
        from_config.last_spawn_config = Some(config("claude", "plain_shell"));
        from_config.last_agent = Some(claude_id());
        assert_eq!(open_repo(from_config).runtime(), Runtime::PlainShell);

        let mut from_agent = repo("r1");
        from_agent.last_agent = Some(claude_id());
        assert_eq!(open_repo(from_agent).runtime(), Runtime::Agent(claude_id()));
        assert_eq!(open_repo(repo("r1")).runtime(), Runtime::Agent(claude_id()));

        let mut shell = repo("r1");
        shell.last_spawn_config = Some(config("claude", "plain_shell"));
        assert_eq!(open_repo(shell).runtime(), Runtime::PlainShell);
        let mut headless = repo("r1");
        headless.last_spawn_config = Some(config("claude", "headless"));
        assert_eq!(
            open_repo(headless).runtime(),
            Runtime::Agent(claude_id()),
            "a stored headless config seeds an interactive agent"
        );
    }

    #[test]
    fn touched_runtime_ignores_later_defaults() {
        let mut shell = repo("r2");
        shell.last_spawn_config = Some(config("claude", "plain_shell"));
        let mut shell_too = repo("r3");
        shell_too.last_spawn_config = Some(config("claude", "plain_shell"));
        let mut form = Setup::repos(vec![repo("r1"), shell, shell_too])
            .open(&mut BranchCache::default())
            .0;
        press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r2")),
        );
        assert_eq!(
            form.runtime(),
            Runtime::PlainShell,
            "the untouched run mode still follows r2"
        );
        press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r3")),
        );
        assert_eq!(
            form.runtime(),
            Runtime::Agent(claude_id()),
            "both touched now"
        );
    }

    #[test]
    fn open_prefills_the_permission_mode_from_settings() {
        let mut cache = BranchCache::default();
        let (form, _) = Setup::repos(vec![repo("r1")])
            .settings(claude_settings(&[("permission_mode", "plan")]))
            .open(&mut cache);
        assert_eq!(
            form.option_value("permission_mode"),
            Some(text("plan")),
            "the Settings value shows"
        );

        let (plain, _) = Setup::repos(vec![repo("r2")]).open(&mut cache);
        assert_eq!(
            plain.option_value("permission_mode"),
            Some(OptionValue::Null)
        );
    }

    #[test]
    fn target_switch_keeps_user_choice_over_defaults() {
        let (mut form, _) =
            Setup::repos(vec![repo("r1"), repo("r2")]).open(&mut BranchCache::default());
        press(&mut form, &choice("permission_mode", "accept-edits"));
        assert_eq!(
            form.option_value("permission_mode"),
            Some(text("accept_edits"))
        );

        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r2")),
        );
        assert_eq!(
            form.option_value("permission_mode"),
            Some(text("accept_edits")),
            "the user's approval choice survives the switch"
        );
    }

    #[test]
    fn prefill_overrides_spawn_defaults() {
        let mut shell = repo("r1");
        shell.last_spawn_config = Some(config("claude", "plain_shell"));
        let (mut form, _) = Setup::repos(vec![shell]).open(&mut BranchCache::default());
        assert_eq!(
            form.runtime(),
            Runtime::PlainShell,
            "the launch-last plain shell wins"
        );
        form.branch.value = "b".to_owned();
        let (request, _, _) = form.build_request();
        assert!(!request.dangerously_skip_permissions);
        assert_eq!(request.mode, SessionMode::PlainShell);
    }

    #[test]
    fn unrelated_message_changes_nothing() {
        let mut form = open_repo(repo("r1"));
        let unrelated = [
            DaemonMessage::PtyOutput {
                session_id: "s1".to_owned(),
                data_b64: String::new(),
            },
            DaemonMessage::SessionUpdated {
                session: session_in(Some("r1"), None),
                request_id: None,
            },
            branches("other", Some("main"), &["main"], &[]),
            DaemonMessage::WorktreesRootSnapshot {
                root: "C:/wt".to_owned(),
                is_override: false,
                entries: Vec::new(),
            },
        ];
        for msg in &unrelated {
            assert!(
                form.on_message(&HostKey::Local, msg).is_none(),
                "{msg:?} is not the form's"
            );
        }
        assert!(
            form.on_message(&HostKey::Local, &branches("r1", None, &[], &[]))
                .is_some(),
            "its own repo's branches are"
        );
    }

    #[test]
    fn use_worktree_seeded_from_repo_default() {
        let mut in_place = repo("r1");
        in_place.default_use_worktree = false;
        let (form, sent) = Setup::repos(vec![in_place]).open(&mut BranchCache::default());
        assert!(!form.use_worktree());
        assert!(
            !sent
                .iter()
                .any(|m| matches!(m, ClientMessage::SuggestBranchName { .. })),
            "no suggestion for an in-place spawn"
        );
        assert!(open_repo(repo("r1")).use_worktree());
    }

    #[test]
    fn base_branch_prefers_origin_default_until_edited() {
        let mut main = repo("r1");
        main.default_branch = Some("main".to_owned());
        let mut form = open_repo(main);
        assert_eq!(form.base(), "main");
        form.on_message(
            &HostKey::Local,
            &branches(
                "r1",
                Some("main"),
                &["main"],
                &["upstream/main", "origin/main"],
            ),
        );
        assert_eq!(form.base(), "origin/main");
        form.edit_base("dev");
        form.on_message(
            &HostKey::Local,
            &branches("r1", Some("main"), &["main"], &["origin/main", "origin/x"]),
        );
        assert_eq!(form.base(), "dev", "an edit sticks");
        assert_eq!(
            prefer_remote_base("main", &["upstream/main".to_owned()]),
            "upstream/main"
        );
        assert_eq!(prefer_remote_base("main", &[]), "main");
        assert_eq!(
            prefer_remote_base("main", &["origin/mainline".to_owned()]),
            "main"
        );
    }

    #[test]
    fn suggestion_fills_branch_until_edited() {
        let mut cache = BranchCache::default();
        let setup = Setup::repos(vec![repo("r1")]);
        let (mut form, sent) = setup.open(&mut cache);
        assert!(has(
            &sent,
            &ClientMessage::SuggestBranchName {
                target: SuggestTarget::Repo {
                    repo_id: "r1".to_owned()
                },
                request_id: None,
            }
        ));
        assert!(form.suggestion_pending(Instant::now()));
        let r1 = Target::repo(&HostKey::Local, "r1");
        form.on_suggestion(&r1, "wt/brave-fox");
        assert_eq!(form.branch(), "wt/brave-fox");
        assert!(!form.suggestion_pending(Instant::now()));

        cache.insert(r1.clone(), "wt/brave-fox".to_owned());
        let (reopened, sent) = setup.open(&mut cache);
        assert_eq!(reopened.branch(), "wt/brave-fox", "cached per target");
        assert!(
            !sent
                .iter()
                .any(|m| matches!(m, ClientMessage::SuggestBranchName { .. }))
        );

        form.edit_branch("mine", &mut cache);
        form.on_suggestion(&r1, "wt/late-owl");
        assert_eq!(form.branch(), "mine", "an edit stops the suggestions");
        assert!(cache.get(&r1).is_none(), "an edit drops the cached name");

        let Outcome::Stay(sent) = press(&mut form, &Control::Random) else {
            panic!("Random keeps the dialog open");
        };
        assert_eq!(sent.len(), 1, "Random asks again: {sent:?}");
        assert_eq!(form.branch(), "mine", "kept until the reply");
        form.on_suggestion(&r1, "wt/new-name");
        assert_eq!(form.branch(), "wt/new-name");
    }

    #[test]
    fn suggestion_gives_up_after_ten_seconds() {
        let start = Instant::now();
        let (mut form, _) = SpawnForm::open(
            FormInputs {
                hosts: vec![this_pc(vec![repo("r1")], Vec::new())],
                focused: None,
                tabs: TabChoices::default(),
                lock: None,
                preselected: None,
            },
            &mut BranchCache::default(),
            start,
        )
        .expect("a form");
        assert!(form.suggestion_pending(start + Duration::from_secs(9)));
        assert_eq!(form.branch_placeholder(start), "Picking a branch name…");
        let later = start + SUGGESTION_TIMEOUT;
        assert!(!form.suggestion_pending(later));
        assert_eq!(form.branch_placeholder(later), "Type a branch name");
        assert!(
            form.request_suggestion(false, later).is_some(),
            "a new request may go once the wait is over"
        );
    }

    #[test]
    fn worktree_off_shows_current_branch() {
        let mut main = repo("r1");
        main.default_branch = Some("main".to_owned());
        let mut form = open_repo(main);
        press(&mut form, &Control::UseWorktree);
        assert_eq!(form.branch(), "main", "the default before the refs arrive");
        form.on_message(
            &HostKey::Local,
            &branches("r1", Some("feature"), &["feature", "main"], &[]),
        );
        assert_eq!(form.branch(), "feature", "the branch checked out");
        assert_eq!(form.branch_placeholder(Instant::now()), "feature");
        let Outcome::Stay(sent) = press(&mut form, &Control::UseWorktree) else {
            panic!("the toggle keeps the dialog open");
        };
        assert_eq!(form.branch(), "", "back on: waits for a suggestion");
        assert!(
            sent.is_empty(),
            "the request sent on open is still on the way"
        );
    }

    #[test]
    fn existing_worktree_pins_existing_worktree() {
        let mut form = open_repo(repo("r1"));
        let Outcome::Stay(sent) = press(&mut form, &Control::Mode(WorktreeMode::Existing)) else {
            panic!("the mode keeps the dialog open");
        };
        assert!(same(
            &sent,
            &[ClientMessage::ListWorktrees {
                repo_id: "r1".to_owned()
            }]
        ));
        assert_eq!(form.existing_placeholder(), "Loading…");
        assert!(!form.can_submit(), "nothing picked yet");
        form.on_message(
            &HostKey::Local,
            &DaemonMessage::Worktrees {
                repo_id: "r1".to_owned(),
                worktrees: vec![
                    worktree("C:/wt/wt.old/r1", "", RootWorktreeStatus::Detached),
                    worktree("C:/wt/x", "feat", RootWorktreeStatus::Stale),
                ],
            },
        );
        assert_eq!(form.existing_options().len(), 2);
        press(&mut form, &Control::Existing("C:/wt/wt.old/r1".to_owned()));
        assert_eq!(
            form.existing_note().as_deref(),
            Some("Runs in C:/wt/wt.old/r1")
        );
        let spawn = submission(form.submit(&mut BranchCache::default()));
        let SpawnTarget::Single {
            existing_worktree,
            branch_name,
            base_branch,
            use_worktree,
            ..
        } = spawn.request.target
        else {
            panic!("a single-repo spawn");
        };
        assert_eq!(existing_worktree.as_deref(), Some("C:/wt/wt.old/r1"));
        assert_eq!(
            branch_name, "r1",
            "a detached worktree is named after its directory"
        );
        assert_eq!(base_branch, None);
        assert!(use_worktree);
    }

    #[test]
    fn active_existing_worktree_asks_before_sharing() {
        let mut form = open_repo(repo("r1"));
        press(&mut form, &Control::Mode(WorktreeMode::Existing));
        form.on_message(
            &HostKey::Local,
            &DaemonMessage::Worktrees {
                repo_id: "r1".to_owned(),
                worktrees: vec![worktree("C:/wt/x", "feat", RootWorktreeStatus::Active)],
            },
        );
        press(&mut form, &Control::Existing("C:/wt/x".to_owned()));
        assert!(form.existing_warning().is_some());
        let mut cache = BranchCache::default();
        assert!(matches!(form.submit(&mut cache), Outcome::ConfirmShare));
        assert_eq!(
            form.share_confirm(),
            Some(ShareButton::Cancel),
            "the safe button first"
        );
        assert!(matches!(
            form.answer_share(ShareButton::Cancel, &mut cache),
            Outcome::Stay(_)
        ));
        form.submit(&mut cache);
        let spawn = submission(form.answer_share(ShareButton::Launch, &mut cache));
        assert!(matches!(
            spawn.request.target,
            SpawnTarget::Single {
                existing_worktree: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn workspace_request_uses_one_branch_for_all_members() {
        let mut first = repo("r1");
        first.default_branch = Some("main".to_owned());
        let setup = Setup {
            repos: vec![first, repo("r2")],
            workspaces: vec![workspace("w1", &["r1", "r2"])],
            focused: None,
            tabs: tabs(Some("t1"), &[]),
            agents: agent_registry::descriptors(),
            agent_settings: BTreeMap::new(),
            lock: None,
            others: Vec::new(),
        };
        let (mut form, sent) = setup.open(&mut BranchCache::default());
        assert_eq!(form.target(), &Target::workspace(&HostKey::Local, "w1"));
        assert!(has(
            &sent,
            &ClientMessage::ListBranches {
                repo_id: "r1".to_owned()
            }
        ));
        assert!(has(
            &sent,
            &ClientMessage::FetchRepo {
                repo_id: "r2".to_owned()
            }
        ));
        form.on_message(
            &HostKey::Local,
            &branches("r1", Some("main"), &["main"], &["origin/main"]),
        );
        form.edit_branch("feature", &mut BranchCache::default());
        let spawn = submission(form.submit(&mut BranchCache::default()));
        assert_eq!(
            spawn.request.target,
            SpawnTarget::Workspace {
                workspace_id: "w1".to_owned(),
                branch_name: "feature".to_owned(),
                base_branch: Some("origin/main".to_owned()),
                use_worktree: true,
                worktree_reuse: WorktreeReusePolicy::default(),
                existing_worktrees: Vec::new(),
            }
        );
    }

    #[test]
    fn workspace_existing_group_pins_its_members() {
        let setup = Setup {
            repos: vec![repo("r1"), repo("r2")],
            workspaces: vec![workspace("w1", &["r1", "r2"])],
            focused: None,
            tabs: tabs(None, &[]),
            agents: agent_registry::descriptors(),
            agent_settings: BTreeMap::new(),
            lock: None,
            others: Vec::new(),
        };
        let mut form = setup.open(&mut BranchCache::default()).0;
        let Outcome::Stay(sent) = press(&mut form, &Control::Mode(WorktreeMode::Existing)) else {
            panic!("stays open");
        };
        assert!(same(&sent, &[ClientMessage::InspectWorktreesRoot]));
        let entry = |workspace_id: &str, path: &str| -> RootWorktreeEntry {
            serde_json::from_value(json!({
                "path": format!("C:/wt/wt.{path}"), "anchor": "a", "branch_slug": path,
                "members": [], "status": { "kind": "stale" }, "session_id": null,
                "size_bytes": 2048, "last_modified_unix": 1000,
                "launch": { "kind": "workspace", "workspace_id": workspace_id, "branch": null,
                    "members": [{ "repo_id": "r1", "path": format!("C:/wt/wt.{path}/r1") }] },
            }))
            .expect("root entry fixture")
        };
        form.on_message(
            &HostKey::Local,
            &DaemonMessage::WorktreesRootSnapshot {
                root: "C:/wt".to_owned(),
                is_override: false,
                entries: vec![entry("w1", "ours"), entry("w9", "theirs")],
            },
        );
        let options = form.existing_options();
        assert_eq!(options.len(), 1, "only this workspace's groups");
        assert_eq!(
            options[0].label(1000 + 7200),
            "ours — stale, 2.0 KB, 2h ago"
        );
        let key = options[0].key.clone();
        press(&mut form, &Control::Existing(key));
        assert_eq!(
            form.existing_note().as_deref(),
            Some("1 member bound; 1 to be created")
        );
        let spawn = submission(form.submit(&mut BranchCache::default()));
        let SpawnTarget::Workspace {
            branch_name,
            existing_worktrees,
            base_branch,
            ..
        } = spawn.request.target
        else {
            panic!("a workspace spawn");
        };
        assert_eq!(branch_name, "ours");
        assert_eq!(existing_worktrees.len(), 1);
        assert_eq!(base_branch, None);
        assert_eq!(spawn.open_in, OpenIn::NewTab, "no current tab to open in");
    }

    #[test]
    fn worktree_default_message_only_when_changed() {
        let mut form = open_repo(repo("r1"));
        form.edit_branch("feature", &mut BranchCache::default());
        assert!(form.build_request().2.is_none(), "unchanged");
        press(&mut form, &Control::UseWorktree);
        assert!(same(
            &form.build_request().2.into_iter().collect::<Vec<_>>(),
            &[ClientMessage::SetRepoWorktreeDefault {
                repo_id: "r1".to_owned(),
                value: false,
            }]
        ));
    }

    #[test]
    fn open_in_defaults_to_current_tab() {
        let mut setup = Setup::repos(vec![repo("r1")]);
        setup.tabs = tabs(Some("t1"), &["t2"]);
        let mut form = setup.open(&mut BranchCache::default()).0;
        form.edit_branch("b", &mut BranchCache::default());
        assert_eq!(form.open_in(), &OpenChoice::CurrentTab);
        assert_eq!(form.build_request().1, OpenIn::CurrentTab("t1".to_owned()));
        press(
            &mut form,
            &Control::OpenIn(OpenChoice::Tab("t2".to_owned())),
        );
        assert_eq!(form.build_request().1, OpenIn::Tab("t2".to_owned()));
        form.set_tabs(tabs(Some("t1"), &[]));
        assert_eq!(
            form.open_in(),
            &OpenChoice::CurrentTab,
            "a closed tab falls back"
        );
        form.set_tabs(tabs(None, &[]));
        assert_eq!(form.build_request().1, OpenIn::NewTab);
    }

    #[test]
    fn submit_blocks_a_second_submit_and_empty_branch() {
        let mut form = open_repo(repo("r1"));
        let mut cache = BranchCache::default();
        assert!(
            matches!(form.submit(&mut cache), Outcome::Stay(_)),
            "no branch yet"
        );
        assert!(!form.controls().contains(&Control::Submit));
        let r1 = Target::repo(&HostKey::Local, "r1");
        form.on_suggestion(&r1, "wt/x");
        cache.insert(r1.clone(), "wt/x".to_owned());
        assert!(matches!(form.submit(&mut cache), Outcome::Spawn(_)));
        assert!(
            cache.get(&r1).is_none(),
            "a submit consumes the cached name"
        );
        assert!(matches!(form.submit(&mut cache), Outcome::Stay(_)), "once");
    }

    #[test]
    fn registry_change_snaps_to_first_target() {
        let (mut form, _) =
            Setup::repos(vec![repo("r1"), repo("r2")]).open(&mut BranchCache::default());
        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r2")),
        );
        let sent = form
            .set_registry(
                this_pc(vec![repo("r1")], Vec::new()),
                &mut BranchCache::default(),
                Instant::now(),
            )
            .expect("r1 is left");
        assert_eq!(form.target(), &Target::repo(&HostKey::Local, "r1"));
        assert!(has(
            &sent,
            &ClientMessage::ListBranches {
                repo_id: "r1".to_owned()
            }
        ));
        assert!(
            form.set_registry(
                this_pc(Vec::new(), Vec::new()),
                &mut BranchCache::default(),
                Instant::now()
            )
            .is_none()
        );
    }

    #[test]
    fn focus_ring_wraps_both_ways() {
        let mut form = open_repo(repo("r1"));
        assert_eq!(form.focused(), Control::Branch, "the branch field first");
        let ring = form.controls();
        assert_eq!(
            ring,
            [
                Control::Close,
                Control::TargetField,
                Control::Runtime(Runtime::Agent(claude_id())),
                Control::Runtime(Runtime::PlainShell),
                choice("provider", "anthropic"),
                choice("provider", "deepseek"),
                Control::OpenIn(OpenChoice::CurrentTab),
                Control::OpenIn(OpenChoice::NewTab),
                Control::UseWorktree,
                Control::Mode(WorktreeMode::New),
                Control::Mode(WorktreeMode::Existing),
                Control::Branch,
                Control::Random,
                Control::Base,
                Control::AdvancedToggle,
                Control::Cancel,
            ]
        );
        form.move_focus(true);
        assert_eq!(form.focused(), Control::Random);
        form.set_focus(Control::Cancel);
        form.move_focus(true);
        assert_eq!(form.focused(), Control::Close, "wraps forward");
        form.move_focus(false);
        assert_eq!(form.focused(), Control::Cancel, "and back");
    }

    /// A form on This PC's `r0` of repos `r0`, `r1` and `r2`.
    fn three_repos() -> SpawnForm {
        Setup::repos(vec![repo("r0"), repo("r1"), repo("r2")])
            .open(&mut BranchCache::default())
            .0
    }

    fn local(id: &str) -> Target {
        Target::repo(&HostKey::Local, id)
    }

    #[test]
    fn the_target_list_opens_on_the_chosen_target_and_clamps_up_and_down() {
        let mut form = three_repos();
        assert!(!form.target_list_open(), "closed until pressed");
        assert_eq!(form.target_highlight(), None);

        press(&mut form, &Control::TargetField);
        assert!(form.target_list_open());
        assert_eq!(
            form.target_highlight(),
            Some(local("r0")),
            "on the chosen one"
        );
        form.target_list_nav(false);
        assert_eq!(
            form.target_highlight(),
            Some(local("r0")),
            "Up stops at the first"
        );
        form.target_list_nav(true);
        form.target_list_nav(true);
        form.target_list_nav(true);
        assert_eq!(
            form.target_highlight(),
            Some(local("r2")),
            "Down stops at the last"
        );
        assert_eq!(form.target(), &local("r0"), "moving picks nothing");

        press(&mut form, &Control::TargetField);
        assert!(!form.target_list_open(), "a second press closes it");
        form.target_list_nav(true);
        assert!(form.target_list_open(), "Down opens a closed list");
        assert_eq!(form.target_highlight(), Some(local("r0")));
    }

    #[test]
    fn the_target_highlight_follows_its_target_when_the_list_changes() {
        let mut form = three_repos();
        let mut cache = BranchCache::default();
        press(&mut form, &Control::TargetField);
        form.target_list_nav(true);
        assert_eq!(form.target_highlight(), Some(local("r1")));

        let ahead = this_pc(
            vec![repo("a0"), repo("r0"), repo("r1"), repo("r2")],
            Vec::new(),
        );
        form.set_registry(ahead, &mut cache, Instant::now());
        assert_eq!(
            form.target_highlight(),
            Some(local("r1")),
            "a repo added ahead of it leaves the highlight on r1"
        );
        let picked = form
            .enter_target_list(&mut cache, Instant::now())
            .map(|_| form.target().clone());
        assert_eq!(
            picked,
            Some(local("r1")),
            "Enter picks what was highlighted"
        );
    }

    #[test]
    fn a_highlighted_target_that_leaves_the_list_gives_way_to_the_chosen_one() {
        let mut form = three_repos();
        let mut cache = BranchCache::default();
        press(&mut form, &Control::TargetField);
        form.target_list_nav(true);
        form.target_list_nav(true);
        assert_eq!(form.target_highlight(), Some(local("r2")));

        let without = this_pc(vec![repo("r0"), repo("r1")], Vec::new());
        form.set_registry(without, &mut cache, Instant::now());
        assert_eq!(
            form.target_highlight(),
            Some(local("r0")),
            "back on the chosen target, not on whatever took r2's place"
        );
        form.target_list_nav(true);
        assert_eq!(form.target_highlight(), Some(local("r1")));
    }

    #[test]
    fn enter_picks_the_highlighted_target_as_its_button_did() {
        let mut form = three_repos();
        let mut cache = BranchCache::default();
        assert!(
            form.enter_target_list(&mut cache, Instant::now()).is_none(),
            "Enter with the list closed is the dialog's"
        );
        press(&mut form, &Control::TargetField);
        form.target_list_nav(true);
        let messages = form
            .enter_target_list(&mut cache, Instant::now())
            .expect("Enter picks while the list shows");

        assert_eq!(form.target(), &local("r1"));
        assert!(!form.target_list_open(), "a pick closes the list");
        assert_eq!(
            form.focused(),
            Control::TargetField,
            "the field keeps the focus"
        );
        assert!(
            messages.iter().any(
                |msg| matches!(msg, ClientMessage::ListBranches { repo_id } if repo_id == "r1")
            ),
            "the new target's branches are asked for: {messages:?}"
        );

        press(&mut form, &Control::Target(local("r2")));
        assert_eq!(form.target(), &local("r2"), "a row press picks too");
        assert_eq!(form.focused(), Control::TargetField);
    }

    #[test]
    fn esc_closes_the_target_list_and_keeps_the_target() {
        let mut form = three_repos();
        press(&mut form, &Control::TargetField);
        form.target_list_nav(true);
        assert!(form.escape_target_list(), "Esc closes the open list");
        assert!(!form.target_list_open());
        assert_eq!(
            form.target(),
            &local("r0"),
            "the highlighted row is not picked"
        );
        assert!(
            !form.escape_target_list(),
            "a closed list leaves Esc to the dialog"
        );
    }

    #[test]
    fn the_target_list_steps_over_host_headers_and_offline_hosts() {
        let mut setup = Setup::repos(vec![repo("r1")]);
        let mut offline = box_inputs(&["r2"], agent_registry::descriptors(), BTreeMap::new());
        offline.offline = true;
        let mut lab = box_inputs(&["r3"], agent_registry::descriptors(), BTreeMap::new());
        lab.host = HostKey::Remote("lab".to_owned());
        lab.label = "lab".to_owned();
        setup.others = vec![offline, lab];
        let (mut form, _) = setup.open(&mut BranchCache::default());
        let lab_r3 = Target::repo(&HostKey::Remote("lab".to_owned()), "r3");

        press(&mut form, &Control::TargetField);
        form.target_list_nav(true);
        assert_eq!(
            form.target_highlight(),
            Some(lab_r3.clone()),
            "Down goes from This PC's repo past the headers and the offline host"
        );
        form.target_list_nav(true);
        assert_eq!(form.target_highlight(), Some(lab_r3));
        form.target_list_nav(false);
        assert_eq!(form.target_highlight(), Some(local("r1")));
    }

    /// A form on This PC's repos named `names`, its Target list open.
    fn open_list_of(names: &[&str]) -> SpawnForm {
        let mut form = Setup::repos(names.iter().map(|name| repo(name)).collect())
            .open(&mut BranchCache::default())
            .0;
        press(&mut form, &Control::TargetField);
        assert!(form.target_list_open());
        form
    }

    #[test]
    fn query_ya_finds_workspace_yaat() {
        let mut setup = Setup::repos(vec![repo("r0"), repo("r1")]);
        setup.workspaces = vec![workspace("yaat", &["r0", "r1"])];
        let (mut form, _) = setup.open(&mut BranchCache::default());
        press(&mut form, &Control::TargetField);

        form.edit_target_query("ya");
        let yaat = Target::workspace(&HostKey::Local, "yaat");
        assert_eq!(form.filtered_targets(), std::slice::from_ref(&yaat));
        assert_eq!(form.target_highlight(), Some(yaat));
        assert_eq!(form.target_query(), "ya");
        assert_eq!(
            form.targets().len(),
            3,
            "the unfiltered set keeps every target"
        );
    }

    #[test]
    fn query_ignores_kind_tag_and_host_suffix() {
        let mut setup = Setup::repos(vec![repo("r0")]);
        setup.workspaces = vec![workspace("w1", &["r0"])];
        setup.others = vec![box_inputs(
            &["r2"],
            agent_registry::descriptors(),
            BTreeMap::new(),
        )];
        let (mut form, _) = setup.open(&mut BranchCache::default());
        press(&mut form, &Control::TargetField);
        assert_eq!(
            form.labelled(&Target::repo(&box_host(), "r2"), true),
            "[REPO]  r2 · box",
            "the label carries a tag and a host suffix"
        );

        for query in ["[", "repo", "ws", "repos", "(1", "·", "r2 ·"] {
            form.edit_target_query(query);
            assert!(
                form.filtered_targets().is_empty(),
                "{query:?} matches no name: {:?}",
                form.filtered_targets()
            );
        }
        form.edit_target_query("w1");
        assert_eq!(
            form.filtered_targets(),
            [Target::workspace(&HostKey::Local, "w1")],
            "the bare name matches"
        );
    }

    #[test]
    fn query_matches_host_name_after_names() {
        let mut setup = Setup::repos(vec![repo("r0")]);
        setup.others = vec![box_inputs(
            &["r9", "boxer"],
            agent_registry::descriptors(),
            BTreeMap::new(),
        )];
        let (mut form, _) = setup.open(&mut BranchCache::default());
        press(&mut form, &Control::TargetField);

        form.edit_target_query("box");
        assert_eq!(
            form.filtered_targets(),
            [
                Target::repo(&box_host(), "boxer"),
                Target::repo(&box_host(), "r9")
            ],
            "the name's match first, then the target found by its host's name"
        );
        let groups = form.filtered_target_groups();
        assert_eq!(
            groups.iter().map(|g| g.label.as_str()).collect::<Vec<_>>(),
            ["box"],
            "This PC, with no match, is left out"
        );
    }

    #[test]
    fn highlight_moves_to_best_match_after_edit() {
        let mut form = open_list_of(&["photo", "beta-tools", "tool"]);
        assert_eq!(form.target_highlight(), Some(local("photo")));

        form.edit_target_query("to");
        assert_eq!(
            form.filtered_targets(),
            [local("tool"), local("beta-tools"), local("photo")],
            "whole prefix, word prefix, substring"
        );
        assert_eq!(form.target_highlight(), Some(local("tool")));
        form.edit_target_query("ph");
        assert_eq!(form.target_highlight(), Some(local("photo")));
    }

    #[test]
    fn nav_moves_through_filtered_list() {
        let mut form = open_list_of(&["a1", "b1", "a2", "a3"]);
        form.edit_target_query("a");
        assert_eq!(
            form.filtered_targets(),
            [local("a1"), local("a2"), local("a3")]
        );
        assert_eq!(form.target_highlight(), Some(local("a1")));
        form.target_list_nav(true);
        assert_eq!(form.target_highlight(), Some(local("a2")), "b1 is skipped");
        form.target_list_nav(true);
        form.target_list_nav(true);
        assert_eq!(form.target_highlight(), Some(local("a3")), "Down clamps");
        form.target_list_nav(false);
        form.target_list_nav(false);
        form.target_list_nav(false);
        assert_eq!(form.target_highlight(), Some(local("a1")), "Up clamps");
        assert!(form.hover_target(&local("a3")));
        assert_eq!(form.target_highlight(), Some(local("a3")));
        assert!(
            !form.hover_target(&local("b1")),
            "a target narrowed away is not hovered"
        );
    }

    #[test]
    fn hover_after_query_edit_targets_the_hovered_row() {
        let mut form = open_list_of(&["a1", "b1", "a2"]);
        assert_eq!(form.filtered_targets()[2], local("a2"));
        form.edit_target_query("a");
        assert!(
            form.hover_target(&local("a2")),
            "a2's row, drawn third before the edit, is second now"
        );
        assert_eq!(form.target_highlight(), Some(local("a2")));
        assert!(
            !form.hover_target(&local("b1")),
            "b1's row, drawn before the edit, is no longer listed"
        );
        assert_eq!(form.target_highlight(), Some(local("a2")));
    }

    #[test]
    fn enter_picks_filtered_highlight() {
        let mut form = open_list_of(&["a1", "b1", "a2"]);
        let mut cache = BranchCache::default();
        form.edit_target_query("a");
        form.target_list_nav(true);
        let messages = form
            .enter_target_list(&mut cache, Instant::now())
            .expect("Enter picks while the list shows");
        assert_eq!(form.target(), &local("a2"));
        assert!(!form.target_list_open());
        assert_eq!(form.target_query(), "", "a pick clears the query");
        assert!(
            messages.iter().any(
                |msg| matches!(msg, ClientMessage::ListBranches { repo_id } if repo_id == "a2")
            ),
            "{messages:?}"
        );
    }

    #[test]
    fn escape_clears_query_then_closes() {
        let mut form = open_list_of(&["a1", "b1", "a2"]);
        form.edit_target_query("b");
        assert_eq!(form.target_highlight(), Some(local("b1")));

        assert!(form.escape_target_list(), "the first Esc is the list's");
        assert!(form.target_list_open(), "and keeps it open");
        assert_eq!(form.target_query(), "");
        assert_eq!(form.filtered_targets().len(), 3, "every target again");
        assert_eq!(form.target_highlight(), Some(local("a1")));

        assert!(form.escape_target_list(), "the second Esc closes it");
        assert!(!form.target_list_open());
        assert!(!form.escape_target_list(), "then Esc is the dialog's");

        press(&mut form, &Control::TargetField);
        form.edit_target_query("a");
        assert!(form.close_target_list());
        assert_eq!(form.target_query(), "", "closing clears the query");
        form.edit_target_query("b");
        assert_eq!(form.target_query(), "", "a closed list takes no query");
        press(&mut form, &Control::TargetField);
        assert_eq!(form.target_query(), "", "it reopens with none");
        assert_eq!(form.filtered_targets().len(), 3);
    }

    #[test]
    fn query_letters_of_this_pc_do_not_match_local_targets() {
        let mut form = open_list_of(&["a1", "b1"]);
        for query in ["this", "pc", "This PC", "hi"] {
            form.edit_target_query(query);
            assert_eq!(
                form.filtered_targets(),
                [] as [Target; 0],
                "{query:?} is in This PC's name, not a target's"
            );
        }
    }

    #[test]
    fn highlight_goes_to_best_match_across_hosts() {
        let mut setup = Setup::repos(vec![repo("my-yaat-tools")]);
        setup.others = vec![box_inputs(
            &["yaat"],
            agent_registry::descriptors(),
            BTreeMap::new(),
        )];
        let (mut form, _) = setup.open(&mut BranchCache::default());
        press(&mut form, &Control::TargetField);

        form.edit_target_query("yaat");
        let on_box = Target::repo(&box_host(), "yaat");
        assert_eq!(
            form.filtered_targets(),
            [local("my-yaat-tools"), on_box.clone()],
            "the groups keep their host order"
        );
        assert_eq!(
            form.target_highlight(),
            Some(on_box),
            "the whole prefix on box beats the word prefix on This PC"
        );
    }

    #[test]
    fn whitespace_only_query_keeps_highlight() {
        let mut form = open_list_of(&["a1", "b1"]);
        form.target_list_nav(true);
        assert_eq!(form.target_highlight(), Some(local("b1")));

        form.edit_target_query("  ");
        assert_eq!(form.target_highlight(), Some(local("b1")), "no edit");
        assert_eq!(form.filtered_targets().len(), 2);
        assert!(form.escape_target_list());
        assert!(!form.target_list_open(), "one Esc closes the list");

        press(&mut form, &Control::TargetField);
        form.edit_target_query("b");
        form.edit_target_query("b ");
        assert_eq!(form.target_highlight(), Some(local("b1")));
        form.target_list_nav(false);
        form.edit_target_query(" b");
        assert_eq!(
            form.target_highlight(),
            Some(local("b1")),
            "the same trimmed query moves nothing"
        );
    }

    #[test]
    fn no_match_has_no_pickable_row() {
        let mut form = open_list_of(&["a1", "b1"]);
        let mut cache = BranchCache::default();
        form.edit_target_query("zzz");
        assert_eq!(form.filtered_targets(), [] as [Target; 0]);
        assert_eq!(form.filtered_target_groups(), [] as [TargetGroup; 0]);
        assert_eq!(form.target_highlight(), None);
        form.target_list_nav(true);
        assert_eq!(form.target_highlight(), None, "Down finds nothing");
        assert!(!form.hover_target(&local("a1")));
        let entered = form.enter_target_list(&mut cache, Instant::now());
        assert!(
            entered.as_ref().is_some_and(Vec::is_empty),
            "Enter is the list's and picks nothing: {entered:?}"
        );
        assert!(form.target_list_open(), "the list stays");
        assert_eq!(form.target(), &local("a1"));
    }

    /// Claude on repo `r1` with a branch name, so Spawn can go.
    fn ready_form() -> SpawnForm {
        let mut form = open_repo(repo("r1"));
        form.branch.value = "b".to_owned();
        form
    }

    fn request_of(form: &SpawnForm) -> SpawnRequest {
        form.build_request().0
    }

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn extra_args_split_by_shell_words_into_the_request() {
        let mut form = ready_form();
        assert!(form.args_shown() && form.args_supported());
        form.edit_args(r#"--a b "c d""#);
        assert_eq!(form.args_note(), None);
        assert_eq!(request_of(&form).extra_args, strings(&["--a", "b", "c d"]));
        form.edit_args("   ");
        assert_eq!(form.args_note(), None, "blank is no arguments");
        assert_eq!(request_of(&form).extra_args, Vec::<String>::new());
        assert!(form.can_submit());
    }

    #[test]
    fn an_unclosed_quote_shows_the_note_and_blocks_spawn() {
        let mut form = ready_form();
        assert!(form.can_submit());
        form.edit_args(r#"--name "a b"#);
        assert_eq!(form.args_note(), Some(ArgsNote::UnclosedQuote));
        assert_eq!(
            ArgsNote::UnclosedQuote.text(),
            "The extra arguments have an unclosed quote."
        );
        assert!(!form.can_submit(), "Spawn waits for the quote to close");
        assert!(!form.controls().contains(&Control::Submit));
    }

    #[test]
    fn a_plain_shell_hides_the_extra_args_and_sends_none() {
        let mut form = ready_form();
        form.edit_args("--debug");
        press(&mut form, &Control::AdvancedToggle);
        assert!(form.controls().contains(&Control::Args));
        press(&mut form, &Control::Runtime(Runtime::PlainShell));
        assert!(!form.args_shown());
        assert_eq!(form.args_note(), None, "a hidden field shows no note");
        assert!(form.can_submit(), "a hidden field blocks nothing");
        assert!(!form.controls().contains(&Control::Args));
        assert_eq!(request_of(&form).extra_args, Vec::<String>::new());
        press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
        assert_eq!(form.args_text(), "--debug", "the text is kept");
    }

    #[test]
    fn a_host_without_the_feature_disables_the_extra_args_and_sends_none() {
        let mut form = ready_form();
        for host in &mut form.hosts {
            host.extra_args = false;
        }
        form.edit_args("--debug");
        press(&mut form, &Control::AdvancedToggle);
        assert!(!form.args_supported());
        assert_eq!(form.args_note(), Some(ArgsNote::HostTooOld));
        assert_eq!(
            ArgsNote::HostTooOld.text(),
            "This host is too old for extra arguments."
        );
        assert!(form.can_submit(), "the note does not block Spawn");
        assert!(
            !form.controls().contains(&Control::Args),
            "nothing to type in"
        );
        assert_eq!(request_of(&form).extra_args, Vec::<String>::new());
    }

    #[test]
    fn plain_shell_clears_to_interactive_and_sends_no_agent_extras() {
        let mut form = ready_form();
        form.edit_option_text("model", "opus");
        press(&mut form, &Control::AdvancedToggle);
        press(&mut form, &choice("permission_mode", "plan"));
        press(&mut form, &Control::EnvAdd);
        form.edit_env_key(0, "FOO");
        form.edit_env_value(0, "1");
        press(&mut form, &Control::Runtime(Runtime::PlainShell));
        let ring = form.controls();
        assert!(
            !ring.iter().any(|c| matches!(
                c,
                Control::FieldText(_)
                    | Control::FieldSuggestion { .. }
                    | Control::FieldChoice { .. }
            )),
            "no agent controls for a plain shell: {ring:?}"
        );
        assert!(ring.contains(&Control::EnvKey(0)), "env vars stay");
        let request = request_of(&form);
        assert_eq!(request.mode, SessionMode::PlainShell);
        assert_eq!(request.initial_prompt, None);
        assert_eq!(request.agent, None);
        assert_eq!(request.extra_env, env(&[("FOO", "1")]));

        press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
        assert_eq!(
            request_of(&form).mode,
            SessionMode::Interactive,
            "an agent after a plain shell runs interactive"
        );
    }

    #[test]
    fn a_bypass_choice_sends_the_derived_flag() {
        let mut form = ready_form();
        press(&mut form, &Control::AdvancedToggle);
        press(&mut form, &choice("permission_mode", "accept-edits"));
        assert!(
            !request_of(&form).dangerously_skip_permissions,
            "another mode sends no flag"
        );
        press(&mut form, &choice("permission_mode", "bypass-permissions"));
        let request = request_of(&form);
        assert_eq!(mode_of(&request).as_deref(), Some("bypass_permissions"));
        assert!(
            request.dangerously_skip_permissions,
            "the bypass choice sends the flag older daemons read"
        );
    }

    #[test]
    fn model_trimmed_and_empty_is_none() {
        let mut form = ready_form();
        assert_eq!(model_of(&request_of(&form)), None);
        form.edit_option_text("model", "  claude-opus-4  ");
        assert_eq!(
            model_of(&request_of(&form)).as_deref(),
            Some("claude-opus-4")
        );
        form.edit_option_text("model", "   ");
        assert_eq!(model_of(&request_of(&form)), None);
    }

    #[test]
    fn alias_chip_sets_model() {
        let mut form = ready_form();
        press(&mut form, &Control::AdvancedToggle);
        let ring = form.controls();
        let chip = |alias: &str| Control::FieldSuggestion {
            field: "model".to_owned(),
            value: alias.to_owned(),
        };
        for alias in ["opus", "sonnet", "haiku"] {
            assert!(ring.contains(&chip(alias)), "{alias} chip");
        }
        form.edit_option_text("model", "something");
        press(&mut form, &chip("haiku"));
        assert_eq!(form.option_value("model"), Some(text("haiku")));
        assert_eq!(model_of(&request_of(&form)).as_deref(), Some("haiku"));
        press(&mut form, &choice("provider", "deepseek"));
        assert!(
            !form
                .controls()
                .iter()
                .any(|c| matches!(c, Control::FieldSuggestion { .. })),
            "claude aliases only on Anthropic"
        );
        assert!(
            form.controls()
                .contains(&Control::FieldText("model".to_owned()))
        );
        assert_eq!(form.option_value("model"), Some(text("haiku")));
    }

    #[test]
    fn env_rows_validate_key_and_duplicates() {
        let mut form = ready_form();
        press(&mut form, &Control::AdvancedToggle);
        for _ in 0..4 {
            press(&mut form, &Control::EnvAdd);
        }
        form.edit_env_key(0, " FOO ");
        form.edit_env_value(0, " a ");
        form.edit_env_key(1, "1BAD");
        form.edit_env_key(2, "FOO");
        form.edit_env_value(2, "b");
        form.edit_env_key(3, "FOO");
        assert_eq!(form.env_problem(0), None, "the first occurrence is fine");
        assert_eq!(form.env_problem(1), Some(EnvProblem::InvalidKey));
        assert_eq!(form.env_problem(2), Some(EnvProblem::Duplicate));
        assert_eq!(form.env_problem(3), Some(EnvProblem::Duplicate));
        assert_eq!(
            EnvProblem::InvalidKey.message(),
            "Key must match [A-Za-z_][A-Za-z0-9_]*"
        );
        assert_eq!(EnvProblem::Duplicate.message(), "Duplicate key");
        assert!(!form.can_submit());

        form.edit_env_key(1, "_OK1");
        form.edit_env_key(2, "BAR");
        form.edit_env_key(3, "baz");
        assert!(form.can_submit());
        assert_eq!(
            request_of(&form).extra_env,
            env(&[("FOO", " a "), ("_OK1", ""), ("BAR", "b"), ("baz", "")]),
            "keys trimmed, values as typed, in row order"
        );
        press(&mut form, &Control::EnvRemove(1));
        assert_eq!(
            request_of(&form).extra_env,
            env(&[("FOO", " a "), ("BAR", "b"), ("baz", "")])
        );
        assert_eq!(form.focused(), Control::EnvAdd);
    }

    /// A ready form with Advanced open and one env row per `(key, value)`.
    fn env_form(rows: &[(&str, &str)]) -> SpawnForm {
        let mut form = ready_form();
        press(&mut form, &Control::AdvancedToggle);
        for (i, (key, value)) in rows.iter().enumerate() {
            press(&mut form, &Control::EnvAdd);
            form.edit_env_key(i, key);
            form.edit_env_value(i, value);
        }
        form
    }

    const SEALED: &str = "${secret:0123456789abcdef0123456789abcdef}";

    #[test]
    fn the_secret_toggle_follows_the_key_until_touched() {
        let mut form = env_form(&[("", "")]);
        assert!(!form.env_rows()[0].secret, "an empty key is not a secret");
        for (key, secret) in [
            ("API", false),
            ("API_TOKEN", true),
            (" db_password ", true),
            ("TOKENIZER_PATH", false),
            ("KEYBOARD", false),
        ] {
            form.edit_env_key(0, key);
            assert_eq!(form.env_rows()[0].secret, secret, "{key:?}");
        }
        form.edit_env_key(0, "API_TOKEN");
        assert!(form.env_secret_shown(0), "a literal row shows the toggle");
        assert!(form.controls().contains(&Control::EnvSecret(0)));
        press(&mut form, &Control::EnvSecret(0));
        assert!(!form.env_rows()[0].secret, "the press turns it off");
        form.edit_env_key(0, "API_TOKEN_2");
        assert!(!form.env_rows()[0].secret, "a touched toggle stays off");
        form.edit_env_key(0, "PLAIN");
        press(&mut form, &Control::EnvSecret(0));
        form.edit_env_key(0, "STILL_PLAIN");
        assert!(form.env_rows()[0].secret, "and stays on once ticked");
        assert_eq!(
            Control::EnvSecret(0).selector(),
            "spawn-env-secret-0",
            "its selector"
        );
    }

    #[test]
    fn a_ticked_row_key_is_in_secret_env_keys() {
        let mut form = env_form(&[
            (" API_TOKEN ", "t0k"),
            ("GH_PAT", "ghp_x"),
            ("LEVEL", "3"),
            ("EMPTY_KEY", ""),
            ("REF_TOKEN", "${env:REF_TOKEN}"),
        ]);
        press(&mut form, &Control::EnvSecret(1));
        let request = request_of(&form);
        assert_eq!(
            request.secret_env_keys,
            ["API_TOKEN".to_owned(), "GH_PAT".to_owned()],
            "ticked non-empty literal rows only, keys trimmed, in row order"
        );
        assert_eq!(request.extra_env.len(), 5, "every row is still sent");
        press(&mut form, &Control::EnvSecret(1));
        assert_eq!(request_of(&form).secret_env_keys, ["API_TOKEN".to_owned()]);
    }

    #[test]
    fn an_unticked_pattern_row_is_not_listed_but_warned() {
        let mut form = env_form(&[("EXAMPLE_API_KEY", "sk-example-x")]);
        assert_eq!(form.env_row_note(0), Some(EnvRowNote::Saved));
        press(&mut form, &Control::EnvSecret(0));
        assert!(request_of(&form).secret_env_keys.is_empty(), "not listed");
        assert_eq!(
            form.env_row_note(0),
            Some(EnvRowNote::PatternKeepsSecret),
            "the daemon still seals it by its name"
        );
        assert!(EnvRowNote::PatternKeepsSecret.is_warning());
        assert!(!form.env_value_masked(0), "a row turned off unmasks");
        assert!(!form.controls().contains(&Control::EnvReveal(0)));
        assert_eq!(form.env_problem(0), None, "a warning is not a problem");
        assert!(form.can_submit());
    }

    #[test]
    fn env_row_notes_by_kind() {
        let mut form = env_form(&[
            ("API_TOKEN", "t0k"),
            ("DB_PASSWORD", "hunter2"),
            ("LEVEL", "3"),
            ("API_TOKEN_REF", "${env:API_TOKEN}"),
            ("SEALED_KEY", SEALED),
            ("MY_SECRET", ""),
            ("MY_SECRET_2", "x${env:A}"),
        ]);
        press(&mut form, &Control::EnvSecret(1));
        let notes: Vec<_> = (0..7).map(|i| form.env_row_note(i)).collect();
        assert_eq!(
            notes,
            [
                Some(EnvRowNote::Saved),
                Some(EnvRowNote::PatternKeepsSecret),
                None,
                None,
                None,
                None,
                Some(EnvRowNote::Saved),
            ],
            "a ticked literal, an un-ticked pattern literal, a plain literal, two \
             references, an empty value, an embedded reference (a literal)"
        );
        assert_eq!(
            EnvRowNote::Saved.text(),
            "Saved in Windows Credential Manager; only a reference is kept."
        );
        assert_eq!(
            EnvRowNote::PatternKeepsSecret.text(),
            "Still saved securely: the name looks like a secret."
        );
        assert!(!EnvRowNote::Saved.is_warning(), "a muted note");
        assert_eq!(form.env_row_note(7), None, "no such row");
    }

    #[test]
    fn a_secret_reference_counts_as_a_reference() {
        let form = duplicated(stored_config(&json!({
            "extra_env": [["API_TOKEN", SEALED], ["NAME", "${secret:short}"]],
        })));
        let row = &form.env_rows()[0];
        assert!(row.is_saved_secret());
        assert!(!form.env_secret_shown(0), "no Secret toggle");
        assert!(!form.env_value_masked(0));
        assert_eq!(form.env_row_note(0), None);
        assert_eq!(
            form.env_row_controls(0),
            [
                Control::EnvKey(0),
                Control::EnvReplace(0),
                Control::EnvRemove(0)
            ],
            "Replace in place of the value"
        );
        assert!(
            !form.env_rows()[1].is_saved_secret(),
            "a malformed id is a literal"
        );
        assert!(form.env_secret_shown(1));
        let request = request_of(&form);
        assert!(
            request.secret_env_keys.is_empty(),
            "{:?}",
            request.secret_env_keys
        );
        assert_eq!(
            request.extra_env[0],
            ("API_TOKEN".to_owned(), SEALED.to_owned()),
            "the reference goes unchanged"
        );
    }

    #[test]
    fn a_typed_secret_reference_stays_an_editable_row() {
        let mut form = env_form(&[("API_TOKEN", "")]);
        form.edit_env_value(0, SEALED);
        let row = &form.env_rows()[0];
        assert_eq!(row.origin, EnvOrigin::Typed, "typed, not prefilled");
        assert!(!row.is_saved_secret());
        assert_eq!(
            form.env_row_controls(0),
            [
                Control::EnvKey(0),
                Control::EnvValue(0),
                Control::EnvRemove(0)
            ],
            "the value field stays; no toggle, no Show"
        );
        assert!(!form.env_value_masked(0), "a reference shows");
        assert_eq!(form.env_row_note(0), None);
        let request = request_of(&form);
        assert_eq!(
            request.extra_env,
            env(&[("API_TOKEN", SEALED)]),
            "sent verbatim"
        );
        assert_eq!(request.secret_env_keys, Vec::<String>::new());
        press(&mut form, &Control::EnvReplace(0));
        assert_eq!(
            form.env_rows()[0].value,
            SEALED,
            "Replace does nothing here"
        );
    }

    #[test]
    fn a_key_edit_that_turns_secret_on_masks_again() {
        let mut form = env_form(&[("API_TOKEN", "t0k")]);
        press(&mut form, &Control::EnvReveal(0));
        assert!(!form.env_value_masked(0), "revealed");
        form.edit_env_key(0, "API_TOKENX");
        assert!(!form.env_rows()[0].secret, "the key turned it off");
        assert!(!form.env_rows()[0].revealed, "and the reveal with it");
        form.edit_env_key(0, "API_TOKEN");
        assert!(form.env_rows()[0].secret);
        assert!(form.env_value_masked(0), "back on, masked again");
        press(&mut form, &Control::EnvReveal(0));
        form.edit_env_key(0, "API_TOKEN ");
        assert!(
            !form.env_value_masked(0),
            "an edit that leaves the toggle as it was keeps the reveal"
        );
    }

    #[test]
    fn replace_clears_a_saved_secret_row_to_a_secret_literal() {
        let mut form = duplicated(stored_config(&json!({
            "extra_env": [["NAME", SEALED]],
        })));
        assert!(form.env_rows()[0].is_saved_secret());
        assert!(!form.env_rows()[0].secret, "a plain name");
        press(&mut form, &Control::EnvReplace(0));
        let row = &form.env_rows()[0];
        assert_eq!(row.value, "", "the value empties");
        assert!(row.secret && row.secret_touched, "a secret literal now");
        assert_eq!(form.focused(), Control::EnvValue(0), "ready for typing");
        assert!(form.env_value_masked(0), "typed masked");
        assert_eq!(
            form.env_row_controls(0),
            [
                Control::EnvKey(0),
                Control::EnvValue(0),
                Control::EnvReveal(0),
                Control::EnvSecret(0),
                Control::EnvRemove(0),
            ]
        );
        form.edit_env_value(0, "new-value");
        assert_eq!(request_of(&form).secret_env_keys, ["NAME".to_owned()]);
        press(&mut form, &Control::EnvReveal(0));
        assert!(!form.env_value_masked(0), "Show unmasks");
        assert!(form.env_revealed(0));
        press(&mut form, &Control::EnvReveal(0));
        assert!(form.env_value_masked(0), "Hide masks again");
        press(&mut form, &Control::EnvReplace(0));
        assert_eq!(
            form.env_rows()[0].value,
            "new-value",
            "Replace does nothing on a literal"
        );
    }

    /// A ready form with one env row and the daemon's names answered.
    fn env_names_form() -> SpawnForm {
        let mut form = ready_form();
        press(&mut form, &Control::EnvAdd);
        let reply = DaemonMessage::EnvNames {
            names: vec![
                EnvName {
                    name: "DEEPSEEK_API_KEY".to_owned(),
                    scopes: vec![EnvScope::User],
                },
                EnvName {
                    name: "Path".to_owned(),
                    scopes: vec![EnvScope::Process, EnvScope::User, EnvScope::System],
                },
                EnvName {
                    name: "ProgramFiles(x86)".to_owned(),
                    scopes: vec![EnvScope::System],
                },
            ],
            request_id: Some(form.env_names_request.clone()),
        };
        assert!(
            form.on_message(&HostKey::Local, &reply).is_some(),
            "the dialog's reply"
        );
        form
    }

    fn env_list_labels(form: &SpawnForm, index: usize) -> Vec<(String, String)> {
        form.list_rows(ListField::EnvValue(index))
            .iter()
            .map(|row| (row.label(), row.detail().unwrap_or_default().to_owned()))
            .collect()
    }

    #[test]
    fn dollar_in_an_empty_env_value_opens_the_name_list() {
        let mut form = env_names_form();
        let field = ListField::EnvValue(0);
        assert!(!form.list_shown(field), "closed until asked");
        form.open_list(field);
        assert!(!form.list_shown(field), "a click opens nothing");
        form.edit_env_value(0, "x");
        form.edit_env_value(0, "x$");
        assert!(!form.list_shown(field), "`$` after text opens nothing");
        form.edit_env_value(0, "");
        form.edit_env_value(0, "$");
        assert!(form.list_shown(field), "`$` into an empty value opens it");
        assert_eq!(
            env_list_labels(&form, 0),
            [
                ("DEEPSEEK_API_KEY".to_owned(), "user".to_owned()),
                ("Path".to_owned(), "process · user · system".to_owned()),
            ],
            "every referable name, each with its scopes"
        );
        assert!(form.escape_list(field), "Esc closes the list");
        assert!(!form.list_shown(field));
        assert!(
            !form.escape_list(field),
            "a closed list leaves Esc to the dialog"
        );
        form.list_nav(field, true);
        assert!(form.list_shown(field), "Down opens it");
        let mut stale = env_names_form();
        let other = DaemonMessage::EnvNames {
            names: Vec::new(),
            request_id: Some("another-dialog".to_owned()),
        };
        assert!(
            stale.on_message(&HostKey::Local, &other).is_none(),
            "another request's reply"
        );
        stale.edit_env_value(0, "$");
        assert_eq!(env_list_labels(&stale, 0).len(), 2, "names kept");
    }

    #[test]
    fn the_name_filter_strips_the_reference_prefix() {
        let mut form = env_names_form();
        form.edit_env_value(0, "$");
        for (typed, wanted) in [
            ("$", 2),
            ("$deep", 1),
            ("${dEeP", 1),
            ("${env:PATH", 1),
            ("${env:Path}", 1),
            ("${env:", 2),
            ("$zzz", 0),
        ] {
            form.edit_env_value(0, typed);
            form.list_edited(ListField::EnvValue(0));
            assert_eq!(env_list_labels(&form, 0).len(), wanted, "{typed}");
        }
        form.edit_env_value(0, "$path");
        assert_eq!(env_list_labels(&form, 0)[0].0, "Path");
        assert!(env_list_labels(&form, 1).is_empty(), "no row 1");
    }

    #[test]
    fn picking_a_name_writes_an_env_reference() {
        let mut cache = BranchCache::default();
        let mut form = env_names_form();
        let field = ListField::EnvValue(0);
        form.edit_env_value(0, "$");
        form.list_nav(field, true);
        assert_eq!(form.list_highlight(field), 1);
        assert!(form.enter_list(field, &mut cache), "Enter commits");
        assert_eq!(form.env_rows()[0].value, "${env:Path}");
        assert!(!form.list_shown(field), "and closes the list");
        assert!(
            !form.enter_list(field, &mut cache),
            "then Enter is the dialog's"
        );
        form.edit_env_value(0, "");
        form.edit_env_value(0, "$");
        form.pick_list(field, 0, &mut cache);
        assert_eq!(form.env_rows()[0].value, "${env:DEEPSEEK_API_KEY}");
        assert!(!form.list_shown(field));
    }

    #[test]
    fn down_in_another_row_starts_at_the_first_name() {
        let mut cache = BranchCache::default();
        let mut form = env_names_form();
        form.edit_env_value(0, "$");
        form.list_nav(ListField::EnvValue(0), true);
        form.list_nav(ListField::EnvValue(0), true);
        assert!(form.enter_list(ListField::EnvValue(0), &mut cache));
        assert_eq!(form.env_rows()[0].value, "${env:Path}");
        press(&mut form, &Control::EnvAdd);
        let field = ListField::EnvValue(1);
        form.list_nav(field, true);
        assert!(form.list_shown(field), "Down opens the list");
        assert_eq!(form.list_highlight(field), 0, "on the first name");
        assert!(form.enter_list(field, &mut cache));
        assert_eq!(form.env_rows()[1].value, "${env:DEEPSEEK_API_KEY}");
        let back = ListField::EnvValue(0);
        form.list_nav(back, true);
        let highlighted = form.list_rows(back)[form.list_highlight(back)].label();
        assert_eq!(
            highlighted, "Path",
            "reopened on the name the value references"
        );
    }

    #[test]
    fn a_picked_row_is_a_reference_row() {
        let mut cache = BranchCache::default();
        let mut form = env_names_form();
        press(&mut form, &Control::AdvancedToggle);
        form.edit_env_key(0, "DEEPSEEK_API_KEY");
        form.edit_env_value(0, "$");
        assert!(form.env_value_masked(0), "a secret row masks the $ too");
        assert!(form.list_shown(ListField::EnvValue(0)), "the list opens");
        assert!(form.enter_list(ListField::EnvValue(0), &mut cache));
        assert_eq!(form.env_rows()[0].value, "${env:DEEPSEEK_API_KEY}");
        assert_eq!(form.env_row_note(0), None);
        assert_eq!(form.env_problem(0), None);
        assert!(!form.env_secret_shown(0), "no Secret toggle");
        assert!(!form.env_value_masked(0), "a reference shows");
        assert!(!form.controls().contains(&Control::EnvSecret(0)));
        assert_eq!(request_of(&form).secret_env_keys, Vec::<String>::new());
    }

    #[test]
    fn env_value_without_key_is_invalid_and_empty_row_dropped() {
        let mut form = ready_form();
        press(&mut form, &Control::EnvAdd);
        press(&mut form, &Control::EnvAdd);
        form.edit_env_value(1, "x");
        assert_eq!(form.env_problem(0), None, "an empty row is no problem");
        assert_eq!(form.env_problem(1), Some(EnvProblem::InvalidKey));
        assert!(!form.can_submit());
        form.edit_env_value(1, "");
        form.edit_env_key(1, "   ");
        assert_eq!(form.env_problem(1), None);
        assert!(form.can_submit());
        assert!(request_of(&form).extra_env.is_empty(), "empty rows dropped");
    }

    #[test]
    fn runtime_switch_keeps_advanced_values() {
        let mut form = ready_form();
        press(&mut form, &Control::AdvancedToggle);
        form.edit_option_text("model", "m");
        press(&mut form, &choice("permission_mode", "plan"));
        press(&mut form, &Control::EnvAdd);
        form.edit_env_key(0, "A");
        form.edit_env_value(0, "1");
        press(&mut form, &Control::Runtime(Runtime::PlainShell));

        press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
        let request = request_of(&form);
        assert_eq!(model_of(&request).as_deref(), Some("m"));
        assert_eq!(mode_of(&request).as_deref(), Some("plan"));
        assert_eq!(request.extra_env, env(&[("A", "1")]));
    }

    #[test]
    fn advanced_collapsed_controls_leave_focus_ring() {
        let mut form = ready_form();
        assert!(!form.advanced_open(), "collapsed on open");
        let collapsed = form.controls();
        assert!(collapsed.contains(&Control::AdvancedToggle));
        assert!(!collapsed.iter().any(|c| matches!(
            c,
            Control::FieldText(_)
                | Control::FieldSuggestion { .. }
                | Control::FieldChoice { .. }
                | Control::EnvAdd
        ) && !matches!(c, Control::FieldChoice { field, .. } if field == "provider")));
        press(&mut form, &Control::AdvancedToggle);
        assert!(form.advanced_open());
        let ring = form.controls();
        let at = ring
            .iter()
            .position(|c| *c == Control::AdvancedToggle)
            .expect("the toggle");
        assert_eq!(
            ring[at..],
            [
                Control::AdvancedToggle,
                choice("permission_mode", "cli-default"),
                choice("permission_mode", "default"),
                choice("permission_mode", "accept-edits"),
                choice("permission_mode", "bypass-permissions"),
                choice("permission_mode", "plan"),
                Control::FieldText("model".to_owned()),
                Control::FieldSuggestion {
                    field: "model".to_owned(),
                    value: "fable".to_owned(),
                },
                Control::FieldSuggestion {
                    field: "model".to_owned(),
                    value: "opus".to_owned(),
                },
                Control::FieldSuggestion {
                    field: "model".to_owned(),
                    value: "sonnet".to_owned(),
                },
                Control::FieldSuggestion {
                    field: "model".to_owned(),
                    value: "haiku".to_owned(),
                },
                choice("effort", "cli-default"),
                choice("effort", "low"),
                choice("effort", "medium"),
                choice("effort", "high"),
                choice("effort", "xhigh"),
                choice("effort", "max"),
                Control::Args,
                Control::EnvAdd,
                Control::Cancel,
                Control::Submit,
            ]
        );
        press(&mut form, &Control::EnvAdd);
        assert_eq!(form.focused(), Control::EnvKey(0), "the new row's key");
        assert!(form.controls().contains(&Control::EnvRemove(0)));
        press(&mut form, &Control::AdvancedToggle);
        assert!(!form.controls().contains(&Control::EnvKey(0)));
        assert_eq!(form.env_rows().len(), 1, "collapsing keeps the rows");
    }

    #[test]
    fn branch_label_from_new_layout_group_path() {
        assert_eq!(
            branch_from_group_path("C:\\wt\\wt.brave-fox\\shop"),
            "brave-fox"
        );
        assert_eq!(
            branch_from_group_path("/wt/wt.feature-login/app/"),
            "feature-login"
        );
        assert_eq!(branch_from_group_path("C:\\wt\\wt.old\\"), "old");
        assert_eq!(branch_from_group_path("C:\\elsewhere\\repo"), "repo");

        let mut form = open_repo(repo("r1"));
        press(&mut form, &Control::Mode(WorktreeMode::Existing));
        let mut grouped = worktree("C:/wt/wt.feat/r1", "", RootWorktreeStatus::Detached);
        grouped.group_path = Some("C:/wt/wt.feat/r1".to_owned());
        form.on_message(
            &HostKey::Local,
            &DaemonMessage::Worktrees {
                repo_id: "r1".to_owned(),
                worktrees: vec![grouped],
            },
        );
        press(&mut form, &Control::Existing("C:/wt/wt.feat/r1".to_owned()));
        let spawn = submission(form.submit(&mut BranchCache::default()));
        let SpawnTarget::Single { branch_name, .. } = spawn.request.target else {
            panic!("a single-repo spawn");
        };
        assert_eq!(
            branch_name, "feat",
            "an unnamed worktree in a group folder takes its wt.<branch> folder's name"
        );
    }

    #[test]
    fn labels_follow_the_tauri_wording() {
        assert_eq!(
            branch_from_worktree_path("C:\\wt\\wt.brave-fox\\"),
            "brave-fox"
        );
        assert_eq!(branch_from_worktree_path(""), "worktree");
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.00 GB");
        assert_eq!(human_relative_time(100, 90), "just now");
        assert_eq!(human_relative_time(90_000, 0), "1d ago");
        let form = Setup {
            repos: vec![repo("r1")],
            workspaces: vec![workspace("w1", &["r1", "r2"])],
            focused: None,
            tabs: TabChoices::default(),
            agents: agent_registry::descriptors(),
            agent_settings: BTreeMap::new(),
            lock: None,
            others: Vec::new(),
        }
        .open(&mut BranchCache::default())
        .0;
        assert_eq!(
            form.target_label(&Target::repo(&HostKey::Local, "r1")),
            "[REPO]  r1"
        );
        assert_eq!(
            form.target_label(&Target::workspace(&HostKey::Local, "w1")),
            "[WS]    w1 (2 repos)"
        );
    }

    /// A group under the worktrees root that launches into `r1` at `path`.
    fn single_group(path: &str, status: &str) -> RootWorktreeEntry {
        serde_json::from_value(json!({
            "path": "C:/wt/wt.feat/r1", "anchor": "r1", "branch_slug": "feat",
            "members": [], "status": { "kind": status }, "session_id": null,
            "size_bytes": null, "last_modified_unix": null,
            "launch": { "kind": "single", "repo_id": "r1", "branch": "feat/x",
                "worktree_path": path },
        }))
        .expect("root entry fixture")
    }

    fn locked_setup(lock: Lock) -> Setup {
        let mut plain = repo("r1");
        plain.default_use_worktree = false;
        let mut setup = Setup::repos(vec![plain, repo("r2")]);
        setup.lock = Some(lock);
        setup
    }

    #[test]
    fn locked_target_shows_alone_and_ignores_target_presses() {
        let setup = locked_setup(Lock::for_target(Target::repo(&HostKey::Local, "r2")));
        let mut form = setup.open(&mut BranchCache::default()).0;
        assert!(form.target_locked());
        assert_eq!(form.shown_targets(), [Target::repo(&HostKey::Local, "r2")]);
        assert!(
            !form
                .controls()
                .iter()
                .any(|c| matches!(c, Control::Target(_))),
            "the locked chip is out of the ring"
        );
        press(&mut form, &Control::TargetField);
        assert!(!form.target_list_open(), "a locked target opens no list");
        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r1")),
        );
        assert_eq!(form.target(), &Target::repo(&HostKey::Local, "r2"));
        let mut unknown = setup;
        unknown.lock = Some(Lock::for_target(Target::repo(&HostKey::Local, "gone")));
        assert!(
            SpawnForm::open(
                FormInputs {
                    hosts: vec![this_pc(unknown.repos.clone(), Vec::new())],
                    focused: None,
                    tabs: TabChoices::default(),
                    lock: unknown.lock.clone(),
                    preselected: None,
                },
                &mut BranchCache::default(),
                Instant::now(),
            )
            .is_none(),
            "an unregistered locked target opens nothing"
        );
    }

    #[test]
    fn a_pinless_lock_shows_only_its_target() {
        let setup = locked_setup(Lock::for_target(Target::repo(&HostKey::Local, "r2")));
        let form = setup.open(&mut BranchCache::default()).0;
        assert!(form.target_locked());
        assert_eq!(form.shown_targets(), [Target::repo(&HostKey::Local, "r2")]);
        assert_eq!(form.mode(), WorktreeMode::New, "no worktree is pinned");
        assert_eq!(form.existing_selected(), None);
    }

    #[test]
    fn a_target_lock_locks_only_the_target() {
        let mut setup = locked_setup(Lock::for_target(Target::repo(&HostKey::Local, "r2")));
        setup.tabs = tabs(Some("t1"), &["t2"]);
        let form = setup.open(&mut BranchCache::default()).0;
        assert!(form.target_locked(), "the target cannot change");
        assert_eq!(form.open_in_locked(), None, "the placement stays free");
        assert_eq!(form.open_in(), &OpenChoice::CurrentTab);
        assert!(
            form.controls()
                .iter()
                .any(|control| matches!(control, Control::OpenIn(_))),
            "the Open-in ring stays"
        );
        assert_eq!(form.build_request().1, OpenIn::CurrentTab("t1".to_owned()));
    }

    #[test]
    fn a_tab_lock_fixes_placement_to_that_tab() {
        let mut setup = Setup::repos(vec![repo("r1"), repo("r2")]);
        setup.tabs = tabs(Some("t1"), &["t2"]);
        setup.lock = Some(Lock::for_tab("t2".to_owned()));
        let form = setup.open(&mut BranchCache::default()).0;
        assert_eq!(form.open_in_locked(), Some("t2"));
        assert_eq!(form.open_in(), &OpenChoice::Tab("t2".to_owned()));
        assert_eq!(form.build_request().1, OpenIn::Tab("t2".to_owned()));
        assert!(
            !form
                .controls()
                .iter()
                .any(|control| matches!(control, Control::OpenIn(_))),
            "the placement cannot change"
        );

        let mut active = Setup::repos(vec![repo("r1")]);
        active.tabs = tabs(Some("t1"), &["t2"]);
        active.lock = Some(Lock::for_tab("t1".to_owned()));
        let form = active.open(&mut BranchCache::default()).0;
        assert_eq!(form.open_in_locked(), Some("t1"));
        assert_eq!(
            form.open_in(),
            &OpenChoice::Tab("t1".to_owned()),
            "a locked active tab is named, not Current tab"
        );
    }

    #[test]
    fn a_tab_lock_keeps_the_target_picker_free() {
        let mut setup = Setup::repos(vec![repo("r1"), repo("r2")]);
        setup.tabs = tabs(Some("t1"), &["t2"]);
        setup.lock = Some(Lock::for_tab("t2".to_owned()));
        let mut form = setup.open(&mut BranchCache::default()).0;
        assert!(!form.target_locked(), "the target can still change");
        assert_eq!(
            form.shown_targets(),
            [
                Target::repo(&HostKey::Local, "r1"),
                Target::repo(&HostKey::Local, "r2")
            ]
        );
        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r2")),
        );
        assert_eq!(form.target(), &Target::repo(&HostKey::Local, "r2"));
    }

    #[test]
    fn a_closed_locked_tab_falls_back_to_the_current_tab() {
        let mut setup = Setup::repos(vec![repo("r1")]);
        setup.tabs = tabs(Some("t1"), &["t2"]);
        setup.lock = Some(Lock::for_tab("t2".to_owned()));
        let mut form = setup.open(&mut BranchCache::default()).0;
        form.set_tabs(tabs(Some("t3"), &[]));
        assert_eq!(form.open_in_locked(), None, "the lock goes with its tab");
        assert_eq!(form.open_in(), &OpenChoice::CurrentTab);
        assert_eq!(form.build_request().1, OpenIn::CurrentTab("t3".to_owned()));
    }

    #[test]
    fn a_tab_only_lock_still_opens_with_repos() {
        let lock = Lock::for_tab("t2".to_owned());
        assert_eq!(
            lock.unregistered(&[repo("r1")], &[]),
            None,
            "a tab-only lock is always registered"
        );
        let mut setup = Setup::repos(vec![repo("r1")]);
        setup.tabs = tabs(Some("t1"), &["t2"]);
        setup.lock = Some(lock);
        let form = setup.open(&mut BranchCache::default()).0;
        assert_eq!(form.target(), &Target::repo(&HostKey::Local, "r1"));
        assert_eq!(form.open_in_locked(), Some("t2"));
    }

    /// A stored spawn config on `r1`, with `fields` laid over a claude,
    /// interactive, untrusted launch on `feat/dup` from `origin/dev`.
    fn stored_config(fields: &serde_json::Value) -> SpawnConfig {
        let mut value = json!({
            "target": { "kind": "single", "repo_id": "r1", "branch_name": "feat/dup",
                "base_branch": "origin/dev", "use_worktree": true },
            "mode": "interactive",
            "dangerously_skip_permissions": false,
            "agent": { "agent": "claude", "options": {} },
        });
        if let (Some(base), Some(more)) = (value.as_object_mut(), fields.as_object()) {
            for (key, field) in more {
                base.insert(key.clone(), field.clone());
            }
        }
        serde_json::from_value(value).expect("spawn config fixture")
    }

    /// `setup`'s dialog with `config` applied as a Shift-duplicate's
    /// prefill, and every request the two sent.
    fn duplicate_on(setup: &Setup, config: SpawnConfig) -> (SpawnForm, Vec<ClientMessage>) {
        let mut cache = BranchCache::default();
        let (mut form, mut sent) = setup.open(&mut cache);
        let prefill = Prefill {
            config: Some(config),
            open_in: None,
        };
        sent.extend(form.apply_prefill(&prefill, &cache, Instant::now()));
        (form, sent)
    }

    /// A dialog held on `r1`, over a Claude permission mode in its
    /// Settings.
    fn duplicate_setup(r1: RepoEntry) -> Setup {
        let mut setup = Setup::repos(vec![r1, repo("r2")])
            .settings(claude_settings(&[("permission_mode", "plan")]));
        setup.lock = Some(Lock::for_target(Target::repo(&HostKey::Local, "r1")));
        setup
    }

    /// The dialog a Shift-duplicate opens on `r1`, over its Settings, with
    /// `config` applied.
    fn duplicated(config: SpawnConfig) -> SpawnForm {
        duplicate_on(&duplicate_setup(repo("r1")), config).0
    }

    #[test]
    fn a_duplicate_prefill_beats_the_agent_settings() {
        let claude = duplicated(stored_config(&json!({})));
        assert_eq!(
            claude.option_value("permission_mode"),
            Some(OptionValue::Null),
            "the source had no mode"
        );
        assert_eq!(claude.runtime(), Runtime::Agent(claude_id()));
        assert!(
            !claude.advanced_open(),
            "the approval-mode default is not the source's own setting"
        );
        let planned = duplicated(stored_config(&json!({
            "agent": { "agent": "claude", "options": { "permission_mode": "plan" } },
        })));
        assert!(
            planned.advanced_open(),
            "the source's own approval mode shows"
        );
        let (request, _, _) = planned.build_request();
        assert!(!request.dangerously_skip_permissions);
        assert_eq!(mode_of(&request).as_deref(), Some("plan"));
    }

    #[test]
    fn a_duplicate_prefill_carries_model_env_and_agent() {
        let form = duplicated(stored_config(&json!({
            "mode": "interactive",
            "dangerously_skip_permissions": true,
            "agent": { "agent": "claude", "options": { "model": "sonnet" } },
            "extra_env": [["API_TOKEN", "${env:API_TOKEN}"], ["LEVEL", "3"]],
        })));
        assert_eq!(form.runtime(), Runtime::Agent(claude_id()));
        assert_eq!(
            form.option_value("permission_mode"),
            Some(OptionValue::Null),
            "the flag alone sets no mode: daemon configs arrive folded"
        );
        assert_eq!(form.option_value("model"), Some(text("sonnet")));
        assert!(form.advanced_open(), "the prefilled Advanced values show");
        assert_eq!(
            form.env_rows(),
            [
                EnvRow::prefilled("API_TOKEN", "${env:API_TOKEN}"),
                EnvRow::prefilled("LEVEL", "3"),
            ]
        );
        let shell = duplicated(stored_config(&json!({ "mode": "plain_shell" })));
        assert_eq!(shell.runtime(), Runtime::PlainShell);
    }

    #[test]
    fn a_duplicate_prefill_shows_the_extra_args_joined_and_sends_them_back() {
        let form = duplicated(stored_config(&json!({ "extra_args": ["--x", "a b"] })));
        assert_eq!(form.args_text(), "--x 'a b'");
        assert!(form.advanced_open(), "the prefilled arguments show");
        assert_eq!(request_of(&form).extra_args, strings(&["--x", "a b"]));
    }

    /// A stored in-place launch on `r1`'s `dev`.
    fn in_place_config() -> SpawnConfig {
        stored_config(&json!({
            "target": { "kind": "single", "repo_id": "r1", "branch_name": "dev",
                "base_branch": null, "use_worktree": false },
        }))
    }

    #[test]
    fn a_duplicate_prefill_keeps_base_and_worktree_after_load_target() {
        let mut form = duplicated(stored_config(&json!({})));
        assert_eq!(form.base(), "origin/dev");
        assert!(form.use_worktree());
        form.on_message(
            &HostKey::Local,
            &branches("r1", Some("main"), &["main"], &["origin/main"]),
        );
        assert_eq!(form.base(), "origin/dev", "the branch list leaves it");
        let in_place = duplicated(in_place_config());
        assert!(!in_place.use_worktree());
        assert_eq!(
            in_place.branch(),
            "dev",
            "an in-place duplicate runs on the source's branch, as the daemon's does"
        );
    }

    #[test]
    fn a_shift_duplicate_never_reuses_the_source_branch() {
        let mut form = duplicated(stored_config(&json!({})));
        assert_ne!(form.branch(), "feat/dup");
        form.on_suggestion(&Target::repo(&HostKey::Local, "r1"), "wt/fresh-owl");
        assert_eq!(
            form.branch(),
            "wt/fresh-owl",
            "the branch follows suggestions as a fresh spawn's does"
        );
        let (request, _, _) = form.build_request();
        assert!(
            matches!(&request.target, SpawnTarget::Single { branch_name, .. } if branch_name == "wt/fresh-owl"),
            "{:?}",
            request.target
        );
        let mut in_place_default = repo("r1");
        in_place_default.default_use_worktree = false;
        let (form, sent) = duplicate_on(
            &duplicate_setup(in_place_default),
            stored_config(&json!({})),
        );
        assert!(form.use_worktree());
        assert_ne!(form.branch(), "feat/dup");
        assert!(
            has(
                &sent,
                &ClientMessage::SuggestBranchName {
                    target: SuggestTarget::Repo {
                        repo_id: "r1".to_owned()
                    },
                    request_id: None,
                }
            ),
            "the worktree the prefill turned on asks for a fresh branch: sent {sent:?}"
        );
    }

    #[test]
    fn a_prefilled_worktree_toggle_does_not_change_the_repo_default() {
        let in_place = duplicated(in_place_config());
        let (_, _, change) = in_place.build_request();
        assert!(change.is_none(), "sent {change:?}");
        let mut toggled = duplicated(in_place_config());
        press(&mut toggled, &Control::UseWorktree);
        press(&mut toggled, &Control::UseWorktree);
        let (_, _, change) = toggled.build_request();
        assert!(
            matches!(&change, Some(ClientMessage::SetRepoWorktreeDefault { repo_id, value: false }) if repo_id == "r1"),
            "the user's own choice is saved: sent {change:?}"
        );
    }

    #[test]
    fn pin_opens_existing_mode_on_the_pinned_worktree() {
        let lock = Lock::from_group(&HostKey::Local, &single_group("C:/wt/wt.feat/r1", "stale"))
            .expect("a lock");
        let (mut form, sent) = locked_setup(lock).open(&mut BranchCache::default());
        assert!(has(
            &sent,
            &ClientMessage::ListWorktrees {
                repo_id: "r1".to_owned()
            }
        ));
        assert_eq!(form.target(), &Target::repo(&HostKey::Local, "r1"));
        assert!(form.target_locked());
        assert!(form.use_worktree(), "on, though r1 defaults to in place");
        assert_eq!(form.mode(), WorktreeMode::Existing);
        assert_eq!(form.existing_selected(), Some("C:/wt/wt.feat/r1"));
        assert_eq!(
            form.focused(),
            Control::Existing("C:/wt/wt.feat/r1".to_owned())
        );
        assert!(form.can_submit(), "the pin is on offer before the list");
        form.on_message(
            &HostKey::Local,
            &DaemonMessage::Worktrees {
                repo_id: "r1".to_owned(),
                worktrees: vec![worktree("C:/wt/other", "o", RootWorktreeStatus::Stale)],
            },
        );
        let keys: Vec<&str> = form
            .existing_options()
            .iter()
            .map(|o| o.key.as_str())
            .collect();
        assert_eq!(
            keys,
            ["C:/wt/wt.feat/r1", "C:/wt/other"],
            "a pin the list lacks stays, first"
        );
        let spawn = submission(form.submit(&mut BranchCache::default()));
        let SpawnTarget::Single {
            existing_worktree,
            branch_name,
            ..
        } = spawn.request.target
        else {
            panic!("a single-repo spawn");
        };
        assert_eq!(existing_worktree.as_deref(), Some("C:/wt/wt.feat/r1"));
        assert_eq!(branch_name, "feat/x");
        assert!(
            spawn.default_change.is_none(),
            "the pin's worktree does not become r1's default"
        );
    }

    #[cfg(windows)]
    #[test]
    fn pin_adopts_the_lists_spelling_of_its_path() {
        let lock = Lock::from_group(&HostKey::Local, &single_group("C:/wt/wt.feat/r1", "active"))
            .expect("a lock");
        let mut form = locked_setup(lock).open(&mut BranchCache::default()).0;
        form.on_message(
            &HostKey::Local,
            &DaemonMessage::Worktrees {
                repo_id: "r1".to_owned(),
                worktrees: vec![worktree(
                    r"c:\WT\wt.feat\r1",
                    "feat/x",
                    RootWorktreeStatus::Active,
                )],
            },
        );
        assert_eq!(form.existing_options().len(), 1, "no synthetic twin");
        assert_eq!(form.existing_selected(), Some(r"c:\WT\wt.feat\r1"));
        assert_eq!(
            form.focused(),
            Control::Existing(r"c:\WT\wt.feat\r1".to_owned())
        );
        assert!(same_key("C:/A/b", r"c:\a\B"));
        assert!(!same_key("C:/a/b", "C:/a/c"));
    }

    #[test]
    fn workspace_pin_binds_the_groups_members() {
        let entry: RootWorktreeEntry = serde_json::from_value(json!({
            "path": "C:/wt/wt.feat/w1", "anchor": "w1", "branch_slug": "feat",
            "members": [], "status": { "kind": "detached" }, "session_id": "s1",
            "size_bytes": null, "last_modified_unix": null,
            "launch": { "kind": "workspace", "workspace_id": "w1", "branch": null,
                "members": [{ "repo_id": "r1", "path": "C:/wt/wt.feat/w1/r1" }] },
        }))
        .expect("root entry fixture");
        let mut setup = Setup::repos(vec![repo("r1"), repo("r2")]);
        setup.workspaces = vec![workspace("w1", &["r1", "r2"])];
        setup.lock = Lock::from_group(&HostKey::Local, &entry);
        let (form, sent) = setup.open(&mut BranchCache::default());
        assert!(has(&sent, &ClientMessage::InspectWorktreesRoot));
        assert_eq!(form.target(), &Target::workspace(&HostKey::Local, "w1"));
        assert_eq!(
            form.existing_note().as_deref(),
            Some("1 member bound; 1 to be created")
        );
        let mut unknown = entry;
        unknown.launch = Some(WorktreeLaunchTarget::Unknown);
        assert!(Lock::from_group(&HostKey::Local, &unknown).is_none());
    }

    /// A stored Claude spawn of `mode` routed to `DeepSeek`.
    fn deepseek_config(mode: &str) -> SpawnConfig {
        serde_json::from_value(json!({
            "target": { "kind": "standalone" },
            "mode": mode,
            "dangerously_skip_permissions": false,
            "agent": { "agent": "claude", "options": { "provider": "deepseek" } },
        }))
        .expect("spawn config fixture")
    }

    /// Claude's provider in its Settings.
    fn provider_setting(provider: &str) -> BTreeMap<AgentId, OptionValues> {
        claude_settings(&[("provider", provider)])
    }

    /// The provider the form's spawn request carries; `None` for the
    /// default, which is not sent, and for a plain shell.
    fn sent_provider(form: &SpawnForm) -> Option<String> {
        option_of(&form.build_request().0, "provider")
    }

    /// The provider the form shows.
    fn provider_of(form: &SpawnForm) -> Option<OptionValue> {
        form.option_value("provider")
    }

    fn provider_stops(form: &SpawnForm) -> Vec<Control> {
        form.controls()
            .into_iter()
            .filter(|control| matches!(control, Control::FieldChoice { field, .. } if field == "provider"))
            .collect()
    }

    #[test]
    fn a_deepseek_duplicate_prefill_keeps_the_provider() {
        let form = duplicated(stored_config(&json!({
            "agent": { "agent": "claude", "options": { "permission_mode": null, "provider": "deepseek" } },
        })));
        assert_eq!(provider_of(&form), Some(text("deepseek")));
        assert_eq!(sent_provider(&form).as_deref(), Some("deepseek"));

        let mut r1 = repo("r1");
        r1.last_spawn_config = Some(deepseek_config("interactive"));
        let setup = duplicate_setup(r1).settings(provider_setting("deepseek"));
        let anthropic = duplicate_on(&setup, stored_config(&json!({}))).0;
        assert_eq!(
            provider_of(&anthropic),
            Some(text("anthropic")),
            "an Anthropic source beats the last spawn and the default"
        );
    }

    #[test]
    fn the_default_seeds_the_form() {
        let form = Setup::repos(vec![repo("r1")])
            .settings(provider_setting("deepseek"))
            .open(&mut BranchCache::default())
            .0;
        assert_eq!(provider_of(&form), Some(text("deepseek")));
        assert_eq!(sent_provider(&form).as_deref(), Some("deepseek"));
        let ring = form.controls();
        let after_runtime = ring
            .iter()
            .position(|c| *c == Control::Runtime(Runtime::PlainShell))
            .map(|at| at + 1);
        assert_eq!(
            ring.iter()
                .position(|c| *c == choice("provider", "anthropic")),
            after_runtime,
            "the row's stops follow the runtime line"
        );
        assert_eq!(
            provider_stops(&form),
            [
                choice("provider", "anthropic"),
                choice("provider", "deepseek")
            ]
        );

        let unset = open_repo(repo("r1"));
        assert_eq!(provider_of(&unset), Some(text("anthropic")));
        let unknown = Setup::repos(vec![repo("r1")])
            .settings(provider_setting("bedrock"))
            .open(&mut BranchCache::default())
            .0;
        assert_eq!(
            provider_of(&unknown),
            Some(text("anthropic")),
            "an unknown default seeds Anthropic"
        );
    }

    #[test]
    fn the_last_spawn_value_beats_the_agent_setting() {
        let mut r1 = repo("r1");
        let mut last = deepseek_config("interactive");
        if let Some(selection) = &mut last.agent {
            selection
                .options
                .insert("permission_mode".to_owned(), text("accept_edits"));
        }
        r1.last_spawn_config = Some(last);
        let settings = claude_settings(&[("permission_mode", "plan")]);
        let form = Setup::repos(vec![r1.clone()])
            .settings(settings.clone())
            .open(&mut BranchCache::default())
            .0;
        assert_eq!(provider_of(&form), Some(text("deepseek")));
        assert_eq!(
            form.option_value("permission_mode"),
            Some(text("accept_edits")),
            "every field of the agent follows its last spawn"
        );

        let mut form = Setup::repos(vec![repo("r0"), r1])
            .settings(settings)
            .open(&mut BranchCache::default())
            .0;
        assert_eq!(provider_of(&form), Some(text("anthropic")));
        assert_eq!(form.option_value("permission_mode"), Some(text("plan")));
        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r1")),
        );
        assert_eq!(
            provider_of(&form),
            Some(text("deepseek")),
            "a target switch follows the new target's last spawn"
        );
        press(&mut form, &choice("provider", "anthropic"));
        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r0")),
        );
        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r1")),
        );
        assert_eq!(
            provider_of(&form),
            Some(text("anthropic")),
            "a chosen provider holds across target switches"
        );
    }

    /// The provider a dialog over `last` opens on, with a `DeepSeek`
    /// Settings value.
    fn seeded_over_deepseek_default(last: SpawnConfig) -> Option<OptionValue> {
        let mut r1 = repo("r1");
        r1.last_spawn_config = Some(last);
        let mut form = Setup::repos(vec![r1])
            .settings(provider_setting("deepseek"))
            .open(&mut BranchCache::default())
            .0;
        press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
        provider_of(&form)
    }

    #[test]
    fn a_plain_shell_duplicate_keeps_the_targets_last_spawn_values() {
        let mut r1 = repo("r1");
        let mut last = deepseek_config("interactive");
        if let Some(selection) = &mut last.agent {
            selection
                .options
                .insert("permission_mode".to_owned(), text("accept_edits"));
        }
        r1.last_spawn_config = Some(last);
        let mut form = duplicate_on(
            &duplicate_setup(r1),
            stored_config(&json!({ "mode": "plain_shell", "agent": null })),
        )
        .0;
        press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
        assert_eq!(provider_of(&form), Some(text("deepseek")));
        assert_eq!(
            form.option_value("permission_mode"),
            Some(text("accept_edits")),
            "the last spawn's value, not the Settings value"
        );
    }

    #[test]
    fn an_offline_groups_note_says_it_is_offline() {
        let offline = TargetGroup {
            host: HostKey::Remote("box".to_owned()),
            label: "lab".to_owned(),
            offline: true,
            targets: Vec::new(),
        };
        assert_eq!(offline.no_repos_note(), "lab is offline");

        let online = TargetGroup {
            offline: false,
            ..offline
        };
        assert_eq!(online.no_repos_note(), "No repos on lab yet.");
    }

    #[test]
    fn a_target_switch_reseeds_the_fields_the_user_did_not_set() {
        let mut r1 = repo("r1");
        let mut last = deepseek_config("interactive");
        if let Some(selection) = &mut last.agent {
            selection
                .options
                .insert("permission_mode".to_owned(), text("plan"));
        }
        r1.last_spawn_config = Some(last);
        let mut form = Setup::repos(vec![repo("r0"), r1])
            .open(&mut BranchCache::default())
            .0;
        press(&mut form, &Control::AdvancedToggle);
        form.edit_option_text("model", "mine");
        press(
            &mut form,
            &Control::Target(Target::repo(&HostKey::Local, "r1")),
        );
        assert_eq!(provider_of(&form), Some(text("deepseek")));
        assert_eq!(form.option_value("permission_mode"), Some(text("plan")));
        assert_eq!(
            form.option_value("model"),
            Some(text("mine")),
            "the typed model stays"
        );
    }

    #[test]
    fn a_plain_shell_duplicate_does_not_pin_the_provider() {
        let setup = duplicate_setup(repo("r1")).settings(provider_setting("deepseek"));
        let mut form = duplicate_on(
            &setup,
            stored_config(&json!({ "mode": "plain_shell", "agent": null })),
        )
        .0;
        assert_eq!(form.runtime(), Runtime::PlainShell);
        press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
        assert_eq!(
            provider_of(&form),
            Some(text("deepseek")),
            "a plain shell's Anthropic options do not pin the provider"
        );
    }

    #[test]
    fn a_last_anthropic_spawn_beats_a_deepseek_default() {
        assert_eq!(
            seeded_over_deepseek_default(config("claude", "interactive")),
            Some(text("anthropic")),
            "a Claude last spawn with no provider field went to Anthropic"
        );
        let mut unknown = config("claude", "interactive");
        unknown.agent = Some(AgentSelection {
            agent: claude_id(),
            options: OptionValues::from([("provider".to_owned(), text("bedrock"))]),
        });
        assert_eq!(
            seeded_over_deepseek_default(unknown),
            Some(text("anthropic")),
            "an unknown last provider counts as Anthropic"
        );
        assert_eq!(
            seeded_over_deepseek_default(config("claude", "plain_shell")),
            Some(text("deepseek")),
            "a plain-shell last spawn leaves the default"
        );
    }

    #[test]
    fn a_plain_shell_sends_no_provider() {
        let mut form = Setup::repos(vec![repo("r1")])
            .settings(provider_setting("deepseek"))
            .open(&mut BranchCache::default())
            .0;
        press(&mut form, &Control::Runtime(Runtime::PlainShell));
        assert_eq!(provider_of(&form), None, "a plain shell hides the row");
        assert_eq!(provider_stops(&form), Vec::<Control>::new());
        assert_eq!(
            sent_provider(&form),
            None,
            "a plain shell carries no agent options"
        );
        press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
        assert_eq!(sent_provider(&form).as_deref(), Some("deepseek"));
    }

    #[test]
    fn switching_claude_shell_claude_keeps_the_choice() {
        let mut form = open_repo(repo("r1"));
        press(&mut form, &choice("provider", "deepseek"));
        press(&mut form, &Control::Runtime(Runtime::PlainShell));
        press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
        assert_eq!(provider_of(&form), Some(text("deepseek")));
        assert_eq!(sent_provider(&form).as_deref(), Some("deepseek"));
    }

    #[test]
    fn deepseek_hides_the_alias_chips_and_sets_the_placeholder() {
        let model = |form: &SpawnForm| {
            form.option_fields()
                .into_iter()
                .find(|field| field.id == "model")
                .map(|field| field.editor)
        };
        let mut form = open_repo(repo("r1"));
        press(&mut form, &Control::AdvancedToggle);
        assert_eq!(
            model(&form),
            Some(FieldEditor::Model {
                placeholder: Some("CLI default".to_owned()),
                suggestions: ["fable", "opus", "sonnet", "haiku"]
                    .map(str::to_owned)
                    .to_vec(),
            })
        );
        press(&mut form, &choice("provider", "deepseek"));
        assert_eq!(
            model(&form),
            Some(FieldEditor::Model {
                placeholder: Some("deepseek-flash".to_owned()),
                suggestions: Vec::new(),
            })
        );
        assert!(!form.controls().contains(&Control::FieldSuggestion {
            field: "model".to_owned(),
            value: "opus".to_owned(),
        }));
        press(&mut form, &Control::Runtime(Runtime::PlainShell));
        assert_eq!(model(&form), None, "a plain shell has no model field");
    }
}
