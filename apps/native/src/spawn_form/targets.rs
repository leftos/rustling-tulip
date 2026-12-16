//! The targets the dialog offers, host by host, their names, and the Target
//! dropdown's list with its query and highlight.

use std::time::Instant;

use protocol::ClientMessage;

use super::{
    BranchCache, Control, HostInputs, OpenChoice, SpawnForm, TabChoices, Target, TargetGroup,
    TargetList, host_in,
};
use crate::fuzzy::{self, Candidate, MatchKey};
use crate::target::HostKey;

impl SpawnForm {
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
    pub(super) fn open_target_list(&mut self) {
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
    pub(super) fn pick_target(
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
    pub(super) fn labelled(&self, target: &Target, name_host: bool) -> String {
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
}
