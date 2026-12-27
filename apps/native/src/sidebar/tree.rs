//! Builds the repos view's containers and leaves: which container a session or
//! run lands in, what nests under it, and the keys of containers and folds.

use protocol::{
    AgentDescriptor, DispatchRunSnapshot, RepoEntry, SessionKind, SessionMode, SessionRole,
    SessionSnapshot, WorkspaceEntry,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use super::host_slice::host_container_key;
use super::labels::{
    agent_up_given, display_label, launch_summary, leaf_tooltip, runtime_label, subline,
};
use super::order::{
    apply_container_order, apply_session_order, cmp_ci, member_repo_ids, normalize_fs_path,
    own_member_holds, path_leaf_name, run_container,
};
use super::rows::{Container, ContainerKind, CwdHome, Leaf, LeafKind, LeafState, TreeInputs};
use super::{deepest_repo_for_cwd, find_container_for_cwd};
use crate::runtime_icon::runtime_icon;
use crate::target::HostKey;

/// Sessions grouped by the container that will hold them.
#[derive(Default)]
pub(super) struct Groups<'a> {
    pub(super) workspaces: HashMap<&'a str, Vec<&'a SessionSnapshot>>,
    pub(super) repos: HashMap<&'a str, Vec<&'a SessionSnapshot>>,
    dirs: BTreeMap<String, Vec<&'a SessionSnapshot>>,
    shells: Vec<&'a SessionSnapshot>,
    detached: Vec<&'a SessionSnapshot>,
    /// Dispatch runs by the key of the container that holds them.
    runs: HashMap<String, Vec<&'a DispatchRunSnapshot>>,
}

impl<'a> Groups<'a> {
    /// Files dispatch run `run` under its repo or workspace, else under a
    /// Dir container for its folder, which is made when no session sits
    /// there.
    fn place_run(
        &mut self,
        run: &'a DispatchRunSnapshot,
        inputs: &TreeInputs<'a>,
        members: &HashSet<&str>,
    ) {
        let key = match run_container(run, inputs.repos, inputs.workspaces, members) {
            CwdHome::Workspace(id) => container_key(ContainerKind::Workspace, &id),
            CwdHome::Repo(id) => container_key(ContainerKind::Repo, &id),
            CwdHome::Dir(path) => {
                let key = container_key(ContainerKind::Dir, &path);
                self.dirs.entry(path).or_default();
                key
            }
        };
        self.runs.entry(key).or_default().push(run);
    }

    pub(super) fn place(
        &mut self,
        s: &'a SessionSnapshot,
        inputs: &TreeInputs<'a>,
        members: &HashSet<&str>,
    ) {
        match session_home(s, inputs.repos, inputs.workspaces, members) {
            SessionHome::Workspace(id) => self.workspaces.entry(id).or_default().push(s),
            SessionHome::Repo(id) => self.repos.entry(id).or_default().push(s),
            SessionHome::Dir(path) => self.dirs.entry(path).or_default().push(s),
            SessionHome::Shell => self.shells.push(s),
            SessionHome::Detached => self.detached.push(s),
        }
    }
}

/// The repos-view container a session's leaf sits in.
pub(super) enum SessionHome<'r> {
    Workspace(&'r str),
    Repo(&'r str),
    Dir(String),
    Shell,
    Detached,
}

impl SessionHome<'_> {
    /// The key [`crate::sidebar::order::active_container_keys`] gives this home; `None` for a
    /// shell, folder or Detached row, which no filter cuts.
    pub(super) fn active_key(&self) -> Option<String> {
        match self {
            Self::Workspace(id) => Some(container_key(ContainerKind::Workspace, id)),
            Self::Repo(id) => Some(container_key(ContainerKind::Repo, id)),
            Self::Dir(_) | Self::Shell | Self::Detached => None,
        }
    }
}

