//! `HostSlice`, one host's part of the sidebar and how daemon messages fold
//! into it, and the keys and labels that name a host's rows.

use protocol::{
    AgentDescriptor, ContainerRef, DaemonMessage, DispatchRunSnapshot, RepoEntry, SessionKind,
    SessionMode, SessionSnapshot, SessionStatus, WorkspaceEntry,
};
use std::collections::{BTreeSet, HashMap, HashSet};

use super::labels::agent_is_up;
use super::rows::{LeafState, TreeInputs};
use super::tree::Groups;
use crate::target::{HostKey, Target};

/// The key [`crate::sidebar::SidebarModel::slices`] names This PC's slice by.
pub(super) static LOCAL_HOST: HostKey = HostKey::Local;

/// One host's part of the sidebar: the registry, sessions and agents its
/// daemon sent, and the orders and sets kept from them.
#[derive(Debug, Default)]
pub(super) struct HostSlice {
    pub(super) repos: Vec<RepoEntry>,
    pub(super) repos_loaded: bool,
    pub(super) workspaces: Vec<WorkspaceEntry>,
    pub(super) sessions: Vec<SessionSnapshot>,
    /// The daemon's agents, in its order, as the connection last sent them;
    /// empty while disconnected.
    pub(super) agents: Vec<AgentDescriptor>,
    /// The last non-empty agent list any connection of this host sent, kept
    /// across a disconnect for labels and titles.
    pub(super) known_agents: Vec<AgentDescriptor>,
    pub(super) container_order: Vec<ContainerRef>,
    pub(super) session_order: HashMap<String, Vec<String>>,
    pub(super) attention: HashSet<String>,
    /// Agent sessions whose turn ended while this client showed another
    /// session focused, until the user looks at them.
    pub(super) unseen: HashSet<String>,
    /// The listed sessions whose agent is the program up in their pane, by
    /// [`agent_is_up`] against [`Self::label_agents`]: refreshed as a
    /// session arrives, changes or leaves and as that list changes.
    pub(super) agent_up: HashSet<String>,
    /// The dispatch runs the daemon lists, in the order it sent them.
    pub dispatch_runs: Vec<DispatchRunSnapshot>,
    /// The daemon has sent a whole session list.
    sessions_loaded: bool,
}

impl HostSlice {
    /// Folds a whole-list or order message into the slice, replacing what
    /// it held of that list; messages it does not track are ignored.
    pub(super) fn apply(&mut self, msg: &DaemonMessage, focused: Option<&str>) {
        match msg {
            DaemonMessage::Repos { repos } => {
                repos.clone_into(&mut self.repos);
                self.repos_loaded = true;
            }
            DaemonMessage::Workspaces { workspaces } => workspaces.clone_into(&mut self.workspaces),
            DaemonMessage::ContainersReordered { ordered } => {
                ordered.clone_into(&mut self.container_order);
            }
            DaemonMessage::SessionsReordered {
                container_id,
                ordered_ids,
            } => {
                self.session_order
                    .insert(container_id.clone(), ordered_ids.clone());
            }
            DaemonMessage::DispatchRuns { .. }
            | DaemonMessage::DispatchRunUpdated { .. }
            | DaemonMessage::DispatchRunRemoved { .. } => self.apply_run_message(msg),
            _ => self.apply_session_message(msg, focused),
        }
    }

    /// Folds a dispatch run list, update or removal into the slice's runs.
    fn apply_run_message(&mut self, msg: &DaemonMessage) {
        match msg {
            DaemonMessage::DispatchRuns { runs } => runs.clone_into(&mut self.dispatch_runs),
            DaemonMessage::DispatchRunUpdated { run } => {
                match self
                    .dispatch_runs
                    .iter_mut()
                    .find(|r| r.run_id == run.run_id)
                {
                    Some(existing) => existing.clone_from(run),
                    None => self.dispatch_runs.push(run.clone()),
                }
            }
            DaemonMessage::DispatchRunRemoved { run_id } => {
                self.dispatch_runs.retain(|r| &r.run_id != run_id);
            }
            _ => {}
        }
    }

    /// Forgets every dispatch run, as a new connection to the host must
    /// before its daemon lists them again.
    pub fn forget_runs(&mut self) {
        self.dispatch_runs.clear();
    }

