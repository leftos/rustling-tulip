//! The trees and host groups the model builds, the view, sort, filter, order
//! and folds behind them, the attention clears, and which sessions are
//! performance-tracked.

use protocol::{ContainerRef, SessionStatus, TabEntry};
use std::collections::HashSet;

use super::{HostGroup, SidebarModel};
use crate::sidebar::host_slice::{HostSlice, host_container_key, host_fold_key, host_label};
use crate::sidebar::order::{active_container_keys, needs_you, sort_containers, sort_group};
use crate::sidebar::rows::{Container, ContainerKind};
use crate::sidebar::tab_tree::{TabHost, TabRollups, build_tab_containers};
use crate::sidebar::tree::{build_containers, session_fold_key};
use crate::sidebar::view_prefs::{RepoFilter, RepoSort, SidebarView};
use crate::target::HostKey;

impl SidebarModel {
    /// Every host's containers, This PC's first, then each remote host's in
    /// order, a remote host's keys carrying its host key
    /// ([`host_container_key`]).
    pub fn containers(&self) -> Vec<Container> {
        self.slices()
            .flat_map(|(host, slice)| self.host_containers(host, slice))
            .collect()
    }

    /// `host`'s containers from its `slice`, a remote host's keys carrying
    /// its host key.
    fn host_containers(&self, host: &HostKey, slice: &HostSlice) -> Vec<Container> {
        let collapsed = &self.ui.collapsed_containers;
        let mut built =
            build_containers(&slice.tree_inputs(collapsed, self.show_finished_subagents()));
        if *host != HostKey::Local {
            for container in &mut built {
                container.key = host_container_key(host, &container.key);
                container.collapsed = collapsed.contains(&container.key);
                container.host = host.clone();
                for leaf in &mut container.leaves {
                    leaf.host = host.clone();
                    if leaf.nested > 0 {
                        leaf.collapsed = collapsed.contains(&session_fold_key(host, &leaf.id));
                    }
                }
            }
        }
        built
    }

    /// The keys of every host's repo and workspace containers a live
    /// session counts for ([`active_container_keys`]).
    pub(crate) fn active_keys(&self) -> HashSet<String> {
        self.slices()
            .flat_map(|(host, slice)| {
                active_container_keys(
                    &slice.repos,
                    &slice.workspaces,
                    &slice.sessions,
                    &slice.dispatch_runs,
                )
                .into_iter()
                .map(move |key| host_container_key(host, &key))
            })
            .collect()
    }

    /// The repos view's containers in the order its rows show:
    /// [`Self::containers`], which keeps the manual order, sorted by the
    /// chosen [`RepoSort`] and, under [`RepoFilter::Active`], cut down to the
    /// repo and workspace rows a live session works in or the Needs You list
    /// shows.
    pub fn display_containers(&self) -> Vec<Container> {
        let active = self.active_keys();
        self.arranged(self.containers(), &active)
    }

    /// `containers` sorted by the chosen [`RepoSort`] and cut down by the
    /// chosen [`RepoFilter`], `active` being the keys a live session counts
    /// for.
    fn arranged(&self, containers: Vec<Container>, active: &HashSet<String>) -> Vec<Container> {
        let sorted = sort_containers(containers, self.repo_sort(), active);
        if self.repo_filter() == RepoFilter::All {
            return sorted;
        }
        sorted
            .into_iter()
            .filter(|c| {
                !matches!(c.kind, ContainerKind::Repo | ContainerKind::Workspace)
                    || active.contains(&c.key)
                    || needs_you(c)
            })
            .collect()
    }

    /// Whether the repos view's Active filter has left the body without a
    /// repo or workspace row: the view is Repos, a daemon's registry is in
    /// and holds one, and none of `shown` is a repo or workspace.
    #[must_use]
    pub fn active_filter_empty(&self, shown: &[Container]) -> bool {
        self.sidebar_view() == SidebarView::Repos
            && self.repo_filter() == RepoFilter::Active
            && self.slices().any(|(_, slice)| slice.has_registry())
            && !shown
                .iter()
                .any(|c| matches!(c.kind, ContainerKind::Repo | ContainerKind::Workspace))
    }

    /// Whether the repos view's rows keyed `a` and `b` sort into the same
    /// group under the chosen [`RepoSort`] ([`sort_group`]); false when
    /// either row is not there.
    pub fn same_sort_group(&self, a: &str, b: &str) -> bool {
        let active = self.active_keys();
        let sort = self.repo_sort();
        let containers = self.containers();
        let group = |key: &str| {
            containers
                .iter()
                .find(|c| c.key == key)
                .map(|c| sort_group(c, sort, &active))
        };
        let a = group(a);
        a.is_some() && a == group(b)
    }