/// Where session `s`'s leaf sits: a plain shell or a standalone session by
/// its folder (a standalone shell an agent was typed into reports
/// Interactive) unless its own member holds that folder more deeply than the
/// repo matching it ([`own_member_holds`]), else a standalone session among
/// the shells, any other under the workspace or repo it was spawned for; one
/// whose workspace or repo is no longer registered under Detached.
pub(super) fn session_home<'r>(
    s: &SessionSnapshot,
    repos: &'r [RepoEntry],
    workspaces: &'r [WorkspaceEntry],
    members: &HashSet<&str>,
) -> SessionHome<'r> {
    let workspace = |id: &str| {
        workspaces
            .iter()
            .find(|w| w.id == id)
            .map_or(SessionHome::Detached, |w| SessionHome::Workspace(&w.id))
    };
    let repo = |id: &str| {
        repos
            .iter()
            .find(|r| r.id == id)
            .map_or(SessionHome::Detached, |r| SessionHome::Repo(&r.id))
    };
    if (s.mode == SessionMode::PlainShell || s.kind == SessionKind::Standalone)
        && let Some(cwd) = s.current_cwd.as_deref().filter(|cwd| !cwd.is_empty())
        && !deepest_repo_for_cwd(cwd, repos).is_some_and(|repo| own_member_holds(s, cwd, repo))
    {
        return match find_container_for_cwd(cwd, repos, workspaces, members) {
            CwdHome::Workspace(id) => workspace(&id),
            CwdHome::Repo(id) => repo(&id),
            CwdHome::Dir(_) if s.kind == SessionKind::Standalone => SessionHome::Shell,
            CwdHome::Dir(path) => SessionHome::Dir(path),
        };
    }
    if s.kind == SessionKind::Standalone {
        return SessionHome::Shell;
    }
    if let Some(id) = s.workspace_id.as_deref() {
        return workspace(id);
    }
    s.members
        .first()
        .map(|m| m.repo_id.as_str())
        .filter(|id| !members.contains(id))
        .map_or(SessionHome::Detached, repo)
}

/// The repos view: workspaces and repos (manual order first, the rest
/// alphabetically), then standalone shells, then unregistered directories,
/// then Detached when it holds anything. A dispatch run a listed session
/// dispatched nests right after that session's leaf ([`nest_runs`]); each
/// container's other runs follow its sessions, newest first.
pub fn build_containers(inputs: &TreeInputs<'_>) -> Vec<Container> {
    let members = member_repo_ids(inputs.workspaces);
    let conversations = conversation_ids(inputs.sessions);
    let mut groups = Groups::default();
    for s in inputs.sessions {
        groups.place(s, inputs, &members);
    }
    for run in inputs.runs {
        if host_conversation(run, &conversations).is_none() {
            groups.place_run(run, inputs, &members);
        }
    }
    let mut out = apply_container_order(
        workspace_containers(inputs, &mut groups),
        repo_containers(inputs, &mut groups, &members),
        inputs.container_order,
    );
    let mut shells: Vec<Container> = groups
        .shells
        .iter()
        .map(|s| {
            container(
                inputs,
                ContainerKind::Shell,
                &s.id,
                display_label(s, inputs.label_agents),
                vec![s],
            )
        })
        .collect();
    shells.sort_by(|a, b| cmp_ci(&a.name, &b.name));
    out.append(&mut shells);
    let mut dirs: Vec<Container> = std::mem::take(&mut groups.dirs)
        .into_iter()
        .map(|(path, sessions)| {
            container(
                inputs,
                ContainerKind::Dir,
                &path,
                path_leaf_name(&path),
                sessions,
            )
        })
        .collect();
    dirs.sort_by(|a, b| cmp_ci(&a.name, &b.name));
    out.append(&mut dirs);
    if !groups.detached.is_empty() {
        let detached = std::mem::take(&mut groups.detached);
        out.push(container(
            inputs,
            ContainerKind::Detached,
            "",
            "Detached".to_owned(),
            detached,
        ));
    }
    for container in &mut out {
        if let Some(runs) = groups.runs.remove(&container.key) {
            append_runs(container, runs, inputs.show_finished_subagents);
        }
    }
    nest_runs(&mut out, inputs, &conversations);
    out
}

/// The agent conversations `sessions` run.
fn conversation_ids(sessions: &[SessionSnapshot]) -> HashSet<&str> {
    sessions
        .iter()
        .filter_map(|s| s.conversation_id.as_deref())
        .collect()
}

