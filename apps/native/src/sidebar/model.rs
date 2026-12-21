//! `SidebarModel`: every host's slice, the saved layout, and the lookups across
//! hosts, with the types those return. Its other methods are in the child
//! modules.

mod containers;
mod settings;
mod state;

use protocol::{
    AgentDescriptor, DaemonMessage, DispatchRunSnapshot, RepoEntry, SessionSnapshot, SpawnConfig,
    TabEntry, WorkspaceEntry,
};

use super::host_slice::{HostSlice, LOCAL_HOST};
use super::labels::display_label;
use super::rows::Container;
use super::ui_state::UiState;
use crate::appearance::ThemeBase;
use crate::popouts::SavedPopout;
use crate::tabs::{SessionRef, collect_panes};
use crate::target::HostKey;
use crate::{launch_last, tab_name};

/// One host's part of the repos view while host groups show: its header's
/// host, name and fold, and its containers in the order its rows show.
#[derive(Debug, Clone, PartialEq)]
pub struct HostGroup {
    pub host: HostKey,
    pub label: String,
    /// Whether the header is folded, hiding every row under it; the
    /// containers keep their own folds.
    pub collapsed: bool,
    pub containers: Vec<Container>,
}

/// Which saved pop-out stays when one is rekeyed onto a key already saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedKeyClash {
    /// The rekeyed entry, renamed, with its placement: an open window
    /// moved to the new key.
    KeepMoved,
    /// The entry already saved under the new key: the rekeyed one, still
    /// waiting to reopen, is dropped.
    KeepExisting,
}

/// Every daemon's registry as the sidebar sees it, one slice per host, plus
/// the window's own layout.
#[derive(Debug, Default)]
pub struct SidebarModel {
    /// This PC's slice, the layout home's.
    pub(super) local: HostSlice,
    /// The remote hosts' slices, in the order they first sent one.
    remote: Vec<(HostKey, HostSlice)>,
    /// The session this client shows focused, as the root last reported it
    /// before folding a message in.
    pub(super) focused: Option<String>,
    ui: UiState,
    /// The saved pop-outs whose windows the user closed since the layout was
    /// last written, each with its place in the saved list when it left,
    /// oldest first: a quit that starts before the next write saves them
    /// again.
    closed_popouts: Vec<(usize, SavedPopout)>,
    /// The active theme's accent and terminal background, the bottom of
    /// every session's appearance cascade.
    theme_base: ThemeBase,
    /// This PC gets no host group: the phone has no This PC.
    this_pc_hidden: bool,
}

impl SidebarModel {
    pub fn new(ui: UiState) -> Self {
        Self {
            ui,
            ..Self::default()
        }
    }

    /// Leaves This PC's group out of [`Self::host_groups`] from now on.
    pub fn hide_this_pc(&mut self) {
        self.this_pc_hidden = true;
    }

    /// Makes `base` the bottom of every appearance cascade, as a theme
    /// switch does.
    pub fn set_theme_base(&mut self, base: ThemeBase) {
        self.theme_base = base;
    }

    /// The active theme's accent and terminal background.
    #[must_use]
    pub fn theme_base(&self) -> ThemeBase {
        self.theme_base
    }

    /// Every host's slice, This PC's first, then the remote hosts in order.
    fn slices(&self) -> impl Iterator<Item = (&HostKey, &HostSlice)> {
        std::iter::once((&LOCAL_HOST, &self.local))
            .chain(self.remote.iter().map(|(host, slice)| (host, slice)))
    }

    /// Every host the sidebar lists, This PC's first, then the remote hosts
    /// in order.
    pub(crate) fn hosts(&self) -> impl Iterator<Item = &HostKey> {
        self.slices().map(|(host, _)| host)
    }

    /// `host`'s slice; `None` for a remote host that never sent one.
    fn slice(&self, host: &HostKey) -> Option<&HostSlice> {
        match host {
            HostKey::Local => Some(&self.local),
            HostKey::Remote(_) => self
                .remote
                .iter()
                .find(|(key, _)| key == host)
                .map(|(_, slice)| slice),
        }
    }

