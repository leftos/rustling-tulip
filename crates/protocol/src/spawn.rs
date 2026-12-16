//! Spawn requests and the config saved from them, and what cleaning up a session did with its
//! branches.

use serde::{Deserialize, Serialize};

use crate::{
    AgentDescriptor, AgentSelection, PromptInjector, RepoEntry, SessionMode, SuggestTarget,
    WorktreeReusePolicy, fold_trusted,
};

/// One workspace member bound to a specific worktree directory that already
/// exists on disk. See [`SpawnTarget::Workspace::existing_worktrees`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PinnedMemberWorktree {
    pub repo_id: String,
    /// Absolute path of the worktree directory to run this member in.
    pub path: String,
}

/// Where a session runs.
///
/// **Pinning.** `Single::existing_worktree` and `Workspace::existing_worktrees`
/// address a worktree by path instead of deriving one from the branch name.
/// Derivation (`<root>/wt.<branch-slug>/<name-slug>[/<offset>]`) stops matching reality
/// as soon as the worktree's checked-out branch no longer slugs back to its own
/// directory name — a branch switched inside the worktree, or a detached HEAD,
/// derives a *different* path and silently creates a second worktree. A pinned
/// member skips derivation and creation entirely and runs in the named
/// directory; the daemon rejects a pin whose directory is gone rather than
/// recreating it. Unlike [`WorktreeReusePolicy::RecreateFromBase`], a pin is a
/// deliberate choice of target rather than a one-shot answer about a collision,
/// so it survives into the persisted [`SpawnConfig`] and replays on resume and
/// "launch last again". A duplicate is the exception: it always gets a fresh
/// branch and a directory of its own, so
/// [`SpawnConfig::to_duplicate_request`] drops the pin.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SpawnTarget {
    Single {
        repo_id: String,
        /// Branch the session will run on. If it doesn't exist yet, the
        /// daemon creates it from `base_branch` (or the repo's default
        /// branch, falling back to `main`).
        branch_name: String,
        /// Base for branch creation. `None` means "use the repo's default".
        base_branch: Option<String>,
        /// When `true`, the daemon runs the session in a worktree under its
        /// worktrees root: the one already holding the branch there, else a
        /// new `wt.<branch-slug>/<repo-slug>`. When `false`, the
        /// branch is checked out in the repo's primary directory and the
        /// session runs there directly.
        use_worktree: bool,
        /// How to resolve a dirty working tree on an in-place
        /// (`use_worktree = false`) switch to a *different* branch. `None`
        /// (default) makes the daemon decline a dirty switch and emit
        /// [`crate::DaemonMessage::CheckoutConfirmRequired`] so the client can confirm;
        /// the confirmed retry resends with `Carry` or `Stash`.
        #[serde(default)]
        checkout_strategy: Option<CheckoutStrategy>,
        /// What to do when a worktree already exists at the target path.
        /// Defaults to [`WorktreeReusePolicy::Reuse`] — the historical
        /// behavior, and the right answer for non-interactive callers
        /// (presets, duplicate, resume) that never saw a collision prompt.
        #[serde(default)]
        worktree_reuse: WorktreeReusePolicy,
        /// Pin the spawn to this existing worktree directory instead of
        /// deriving one from `branch_name`. See the module-level notes on
        /// pinning below; requires `use_worktree = true`.
        #[serde(default)]
        existing_worktree: Option<String>,
    },
    Workspace {
        workspace_id: String,
        /// Same branch name used across all member repos.
        branch_name: String,
        /// Base branch when a member repo doesn't already have `branch_name`.
        base_branch: Option<String>,
        /// See [`SpawnTarget::Single::use_worktree`]; applied independently to
        /// each member.
        use_worktree: bool,
        /// See [`SpawnTarget::Single::worktree_reuse`]; applied to every member.
        #[serde(default)]
        worktree_reuse: WorktreeReusePolicy,
        /// Members pinned to an existing worktree directory. Members absent
        /// from this list derive their path from `branch_name` and are created
        /// as usual, which lands them in the same `wt.<slug>/<workspace-slug>/`
        /// group (unless their branch already has a worktree) — so a
        /// workspace that gained a repo since the group was made still
        /// launches. Entries naming a repo that isn't a current member are
        /// ignored. Requires `use_worktree = true`.
        #[serde(default)]
        existing_worktrees: Vec<PinnedMemberWorktree>,
    },
    Standalone {
        /// Absolute directory for a non-repo shell. `None` lets the daemon
        /// choose its platform default, usually the user's home directory.
        #[serde(default)]
        cwd: Option<String>,
        /// Extra directories an interactive agent session is given access
        /// to. Plain shells ignore them.
        #[serde(default)]
        add_dirs: Vec<String>,
    },
}

