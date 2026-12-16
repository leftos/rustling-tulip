//! The rows the sidebar draws: the containers, their leaves and the state each
//! leaf shows, with their fixed texts and the inputs a tree is built from.

use protocol::{
    AgentDescriptor, AgentId, ContainerRef, DispatchRunSnapshot, RepoEntry, SessionChip,
    SessionMode, SessionSnapshot, SessionStatus, WorkspaceEntry,
};
use std::collections::{BTreeSet, HashMap, HashSet};

use super::labels::non_empty;
use super::view_prefs::LeafDensity;
use crate::runtime_icon::RuntimeIcon;
use crate::target::HostKey;

/// What a container row groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerKind {
    Workspace,
    Repo,
    /// One standalone shell outside every registered repo.
    Shell,
    /// Plain shells sharing an unregistered working directory.
    Dir,
    /// Sessions whose repo or workspace is no longer registered.
    Detached,
    /// The sessions a daemon tab's panes show, in the tabs view.
    Tab,
    /// Live sessions no tab's pane shows, in the tabs view.
    Unbound,
}

impl ContainerKind {
    #[must_use]
    pub fn tag(self) -> &'static str {
        match self {
            Self::Workspace => "WS",
            Self::Repo => "REPO",
            Self::Shell => "SH",
            Self::Dir => "DIR",
            Self::Detached => "DET",
            Self::Tab => "TAB",
            Self::Unbound => "UNB",
        }
    }
}

/// The Unbound container's hover text.
pub const UNBOUND_HOVER: &str = "Sessions and dispatch runs alive but not shown in any tab. \
     Click the unbound pill on a session to open it in a new tab.";

/// What an expanded Detached container says above its sessions.
pub const DETACHED_BANNER: &str =
    "These sessions are still running, but their repo or workspace is no longer registered.";

/// What a leaf stands for: a session, a dispatch run the daemon lists, or a
/// subagent one of its sessions started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafKind {
    Session,
    Dispatch,
    Subagent,
}

/// One session row.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-session marks the row draws, not a state machine"
)]
pub struct Leaf {
    pub id: String,
    pub kind: LeafKind,
    /// The host that lists the session: a Repos-view leaf's container's,
    /// a tab's leaf the host of the pane that shows it.
    pub host: HostKey,
    pub status: SessionStatus,
    pub mode: SessionMode,
    /// The agent driving the session; `None` for a plain shell.
    pub agent: Option<AgentId>,
    pub label: String,
    /// The session is the account service's login run, whose scratch folder
    /// offers no Add repo.
    pub account_login: bool,
    /// The session's agent is the program up in its pane
    /// ([`crate::sidebar::agent_is_up`]), so an agent that has ended reads false.
    pub agent_up: bool,
    /// The line under the label: the branch, the members' repos and
    /// branches, or a shell's folder.
    pub subline: Option<String>,
    pub runtime: Option<String>,
    /// The runtime's icon; `None` for a shell with no known program.
    pub icon: Option<RuntimeIcon>,
    /// The chips the daemon evaluated from the session's agent options;
    /// empty when there is nothing to say.
    pub chips: Vec<SessionChip>,
    /// The session is in the attention set; Needs You reads this raw value,
    /// the `!` badge reads [`Leaf::shows_attention`].
    pub attention: bool,
    /// The session is marked "Don't count as busy".
    pub busy_excluded: bool,
    /// The agent's last turn ended while this client looked elsewhere.
    pub unseen: bool,
    /// The session is idle with its turn's background work still running.
    pub background: bool,
    pub state: LeafState,
    /// The label's hover text.
    pub tooltip: String,
    /// How far the row nests: a subagent's depth under its host session (1 to
    /// 3), 1 for a dispatch run under the session that dispatched it, 0 for
    /// every other row.
    pub depth: u8,
    /// The id of the session a nested row sits under; `None` at depth 0.
    pub host_session: Option<String>,
    /// The dispatch run a subagent row belongs to; `None` for every other
    /// row.
    pub run_id: Option<String>,
    /// A dispatch run row's run status, which tells a finished run from a
    /// stopping one; `None` for every other row.
    pub run_status: Option<protocol::DispatchRunStatus>,
    /// How many nested rows follow this session's row: its subagents, then
    /// its dispatch runs.
    pub nested: usize,
    /// How many of [`Leaf::nested`] are its subagents.
    pub nested_subagents: usize,
    /// The session's nested rows are folded away ([`crate::sidebar::tree::session_fold_key`]).
    pub collapsed: bool,
}

/// What a leaf tags its session as besides its runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeafState {
    Live,
    /// Reattached after a daemon restart with its PTY lost.
    Orphan,
    /// Left behind by a daemon crash, with the prompt it was running.
    Abandoned {
        last_prompt: Option<String>,
    },
    /// Parked, with the worktrees it kept.
    Inactive {
        worktree_paths: Vec<String>,
    },
}

impl LeafState {
    /// A parked session is parked whatever else it is; an abandoned one
    /// is not also an orphan.
    pub(super) fn of(s: &SessionSnapshot) -> Self {
        if s.is_inactive {
            Self::Inactive {
                worktree_paths: s.worktree_paths.clone(),
            }
        } else if s.is_abandoned {
            Self::Abandoned {
                last_prompt: non_empty(s.last_prompt.as_deref()).map(str::to_owned),
            }
        } else if s.is_orphan {
            Self::Orphan
        } else {
            Self::Live
        }
    }

