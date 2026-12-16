//! Open in, the worktree choice, the existing worktrees and the branch fields'
//! values, and whether the form can be submitted.

use std::time::Instant;

use protocol::ClientMessage;

use super::{
    ArgsNote, BranchCache, ExistingOption, OpenChoice, Pin, SpawnForm, TabChoices, Target,
    WorktreeMode,
};

impl SpawnForm {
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

    pub(super) fn toggle_use_worktree(
        &mut self,
        cache: &BranchCache,
        now: Instant,
    ) -> Vec<ClientMessage> {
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

    pub(super) fn set_mode(&mut self, mode: WorktreeMode) -> Vec<ClientMessage> {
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
    pub(super) fn list_existing(&mut self) -> Vec<ClientMessage> {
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

    pub(super) fn selected_option(&self) -> Option<&ExistingOption> {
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
}