/// How to resolve a dirty working tree when checking out a branch in place
/// (`SpawnTarget::Single { use_worktree: false }`). Sent on the confirmed retry
/// after the daemon asked via [`crate::DaemonMessage::CheckoutConfirmRequired`]. Grows
/// a catch-all so an older daemon decoding a newer choice falls back to the
/// safe (decline) path.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutStrategy {
    /// Switch with `git checkout`, carrying uncommitted changes across (git
    /// refuses if they would conflict with the target branch).
    Carry,
    /// Stash uncommitted changes (including untracked), switch, and leave the
    /// stash for the user to pop.
    Stash,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpawnRequest {
    pub label: Option<String>,
    pub target: SpawnTarget,
    pub mode: SessionMode,
    pub initial_prompt: Option<String>,
    /// Deprecated: true exactly when `agent`'s options hold its descriptor's bypass choice
    /// ([`fold_trusted`]); kept on the wire for peers that read or send it.
    #[serde(default)]
    pub dangerously_skip_permissions: bool,
    /// The agent to run and its options; `None` exactly for a plain shell.
    pub agent: Option<AgentSelection>,
    /// Extra environment variables merged on top of the daemon's keep-list;
    /// later entries override the keep-list on key collision. A value written
    /// exactly `${env:NAME}` is an env reference: the daemon reads `NAME` from
    /// its own environment (then, on Windows, the user's) at spawn, and only the
    /// reference is stored and echoed. A value written exactly `${secret:ID}` is
    /// a secret reference: the daemon reads the value saved under `ID` in
    /// Windows Credential Manager at spawn, again storing and echoing only the
    /// reference. See [`crate::env_rows::reference`].
    ///
    /// A *literal* value under a secret key — see
    /// [`crate::env_rows::is_secret_key`], plus any key this request lists in
    /// [`Self::secret_env_keys`] — is sealed before the spawn config is
    /// captured: the daemon moves the value into the store and replaces it with
    /// a secret reference. A literal secret is never stored and never echoed
    /// back, so a client that replays a config verbatim keeps working.
    #[serde(default)]
    pub extra_env: Vec<(String, String)>,
    /// Extra command-line arguments the user added to this spawn, already
    /// split, passed after the agent's own arguments and the host's
    /// launch-command extras; interactive agent spawns only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
    /// Keys whose rows this client considers secret whatever their name, set by
    /// the spawn dialog's per-row Secret toggle. The daemon seals the union of
    /// these and the rows its own name pattern catches, so a secret under a
    /// name the pattern misses is still sealed. Not part of [`SpawnConfig`]:
    /// once a row is sealed, its reference marks it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret_env_keys: Vec<String>,
    /// Optional scripted PTY input fed to the child after the PTY comes up.
    /// When set on `SessionMode::Interactive`, the daemon does not pass the
    /// prompt on the command line (the injector is expected to deliver it).
    /// A plain shell runs it as typed input. Ignored for headless sessions.
    #[serde(default)]
    pub prompt_injector: Option<PromptInjector>,
    /// Chosen by the client so it can tell its own spawn's reply apart: the
    /// daemon echoes it on the [`crate::DaemonMessage::SessionUpdated`] or
    /// [`crate::DaemonMessage::CheckoutConfirmRequired`] it sends back to the
    /// requester. Broadcasts never carry it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The agent's conversation to resume. An interactive agent spawn resumes
    /// it in place of a fresh conversation id and drops the initial
    /// prompt. A daemon that cannot resume the
    /// chosen agent's conversation ignores it and starts a fresh run. Not
    /// part of [`SpawnConfig`], so it is never replayed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_conversation: Option<String>,
}