    fn apply_session_message(&mut self, msg: &DaemonMessage, focused: Option<&str>) {
        match msg {
            DaemonMessage::Sessions { sessions } => {
                for session in sessions {
                    let before = self.turn_state(&session.id);
                    self.note_turn(before, session, focused);
                }
                self.unseen
                    .retain(|id| sessions.iter().any(|s| &s.id == id));
                self.agent_up
                    .retain(|id| sessions.iter().any(|s| &s.id == id));
                self.sync_attention(sessions);
                sessions.clone_into(&mut self.sessions);
                self.sessions_loaded = true;
            }
            DaemonMessage::SessionUpdated { session, .. } => self.update_session(session, focused),
            DaemonMessage::SessionRemoved { session_id } => {
                self.sessions.retain(|s| &s.id != session_id);
                self.attention.remove(session_id);
                self.unseen.remove(session_id);
                self.agent_up.remove(session_id);
            }
            DaemonMessage::Attention { session_id, .. } => {
                self.attention.insert(session_id.clone());
            }
            _ => {}
        }
    }

    /// Replace or append the session; a session that settled back into
    /// working, idle or spawning on its own, or that its owner stopped or
    /// parked, no longer needs attention.
    fn update_session(&mut self, session: &SessionSnapshot, focused: Option<&str>) {
        let before = self.turn_state(&session.id);
        self.note_turn(before, session, focused);
        match self.sessions.iter_mut().find(|s| s.id == session.id) {
            Some(existing) => existing.clone_from(session),
            None => self.sessions.push(session.clone()),
        }
        if settled(session.status) || ended_by_owner(session) {
            self.attention.remove(&session.id);
        }
    }

    /// Brings the attention set in line with a whole session list: ids the
    /// list lacks leave, live waiting sessions join, settled ones and those
    /// their owner ended leave, and every other listed session keeps the mark
    /// it had.
    fn sync_attention(&mut self, sessions: &[SessionSnapshot]) {
        self.attention
            .retain(|id| sessions.iter().any(|s| &s.id == id));
        for session in sessions {
            if waits_live(session) {
                self.attention.insert(session.id.clone());
            } else if settled(session.status) || ended_by_owner(session) {
                self.attention.remove(&session.id);
            }
        }
    }

    pub(super) fn session(&self, id: &str) -> Option<&SessionSnapshot> {
        self.sessions.iter().find(|s| s.id == id)
    }

    /// The listed session's status and background flag, before an update
    /// replaces them.
    fn turn_state(&self, id: &str) -> Option<(SessionStatus, bool)> {
        self.session(id).map(|s| (s.status, s.background))
    }

    /// An agent session whose turn ends while another session is shown
    /// focused joins the unseen set: it goes idle with no background work
    /// left, from working or from idle with background work. Any status but
    /// idle leaves the set, so it holds only idle sessions, and so does an
    /// update that shows the session's agent gone: only an agent still up in
    /// its pane waits on the user. The agent-up set records whether it is.
    fn note_turn(
        &mut self,
        before: Option<(SessionStatus, bool)>,
        session: &SessionSnapshot,
        focused: Option<&str>,
    ) {
        let turn_running = matches!(
            before,
            Some((SessionStatus::Working, _) | (SessionStatus::Idle, true))
        );
        let up = agent_is_up(session, self.label_agents());
        if up {
            self.agent_up.insert(session.id.clone());
        } else {
            self.agent_up.remove(&session.id);
        }
        match session.status {
            SessionStatus::Idle if !up => {
                self.unseen.remove(&session.id);
            }
            SessionStatus::Idle
                if turn_running && !session.background && focused != Some(session.id.as_str()) =>
            {
                self.unseen.insert(session.id.clone());
            }
            SessionStatus::Idle => {}
            _ => {
                self.unseen.remove(&session.id);
            }
        }
    }

    /// The list a session label or title reads: the connection's, else the
    /// last one a connection of this host sent.
    pub(super) fn label_agents(&self) -> &[AgentDescriptor] {
        if self.agents.is_empty() {
            &self.known_agents
        } else {
            &self.agents
        }
    }

    /// Recomputes the agent-up set for every listed session, as a change of
    /// [`Self::label_agents`] must.
    pub(super) fn refresh_agent_up(&mut self) {
        let agents = self.label_agents();
        let up = self
            .sessions
            .iter()
            .filter(|s| agent_is_up(s, agents))
            .map(|s| s.id.clone())
            .collect();
        self.agent_up = up;
    }