    /// `host`'s slice, to update; a remote host's first one joins the end.
    fn slice_mut(&mut self, host: &HostKey) -> &mut HostSlice {
        if *host == HostKey::Local {
            return &mut self.local;
        }
        let index = self
            .remote
            .iter()
            .position(|(key, _)| key == host)
            .unwrap_or_else(|| {
                self.remote.push((host.clone(), HostSlice::default()));
                self.remote.len() - 1
            });
        &mut self.remote[index].1
    }

    /// `host`'s slice, to update; `None` for a remote host that never sent
    /// one, which gains none.
    fn listed_slice_mut(&mut self, host: &HostKey) -> Option<&mut HostSlice> {
        match host {
            HostKey::Local => Some(&mut self.local),
            HostKey::Remote(_) => self
                .remote
                .iter_mut()
                .find(|(key, _)| key == host)
                .map(|(_, slice)| slice),
        }
    }

    /// The slice that lists session `id`, else This PC's.
    fn slice_of_session(&self, id: &str) -> &HostSlice {
        self.slices()
            .map(|(_, slice)| slice)
            .find(|slice| slice.session(id).is_some())
            .unwrap_or(&self.local)
    }

    /// Forgets everything `host`'s daemon sent, as a switch of its
    /// connection to another daemon must; other hosts' slices and the
    /// layout in `ui`, which is this PC's, stay. A remote host keeps its
    /// place in the order; This PC's also forgets the focused session, a
    /// session of the layout home.
    pub fn clear_host(&mut self, host: &HostKey) {
        if *host == HostKey::Local {
            self.focused = None;
        }
        if let Some(slice) = match host {
            HostKey::Local => Some(&mut self.local),
            HostKey::Remote(_) => self
                .remote
                .iter_mut()
                .find(|(key, _)| key == host)
                .map(|(_, slice)| slice),
        } {
            *slice = HostSlice::default();
        }
    }

    /// Keeps `host`'s agents, in its daemon's order, as its connection
    /// sends them; a list a disconnect leaves empty keeps the last one for
    /// labels. A change of the list labels read refreshes whether each of
    /// the host's sessions has its agent up.
    pub fn set_agents(&mut self, host: &HostKey, agents: Vec<AgentDescriptor>) {
        let slice = self.slice_mut(host);
        // An empty list leaves `known_agents`, the list labels then read,
        // which the last non-empty one already set.
        let changed = !agents.is_empty() && slice.label_agents() != agents.as_slice();
        if !agents.is_empty() {
            slice.known_agents.clone_from(&agents);
        }
        slice.agents = agents;
        if changed {
            slice.refresh_agent_up();
        }
    }

    /// `host`'s agents, in its daemon's order, as its connection last sent
    /// them; empty for a host that sent none.
    #[must_use]
    pub fn agents(&self, host: &HostKey) -> &[AgentDescriptor] {
        self.slice(host).map_or(&[], |slice| &slice.agents)
    }

    /// The agents a session label or title reads: the connection's list, else
    /// the last one a connection of this host sent, so a reconnect keeps
    /// labels.
    #[must_use]
    pub fn label_agents(&self, host: &HostKey) -> &[AgentDescriptor] {
        self.slice(host).map_or(&[], |slice| slice.label_agents())
    }

    /// The agents of the host that lists session `id`, This PC's for a
    /// session no host lists: the live list its connection last sent, which
    /// behaviour such as whether chat is available reads.
    #[must_use]
    pub fn session_agents(&self, id: &str) -> &[AgentDescriptor] {
        &self.slice_of_session(id).agents
    }

    /// [`Self::label_agents`] of the host that lists session `id`, This PC's
    /// for a session no host lists: what a session's label, title and agent
    /// name read, kept while its host reconnects.
    #[must_use]
    pub fn session_label_agents(&self, id: &str) -> &[AgentDescriptor] {
        self.slice_of_session(id).label_agents()
    }