/// Subset of [`SpawnRequest`] that fully describes "what kind of session
/// this was launched as", minus identifiers and one-shot kickoff fields.
/// Daemon persists this on each session record + orphan sidecar so a
/// session can be duplicated without re-prompting the user for every option.
///
/// Excluded fields versus `SpawnRequest`:
/// - `label`: a duplicate auto-generates a fresh `<repo>:<branch>` label.
/// - `initial_prompt`: kickoff messages are one-shot, not part of identity.
/// - `prompt_injector`: same — injectors deliver kickoff content.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpawnConfig {
    pub target: SpawnTarget,
    pub mode: SessionMode,
    /// Deprecated: true exactly when `agent`'s options hold its descriptor's bypass choice
    /// ([`fold_trusted`]); kept on the wire for peers that read or send it.
    #[serde(default)]
    pub dangerously_skip_permissions: bool,
    /// See [`SpawnRequest::agent`].
    pub agent: Option<AgentSelection>,
    /// Extra environment variables for the child, as captured at spawn. Values
    /// are literals or references (see [`SpawnRequest::extra_env`]); a secret
    /// literal was sealed into a `${secret:<id>}` reference before this config
    /// was built, so a stored or echoed config carries no secret values.
    #[serde(default)]
    pub extra_env: Vec<(String, String)>,
    /// Extra command-line arguments the user added to this spawn, already
    /// split, passed after the agent's own arguments and the host's
    /// launch-command extras; interactive agent spawns only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
}

impl SpawnRequest {
    /// Fold this request's deprecated trusted flag into its agent's bypass choice ([`fold_trusted`]).
    ///
    /// Args:
    ///     descriptor: The descriptor of the request's agent, when the host has it.
    ///
    /// Returns:
    ///     True when the flag or the options changed.
    pub fn fold_trusted(&mut self, descriptor: Option<&AgentDescriptor>) -> bool {
        fold_trusted(
            &mut self.dangerously_skip_permissions,
            self.mode,
            self.agent.as_mut(),
            descriptor,
        )
    }
}

impl SpawnTarget {
    /// Drop the one-shot answers a persisted [`SpawnConfig`] must not
    /// replay: the worktree-collision decision goes back to
    /// [`WorktreeReusePolicy::Reuse`], and an in-place target's
    /// [`SpawnTarget::Single::checkout_strategy`] goes back to `None`.
    ///
    /// Both are answers the user gave about one launch they were shown: a
    /// `RecreateFromBase` collision policy, and a `Carry` or `Stash` for a
    /// dirty checkout. Replaying either from "launch last again" or a
    /// resumed session would act on a collision or a dirty tree nobody was
    /// asked about — deleting a worktree, or carrying changes the user never
    /// chose for that tree. A duplicate of a worktree session replays no
    /// policy at all; see [`SpawnConfig::to_duplicate_request`].
    #[must_use]
    pub fn with_one_shot_answers_cleared(mut self) -> Self {
        match &mut self {
            Self::Single {
                worktree_reuse,
                checkout_strategy,
                ..
            } => {
                *worktree_reuse = WorktreeReusePolicy::Reuse;
                *checkout_strategy = None;
            }
            Self::Workspace { worktree_reuse, .. } => {
                *worktree_reuse = WorktreeReusePolicy::Reuse;
            }
            Self::Standalone { .. } => {}
        }
        self
    }

    /// Which repo or workspace a branch-name suggestion for this target would
    /// be about. `None` for a standalone shell — it has no repo to name a
    /// branch in.
    #[must_use]
    pub fn suggest_target(&self) -> Option<SuggestTarget> {
        match self {
            Self::Single { repo_id, .. } => Some(SuggestTarget::Repo {
                repo_id: repo_id.clone(),
            }),
            Self::Workspace { workspace_id, .. } => Some(SuggestTarget::Workspace {
                workspace_id: workspace_id.clone(),
            }),
            Self::Standalone { .. } => None,
        }
    }

    /// Whether this target creates worktrees, so a replay needs a branch name
    /// no other launch holds.
    #[must_use]
    pub fn uses_worktree(&self) -> bool {
        matches!(
            self,
            Self::Single {
                use_worktree: true,
                ..
            } | Self::Workspace {
                use_worktree: true,
                ..
            }
        )
    }