/// The conversation of the listed session that dispatched `run`; `None`
/// when no session of `conversations` did.
fn host_conversation<'a>(
    run: &'a DispatchRunSnapshot,
    conversations: &HashSet<&str>,
) -> Option<&'a str> {
    run.session_id
        .as_deref()
        .filter(|id| conversations.contains(id))
}

/// What the nested-row builders fold by and which subagent rows they keep.
#[derive(Clone, Copy)]
pub(super) struct NestOptions<'a> {
    /// The containers the user folded.
    pub(super) collapsed: &'a BTreeSet<String>,
    /// Whether a finished subagent row shows.
    pub(super) show_finished: bool,
}

/// Nests each subagent a listed session started, then each run it
/// dispatched, under the first session leaf of `containers`, in their order,
/// that runs its conversation.
fn nest_runs<'a>(
    containers: &mut [Container],
    inputs: &TreeInputs<'a>,
    conversations: &HashSet<&str>,
) {
    let mut runs: HashMap<&'a str, Vec<&'a DispatchRunSnapshot>> = HashMap::new();
    for run in inputs.runs {
        if let Some(conversation) = host_conversation(run, conversations) {
            runs.entry(conversation).or_default().push(run);
        }
    }
    let sessions: HashMap<&str, &'a SessionSnapshot> =
        inputs.sessions.iter().map(|s| (s.id.as_str(), s)).collect();
    for container in containers {
        let mut at = 0;
        while at < container.leaves.len() {
            let host = if container.leaves[at].kind == LeafKind::Session {
                sessions.get(container.leaves[at].id.as_str()).copied()
            } else {
                None
            };
            if let Some(host) = host {
                let host_runs = host
                    .conversation_id
                    .as_deref()
                    .and_then(|conversation| runs.remove(conversation))
                    .unwrap_or_default();
                let shown =
                    crate::subagents::shown(&host.subagents, inputs.show_finished_subagents);
                if !shown.is_empty() || !host_runs.is_empty() {
                    at += nest_after(
                        &mut container.leaves,
                        at,
                        host,
                        host_runs,
                        NestOptions {
                            collapsed: inputs.collapsed,
                            show_finished: inputs.show_finished_subagents,
                        },
                    );
                }
            }
            at += 1;
        }
    }
}

/// Puts a leaf per subagent of `host_session` in its list's order, then a
/// leaf per run of `runs`, oldest first, each run's own subagents right
/// after it, right after the session leaf at `at`, and sets that leaf's
/// nested counts and fold from `collapsed`; returns how many went in.
pub(super) fn nest_after(
    leaves: &mut Vec<Leaf>,
    at: usize,
    host_session: &SessionSnapshot,
    mut runs: Vec<&DispatchRunSnapshot>,
    options: NestOptions<'_>,
) -> usize {
    let Some(host) = leaves.get_mut(at) else {
        return 0;
    };
    runs.sort_by(|a, b| {
        a.started_at
            .cmp(&b.started_at)
            .then_with(|| a.run_id.cmp(&b.run_id))
    });
    let subagents = crate::subagents::shown(&host_session.subagents, options.show_finished);
    let run_subagents: usize = runs
        .iter()
        .map(|run| crate::subagents::shown(&run.subagents, options.show_finished).len())
        .sum();
    host.nested_subagents = subagents.len() + run_subagents;
    host.nested = host.nested_subagents + runs.len();
    host.collapsed = options
        .collapsed
        .contains(&session_fold_key(&host.host, &host.id));
    let (host_key, host_id) = (host.host.clone(), host.id.clone());
    let mut nested: Vec<Leaf> = subagents
        .into_iter()
        .map(|snapshot| crate::subagents::subagent_leaf(&host_key, &host_id, snapshot))
        .collect();
    for run in runs {
        nested.push(Leaf {
            depth: 1,
            host_session: Some(host_id.clone()),
            ..crate::dispatch_runs::dispatch_leaf(run, &host_key)
        });
        nested.extend(run_subagent_leaves(
            &host_key,
            run,
            Some(&host_id),
            1,
            options.show_finished,
        ));
    }
    let count = nested.len();
    let after = at + 1;
    leaves.splice(after..after, nested);
    count
}

