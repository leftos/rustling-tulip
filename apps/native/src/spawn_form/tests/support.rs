//! Fixtures and helpers the test files share.

use super::*;

fn wire(msg: &ClientMessage) -> serde_json::Value {
    serde_json::to_value(msg).expect("a message encodes")
}

pub(super) fn has(sent: &[ClientMessage], msg: &ClientMessage) -> bool {
    sent.iter().any(|m| wire(m) == wire(msg))
}

pub(super) fn same(sent: &[ClientMessage], expected: &[ClientMessage]) -> bool {
    sent.iter().map(wire).eq(expected.iter().map(wire))
}

pub(super) fn repo(id: &str) -> RepoEntry {
    serde_json::from_value(json!({ "id": id, "name": id, "path": format!("C:/{id}") }))
        .expect("repo fixture")
}

pub(super) fn workspace(id: &str, members: &[&str]) -> WorkspaceEntry {
    serde_json::from_value(json!({ "id": id, "name": id, "member_repo_ids": members }))
        .expect("workspace fixture")
}

pub(super) fn config(kind: &str, mode: &str) -> SpawnConfig {
    serde_json::from_value(json!({
        "target": { "kind": "standalone" },
        "mode": mode,
        "dangerously_skip_permissions": false,
        "agent": (mode != "plain_shell").then(|| json!({ "agent": kind, "options": {} })),
    }))
    .expect("spawn config fixture")
}

pub(super) fn claude_id() -> AgentId {
    AgentId("claude".to_owned())
}

pub(super) fn text(value: &str) -> OptionValue {
    OptionValue::Text(value.to_owned())
}

/// The text option `id` that `request` carries.
pub(super) fn option_of(request: &SpawnRequest, id: &str) -> Option<String> {
    match request.agent.as_ref()?.options.get(id)? {
        OptionValue::Text(value) => Some(value.clone()),
        _ => None,
    }
}

/// The Claude permission mode `request` carries.
pub(super) fn mode_of(request: &SpawnRequest) -> Option<String> {
    option_of(request, "permission_mode")
}

/// The Claude model `request` carries.
pub(super) fn model_of(request: &SpawnRequest) -> Option<String> {
    option_of(request, "model")
}

/// The control of choice `choice` (its selector part) of field `field`.
pub(super) fn choice(field: &str, choice: &str) -> Control {
    Control::FieldChoice {
        field: field.to_owned(),
        choice: choice.to_owned(),
    }
}

/// Claude's Settings values `pairs`.
pub(super) fn claude_settings(pairs: &[(&str, &str)]) -> BTreeMap<AgentId, OptionValues> {
    BTreeMap::from([(
        claude_id(),
        pairs
            .iter()
            .map(|(id, value)| ((*id).to_owned(), text(value)))
            .collect(),
    )])
}