    /// Whether this target spawns into a registered folder that is not a git
    /// repository: it runs in place whatever the stored config says.
    #[must_use]
    pub fn replays_in_place(&self, repos: &[RepoEntry]) -> bool {
        match self {
            Self::Single { repo_id, .. } => repos
                .iter()
                .find(|repo| &repo.id == repo_id)
                .is_some_and(|repo| !repo.is_git),
            Self::Workspace { .. } | Self::Standalone { .. } => false,
        }
    }
}

impl SpawnConfig {
    /// Fold this config's deprecated trusted flag into its agent's bypass choice ([`fold_trusted`]).
    ///
    /// Args:
    ///     descriptor: The descriptor of the config's agent, when the host has it.
    ///
    /// Returns:
    ///     True when the flag or the options changed.
    pub fn fold_trusted(&mut self, descriptor: Option<&AgentDescriptor>) -> bool {
        fold_trusted(
            &mut self.dangerously_skip_permissions,
            self.mode,
            self.agent.as_mut(),
            descriptor,
        )
    }

    /// Capture the spawn-time config from a [`SpawnRequest`], dropping the
    /// fields a duplicate doesn't want to inherit.
    #[must_use]
    pub fn from_request(req: &SpawnRequest) -> Self {
        Self {
            target: req.target.clone().with_one_shot_answers_cleared(),
            mode: req.mode,
            dangerously_skip_permissions: req.dangerously_skip_permissions,
            agent: req.agent.clone(),
            extra_env: req.extra_env.clone(),
            extra_args: req.extra_args.clone(),
        }
    }

    /// Build a fresh [`SpawnRequest`] for cloning this session. The new
    /// request gets no label override (daemon picks `<repo>:<branch>`),
    /// no kickoff prompt, and no injector — every other spawn-time field
    /// is preserved verbatim.
    #[must_use]
    pub fn to_clone_request(&self) -> SpawnRequest {
        SpawnRequest {
            label: None,
            target: self.target.clone(),
            mode: self.mode,
            initial_prompt: None,
            dangerously_skip_permissions: self.dangerously_skip_permissions,
            agent: self.agent.clone(),
            extra_env: self.extra_env.clone(),
            extra_args: self.extra_args.clone(),
            secret_env_keys: Vec::new(),
            prompt_injector: None,
            request_id: None,
            resume_conversation: None,
        }
    }

    /// Build the request for a duplicate. A worktree target gets
    /// `fresh_branch`, [`WorktreeReusePolicy::RefuseLeftover`] and no worktree
    /// pin, so the clone runs on its own branch in a directory of its own and
    /// never attaches a leftover. A duplicate never shares the source's
    /// directory, pinned or not: the pin goes with the branch it was cloned
    /// alongside, and the clone derives its path from `fresh_branch` like any
    /// other fresh spawn. In-place and standalone targets clone verbatim.
    ///
    /// Every one-shot answer the target carries is dropped, whatever the
    /// config's own provenance: a config stored before
    /// [`SpawnConfig::from_request`] cleared them still holds a `Carry`/`Stash`
    /// checkout choice and a [`WorktreeReusePolicy::RecreateFromBase`] collision
    /// choice, and this is the path every replay runs through.
    #[must_use]
    pub fn to_duplicate_request(&self, fresh_branch: Option<String>) -> SpawnRequest {
        let mut req = self.to_clone_request();
        req.target = req.target.with_one_shot_answers_cleared();
        let Some(fresh) = fresh_branch else {
            return req;
        };
        match &mut req.target {
            SpawnTarget::Single {
                branch_name,
                use_worktree: true,
                worktree_reuse,
                existing_worktree,
                ..
            } => {
                *branch_name = fresh;
                *worktree_reuse = WorktreeReusePolicy::RefuseLeftover;
                *existing_worktree = None;
            }
            SpawnTarget::Workspace {
                branch_name,
                use_worktree: true,
                worktree_reuse,
                existing_worktrees,
                ..
            } => {
                *branch_name = fresh;
                *worktree_reuse = WorktreeReusePolicy::RefuseLeftover;
                existing_worktrees.clear();
            }
            SpawnTarget::Single { .. }
            | SpawnTarget::Workspace { .. }
            | SpawnTarget::Standalone { .. } => {}
        }
        req
    }