    /// The container tree's inputs from this slice, folded by `collapsed`,
    /// with finished subagent rows shown when `show_finished_subagents`.
    pub(super) fn tree_inputs<'a>(
        &'a self,
        collapsed: &'a BTreeSet<String>,
        show_finished_subagents: bool,
    ) -> TreeInputs<'a> {
        TreeInputs {
            repos: &self.repos,
            workspaces: &self.workspaces,
            sessions: &self.sessions,
            agents: &self.agents,
            label_agents: self.label_agents(),
            container_order: &self.container_order,
            session_order: &self.session_order,
            attention: &self.attention,
            unseen: &self.unseen,
            collapsed,
            runs: &self.dispatch_runs,
            show_finished_subagents,
        }
    }

    /// Whether the host's connection is up and its daemon has listed its
    /// sessions, so a session it does not list is gone.
    pub(super) fn connected(&self) -> bool {
        self.sessions_loaded && !self.agents.is_empty()
    }

    /// Whether the registry is in and holds a repo or a workspace.
    pub(super) fn has_registry(&self) -> bool {
        self.repos_loaded && !(self.repos.is_empty() && self.workspaces.is_empty())
    }

    /// The registered workspace or repo the repos view files `s` under;
    /// `None` when it files it under a Shell, Dir or Detached container.
    fn filed_group_name(&self, s: &SessionSnapshot) -> Option<String> {
        let collapsed = BTreeSet::new();
        // Nothing folds here and no leaf is built: every row shows.
        let inputs = self.tree_inputs(&collapsed, true);
        let members: HashSet<&str> = self
            .workspaces
            .iter()
            .flat_map(|w| w.member_repo_ids.iter().map(String::as_str))
            .collect();
        let mut groups = Groups::default();
        groups.place(s, &inputs, &members);
        if let Some(id) = groups.workspaces.keys().next() {
            return self
                .workspaces
                .iter()
                .find(|w| w.id == *id)
                .map(|w| w.name.clone());
        }
        let id = groups.repos.keys().next()?;
        self.repos
            .iter()
            .find(|r| r.id == *id)
            .map(|r| r.name.clone())
    }

    /// The name an unnamed tab reads for session `id` of this slice: a
    /// workspace session's workspace, a repo or worktree session's repo, a
    /// plain shell's or standalone session's filed repo or workspace; `None` for a session the slice
    /// does not list.
    pub(super) fn session_group_name(&self, id: &str) -> Option<String> {
        let s = self.session(id)?;
        if s.mode == SessionMode::PlainShell || s.kind == SessionKind::Standalone {
            return self.filed_group_name(s);
        }
        if let Some(workspace_id) = s.workspace_id.as_deref() {
            return self
                .workspaces
                .iter()
                .find(|w| w.id == workspace_id)
                .map(|w| w.name.clone());
        }
        s.members.first().map(|m| m.repo_name.clone())
    }
}

/// Whether `status` has settled back into work, so the session no longer
/// needs attention.
fn settled(status: SessionStatus) -> bool {
    matches!(
        status,
        SessionStatus::Working | SessionStatus::Idle | SessionStatus::Spawning
    )
}

/// Whether `snapshot` is a session the owner ended: stopped, not abandoned,
/// and either parked or with no exit code. A self-exit carries its exit code,
/// and an abandoned session keeps its Error mark.
fn ended_by_owner(snapshot: &SessionSnapshot) -> bool {
    snapshot.status == SessionStatus::Stopped
        && !snapshot.is_abandoned
        && (snapshot.exit_code.is_none() || snapshot.is_inactive)
}

/// Whether `session` waits on the user while live, rather than parked,
/// abandoned or otherwise past.
fn waits_live(session: &SessionSnapshot) -> bool {
    session.status == SessionStatus::AwaitingInput
        && !matches!(
            LeafState::of(session),
            LeafState::Inactive { .. } | LeafState::Abandoned { .. }
        )
}

/// The key a container of `host` folds by: This PC's keeps the plain `key`,
/// a remote host's carries its host key in front, `<host key>::<key>`, so
/// two hosts' `detached` rows or equal folders never share a fold.
#[must_use]
pub fn host_container_key(host: &HostKey, key: &str) -> String {
    match host.wire() {
        None => key.to_owned(),
        Some(name) => format!("{name}::{key}"),
    }
}

/// The key a host's header folds by in the collapsed set: `host:local` for
/// This PC, `host:<host key>` for a remote host.
#[must_use]
pub fn host_fold_key(host: &HostKey) -> String {
    format!("host:{}", host.wire().unwrap_or("local"))
}

/// The name a host's header shows: "This PC", else the remote host's short
/// name ([`Target::short_name`]), else its key when the key names no host.
#[must_use]
pub fn host_label(host: &HostKey) -> String {
    let HostKey::Remote(key) = host else {
        return "This PC".to_owned();
    };
    let target = match key.strip_prefix("ssh:") {
        Some(ssh) => Target::parse_ssh(ssh, None).ok(),
        None => Target::parse_tailnet(key, None).ok(),
    };
    target
        .as_ref()
        .and_then(Target::short_name)
        .unwrap_or(key)
        .to_owned()
}