/// One leaf per subagent `run` lists, in its order, each drawing
/// `run_depth` levels below the run's own row.
pub(super) fn run_subagent_leaves(
    host: &HostKey,
    run: &DispatchRunSnapshot,
    host_session: Option<&str>,
    run_depth: u8,
    show_finished: bool,
) -> Vec<Leaf> {
    crate::subagents::shown(&run.subagents, show_finished)
        .into_iter()
        .map(|snapshot| {
            crate::subagents::run_subagent_leaf(host, run, host_session, run_depth, snapshot)
        })
        .collect()
}

/// Appends a leaf per dispatch run to `container`, after its sessions,
/// newest first; the manual session order never moves them.
fn append_runs(
    container: &mut Container,
    mut runs: Vec<&DispatchRunSnapshot>,
    show_finished: bool,
) {
    crate::dispatch_runs::sort_newest_first(&mut runs);
    for run in runs {
        container
            .leaves
            .push(crate::dispatch_runs::dispatch_leaf(run, &HostKey::Local));
        container.leaves.extend(run_subagent_leaves(
            &HostKey::Local,
            run,
            None,
            0,
            show_finished,
        ));
    }
}

fn workspace_containers(inputs: &TreeInputs<'_>, groups: &mut Groups<'_>) -> Vec<Container> {
    let mut workspaces: Vec<&WorkspaceEntry> = inputs.workspaces.iter().collect();
    workspaces.sort_by(|a, b| cmp_ci(&a.name, &b.name));
    workspaces
        .into_iter()
        .map(|w| {
            let sessions = groups.workspaces.remove(w.id.as_str()).unwrap_or_default();
            container(
                inputs,
                ContainerKind::Workspace,
                &w.id,
                w.name.clone(),
                sessions,
            )
        })
        .collect()
}

fn repo_containers(
    inputs: &TreeInputs<'_>,
    groups: &mut Groups<'_>,
    members: &HashSet<&str>,
) -> Vec<Container> {
    let mut repos: Vec<&RepoEntry> = inputs
        .repos
        .iter()
        .filter(|r| !members.contains(r.id.as_str()))
        .collect();
    repos.sort_by(|a, b| cmp_ci(&a.name, &b.name));
    repos
        .into_iter()
        .map(|r| {
            let sessions = groups.repos.remove(r.id.as_str()).unwrap_or_default();
            container(inputs, ContainerKind::Repo, &r.id, r.name.clone(), sessions)
        })
        .collect()
}

/// A container whose sessions are sorted by label, then by the container's
/// manual order.
fn container(
    inputs: &TreeInputs<'_>,
    kind: ContainerKind,
    id: &str,
    name: String,
    mut sessions: Vec<&SessionSnapshot>,
) -> Container {
    let path = match kind {
        ContainerKind::Dir => Some(id.to_owned()),
        ContainerKind::Shell => sessions
            .first()
            .and_then(|s| s.current_cwd.as_deref())
            .filter(|cwd| !cwd.is_empty())
            .map(normalize_fs_path),
        ContainerKind::Workspace
        | ContainerKind::Repo
        | ContainerKind::Detached
        | ContainerKind::Tab
        | ContainerKind::Unbound => None,
    };
    sessions.sort_by(|a, b| cmp_ci(&a.label, &b.label));
    let leaves: Vec<Leaf> = apply_session_order(sessions, inputs.session_order.get(id))
        .into_iter()
        .map(|s| {
            leaf(
                s,
                inputs.attention,
                inputs.unseen,
                false,
                inputs.label_agents,
            )
        })
        .collect();
    let key = container_key(kind, id);
    let plain = kind == ContainerKind::Repo
        && inputs
            .repos
            .iter()
            .any(|repo| repo.id == id && !repo.is_git);
    let summary = match kind {
        ContainerKind::Repo => inputs
            .repos
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| launch_summary(r.last_spawn_config.as_ref(), inputs.agents)),
        ContainerKind::Workspace => inputs
            .workspaces
            .iter()
            .find(|w| w.id == id)
            .and_then(|w| launch_summary(w.last_spawn_config.as_ref(), inputs.agents)),
        ContainerKind::Shell
        | ContainerKind::Dir
        | ContainerKind::Detached
        | ContainerKind::Tab
        | ContainerKind::Unbound => None,
    };
    Container {
        collapsed: inputs.collapsed.contains(&key),
        attention: leaves.iter().any(Leaf::shows_attention),
        host: HostKey::Local,
        key,
        id: id.to_owned(),
        kind,
        plain,
        name,
        summary,
        hover: None,
        path,
        leaves,
    }
}