    /// The repo or workspace a worktree config asks a fresh branch name
    /// about; `None` when the config runs in place, outside a repo, or in a
    /// folder that is no git repository.
    #[must_use]
    pub fn replay_suggest_target(&self, repos: &[RepoEntry]) -> Option<SuggestTarget> {
        if !self.target.uses_worktree() || self.target.replays_in_place(repos) {
            return None;
        }
        self.target.suggest_target()
    }

    /// The request a replay sends: the stored config as a duplicate, with the
    /// fresh branch name a worktree launch waited for. A folder that is no git
    /// repository runs in place, on no branch, whatever the stored config
    /// says.
    #[must_use]
    pub fn to_replay_request(
        &self,
        repos: &[RepoEntry],
        fresh_branch: Option<String>,
    ) -> SpawnRequest {
        let mut request = self.to_duplicate_request(fresh_branch);
        let in_place = request.target.replays_in_place(repos);
        if in_place
            && let SpawnTarget::Single {
                branch_name,
                base_branch,
                use_worktree,
                existing_worktree,
                ..
            } = &mut request.target
        {
            branch_name.clear();
            *base_branch = None;
            *use_worktree = false;
            *existing_worktree = None;
        }
        request
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanupAction {
    pub repo_id: String,
    pub remove_worktree: bool,
    /// What to do with the session branch once the worktree is gone.
    /// Absent on the wire from clients that predate the choice, which
    /// decodes to [`BranchCleanup::Auto`] — the historical behaviour.
    #[serde(default)]
    pub branch: BranchCleanup,
}

/// The user's answer to "what happens to the session branch?" when a discard
/// removes a worktree. Only consulted for worktrees under the daemon's own
/// worktrees root; a branch checked out somewhere else is never touched.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum BranchCleanup {
    /// Delete the branch only when the daemon judges it merged — by ancestry
    /// or by patch equivalence — into the session's base branch or that
    /// base's remote-tracking counterpart. Otherwise the branch survives.
    #[default]
    Auto,
    /// Never touch the branch, however merged it looks.
    Keep,
    /// Delete the branch unconditionally (`git branch -D`), discarding any
    /// commits that exist nowhere else.
    Delete,
    /// A value this build does not know. Treated exactly like [`Self::Auto`].
    #[serde(other)]
    Unknown,
}

/// One member repo's branch and what a discard would do to it. Carried by
/// [`crate::DaemonMessage::DiscardPreview`] so the confirm dialog can name the
/// outcome per repo instead of guessing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemberBranchFate {
    pub repo_id: String,
    pub repo_name: String,
    pub branch: String,
    pub fate: BranchFate,
}

/// What the daemon would do with one member's branch under
/// [`BranchCleanup::Auto`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BranchFate {
    /// Every commit on the branch already exists in `into`, so the branch
    /// would be deleted. `via` says how that was established.
    WillDelete { into: String, via: MergeEvidence },
    /// The branch holds work that landed nowhere the daemon checked, so it
    /// survives unless the user explicitly asks for a delete.
    KeptByDefault {
        /// Commits unique to the branch, counted against the closest target.
        /// `None` when git could not answer and the count is unknown.
        unique_commits: Option<u32>,
        /// Refs the branch was measured against, in the order they were tried.
        checked_against: Vec<String>,
    },
    /// The daemon will not delete this branch under any [`BranchCleanup`].
    Untouched { reason: UntouchedReason },
    /// A fate this build does not know how to render.
    #[serde(other)]
    Unknown,
}

/// How a [`BranchFate::WillDelete`] was established.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MergeEvidence {
    /// The branch tip is reachable from the target (`merge-base --is-ancestor`).
    Ancestry,
    /// The branch introduces no patch the target does not already carry
    /// (`git cherry` printed no `+` lines) — a cherry-picked or rebased land.
    PatchEquivalent,
    #[serde(other)]
    Unknown,
}

/// Why a branch is off-limits to the discard reaper.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UntouchedReason {
    /// The member's working tree is not under the daemon's worktrees root —
    /// an in-place checkout or a pinned external worktree.
    ExternalWorktree,
    /// Another worktree currently has the branch checked out.
    CheckedOutElsewhere,
    /// No `refs/heads/<branch>` in the repo; nothing left to delete.
    BranchMissing,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AttentionReason {
    AwaitingInput,
    Stopped,
    Error,
}