    /// The state's tag and its hover text; `None` for a live session.
    #[must_use]
    pub fn tag(&self) -> Option<(String, String)> {
        let (tag, tip) = match self {
            Self::Live => return None,
            Self::Orphan => (
                "orphan",
                "Reattached after daemon restart; PTY detached".to_owned(),
            ),
            Self::Abandoned { last_prompt } => (
                "abandoned",
                last_prompt.as_ref().map_or_else(
                    || "Daemon crashed mid-run".to_owned(),
                    |prompt| format!("Daemon crashed mid-run. Last prompt:\n{prompt}"),
                ),
            ),
            Self::Inactive { worktree_paths } if worktree_paths.is_empty() => {
                ("inactive", "Parked".to_owned())
            }
            Self::Inactive { worktree_paths } => (
                "inactive",
                format!(
                    "Parked. Worktree kept on disk:\n{}",
                    worktree_paths.join("\n")
                ),
            ),
        };
        Some((tag.to_owned(), tip))
    }
}

impl Leaf {
    /// Whether the leaf wears the `!` badge and rolls it up to its
    /// container: it needs attention and counts as busy.
    #[must_use]
    pub fn shows_attention(&self) -> bool {
        self.attention && !self.busy_excluded
    }

    /// The row's tags as text and hover text: the runtime, then the
    /// orphan, abandoned or parked state.
    #[must_use]
    pub fn tags(&self) -> Vec<(String, String)> {
        let mut tags: Vec<(String, String)> = self.runtime_tag().into_iter().collect();
        tags.extend(self.state.tag());
        tags
    }

    /// The runtime tag and its hover text; `None` for a shell with no
    /// known program.
    #[must_use]
    pub fn runtime_tag(&self) -> Option<(String, String)> {
        let runtime = self.runtime.as_ref()?;
        Some((runtime.clone(), format!("Running {runtime}")))
    }

    /// The hover text at `density`: Compact adds the subline it does not
    /// draw, except on a shell, whose hover already ends with its folder.
    #[must_use]
    pub fn hover(&self, density: LeafDensity) -> String {
        match (&self.subline, density) {
            (Some(subline), LeafDensity::Compact) if self.mode != SessionMode::PlainShell => {
                format!("{}\n{subline}", self.tooltip)
            }
            _ => self.tooltip.clone(),
        }
    }
}

/// One container row and its sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    /// Stable key, also the persisted collapsed-container entry.
    pub key: String,
    /// The id a manual session order is stored under.
    pub id: String,
    pub kind: ContainerKind,
    /// A registered folder that is not a git repository: the row reads `DIR`
    /// with the folder icon, though its kind stays [`ContainerKind::Repo`].
    pub plain: bool,
    pub name: String,
    /// The last launch's one-line summary; repos and workspaces that have
    /// launched before have one.
    pub summary: Option<String>,
    /// The row's hover text, when it has one.
    pub hover: Option<String>,
    /// The folder the row's actions act on: a DIR container's path, or a
    /// standalone shell's current folder; `None` for every other kind and
    /// for a shell with no folder.
    pub path: Option<String>,
    pub leaves: Vec<Leaf>,
    /// Any leaf shows attention ([`Leaf::shows_attention`]).
    pub attention: bool,
    pub collapsed: bool,
    /// The host whose sessions, repos and workspaces the row was built
    /// from.
    pub host: HostKey,
}

impl Container {
    /// The tag the row draws: `DIR` for a plain folder, else its kind's.
    #[must_use]
    pub fn tag(&self) -> &'static str {
        if self.plain { "DIR" } else { self.kind.tag() }
    }

    /// The row's hover text: its own, else the last launch's summary.
    #[must_use]
    pub fn tooltip(&self) -> Option<String> {
        self.hover.clone().or_else(|| {
            self.summary
                .as_ref()
                .map(|summary| format!("Last launch: {summary}"))
        })
    }
}

/// Everything the container tree is built from.
pub struct TreeInputs<'a> {
    pub repos: &'a [RepoEntry],
    pub workspaces: &'a [WorkspaceEntry],
    pub sessions: &'a [SessionSnapshot],
    /// The daemon's agents, in its order; empty while disconnected.
    pub agents: &'a [AgentDescriptor],
    /// The agents a leaf's label and title read: its connection's list, else
    /// the last one the host sent.
    pub label_agents: &'a [AgentDescriptor],
    pub container_order: &'a [ContainerRef],
    /// Manual session order per container id.
    pub session_order: &'a HashMap<String, Vec<String>>,
    pub attention: &'a HashSet<String>,
    /// Agent sessions whose finished turn this client has not seen.
    pub unseen: &'a HashSet<String>,
    pub collapsed: &'a BTreeSet<String>,
    /// The dispatch runs the host's daemon lists.
    pub runs: &'a [DispatchRunSnapshot],
    /// Whether finished and failed subagent rows show.
    pub show_finished_subagents: bool,
}

/// Where a working directory belongs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CwdHome {
    Workspace(String),
    Repo(String),
    /// No registered repo contains it; keyed by the normalised path.
    Dir(String),
}
