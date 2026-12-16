//! Submitting the dialog: the "Share this worktree?" confirm and the spawn
//! request the form's fields make.

use protocol::{
    AgentSelection, ClientMessage, SessionMode, SpawnRequest, SpawnTarget, WorktreeReusePolicy,
};

use super::helpers::current_tab_open_in;
use super::{
    BranchCache, ExistingOption, OpenChoice, Outcome, Pin, Runtime, ShareButton, SpawnForm,
    Submission, Target, same_key,
};
use crate::spawns::OpenIn;

impl SpawnForm {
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