    /// Whether session `s`'s agent is the program up in its pane, by
    /// [`crate::sidebar::agent_is_up`] and the label agent list of the host that lists it,
    /// as that host's slice last worked it out; false for a session no host
    /// lists.
    #[must_use]
    pub fn session_agent_up(&self, s: &SessionSnapshot) -> bool {
        self.slice_of_session(&s.id).agent_up.contains(&s.id)
    }

    /// Every host's sessions, This PC's first, each with whether its agent
    /// is up in its pane, as [`Self::session_agent_up`] reads it.
    pub fn sessions_with_agent_up(&self) -> impl Iterator<Item = (&SessionSnapshot, bool)> {
        self.slices().flat_map(|(_, slice)| {
            slice
                .sessions
                .iter()
                .map(|s| (s, slice.agent_up.contains(&s.id)))
        })
    }

    /// Fold a message from `host`'s daemon into that host's slice; a whole
    /// list replaces only that host's list, and messages the model does not
    /// track are ignored.
    pub fn apply(&mut self, host: &HostKey, msg: &DaemonMessage) {
        let focused = self.focused.clone();
        self.slice_mut(host).apply(msg, focused.as_deref());
    }

    /// Forgets `host`'s dispatch runs, as a new connection to it must; a
    /// remote host that never sent a slice gains none.
    pub fn forget_runs(&mut self, host: &HostKey) {
        if let Some(slice) = self.listed_slice_mut(host) {
            slice.forget_runs();
        }
    }

    /// Records the session this client shows focused, so a turn that ends
    /// there is not marked unseen.
    pub fn set_focused_session(&mut self, id: Option<&str>) {
        self.focused = id.map(str::to_owned);
    }

    /// The user looked at the session: its finished turn is seen.
    pub fn mark_seen(&mut self, id: &str) {
        self.local.unseen.remove(id);
        for (_, slice) in &mut self.remote {
            slice.unseen.remove(id);
        }
    }

    /// The user looked at `host`'s session `id`: its finished turn is seen;
    /// another host's session of the same id keeps its mark.
    pub fn mark_seen_on(&mut self, host: &HostKey, id: &str) {
        if let Some(slice) = self.listed_slice_mut(host) {
            slice.unseen.remove(id);
        }
    }

    /// Whether the session's last turn ended unseen.
    pub fn is_unseen(&self, id: &str) -> bool {
        self.slices().any(|(_, slice)| slice.unseen.contains(id))
    }

    /// Whether `host`'s session `id` ended its last turn unseen; another
    /// host's session of the same id does not count.
    #[must_use]
    pub fn is_unseen_on(&self, host: &HostKey, id: &str) -> bool {
        self.slice(host)
            .is_some_and(|slice| slice.unseen.contains(id))
    }

    /// How many sessions, over every host, ended a turn unseen.
    #[must_use]
    pub fn unseen_count(&self) -> usize {
        self.slices().map(|(_, slice)| slice.unseen.len()).sum()
    }

    /// This PC's sessions, the layout home's.
    pub fn local_sessions(&self) -> &[SessionSnapshot] {
        &self.local.sessions
    }

    /// `host`'s sessions, in its daemon's order; none for a remote host
    /// that never sent a list.
    pub fn sessions_of(&self, host: &HostKey) -> &[SessionSnapshot] {
        self.slice(host).map_or(&[], |slice| &slice.sessions)
    }

    /// Every host's sessions, This PC's first, then the remote hosts' in
    /// order.
    pub fn all_sessions(&self) -> impl Iterator<Item = &SessionSnapshot> {
        self.slices().flat_map(|(_, slice)| slice.sessions.iter())
    }

    /// Every host's session list with its host, This PC's first, then the
    /// remote hosts' in order: what placement and the tab counts read.
    #[must_use]
    pub fn sessions_by_host(&self) -> Vec<(HostKey, &[SessionSnapshot])> {
        self.slices()
            .map(|(host, slice)| (host.clone(), slice.sessions.as_slice()))
            .collect()
    }