    /// The tabs view's containers for `tabs`, This PC's layout, in the
    /// daemon's tab order, each pane's session read from its own host.
    pub fn tab_containers(&self, tabs: &[TabEntry]) -> Vec<Container> {
        let hosts: Vec<TabHost<'_>> = self
            .slices()
            .map(|(host, slice)| TabHost {
                host,
                sessions: &slice.sessions,
                runs: &slice.dispatch_runs,
                label_agents: slice.label_agents(),
                rollups: TabRollups {
                    session_order: &slice.session_order,
                    attention: &slice.attention,
                    unseen: &slice.unseen,
                },
            })
            .collect();
        build_tab_containers(
            &self.shown_tabs(tabs),
            &hosts,
            &self.ui.collapsed_containers,
            self.show_finished_subagents(),
        )
    }

    /// Takes `ordered` as `host`'s manual container order at once, before
    /// its daemon's broadcast of it arrives; that broadcast writes the same
    /// order, and one that disagrees replaces it.
    pub fn reorder_containers_local(&mut self, host: &HostKey, ordered: &[ContainerRef]) {
        ordered.clone_into(&mut self.slice_mut(host).container_order);
    }

    /// Takes `ordered_ids` as the manual session order of `host`'s
    /// workspace, repo or tab `container_id` at once, before its daemon's
    /// broadcast of it arrives; that broadcast writes the same order, and
    /// one that disagrees replaces it.
    pub fn reorder_sessions_local(
        &mut self,
        host: &HostKey,
        container_id: &str,
        ordered_ids: &[String],
    ) {
        self.slice_mut(host)
            .session_order
            .insert(container_id.to_owned(), ordered_ids.to_vec());
    }

    /// How the sessions panel groups its sessions.
    pub fn sidebar_view(&self) -> SidebarView {
        self.ui.sidebar_view
    }

    /// Records how the sessions panel groups its sessions; returns whether
    /// it changed.
    pub fn set_sidebar_view(&mut self, view: SidebarView) -> bool {
        if self.ui.sidebar_view == view {
            return false;
        }
        self.ui.sidebar_view = view;
        true
    }

    /// Records the machines whose CPU and RAM the status bar shows, by host
    /// key; returns whether that changed.
    pub fn set_perf_tracked(&mut self, keys: Vec<String>) -> bool {
        if self.ui.perf_tracked.as_ref() == Some(&keys) {
            return false;
        }
        self.ui.perf_tracked = Some(keys);
        true
    }

    /// Stops tracking host `key`'s CPU and RAM, as when the host is
    /// forgotten; returns whether that changed. No saved choice (This PC
    /// alone) stays no saved choice.
    pub fn forget_perf_tracked(&mut self, key: &str) -> bool {
        let Some(keys) = &mut self.ui.perf_tracked else {
            return false;
        };
        let before = keys.len();
        keys.retain(|kept| kept != key);
        keys.len() != before
    }

    /// Which repo and workspace rows the repos view shows.
    pub fn repo_filter(&self) -> RepoFilter {
        self.ui.repo_filter
    }

    /// Records which repo and workspace rows the repos view shows; returns
    /// whether it changed.
    pub fn set_repo_filter(&mut self, filter: RepoFilter) -> bool {
        if self.ui.repo_filter == filter {
            return false;
        }
        self.ui.repo_filter = filter;
        true
    }

    /// Drops the folds of the tabs that are not in `live`, and the session
    /// folds ([`session_fold_key`]) whose session a connected host no
    /// longer lists; returns whether any went.
    pub fn prune_tab_folds(&mut self, live: &HashSet<&str>) -> bool {
        let gone = self.gone_session_folds();
        let collapsed = &mut self.ui.collapsed_containers;
        let before = collapsed.len();
        collapsed.retain(|key| {
            key.strip_prefix("tab:").is_none_or(|id| live.contains(id)) && !gone.contains(key)
        });
        collapsed.len() != before
    }

    /// The saved session folds whose session its host, connected and
    /// listing its sessions, no longer lists; a host that is not connected
    /// keeps every fold.
    fn gone_session_folds(&self) -> HashSet<String> {
        let mut gone = HashSet::new();
        for (host, slice) in self.slices().filter(|(_, slice)| slice.connected()) {
            let prefix = session_fold_key(host, "");
            for key in &self.ui.collapsed_containers {
                if let Some(id) = key.strip_prefix(&prefix)
                    && slice.session(id).is_none()
                {
                    gone.insert(key.clone());
                }
            }
        }
        gone
    }

    #[cfg(test)]
    pub fn clear_attention(&mut self, id: &str) {
        self.local.attention.remove(id);
        for (_, slice) in &mut self.remote {
            slice.attention.remove(id);
        }
    }

