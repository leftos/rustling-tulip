//! Opening the form and loading a target into it: the prefill, the lock, the
//! defaults of the runtime and the branch fields, and the branch suggestion.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use protocol::{
    AgentId, ClientMessage, RepoEntry, SessionMode, SpawnConfig, SpawnTarget, WorkspaceEntry,
};

use super::helpers::{is_plain_shell, prefer_remote_base};
use super::{
    Advanced, AgentChoice, BaseField, BranchCache, BranchField, Control, EnvRow, Existing,
    ExistingOption, FormInputs, HostInputs, OpenChoice, Prefill, Refs, RuntimeChoice,
    SUGGESTION_TIMEOUT, SpawnForm, Target, TargetList, Touched, WorktreeMode, config_agent,
    host_in, opening_lock, secret_rows_dropped_note, stored_options,
};
use crate::agent_options::AgentOptions;
use crate::combobox::Combobox;
use crate::spawn_preview::Preview;
use crate::target::HostKey;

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
    pub(super) fn offers_tab(&self, id: &str) -> bool {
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
    pub(super) fn adopt_target_agents(&mut self) {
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
    pub(super) fn load_target(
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
    pub(super) fn seed_suggestion(
        &mut self,
        cache: &BranchCache,
        now: Instant,
    ) -> Option<ClientMessage> {
        if let Some(name) = cache.get(&self.target) {
            name.clone_into(&mut self.branch.value);
            None
        } else {
            self.branch.value.clear();
            self.request_suggestion(false, now)
        }
    }

    pub(super) fn request_suggestion(
        &mut self,
        force: bool,
        now: Instant,
    ) -> Option<ClientMessage> {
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
    pub(super) fn repo(&self, id: &str) -> Option<&RepoEntry> {
        self.target_host()?.repos.iter().find(|r| r.id == id)
    }

    /// Workspace `id` on the target's host.
    pub(super) fn workspace(&self, id: &str) -> Option<&WorkspaceEntry> {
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
    pub(super) fn plain_single_target(&self) -> bool {
        matches!(self.target, Target::Repo { .. }) && !self.git_choices_shown()
    }

    /// The repo whose branches seed the fields: the repo, or a workspace's
    /// first git member, else its first member.
    pub(super) fn defaults_repo(&self) -> Option<&RepoEntry> {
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

    pub(super) fn branches_repo_id(&self) -> Option<String> {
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
}