    /// How many of This PC's sessions are abandoned, the set
    /// `ResumeAllAbandoned` acts on.
    #[must_use]
    pub fn abandoned_count(&self) -> usize {
        self.local
            .sessions
            .iter()
            .filter(|s| s.is_abandoned)
            .count()
    }

    /// This PC's registered repos, in its daemon's order.
    pub fn repos(&self) -> &[RepoEntry] {
        &self.local.repos
    }

    /// `host`'s registered repos, in its daemon's order; none for a remote
    /// host that never sent a list.
    pub fn repos_of(&self, host: &HostKey) -> &[RepoEntry] {
        self.slice(host).map_or(&[], |slice| &slice.repos)
    }

    /// Every host's registered repos with their host, This PC's first, then
    /// the remote hosts' in order.
    pub fn all_repos(&self) -> impl Iterator<Item = (&HostKey, &RepoEntry)> {
        self.slices()
            .flat_map(|(host, slice)| slice.repos.iter().map(move |repo| (host, repo)))
    }

    /// Whether This PC's repo list has arrived.
    pub fn repos_loaded(&self) -> bool {
        self.local.repos_loaded
    }

    /// Whether `host`'s repo list has arrived; false for a remote host that
    /// never sent one.
    pub fn repos_loaded_of(&self, host: &HostKey) -> bool {
        self.slice(host).is_some_and(|slice| slice.repos_loaded)
    }

    /// This PC's registered workspaces, in its daemon's order.
    pub fn workspaces(&self) -> &[WorkspaceEntry] {
        &self.local.workspaces
    }

    /// `host`'s registered workspaces, in its daemon's order; none for a
    /// remote host that never sent a list.
    pub fn workspaces_of(&self, host: &HostKey) -> &[WorkspaceEntry] {
        self.slice(host).map_or(&[], |slice| &slice.workspaces)
    }

    /// The spawn config `host`'s `container` last launched with, when it
    /// has one; another host's container of the same id does not count.
    #[must_use]
    pub fn last_spawn_config(
        &self,
        host: &HostKey,
        container: launch_last::Container<'_>,
    ) -> Option<SpawnConfig> {
        self.slice(host).and_then(|slice| {
            launch_last::stored_config(container, &slice.repos, &slice.workspaces)
        })
    }

    /// Session `id`, on whichever host lists it.
    pub fn session(&self, id: &str) -> Option<&SessionSnapshot> {
        self.find_session(id).map(|(_, session)| session)
    }

    /// Session `id` as `host` lists it; `None` when that host does not.
    #[must_use]
    pub fn session_on(&self, host: &HostKey, id: &str) -> Option<&SessionSnapshot> {
        self.slice(host).and_then(|slice| slice.session(id))
    }

    /// Dispatch run `run_id` as `host` lists it; `None` when that host does
    /// not.
    #[must_use]
    pub fn run_on(&self, host: &HostKey, run_id: &str) -> Option<&DispatchRunSnapshot> {
        self.slice(host)?
            .dispatch_runs
            .iter()
            .find(|run| run.run_id == run_id)
    }

    /// Session `id` and the host that lists it.
    #[must_use]
    pub fn find_session(&self, id: &str) -> Option<(HostKey, &SessionSnapshot)> {
        self.slices()
            .find_map(|(host, slice)| slice.session(id).map(|session| (host.clone(), session)))
    }

    /// Repo `id` and the host that registered it.
    #[must_use]
    pub fn find_repo(&self, id: &str) -> Option<(HostKey, &RepoEntry)> {
        self.slices().find_map(|(host, slice)| {
            slice
                .repos
                .iter()
                .find(|repo| repo.id == id)
                .map(|repo| (host.clone(), repo))
        })
    }

    /// Workspace `id` and the host that registered it.
    #[must_use]
    pub fn find_workspace(&self, id: &str) -> Option<(HostKey, &WorkspaceEntry)> {
        self.slices().find_map(|(host, slice)| {
            slice
                .workspaces
                .iter()
                .find(|workspace| workspace.id == id)
                .map(|workspace| (host.clone(), workspace))
        })
    }