/// The user's home folder, which a shell's subline shows as `~`.
static HOME: LazyLock<Option<String>> =
    LazyLock::new(|| std::env::home_dir().map(|home| home.to_string_lossy().into_owned()));

/// Session `s`'s leaf; `tabs_view` names the repo beside a single repo's
/// branch, since no repo container above it does.
pub(super) fn leaf(
    s: &SessionSnapshot,
    attention: &HashSet<String>,
    unseen: &HashSet<String>,
    tabs_view: bool,
    label_agents: &[AgentDescriptor],
) -> Leaf {
    let runtime = runtime_label(s, label_agents);
    let up = agent_up_given(s, runtime.as_deref(), label_agents);
    Leaf {
        id: s.id.clone(),
        kind: LeafKind::Session,
        // This PC's, as a built container's; a remote host's caller sets
        // its own.
        host: HostKey::Local,
        status: s.status,
        mode: s.mode,
        agent: s.agent.clone(),
        label: display_label(s, label_agents),
        account_login: s.role == SessionRole::AccountLogin,
        agent_up: up,
        subline: subline(s, HOME.as_deref(), tabs_view),
        icon: runtime_icon(s, runtime.as_deref(), label_agents),
        runtime,
        chips: s.agent_chips.clone(),
        attention: attention.contains(&s.id),
        busy_excluded: s.busy_excluded,
        unseen: unseen.contains(&s.id),
        background: s.background,
        state: LeafState::of(s),
        tooltip: leaf_tooltip(s, label_agents),
        depth: 0,
        host_session: None,
        run_id: None,
        run_status: None,
        nested: 0,
        nested_subagents: 0,
        collapsed: false,
    }
}

/// The key a container folds by.
pub(super) fn container_key(kind: ContainerKind, id: &str) -> String {
    match kind {
        ContainerKind::Workspace => format!("ws:{id}"),
        ContainerKind::Repo => format!("repo:{id}"),
        ContainerKind::Shell => format!("standalone:{id}"),
        ContainerKind::Dir => format!("cwd:{id}"),
        ContainerKind::Detached => "detached".to_owned(),
        ContainerKind::Tab => format!("tab:{id}"),
        ContainerKind::Unbound => "unbound".to_owned(),
    }
}

/// The key the rows nested under `host`'s session `id` fold by in the
/// collapsed set: `session:<id>`, a remote host's carrying its host key in
/// front as [`host_container_key`] does.
#[must_use]
pub fn session_fold_key(host: &HostKey, id: &str) -> String {
    host_container_key(host, &format!("session:{id}"))
}

/// Every session row with rows nested under it, in the containers the
/// sidebar draws, as the key its fold saves under ([`session_fold_key`]) and
/// whether that fold is closed. A folded container draws no leaf, so the
/// sessions under it offer no fold.
#[must_use]
pub fn session_fold_states(containers: &[Container]) -> Vec<(String, bool)> {
    containers
        .iter()
        .filter(|container| !container.collapsed)
        .flat_map(|container| container.leaves.iter())
        .filter(|leaf| leaf.kind == LeafKind::Session && leaf.nested > 0)
        .map(|leaf| (session_fold_key(&leaf.host, &leaf.id), leaf.collapsed))
        .collect()
}

/// Which way a fold-all click moves: `Some(true)` closes every session
/// fold while any is open, `Some(false)` opens them all when every one is
/// closed, and `None` while no session has rows nested under it.
#[must_use]
pub fn fold_all_target(states: &[(String, bool)]) -> Option<bool> {
    if states.is_empty() {
        return None;
    }
    Some(states.iter().any(|&(_, closed)| !closed))
}
