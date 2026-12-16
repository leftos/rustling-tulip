//! The daemon's replies folded into the form, the worktree preview they feed,
//! and the lists under the branch, base and environment value fields.

use std::time::Instant;

use protocol::{ClientMessage, DaemonMessage, MemberSpawnPreview};

use super::{
    BranchCache, Control, ExistingOption, ListField, SpawnForm, Target, WorktreeMode,
    env_name_rows, same_key,
};
use crate::combobox::{ComboRow, Combobox};
use crate::spawn_preview::{PreviewKey, ReuseChoice};
use crate::target::HostKey;

impl SpawnForm {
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
    pub(super) fn base_shown(&self) -> bool {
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

    pub(super) fn listing_existing(&self) -> bool {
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
}