pub(super) fn session_in(repo_id: Option<&str>, workspace_id: Option<&str>) -> SessionSnapshot {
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

pub(super) fn tabs(current: Option<&str>, others: &[&str]) -> TabChoices {
    let choice = |id: &str| TabChoice {
        id: id.to_owned(),
        name: format!("{id} name"),
    };
    TabChoices {
        current: current.map(choice),
        others: others.iter().map(|id| choice(id)).collect(),
    }
}

pub(super) struct Setup {
    pub(super) repos: Vec<RepoEntry>,
    pub(super) workspaces: Vec<WorkspaceEntry>,
    pub(super) focused: Option<SessionSnapshot>,
    pub(super) tabs: TabChoices,
    pub(super) agents: Vec<AgentDescriptor>,
    pub(super) agent_settings: BTreeMap<AgentId, OptionValues>,
    pub(super) lock: Option<Lock>,
    /// The hosts connected beside This PC.
    pub(super) others: Vec<HostInputs>,
}

/// This PC holding `repos` and `workspaces`, with every agent and no
/// Settings values.
pub(super) fn this_pc(repos: Vec<RepoEntry>, workspaces: Vec<WorkspaceEntry>) -> HostInputs {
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
    pub(super) fn repos(repos: Vec<RepoEntry>) -> Self {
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
    pub(super) fn settings(mut self, settings: BTreeMap<AgentId, OptionValues>) -> Self {
        self.agent_settings = settings;
        self
    }

    pub(super) fn open(&self, cache: &mut BranchCache) -> (SpawnForm, Vec<ClientMessage>) {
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

pub(super) fn open_repo(repo: RepoEntry) -> SpawnForm {
    Setup::repos(vec![repo]).open(&mut BranchCache::default()).0
}

/// `repo(id)` as a folder that is not a git repository.
pub(super) fn plain(id: &str) -> RepoEntry {
    RepoEntry {
        is_git: false,
        ..repo(id)
    }
}

pub(super) fn press(form: &mut SpawnForm, control: &Control) -> Outcome {
    form.press(control, &mut BranchCache::default(), Instant::now())
}

pub(super) fn branches(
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

pub(super) fn submission(outcome: Outcome) -> Submission {
    match outcome {
        Outcome::Spawn(submission) => *submission,
        other => panic!("expected a spawn, got {other:?}"),
    }
}

pub(super) fn worktree(path: &str, branch: &str, status: RootWorktreeStatus) -> WorktreeInfo {
    WorktreeInfo {
        branch: branch.to_owned(),
        path: path.to_owned(),
        status,
        group_path: None,
        size_bytes: None,
        last_modified_unix: None,
    }
}

/// The remote host the multi-host cases connect beside This PC.
pub(super) fn box_host() -> HostKey {
    HostKey::Remote("box".to_owned())
}

/// The remote host holding `repos`, listing `agents`, with Settings
/// values `settings`.
pub(super) fn box_inputs(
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

/// Claude on repo `r1` with a branch name, so Spawn can go.
pub(super) fn ready_form() -> SpawnForm {
    let mut form = open_repo(repo("r1"));
    form.branch.value = "b".to_owned();
    form
}

pub(super) fn request_of(form: &SpawnForm) -> SpawnRequest {
    form.build_request().0
}

pub(super) fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

pub(super) fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

/// A group under the worktrees root that launches into `r1` at `path`.
pub(super) fn single_group(path: &str, status: &str) -> RootWorktreeEntry {
    serde_json::from_value(json!({
        "path": "C:/wt/wt.feat/r1", "anchor": "r1", "branch_slug": "feat",
        "members": [], "status": { "kind": status }, "session_id": null,
        "size_bytes": null, "last_modified_unix": null,
        "launch": { "kind": "single", "repo_id": "r1", "branch": "feat/x",
            "worktree_path": path },
    }))
    .expect("root entry fixture")
}

pub(super) fn locked_setup(lock: Lock) -> Setup {
    let mut plain = repo("r1");
    plain.default_use_worktree = false;
    let mut setup = Setup::repos(vec![plain, repo("r2")]);
    setup.lock = Some(lock);
    setup
}

/// A stored spawn config on `r1`, with `fields` laid over a claude,
/// interactive, untrusted launch on `feat/dup` from `origin/dev`.
pub(super) fn stored_config(fields: &serde_json::Value) -> SpawnConfig {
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
pub(super) fn duplicate_on(setup: &Setup, config: SpawnConfig) -> (SpawnForm, Vec<ClientMessage>) {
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
pub(super) fn duplicate_setup(r1: RepoEntry) -> Setup {
    let mut setup = Setup::repos(vec![r1, repo("r2")])
        .settings(claude_settings(&[("permission_mode", "plan")]));
    setup.lock = Some(Lock::for_target(Target::repo(&HostKey::Local, "r1")));
    setup
}

/// The dialog a Shift-duplicate opens on `r1`, over its Settings, with
/// `config` applied.
pub(super) fn duplicated(config: SpawnConfig) -> SpawnForm {
    duplicate_on(&duplicate_setup(repo("r1")), config).0
}