    /// `host`'s session `id` no longer needs attention, unless it still waits
    /// on the user: a waiting session keeps its mark until an update moves it to
    /// working, idle or spawning (`HostSlice::update_session`), or until a look
    /// after it stopped or failed. Another host's session of the same id keeps its
    /// mark.
    pub fn clear_attention_on(&mut self, host: &HostKey, id: &str) {
        let Some(slice) = self.listed_slice_mut(host) else {
            return;
        };
        let waiting = slice
            .session(id)
            .is_some_and(|s| s.status == SessionStatus::AwaitingInput);
        if !waiting {
            slice.attention.remove(id);
        }
    }

    pub fn toggle_container(&mut self, key: &str) {
        let collapsed = &mut self.ui.collapsed_containers;
        if !collapsed.remove(key) {
            collapsed.insert(key.to_owned());
        }
    }

    /// Folds or unfolds the rows nested under `host`'s session `id`
    /// ([`session_fold_key`]).
    pub fn toggle_session_fold(&mut self, host: &HostKey, id: &str) {
        self.toggle_container(&session_fold_key(host, id));
    }

    /// Closes the fold of every key in `keys` when `collapse`, else opens
    /// them; a host's and a container's fold stay as they are.
    pub fn set_session_folds(&mut self, keys: &[String], collapse: bool) {
        let collapsed = &mut self.ui.collapsed_containers;
        for key in keys {
            if collapse {
                collapsed.insert(key.clone());
            } else {
                collapsed.remove(key);
            }
        }
    }

    /// Folds or unfolds `host`'s header ([`host_fold_key`]); the folds of
    /// the containers under it stay as they are.
    pub fn toggle_host(&mut self, host: &HostKey) {
        self.toggle_container(&host_fold_key(host));
    }

    /// Unfolds container `key`, leaving an open one open; returns whether
    /// it was folded.
    pub fn expand_container(&mut self, key: &str) -> bool {
        self.ui.collapsed_containers.remove(key)
    }

    /// Unfolds `host`'s header ([`Self::expand_container`]); returns
    /// whether it was folded.
    pub fn expand_host(&mut self, host: &HostKey) -> bool {
        self.expand_container(&host_fold_key(host))
    }

    /// The repos view's rows grouped under a header per host, or none while
    /// This PC is the only host configured (no saved host, switched on or
    /// off). Hosts go This PC first, then the saved hosts in saved order,
    /// then any other host that sent a list, by host key; each group's
    /// containers are sorted and filtered as [`Self::display_containers`]
    /// does, within that host only. A host keeps its group when every row
    /// is filtered out, or when it never sent a list.
    #[must_use]
    pub fn host_groups(&self) -> Vec<HostGroup> {
        if self.ui.saved_hosts.is_empty() {
            return Vec::new();
        }
        let active = self.active_keys();
        self.groups_arranged(|containers| self.arranged(containers, &active))
    }

    /// [`Self::host_groups`] in the manual order whatever the chosen
    /// [`RepoSort`] and [`RepoFilter`]: the daemon's container order, then
    /// the shell, folder and Detached rows, nothing filtered out, so a row
    /// keeps its place when a session's status changes. The phone's Home
    /// lists these.
    #[must_use]
    pub fn host_groups_in_place(&self) -> Vec<HostGroup> {
        if self.ui.saved_hosts.is_empty() {
            return Vec::new();
        }
        let active = HashSet::new();
        self.groups_arranged(|containers| sort_containers(containers, RepoSort::Manual, &active))
    }

    /// Every host's group, its containers put in order by `arrange`.
    fn groups_arranged(
        &self,
        arrange: impl Fn(Vec<Container>) -> Vec<Container>,
    ) -> Vec<HostGroup> {
        self.grouped_hosts()
            .into_iter()
            .map(|host| {
                let containers = match self.slice(&host) {
                    Some(slice) => arrange(self.host_containers(&host, slice)),
                    None => Vec::new(),
                };
                HostGroup {
                    label: host_label(&host),
                    collapsed: self.ui.collapsed_containers.contains(&host_fold_key(&host)),
                    host,
                    containers,
                }
            })
            .collect()
    }

    /// The hosts that get a group, in [`Self::host_groups`]' order.
    fn grouped_hosts(&self) -> Vec<HostKey> {
        let mut hosts = if self.this_pc_hidden {
            Vec::new()
        } else {
            vec![HostKey::Local]
        };
        let saved = self
            .ui
            .saved_hosts
            .iter()
            .filter_map(|saved| saved.target().ok())
            .map(|target| HostKey::of(&target));
        for host in saved {
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
        let mut unsaved: Vec<HostKey> = self
            .remote
            .iter()
            .map(|(host, _)| host)
            .filter(|host| !hosts.contains(host))
            .cloned()
            .collect();
        unsaved.sort_by(|a, b| a.wire().cmp(&b.wire()));
        hosts.extend(unsaved);
        hosts
    }
}