    /// The repo or workspace name an unnamed tab reads for `session`, plain,
    /// without its host; `None` when its host does not list it or it adds no
    /// name (a shell filed under no repo or workspace).
    #[must_use]
    pub fn session_group_name(&self, session: &SessionRef) -> Option<String> {
        self.slice(&session.host)?.session_group_name(&session.id)
    }

    /// The name `tab` shows among the window's `tabs`: its entry in
    /// [`Self::tab_display_names`], or its derived name
    /// ([`Self::derived_tab_name`]) when `tabs` does not hold it.
    #[must_use]
    pub fn tab_display_name(&self, tab: &TabEntry, tabs: &[TabEntry]) -> String {
        tabs.iter()
            .position(|other| other.id == tab.id)
            .and_then(|at| self.tab_display_names(tabs).into_iter().nth(at))
            .unwrap_or_else(|| self.derived_tab_name(tab))
    }

    /// The names `tabs` show, in order: each one's derived name, with the
    /// default-named tabs that share one told apart by their first session
    /// ([`tab_name::disambiguate`]).
    #[must_use]
    pub fn tab_display_names(&self, tabs: &[TabEntry]) -> Vec<String> {
        let derived: Vec<String> = tabs.iter().map(|tab| self.derived_tab_name(tab)).collect();
        let hints: Vec<Option<String>> = tabs
            .iter()
            .zip(&derived)
            .map(|(tab, name)| self.tab_hint(tab, name))
            .collect();
        let inputs: Vec<tab_name::TabTitleInput<'_>> = tabs
            .iter()
            .zip(derived.iter().zip(&hints))
            .map(|(tab, (name, hint))| tab_name::TabTitleInput {
                derived: name,
                is_default: tab_name::is_default_tab_name(&tab.name),
                hint: hint.as_deref(),
            })
            .collect();
        tab_name::disambiguate(&inputs)
    }

    /// The name `tab` shows on its own: its stored name, or for a tab nobody
    /// named the repos and workspaces of its sessions in pane order
    /// ([`tab_name::display_name`]).
    #[must_use]
    pub fn derived_tab_name(&self, tab: &TabEntry) -> String {
        if !tab_name::is_default_tab_name(&tab.name) {
            return tab.name.clone();
        }
        let names: Vec<Option<String>> = tab_sessions(tab)
            .iter()
            .map(|session| self.session_group_name(session))
            .collect();
        tab_name::display_name(&tab.name, names.iter().map(Option::as_deref))
    }

    /// What tells default-named `tab` apart from another of its `derived`
    /// name: its first session's display label when that says something
    /// else, else its first member's branch; `None` for a named tab.
    fn tab_hint(&self, tab: &TabEntry, derived: &str) -> Option<String> {
        if !tab_name::is_default_tab_name(&tab.name) {
            return None;
        }
        let first = tab_sessions(tab).into_iter().next()?;
        let session = self.session_on(&first.host, &first.id)?;
        let label = display_label(session, self.label_agents(&first.host));
        if let Some(hint) = tab_name::label_hint(&label, derived) {
            return Some(hint.to_owned());
        }
        session
            .members
            .first()
            .map(|member| member.branch.clone())
            .filter(|branch| !branch.trim().is_empty())
    }

    /// `tabs` with each one's name replaced by the name it shows, for the
    /// lists that offer tabs by name.
    #[must_use]
    pub fn shown_tabs(&self, tabs: &[TabEntry]) -> Vec<TabEntry> {
        tabs.iter()
            .zip(self.tab_display_names(tabs))
            .map(|(tab, name)| TabEntry {
                name,
                ..tab.clone()
            })
            .collect()
    }
}

/// The sessions `tab`'s panes show, in pane order.
fn tab_sessions(tab: &TabEntry) -> Vec<SessionRef> {
    tab.grid()
        .map(collect_panes)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|pane| pane.session.map(|id| SessionRef::new(pane.host, id)))
        .collect()
}
