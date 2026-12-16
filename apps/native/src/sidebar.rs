//! The sidebar's model: the repos view's containers and session leaves built
//! from the daemon's registry, the attention set, and the persisted sidebar
//! layout. Plain Rust, so every rule is unit-tested; `sidebar_view` renders it.

use protocol::{
    AgentDescriptor, AgentId, AppearanceOverrides, CharRange, ContainerRef, DaemonMessage,
    DispatchRunSnapshot, PaneFollow, RepoEntry, SessionChip, SessionKind, SessionMode, SessionRole,
    SessionSnapshot, SessionStatus, SpawnConfig, SpawnTarget, TabEntry, WorkspaceEntry,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;

use crate::agent_options::{AgentOptions, descriptor_for};
use crate::appearance::{self, AppColors, AppLevel, Resolved, ThemeBase};
use crate::chat::{ChatMode, PaneView};
use crate::connection_picker::SavedHost;
use crate::fonts::{self, FontSettings};
use crate::launch_last;
use crate::phone::key_grid::{self, GridKey};
use crate::phone::quick_replies::{self, ReplyGroup, ReplySet};
use crate::plan::PlanFilter;
use crate::popouts::{PopoutKey, SavedPopout};
use crate::runtime_icon::{RuntimeIcon, runtime_icon};
use crate::source_control::{Part, ScKey, ScUiState};
use crate::tab_name;
use crate::tabs::{SessionRef, collect_panes};
use crate::target::{HostKey, Target};
use crate::toast_stack::ToastAnchor;
use crate::transcript_view::TranscriptView;
use crate::window_state::WindowState;

pub use crate::start_guard::UI_FILE;
pub const MIN_WIDTH: f32 = 200.0;
pub const DEFAULT_WIDTH: f32 = 280.0;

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

/// How the sessions panel groups its sessions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidebarView {
    /// By daemon tab, then the sessions no tab shows.
    Tabs,
    /// By workspace, repo, shell and folder; also what a value this build
    /// does not know loads as (`serde(other)` must be the last variant).
    #[default]
    #[serde(other)]
    Repos,
}

/// Which repo and workspace rows the repos view shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepoFilter {
    /// Only the ones a live session works in.
    Active,
    /// Every one of them; also what a value this build does not know loads
    /// as (`serde(other)` must be the last variant).
    #[default]
    #[serde(other)]
    All,
}

/// How much room a session leaf takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LeafDensity {
    /// One line, the subline moved into the hover text.
    Compact,
    /// The label line over the subline, with a chip row when the chips do
    /// not fit beside the subline; also what a value this build does not
    /// know loads as (`serde(other)` must be the last variant).
    #[default]
    #[serde(other)]
    Comfortable,
}

/// How subagent rows and dispatch run rows draw in the sidebar, whatever the
/// leaf density. A missing value, or one this build does not know, loads as
/// what the file's older keys say (`general_migrated`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentRows {
    /// Every one draws comfortable.
    #[default]
    Comfortable,
    /// A finished one draws compact, a running one comfortable.
    FinishedCompact,
    /// Every one draws compact.
    Compact,
}

/// The [`SubagentRows`] a file saved before that setting existed draws as:
/// with a compact leaf density every row drew compact; with a comfortable one
/// a finished subagent drew compact only when `finished_compact` (the old
/// `finished_subagent_rows: "compact"`).
fn migrated_subagent_rows(density: LeafDensity, finished_compact: bool) -> SubagentRows {
    match (density, finished_compact) {
        (LeafDensity::Compact, _) => SubagentRows::Compact,
        (LeafDensity::Comfortable, false) => SubagentRows::Comfortable,
        (LeafDensity::Comfortable, true) => SubagentRows::FinishedCompact,
    }
}

/// Reads `general`, taking `subagent_rows` from the older keys when it is
/// missing or not a known choice: the leaf density and
/// `finished_subagent_rows` (`"follow"` or `"compact"`, a missing or unknown
/// value read as `"follow"`), which releases up to v0.15.0-alpha saved and
/// which is read only here.
fn general_migrated<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<GeneralSettings, D::Error> {
    let mut value = serde_json::Value::deserialize(deserializer)?;
    let saved = value.get("subagent_rows").cloned();
    let finished_compact = value
        .get("finished_subagent_rows")
        .and_then(serde_json::Value::as_str)
        == Some("compact");
    if let Some(group) = value.as_object_mut() {
        group.remove("subagent_rows");
        group.remove("finished_subagent_rows");
    }
    let mut general = GeneralSettings::deserialize(value).map_err(serde::de::Error::custom)?;
    let known = saved
        .as_ref()
        .and_then(|rows| SubagentRows::deserialize(rows).ok());
    if let (Some(rows), None) = (&saved, known) {
        tracing::warn!("general.subagent_rows {rows} is not a known choice; using the older keys");
    }
    general.subagent_rows =
        known.unwrap_or_else(|| migrated_subagent_rows(general.leaf_density, finished_compact));
    Ok(general)
}

/// How many of a repo or workspace's sessions show under its row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionsUnderRepos {
    /// Only the sessions still at work: a starting, working, waiting or
    /// failed one, and one carrying background work, an unseen finish or a
    /// request for the owner.
    Busy,
    /// None of them; the row keeps its session count.
    None,
    /// Every session of the repo or workspace; also what a value this build
    /// does not know loads as (`serde(other)` must be the last variant).
    #[default]
    #[serde(other)]
    Every,
}

impl SessionsUnderRepos {
    /// Whether `leaf` shows under its repo or workspace row in this mode.
    #[must_use]
    pub fn shows(self, leaf: &Leaf) -> bool {
        match self {
            Self::Every => true,
            Self::None => false,
            Self::Busy => {
                matches!(
                    leaf.status,
                    SessionStatus::Spawning
                        | SessionStatus::Working
                        | SessionStatus::AwaitingInput
                        | SessionStatus::Error
                ) || leaf.background
                    || leaf.unseen
                    || leaf.attention
            }
        }
    }
}

/// How the repos view orders its repo and workspace rows; shell, folder and
/// Detached rows stay after them whatever the choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoSort {
    /// The manual order a drag sets.
    Manual,
    /// The ones a live session counts for first, then the rest.
    Active,
    /// The ones with a session that needs the owner first, then the active
    /// ones, then the rest; also what a value this build does not know loads
    /// as (`serde(other)` must be the last variant).
    #[default]
    #[serde(other)]
    NeedsYou,
}

/// How the phone's Home orders the sessions inside each host; the hosts
/// keep their order whatever the choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneOrder {
    /// Groups and sessions by name, case-insensitive; Detached stays last.
    Alphabetical,
    /// One group per tab of the desktop's own layout on the host, then the
    /// sessions in no tab.
    DesktopTabs,
    /// Every row in its fixed place, as the sidebar keeps them; also what a
    /// missing value or one this build does not know loads as
    /// (`serde(other)` must be the last variant).
    #[default]
    #[serde(other)]
    Manual,
}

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
    /// ([`agent_is_up`]), so an agent that has ended reads false.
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
    /// The session's nested rows are folded away ([`session_fold_key`]).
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
    fn of(s: &SessionSnapshot) -> Self {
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

/// Which panel the activity rail shows beside it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    SourceControl,
    /// The sessions waiting on the user.
    NeedsYou,
    /// This PC's gate slots; shown only while its daemon pushes a gate
    /// state, else the sessions panel shows in its place.
    Gates,
    /// The sessions panel; also what a value this build does not know loads
    /// as, so a newer build's panel keeps the rest of the file (`serde(other)`
    /// must be the last variant).
    #[default]
    #[serde(other)]
    Sessions,
}

/// The six [`UiState`] fields that make the app's look, held apart: the
/// look `native-ui.json` keeps while Settings previews another.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SavedAppearance {
    pub(crate) terminal_font: FontSettings,
    pub(crate) ui_font_family: Option<String>,
    pub(crate) ui_text_size: i8,
    pub(crate) ui_font_weight: u16,
    pub(crate) terminal_frame_width: Option<u16>,
    pub(crate) theme: Option<String>,
}

/// The persisted sidebar layout.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is a saved toggle of its own, set and read separately"
)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    pub sidebar_width: f32,
    pub sidebar_collapsed: bool,
    /// The panel the rail last showed.
    #[serde(default)]
    pub activity: Activity,
    /// How the sessions panel groups its sessions.
    #[serde(default)]
    pub sidebar_view: SidebarView,
    /// Which repo and workspace rows the repos view shows.
    #[serde(default)]
    pub repo_filter: RepoFilter,
    pub collapsed_containers: BTreeSet<String>,
    /// The tab shown when the client last ran, restored when the daemon
    /// sends the tab list.
    pub active_tab_id: Option<String>,
    /// The folder "+ Shell" opens in, when the user picked one.
    #[serde(default)]
    pub quick_shell_dir: Option<String>,
    /// The folder Add repo's picker opens at: the parent of the folder it
    /// last added.
    #[serde(default)]
    pub last_repo_dir: Option<String>,
    /// The folder the workspace creator's file picker opens at: the parent of
    /// the `.code-workspace` file it last picked.
    #[serde(default)]
    pub last_vscode_dir: Option<String>,
    /// The font every new terminal pane starts from.
    #[serde(default)]
    pub terminal_font: FontSettings,
    /// The family the interface draws in; `None` is
    /// [`crate::fonts::DEFAULT_UI_FAMILY`].
    #[serde(default)]
    pub ui_font_family: Option<String>,
    /// The whole pixels added to every UI text size, within
    /// [`crate::fonts::UI_TEXT_SIZE_OFFSETS`]; a stored value outside it
    /// clamps on load.
    #[serde(default, deserialize_with = "clamped_ui_text_size")]
    pub ui_text_size: i8,
    /// The interface's body weight, one of [`crate::fonts::UI_WEIGHTS`]; any
    /// other stored value loads as [`crate::fonts::DEFAULT_UI_WEIGHT`].
    #[serde(deserialize_with = "offered_ui_font_weight")]
    pub ui_font_weight: u16,
    /// The app's terminal frame width in px, within
    /// [`protocol::TERMINAL_FRAME_WIDTHS`]; `None` is
    /// [`crate::appearance::DEFAULT_FRAME_WIDTH`], and any other stored value
    /// loads as `None`.
    #[serde(default, deserialize_with = "offered_frame_width")]
    pub terminal_frame_width: Option<u16>,
    /// The theme the interface draws in: a built-in's id or a user theme's
    /// file slug; `None` is the built-in theme.
    #[serde(default)]
    pub theme: Option<String>,
    /// The phone's Quick replies for sessions with an agent, in order;
    /// `None` is the built-in agent set (`phone::quick_replies::defaults`). A
    /// value that is not a list reads as `None`, a group that does not decode
    /// is dropped, and the list loads normalised.
    #[serde(
        default,
        deserialize_with = "decodable_reply_groups",
        skip_serializing_if = "Option::is_none"
    )]
    pub phone_agent_replies: Option<Vec<ReplyGroup>>,
    /// The same for sessions with no agent; `None` is the y/n pair.
    #[serde(
        default,
        deserialize_with = "decodable_reply_groups",
        skip_serializing_if = "Option::is_none"
    )]
    pub phone_shell_replies: Option<Vec<ReplyGroup>>,
    /// The phone's key grid, in grid order; `None` is the built-in grid
    /// (`phone::key_grid::defaults`). A value that is not a list reads as
    /// `None`, a key that does not decode is dropped, and the grid loads
    /// normalised.
    #[serde(
        default,
        deserialize_with = "decodable_grid_keys",
        skip_serializing_if = "Option::is_none"
    )]
    pub phone_keys: Option<Vec<GridKey>>,
    /// How the phone's Home orders its sessions; a file without it, or with
    /// a value that names no order, loads as Manual.
    #[serde(default)]
    pub phone_order: PhoneOrder,
    /// Whether the phone's Home gathers each host's sessions waiting on the
    /// owner into a "Needs you" group at its top, after the saved order.
    /// v0.18.0-alpha saved that as the order itself
    /// (`"phone_order": "needs_you_first"`), which loads as Manual with this
    /// on (`migrate_needs_you_first_order`); a file with neither loads as
    /// Manual with this off.
    #[serde(default)]
    pub phone_needs_you_first: bool,
    /// Whether the phone in two panes hides Home's list while a session,
    /// the viewer or the browser shows, so the session pane takes the whole
    /// width; off unless saved on.
    #[serde(default)]
    pub phone_list_collapsed: bool,
    /// Terminal font sizes overridden per tab, by tab id; a tab's size wins
    /// over its session's, its container's and the app's.
    #[serde(default)]
    pub tab_font_sizes: BTreeMap<String, f32>,
    /// The source-control panel's pinned repo and collapsed sections.
    #[serde(default)]
    pub source_control: ScUiState,
    /// The app-level colours releases up to v0.5.2-alpha saved, read so the
    /// boot can move them into a theme
    /// ([`crate::theme_store::migrate_app_colors`]); written back only while
    /// that move has not happened.
    #[serde(default, skip_serializing_if = "AppColors::is_empty")]
    pub app_appearance: AppColors,
    /// The custom colours chosen lately, newest first, `#rrggbb`.
    #[serde(default)]
    pub recent_colors: Vec<String>,
    /// Whether the diff tabs show whitespace-only changes.
    #[serde(default = "include_whitespace_by_default")]
    pub diff_include_whitespace: bool,
    /// Whether the diff tabs colour code by the file's language.
    #[serde(default = "highlight_by_default")]
    pub diff_highlight: bool,
    /// Whether a Markdown file opens in the viewer rendered, not as source.
    #[serde(default = "rendered_by_default")]
    pub viewer_markdown_rendered: bool,
    /// The main window's place when it last moved; `None` until it has.
    #[serde(default)]
    pub window: Option<WindowState>,
    /// The open pop-outs, in the order they opened, reopened at the next
    /// launch. An entry that does not decode is dropped on load.
    #[serde(default, deserialize_with = "decodable_popouts")]
    pub popouts: Vec<SavedPopout>,
    /// The Settings modal's General tab.
    #[serde(default, deserialize_with = "general_migrated")]
    pub general: GeneralSettings,
    /// The Settings modal's App title tab.
    #[serde(default)]
    pub title: TitleSettings,
    /// Which OS notifications fire.
    #[serde(default)]
    pub notifications: NotificationSettings,
    /// The Trusted launch default older releases saved, until each host's
    /// agent Settings took it.
    #[serde(default)]
    pub spawn: SpawnDefaults,
    /// The tailnet and SSH hosts the user added, in the order they were
    /// added; the window connects to each enabled one at launch, in this
    /// order. An entry that is not a valid host, or of an unknown kind, is
    /// dropped on load.
    #[serde(default, deserialize_with = "valid_saved_hosts")]
    pub saved_hosts: Vec<SavedHost>,
    /// The session count each remote host last had, by
    /// [`crate::target::Target::host_key`]: a tailnet host's
    /// lower-cased `MagicDNS` name, or `ssh:` and an SSH host's string. A
    /// connect whose first list differs offers the import.
    #[serde(default)]
    pub host_session_counts: BTreeMap<String, u32>,
    /// The view each session was last switched to, by host and session id;
    /// a new pane showing the session opens in it.
    #[serde(default)]
    pub session_views: SessionViews,
    /// How each pane that follows a dispatch run or a subagent was last
    /// switched to draw its transcript, by pane id; a pane not named opens
    /// in Chat. A file without it (every release before it) loads as none.
    #[serde(default)]
    pub transcript_views: TranscriptViews,
    /// How chat panes draw tool calls, which the chat pane header's Compact
    /// toggle switches; a file without it (v0.5.1-alpha and later releases
    /// before it) or with a value that names no mode loads as Compact.
    #[serde(default)]
    pub chat_mode: ChatMode,
    /// The widest a chat pane's column draws, in whole logical px, centred
    /// in a wider pane; `0` draws it at the pane's full width. A file
    /// without it (v0.5.1-alpha and later releases before it) or with a
    /// value that is not a whole number of px loads as
    /// [`DEFAULT_CHAT_MAX_WIDTH`].
    #[serde(
        default = "default_chat_max_width",
        deserialize_with = "chat_max_width_or_default"
    )]
    pub chat_max_width: u32,
    /// The Dashboard tab's choices.
    #[serde(deserialize_with = "dashboard_or_default")]
    pub dashboard: DashboardSettings,
    /// The Plan tab's repo pick and Active only switch; a file without it, as
    /// every release before it wrote, loads as all repos with the switch off.
    #[serde(deserialize_with = "plan_or_default")]
    pub plan: PlanFilter,
    /// The client version the last launch with an active updater ran as;
    /// `None` until such a launch wrote it. A launch that finds an older one
    /// says what changed. A launch whose updater is inactive (a dev build)
    /// leaves it alone, since a dev build shares the installed client's
    /// layout and would otherwise overwrite its version, and the installed
    /// client would then announce an update that never happened.
    #[serde(default)]
    pub last_installed_version: Option<String>,
    /// The machines whose CPU and RAM the status bar shows, by host key
    /// ([`LOCAL_HOST_KEY`] for This PC, else
    /// [`crate::target::Target::host_key`]), in the order they were picked.
    /// `None`, as in every file written before it, is This PC alone; an
    /// empty list is none.
    #[serde(default)]
    pub perf_tracked: Option<Vec<String>>,
}

impl Serialize for ChatMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

/// Reads `chat_mode`, never failing the file: a value that is not
/// `"compact"` or `"comfortable"` loads as Compact, with a warning.
impl<'de> Deserialize<'de> for ChatMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if let Some(mode) = value.as_str().and_then(ChatMode::of_name) {
            return Ok(mode);
        }
        if !value.is_null() {
            tracing::warn!("saved chat mode {value} names no mode; chats draw compact");
        }
        Ok(Self::default())
    }
}

/// The widest a chat pane's column draws until the user sets it, in
/// logical px.
pub const DEFAULT_CHAT_MAX_WIDTH: u32 = 960;

fn default_chat_max_width() -> u32 {
    DEFAULT_CHAT_MAX_WIDTH
}

/// Reads `chat_max_width`, never failing the file: a value that is not a
/// whole number of px loads as [`DEFAULT_CHAT_MAX_WIDTH`], with a warning.
fn chat_max_width_or_default<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    if let Some(width) = value.as_u64().and_then(|width| u32::try_from(width).ok()) {
        return Ok(width);
    }
    if !value.is_null() {
        tracing::warn!(
            "saved chat width {value} is not a whole number of px; chats cap at {DEFAULT_CHAT_MAX_WIDTH}"
        );
    }
    Ok(DEFAULT_CHAT_MAX_WIDTH)
}

/// What a session's entry under `session_views` holds when its last view
/// was its chat, or its summary.
const CHAT_VIEW: &str = "chat";
const SUMMARY_VIEW: &str = "summary";

/// The name `session_views` writes for `view`; a terminal is not written.
fn view_name(view: PaneView) -> Option<&'static str> {
    match view {
        PaneView::Terminal => None,
        PaneView::Chat => Some(CHAT_VIEW),
        PaneView::Summary => Some(SUMMARY_VIEW),
    }
}

/// The view a saved `session_views` name stands for, when it names one.
fn view_of_name(name: &str) -> Option<PaneView> {
    match name {
        CHAT_VIEW => Some(PaneView::Chat),
        SUMMARY_VIEW => Some(PaneView::Summary),
        _ => None,
    }
}

/// The host key `session_views` files this PC's daemon under; a remote host
/// uses [`crate::target::Target::session_count_key`].
pub const LOCAL_HOST_KEY: &str = "local";

/// The key `session_views` files `host`'s sessions under.
#[must_use]
pub fn session_view_key(host: &HostKey) -> String {
    host.wire().unwrap_or(LOCAL_HOST_KEY).to_owned()
}

/// The view each session was last switched to, saved under `session_views`
/// as `{"<host key>": {"<session id>": "chat" | "summary"}}`, so each host's
/// sessions are kept apart. A terminal is not written: a session not named
/// shows its terminal, and a host with none is not written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionViews {
    hosts: BTreeMap<String, BTreeMap<String, PaneView>>,
}

impl SessionViews {
    /// The view session `session_id` of host `host` was last switched to.
    #[must_use]
    pub fn get(&self, host: &str, session_id: &str) -> PaneView {
        self.hosts
            .get(host)
            .and_then(|views| views.get(session_id))
            .copied()
            .unwrap_or_default()
    }

    /// Remembers `view` as session `session_id`'s of host `host`; returns
    /// whether that changed what is remembered.
    pub fn remember(&mut self, host: &str, session_id: &str, view: PaneView) -> bool {
        if view != PaneView::Terminal {
            let previous = self
                .hosts
                .entry(host.to_owned())
                .or_default()
                .insert(session_id.to_owned(), view);
            return previous != Some(view);
        }
        let Some(views) = self.hosts.get_mut(host) else {
            return false;
        };
        let removed = views.remove(session_id).is_some();
        if views.is_empty() {
            self.hosts.remove(host);
        }
        removed
    }

    /// Forgets every session of host `host` that `keep` refuses, leaving
    /// the other hosts alone; returns whether one went.
    pub fn retain(&mut self, host: &str, mut keep: impl FnMut(&str) -> bool) -> bool {
        let Some(views) = self.hosts.get_mut(host) else {
            return false;
        };
        let before = views.len();
        views.retain(|session_id, _| keep(session_id));
        let changed = views.len() != before;
        if views.is_empty() {
            self.hosts.remove(host);
        }
        changed
    }

    /// Moves the remembered views of `session_ids` from host `from` to host
    /// `to`, keeping any view `to` already has for a session; returns whether
    /// anything moved or was dropped.
    pub fn move_sessions(&mut self, from: &str, to: &str, session_ids: &[String]) -> bool {
        if from == to {
            return false;
        }
        let Some(views) = self.hosts.get(from) else {
            return false;
        };
        let moving: Vec<(String, PaneView)> = session_ids
            .iter()
            .filter_map(|session_id| {
                views
                    .get(session_id)
                    .map(|view| (session_id.clone(), *view))
            })
            .collect();
        if moving.is_empty() {
            return false;
        }
        if let Some(views) = self.hosts.get_mut(from) {
            for (session_id, _) in &moving {
                views.remove(session_id);
            }
        }
        let target = self.hosts.entry(to.to_owned()).or_default();
        for (session_id, view) in moving {
            target.entry(session_id).or_insert(view);
        }
        if self.hosts.get(from).is_some_and(BTreeMap::is_empty) {
            self.hosts.remove(from);
        }
        true
    }
}

/// One host's remembered views as written: `{"<session id>": "chat"}`.
struct HostViews<'a>(&'a BTreeMap<String, PaneView>);

impl Serialize for HostViews<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            self.0
                .iter()
                .filter_map(|(session_id, view)| Some((session_id, view_name(*view)?))),
        )
    }
}

impl Serialize for SessionViews {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            self.hosts
                .iter()
                .map(|(host, views)| (host, HostViews(views))),
        )
    }
}

/// Reads `session_views`, never failing the file: a value that is not a map
/// remembers nothing, a host whose value is not a map is dropped, and an
/// entry whose view is not `"chat"` or `"summary"` is dropped, each with a
/// warning.
impl<'de> Deserialize<'de> for SessionViews {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entries = match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::Null => return Ok(Self::default()),
            serde_json::Value::Object(entries) => entries,
            other => {
                tracing::warn!(
                    "saved session views are {}, not a map; every session opens on its terminal",
                    json_type(&other)
                );
                return Ok(Self::default());
            }
        };
        let hosts = entries
            .into_iter()
            .filter_map(|(host, views)| {
                let views = decode_host_views(&host, views)?;
                (!views.is_empty()).then_some((host, views))
            })
            .collect();
        Ok(Self { hosts })
    }
}

/// The views saved for host `host`'s sessions; `None`, with a warning, when
/// its value is not a map.
fn decode_host_views(host: &str, views: serde_json::Value) -> Option<BTreeMap<String, PaneView>> {
    let serde_json::Value::Object(entries) = views else {
        tracing::warn!(
            "saved session views of host {host} are {}, not a map; dropped",
            json_type(&views)
        );
        return None;
    };
    Some(
        entries
            .into_iter()
            .filter_map(|(session_id, view)| {
                if let Some(known) = view.as_str().and_then(view_of_name) {
                    return Some((session_id, known));
                }
                tracing::warn!(
                    "saved view {view} of session {session_id} on host {host} is not a chat or a summary; dropped"
                );
                None
            })
            .collect(),
    )
}

/// What a pane's entry under `transcript_views` holds when it draws its
/// transcript as a log.
const LOG_VIEW: &str = "log";

/// How each pane that follows a dispatch run or a subagent was last switched
/// to draw its transcript, saved under `transcript_views` as
/// `{"<pane id>": "log"}`. Pane ids are the daemon's grid pane ids, unique
/// across hosts. Chat, the default, is not written: a pane not named opens in
/// Chat.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptViews {
    panes: BTreeMap<String, TranscriptView>,
}

impl TranscriptViews {
    /// How pane `pane_id` was last switched to draw its transcript.
    #[must_use]
    pub fn get(&self, pane_id: &str) -> TranscriptView {
        self.panes.get(pane_id).copied().unwrap_or_default()
    }

    /// Remembers `view` as pane `pane_id`'s; returns whether that changed
    /// what is remembered.
    pub fn remember(&mut self, pane_id: &str, view: TranscriptView) -> bool {
        if view == TranscriptView::default() {
            return self.panes.remove(pane_id).is_some();
        }
        self.panes.insert(pane_id.to_owned(), view) != Some(view)
    }

    /// Forgets every pane `keep` refuses; returns whether one went.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) -> bool {
        let before = self.panes.len();
        self.panes.retain(|pane_id, _| keep(pane_id));
        self.panes.len() != before
    }
}

impl Serialize for TranscriptViews {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            self.panes
                .iter()
                .filter(|(_, view)| **view == TranscriptView::Log)
                .map(|(pane_id, _)| (pane_id, LOG_VIEW)),
        )
    }
}

/// Reads `transcript_views`, never failing the file: a value that is not a
/// map remembers nothing, and an entry whose view is not `"log"` is dropped,
/// each with a warning.
impl<'de> Deserialize<'de> for TranscriptViews {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entries = match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::Null => return Ok(Self::default()),
            serde_json::Value::Object(entries) => entries,
            other => {
                tracing::warn!(
                    "saved transcript views are {}, not a map; every follow pane opens in Chat",
                    json_type(&other)
                );
                return Ok(Self::default());
            }
        };
        let panes = entries
            .into_iter()
            .filter_map(|(pane_id, view)| {
                if view.as_str() == Some(LOG_VIEW) {
                    return Some((pane_id, TranscriptView::Log));
                }
                tracing::warn!(
                    "saved transcript view {view} of pane {pane_id} is not a log; dropped"
                );
                None
            })
            .collect();
        Ok(Self { panes })
    }
}

/// Reads `ui_text_size`, never failing the file: a whole number clamps to
/// [`crate::fonts::UI_TEXT_SIZE_OFFSETS`], and anything else loads as no
/// offset with a warning naming it.
fn clamped_ui_text_size<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i8, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let whole = value.as_i64().or_else(|| value.as_u64().map(|_| i64::MAX));
    Ok(whole.map_or_else(
        || {
            tracing::warn!("ui_text_size {value} is not a whole number; drawing at no offset");
            0
        },
        crate::fonts::clamped_ui_text_size,
    ))
}

/// Reads `ui_font_weight`, never failing the file: anything but a weight the
/// setting offers loads as the default with a warning naming it.
fn offered_ui_font_weight<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u16, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let offered = value
        .as_u64()
        .and_then(|weight| u16::try_from(weight).ok())
        .filter(|weight| crate::fonts::UI_WEIGHTS.contains(weight));
    Ok(offered.unwrap_or_else(|| {
        tracing::warn!(
            "ui_font_weight {value} is not 400, 500 or 600; drawing at {}",
            crate::fonts::DEFAULT_UI_WEIGHT
        );
        crate::fonts::DEFAULT_UI_WEIGHT
    }))
}

/// Reads `terminal_frame_width`, never failing the file: a whole number in
/// [`protocol::TERMINAL_FRAME_WIDTHS`] is kept, `null` is unset, and anything
/// else is unset with a warning naming it.
fn offered_frame_width<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u16>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(None);
    }
    let offered = value
        .as_u64()
        .and_then(|width| u16::try_from(width).ok())
        .filter(|width| protocol::TERMINAL_FRAME_WIDTHS.contains(width));
    if offered.is_none() {
        tracing::warn!(
            "terminal_frame_width {value} is not {} to {}; drawing the default",
            protocol::TERMINAL_FRAME_WIDTHS.start(),
            protocol::TERMINAL_FRAME_WIDTHS.end()
        );
    }
    // The default reads as unset, as `set_terminal_frame_width` stores it.
    Ok(offered.filter(|width| *width != crate::appearance::DEFAULT_FRAME_WIDTH))
}

/// Reads `saved_hosts`, keeping each tailnet entry whose name passes the
/// DNS-name check and whose port is 1 to 65535, and each SSH entry whose
/// host string passes its check, normalised; every other entry, an unknown
/// kind included, is dropped with a warning naming it.
fn valid_saved_hosts<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<SavedHost>, D::Error> {
    let entries = Option::<Vec<serde_json::Value>>::deserialize(deserializer)?;
    Ok(entries
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| {
            let host: SavedHost = serde_json::from_value(entry.clone())
                .inspect_err(|err| {
                    tracing::warn!("saved host {entry} is not a host record ({err}); dropped");
                })
                .ok()?;
            match host.normalised() {
                Ok(normal) => Some(normal),
                Err(err) => {
                    tracing::warn!(
                        "saved host {:?} {}:{} is not valid ({err}); dropped",
                        host.kind,
                        host.name,
                        host.port
                    );
                    None
                }
            }
        })
        .collect())
}

/// Reads `popouts`, never failing the file: a value that is not a list
/// loads as no pop-outs, and each entry is read by [`decode_saved_popout`],
/// each with a warning naming what was wrong.
fn decodable_popouts<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<SavedPopout>, D::Error> {
    let entries = match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Null => return Ok(Vec::new()),
        serde_json::Value::Array(entries) => entries,
        other => {
            tracing::warn!(
                "saved pop-outs are {}, not a list; no pop-out reopens",
                json_type(&other)
            );
            return Ok(Vec::new());
        }
    };
    Ok(entries.iter().filter_map(decode_saved_popout).collect())
}

/// One saved pop-out: an entry whose window place does not decode keeps
/// its key with no place, and one whose key does not decode is dropped.
fn decode_saved_popout(entry: &serde_json::Value) -> Option<SavedPopout> {
    if let Ok(saved) = SavedPopout::deserialize(entry) {
        return Some(saved);
    }
    match PopoutKey::deserialize(entry.get("key").unwrap_or(&serde_json::Value::Null)) {
        Ok(key) => {
            tracing::warn!(
                "saved pop-out {entry} has a window place that does not decode; \
                 it reopens at its first-open place"
            );
            Some(SavedPopout { key, window: None })
        }
        Err(err) => {
            tracing::warn!("saved pop-out {entry} is not a pop-out record ({err}); dropped");
            None
        }
    }
}

/// What kind of JSON value `value` is, as a warning names it.
fn json_type(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a boolean",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "a list",
        serde_json::Value::Object(_) => "an object",
    }
}

/// Reads a phone Quick reply set, never failing the file: `null` or a value
/// that is not a list loads as absent, each group that does not decode is
/// dropped with a warning, and what reads is normalised.
fn decodable_reply_groups<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<ReplyGroup>>, D::Error> {
    let entries = match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Null => return Ok(None),
        serde_json::Value::Array(entries) => entries,
        other => {
            tracing::warn!(
                "the saved phone Quick replies are {}, not a list; the built-in replies show",
                json_type(&other)
            );
            return Ok(None);
        }
    };
    let groups = entries
        .iter()
        .filter_map(|entry| match ReplyGroup::deserialize(entry) {
            Ok(group) => Some(group),
            Err(err) => {
                tracing::warn!("saved Quick reply group {entry} does not decode ({err}); dropped");
                None
            }
        })
        .collect();
    Ok(Some(quick_replies::normalized(groups)))
}

/// Reads the phone's key grid, never failing the file: `null` or a value that
/// is not a list loads as absent, each key that does not decode is dropped
/// with a warning, and the grid reads normalised.
fn decodable_grid_keys<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<GridKey>>, D::Error> {
    let entries = match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Null => return Ok(None),
        serde_json::Value::Array(entries) => entries,
        other => {
            tracing::warn!(
                "the saved phone key grid is {}, not a list; the built-in keys show",
                json_type(&other)
            );
            return Ok(None);
        }
    };
    let keys = entries
        .iter()
        .filter_map(|entry| match GridKey::deserialize(entry) {
            Ok(key) => Some(key),
            Err(err) => {
                tracing::warn!("saved phone key {entry} does not decode ({err}); dropped");
                None
            }
        })
        .collect();
    Ok(Some(key_grid::normalized(keys)))
}

/// The Trusted launch choice older releases saved, read so each host's
/// agent Settings take it as the agent's bypass choice; written back while
/// it is owed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpawnDefaults {
    /// The Settings default: new agent sessions launched trusted.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trusted: bool,
    /// The Trusted launch choice of the last dialog the user submitted,
    /// which won over `trusted`; `None` when none was saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_trusted: Option<bool>,
    /// The hosts whose agent Settings already took the bypass choice, by
    /// [`trusted_move_key`].
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub trusted_moved: BTreeSet<String>,
}

impl SpawnDefaults {
    /// Whether the saved choice launched trusted, so each host's agent
    /// Settings are owed the bypass choice.
    #[must_use]
    pub fn bypass_owed(&self) -> bool {
        self.last_trusted.unwrap_or(self.trusted)
    }
}

/// The name [`SpawnDefaults::trusted_moved`] records `host` under: This PC
/// is `@local`, another host its key.
#[must_use]
pub(crate) fn trusted_move_key(host: &HostKey) -> String {
    match host {
        HostKey::Local => "@local".to_owned(),
        HostKey::Remote(key) => key.clone(),
    }
}

/// The holds the Notifications tab offers for a Finished toast, in the order
/// it shows them.
pub(crate) const FINISHED_GRACE_CHOICES: [u32; 5] = [0, 2, 5, 10, 20];

/// How long a file without `finished_grace_secs` holds a Finished toast, as
/// every release before this one did.
pub(crate) const DEFAULT_FINISHED_GRACE_SECS: u32 = 5;

/// Which OS notifications fire. Keys this build does not know, such as
/// the old `stopped` and `error` toggles, are dropped on load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    /// Whether a session awaiting input raises Needs you; on unless turned
    /// off.
    pub awaiting_input: bool,
    /// Whether a session whose turn ended with no background work left
    /// raises Finished; on unless turned off.
    pub finished: bool,
    /// When a notification for a session the owner is looking at is skipped.
    #[serde(deserialize_with = "skip_or_default")]
    pub skip_when: NotifySkip,
    /// The sound a Needs you notification plays; a file without the key,
    /// as every release before it wrote, plays the default one.
    #[serde(deserialize_with = "sound_or_default")]
    pub needs_you_sound: ToastSound,
    /// The sound a Finished notification plays; a file without the key, as
    /// every release before this one wrote, plays the default one.
    #[serde(deserialize_with = "finished_sound_or_default")]
    pub finished_sound: ToastSound,
    /// Which toasts the client raises: the OS's or its own; a file without
    /// the key, as every release before this one wrote, keeps the OS's.
    #[serde(deserialize_with = "toast_style_or_default")]
    pub toast_style: ToastStyle,
    /// Where on the screen's edge the app's own toasts stack; a file
    /// without the key, as every release before this one wrote, or with an
    /// unknown value, reads as bottom right.
    #[serde(deserialize_with = "toast_anchor_or_default")]
    pub toast_anchor: ToastAnchor,
    /// How long a Finished toast is held before it is raised, one of
    /// [`FINISHED_GRACE_CHOICES`] seconds; a file without the key, as every
    /// release before this one wrote, holds it 5 s.
    #[serde(
        default = "default_finished_grace",
        deserialize_with = "grace_or_default"
    )]
    pub finished_grace_secs: u32,
    /// Whether an auto-switch, every account used up or a stopped
    /// auto-switch raises an account toast; on unless turned off, and a file
    /// without the key, as every release before this one wrote, reads on.
    pub account_switches: bool,
}

/// The sound a toast plays. Saved as `"off"`, `"default"`,
/// `{ "bundled": "<id>" }` or `{ "custom": "<path>" }`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToastSound {
    /// No sound.
    Off,
    /// The toast kind's default sound.
    #[default]
    Default,
    /// One of the sounds bundled with the client.
    Bundled(crate::sound::BundledSound),
    /// A `.wav` or `.ogg` file the owner chose; one that is missing or will
    /// not decode plays the kind's default sound instead.
    Custom(std::path::PathBuf),
}

/// Which toasts the client raises. Saved as `"os"` or `"app"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToastStyle {
    /// The operating system's own toasts, as every release before this one
    /// raised.
    #[default]
    Os,
    /// The client's own toast windows.
    App,
}

/// The Dashboard tab's saved choices; a file without them, as every release
/// before this one wrote, gets the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DashboardSettings {
    /// The view the tab draws.
    #[serde(deserialize_with = "dashboard_view_or_default")]
    pub view: DashboardView,
}

/// The view the Dashboard tab draws, in the toggle's order. Saved as
/// `"compact"`, `"repo"` or `"by_status"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DashboardView {
    /// One line per agent, with no scrolling.
    Compact,
    /// A lane per repo or workspace, with its sessions and their last two
    /// hours.
    #[default]
    #[serde(rename = "repo")]
    ByRepo,
    /// The grouped two-line rows.
    ByStatus,
}

impl DashboardView {
    /// The view one place left on the toggle; Compact, the first, stays.
    #[must_use]
    pub fn left(self) -> Self {
        match self {
            Self::Compact | Self::ByRepo => Self::Compact,
            Self::ByStatus => Self::ByRepo,
        }
    }

    /// The view one place right on the toggle; By status, the last, stays.
    #[must_use]
    pub fn right(self) -> Self {
        match self {
            Self::Compact => Self::ByRepo,
            Self::ByRepo | Self::ByStatus => Self::ByStatus,
        }
    }

    /// The view after this one on the toggle, By status wrapping to Compact.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Compact => Self::ByRepo,
            Self::ByRepo => Self::ByStatus,
            Self::ByStatus => Self::Compact,
        }
    }
}

/// Reads `dashboard` so that a value that is not its object loads as the
/// default and never fails the rest of the file.
fn dashboard_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<DashboardSettings, D::Error> {
    read_choice(deserializer, "dashboard", "the default")
}

/// Reads `plan` so that a value that is not its object loads as the default
/// and never fails the rest of the file. The object is read first, since a
/// list would otherwise read as the fields in order.
fn plan_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<PlanFilter, D::Error> {
    let fields: serde_json::Map<String, serde_json::Value> =
        read_choice(deserializer, "plan", "the default")?;
    PlanFilter::deserialize(serde_json::Value::Object(fields)).map_err(serde::de::Error::custom)
}

/// Reads `dashboard.view` so that any value that is not a known choice loads
/// as By repo and never fails the rest of the file.
fn dashboard_view_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<DashboardView, D::Error> {
    read_choice(deserializer, "dashboard.view", "repo")
}

/// Reads `needs_you_sound` so that any value that is not a known choice
/// loads as the default and never fails the rest of the file.
fn sound_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ToastSound, D::Error> {
    read_choice(deserializer, "notifications.needs_you_sound", "default")
}

/// Reads `finished_sound` as `needs_you_sound` is read.
fn finished_sound_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ToastSound, D::Error> {
    read_choice(deserializer, "notifications.finished_sound", "default")
}

/// Reads `skip_when` so that any value that is not a known choice (null, a
/// number, an object, an unknown word) loads as the default and never fails
/// the rest of the file.
fn skip_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<NotifySkip, D::Error> {
    read_choice(deserializer, "notifications.skip_when", "on_screen")
}

/// Reads `toast_style` so that any value that is not a known choice loads as
/// the OS's own toasts and never fails the rest of the file.
fn toast_style_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ToastStyle, D::Error> {
    read_choice(deserializer, "notifications.toast_style", "os")
}

/// Reads `toast_anchor` so that any value that is not one of the eight
/// spots loads as bottom right and never fails the rest of the file.
fn toast_anchor_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ToastAnchor, D::Error> {
    read_choice(deserializer, "notifications.toast_anchor", "bottom_right")
}

/// The finished grace a file without `finished_grace_secs` loads.
fn default_finished_grace() -> u32 {
    DEFAULT_FINISHED_GRACE_SECS
}

/// Reads `finished_grace_secs` so that any value that is not one of the
/// offered holds loads as the default and never fails the rest of the file.
fn grace_or_default<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    if let Ok(secs) = u32::deserialize(&value)
        && FINISHED_GRACE_CHOICES.contains(&secs)
    {
        return Ok(secs);
    }
    tracing::warn!(
        "notifications.finished_grace_secs {value} is not one of \
         {FINISHED_GRACE_CHOICES:?} seconds; using {DEFAULT_FINISHED_GRACE_SECS}"
    );
    Ok(DEFAULT_FINISHED_GRACE_SECS)
}

/// Reads a setting that is one of a fixed set of words, warning with `key`
/// when its value is not a known choice and naming the default `fallback` it
/// loads instead.
pub(crate) fn read_choice<'de, D, T>(
    deserializer: D,
    key: &str,
    fallback: &str,
) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match T::deserialize(&value) {
        Ok(choice) => choice,
        Err(err) => {
            tracing::warn!("{key} {value} is not a known choice ({err}); using {fallback}");
            T::default()
        }
    })
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            awaiting_input: true,
            finished: true,
            skip_when: NotifySkip::default(),
            needs_you_sound: ToastSound::default(),
            finished_sound: ToastSound::default(),
            toast_style: ToastStyle::default(),
            toast_anchor: ToastAnchor::default(),
            finished_grace_secs: DEFAULT_FINISHED_GRACE_SECS,
            account_switches: true,
        }
    }
}

/// When the desktop client skips a notification for a session the owner is
/// already looking at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifySkip {
    /// When the client window is focused and a pane of its active tab shows
    /// the session, with nothing drawn over the panes.
    #[default]
    OnScreen,
    /// Whenever the client window is focused.
    Focused,
    /// Never: every notification fires.
    Never,
}

/// The General settings saved on this machine.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent settings a user switches on their own — copy on selection, click-through, update checks, detailed logging — not one state"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    /// Whether a mouse selection in a terminal is copied on release.
    pub copy_on_select: bool,
    /// Whether a press on a pane that isn't focused also acts in it; off,
    /// the press only focuses that pane.
    pub click_through_inactive_pane: bool,
    /// How much room each session leaf takes.
    pub leaf_density: LeafDensity,
    /// Whether finished and failed subagent rows show in the sidebar;
    /// running ones always do.
    pub show_finished_subagents: bool,
    /// How subagent rows and dispatch run rows draw, whatever the leaf
    /// density.
    pub subagent_rows: SubagentRows,
    /// How many of a repo or workspace's sessions show under its row.
    pub sessions_under_repos: SessionsUnderRepos,
    /// How the repos view orders its repo and workspace rows.
    pub repo_sort: RepoSort,
    /// Whether the client checks for updates at launch and every hour;
    /// Settings' Check now checks either way.
    pub check_updates: bool,
    /// Whether the client logs the `status_trace` lines that say why each
    /// session changes status. A `RUST_LOG` set at launch wins over it.
    pub detailed_logging: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            copy_on_select: true,
            click_through_inactive_pane: true,
            leaf_density: LeafDensity::Comfortable,
            show_finished_subagents: true,
            subagent_rows: SubagentRows::Comfortable,
            sessions_under_repos: SessionsUnderRepos::Every,
            repo_sort: RepoSort::NeedsYou,
            check_updates: true,
            detailed_logging: false,
        }
    }
}

/// What the tab pills' badges and the taskbar badge count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountMode {
    /// Busy terminals over all live ones.
    Busy,
    /// Idle terminals over all live ones.
    Idle,
    /// The terminals waiting on the owner, nothing at 0; also what a value
    /// this build does not know loads as (`serde(other)` must be the last
    /// variant).
    #[default]
    #[serde(other)]
    NeedsYou,
}

/// What the main window's title shows, and what the tab pills and the
/// taskbar badge count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TitleSettings {
    /// The count over every tab on the main window's taskbar button.
    pub show_count: bool,
    /// ` — rustling-tulip` after the active tab's name in the title.
    pub suffix: bool,
    /// What the taskbar badge and the tab pills' badges count.
    pub count: CountMode,
}

impl Default for TitleSettings {
    fn default() -> Self {
        Self {
            show_count: true,
            suffix: true,
            count: CountMode::NeedsYou,
        }
    }
}

/// A layout saved before the diff tabs' whitespace toggle existed shows
/// whitespace changes.
fn include_whitespace_by_default() -> bool {
    true
}

/// A layout saved before the diff tabs' highlight toggle existed colours
/// the diffs.
fn highlight_by_default() -> bool {
    true
}

/// A layout saved before the viewer's Markdown toggle existed renders
/// Markdown.
fn rendered_by_default() -> bool {
    true
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            sidebar_width: DEFAULT_WIDTH,
            sidebar_collapsed: false,
            activity: Activity::Sessions,
            sidebar_view: SidebarView::Repos,
            repo_filter: RepoFilter::All,
            collapsed_containers: BTreeSet::new(),
            active_tab_id: None,
            quick_shell_dir: None,
            last_repo_dir: None,
            last_vscode_dir: None,
            terminal_font: FontSettings::default(),
            ui_font_family: None,
            ui_text_size: 0,
            ui_font_weight: crate::fonts::DEFAULT_UI_WEIGHT,
            terminal_frame_width: None,
            theme: None,
            phone_agent_replies: None,
            phone_shell_replies: None,
            phone_keys: None,
            phone_order: PhoneOrder::Manual,
            phone_needs_you_first: false,
            phone_list_collapsed: false,
            tab_font_sizes: BTreeMap::new(),
            source_control: ScUiState::default(),
            app_appearance: AppColors::default(),
            recent_colors: Vec::new(),
            diff_include_whitespace: true,
            diff_highlight: true,
            viewer_markdown_rendered: true,
            window: None,
            popouts: Vec::new(),
            general: GeneralSettings::default(),
            title: TitleSettings::default(),
            notifications: NotificationSettings::default(),
            spawn: SpawnDefaults::default(),
            saved_hosts: Vec::new(),
            host_session_counts: BTreeMap::new(),
            session_views: SessionViews::default(),
            transcript_views: TranscriptViews::default(),
            chat_mode: ChatMode::default(),
            chat_max_width: DEFAULT_CHAT_MAX_WIDTH,
            dashboard: DashboardSettings::default(),
            plan: PlanFilter::default(),
            last_installed_version: None,
            perf_tracked: None,
        }
    }
}

/// The key [`SidebarModel::slices`] names This PC's slice by.
static LOCAL_HOST: HostKey = HostKey::Local;

/// One host's part of the sidebar: the registry, sessions and agents its
/// daemon sent, and the orders and sets kept from them.
#[derive(Debug, Default)]
struct HostSlice {
    repos: Vec<RepoEntry>,
    repos_loaded: bool,
    workspaces: Vec<WorkspaceEntry>,
    sessions: Vec<SessionSnapshot>,
    /// The daemon's agents, in its order, as the connection last sent them;
    /// empty while disconnected.
    agents: Vec<AgentDescriptor>,
    /// The last non-empty agent list any connection of this host sent, kept
    /// across a disconnect for labels and titles.
    known_agents: Vec<AgentDescriptor>,
    container_order: Vec<ContainerRef>,
    session_order: HashMap<String, Vec<String>>,
    attention: HashSet<String>,
    /// Agent sessions whose turn ended while this client showed another
    /// session focused, until the user looks at them.
    unseen: HashSet<String>,
    /// The listed sessions whose agent is the program up in their pane, by
    /// [`agent_is_up`] against [`Self::label_agents`]: refreshed as a
    /// session arrives, changes or leaves and as that list changes.
    agent_up: HashSet<String>,
    /// The dispatch runs the daemon lists, in the order it sent them.
    pub dispatch_runs: Vec<DispatchRunSnapshot>,
    /// The daemon has sent a whole session list.
    sessions_loaded: bool,
}

impl HostSlice {
    /// Folds a whole-list or order message into the slice, replacing what
    /// it held of that list; messages it does not track are ignored.
    fn apply(&mut self, msg: &DaemonMessage, focused: Option<&str>) {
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
    /// working, idle or spawning on its own no longer needs attention.
    fn update_session(&mut self, session: &SessionSnapshot, focused: Option<&str>) {
        let before = self.turn_state(&session.id);
        self.note_turn(before, session, focused);
        match self.sessions.iter_mut().find(|s| s.id == session.id) {
            Some(existing) => existing.clone_from(session),
            None => self.sessions.push(session.clone()),
        }
        if matches!(
            session.status,
            SessionStatus::Working | SessionStatus::Idle | SessionStatus::Spawning
        ) {
            self.attention.remove(&session.id);
        }
    }

    fn session(&self, id: &str) -> Option<&SessionSnapshot> {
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
    fn label_agents(&self) -> &[AgentDescriptor] {
        if self.agents.is_empty() {
            &self.known_agents
        } else {
            &self.agents
        }
    }

    /// Recomputes the agent-up set for every listed session, as a change of
    /// [`Self::label_agents`] must.
    fn refresh_agent_up(&mut self) {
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
    fn tree_inputs<'a>(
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
    fn connected(&self) -> bool {
        self.sessions_loaded && !self.agents.is_empty()
    }

    /// Whether the registry is in and holds a repo or a workspace.
    fn has_registry(&self) -> bool {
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
    /// plain shell's filed repo or workspace; `None` for a session the slice
    /// does not list.
    fn session_group_name(&self, id: &str) -> Option<String> {
        let s = self.session(id)?;
        if s.mode == SessionMode::PlainShell {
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
    local: HostSlice,
    /// The remote hosts' slices, in the order they first sent one.
    remote: Vec<(HostKey, HostSlice)>,
    /// The session this client shows focused, as the root last reported it
    /// before folding a message in.
    focused: Option<String>,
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
    /// [`agent_is_up`] and the label agent list of the host that lists it,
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

    /// The name `tab` shows: its stored name, or for a tab nobody named the
    /// repos and workspaces of its sessions in pane order
    /// ([`tab_name::display_name`]).
    #[must_use]
    pub fn tab_display_name(&self, tab: &TabEntry) -> String {
        if !tab_name::is_default_tab_name(&tab.name) {
            return tab.name.clone();
        }
        let names: Vec<Option<String>> = tab
            .grid()
            .map(collect_panes)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|pane| pane.session.map(|id| SessionRef::new(pane.host, id)))
            .map(|session| self.session_group_name(&session))
            .collect();
        tab_name::display_name(&tab.name, names.iter().map(Option::as_deref))
    }

    /// `tabs` with each one's name replaced by the name it shows, for the
    /// lists that offer tabs by name.
    #[must_use]
    pub fn shown_tabs(&self, tabs: &[TabEntry]) -> Vec<TabEntry> {
        tabs.iter()
            .map(|tab| TabEntry {
                name: self.tab_display_name(tab),
                ..tab.clone()
            })
            .collect()
    }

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

    /// The view the Dashboard tab draws.
    pub fn dashboard_view(&self) -> DashboardView {
        self.ui.dashboard.view
    }

    /// Records the view the Dashboard tab draws; returns whether it changed.
    pub fn set_dashboard_view(&mut self, view: DashboardView) -> bool {
        if self.ui.dashboard.view == view {
            return false;
        }
        self.ui.dashboard.view = view;
        true
    }

    /// The Plan tab's repo pick and Active only switch.
    pub fn plan_filter(&self) -> &PlanFilter {
        &self.ui.plan
    }

    /// Records the Plan tab's filter; returns whether it changed.
    pub fn set_plan_filter(&mut self, filter: PlanFilter) -> bool {
        if self.ui.plan == filter {
            return false;
        }
        self.ui.plan = filter;
        true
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

    pub fn toggle_sidebar(&mut self) {
        self.ui.sidebar_collapsed = !self.ui.sidebar_collapsed;
    }

    pub fn is_collapsed(&self) -> bool {
        self.ui.sidebar_collapsed
    }

    /// The panel the rail shows.
    pub fn activity(&self) -> Activity {
        self.ui.activity
    }

    /// A rail click on `item`: the active item folds or unfolds the panel;
    /// the other one takes its place, unfolding a folded panel.
    pub fn click_activity(&mut self, item: Activity) {
        if self.ui.activity == item {
            self.ui.sidebar_collapsed = !self.ui.sidebar_collapsed;
        } else {
            self.ui.activity = item;
            self.ui.sidebar_collapsed = false;
        }
    }

    /// Shows `item`'s panel, unfolding a folded one; never folds it.
    pub fn show_activity(&mut self, item: Activity) {
        self.ui.activity = item;
        self.ui.sidebar_collapsed = false;
    }

    /// The source-control panel's persisted state.
    pub fn source_control(&self) -> &ScUiState {
        &self.ui.source_control
    }

    /// Pins the source-control panel to `repo_id`, or back to following the
    /// active pane; returns whether the pin moved.
    pub fn set_pinned_repo(&mut self, repo_id: Option<String>) -> bool {
        let pinned = &mut self.ui.source_control.pinned_repo;
        if *pinned == repo_id {
            return false;
        }
        *pinned = repo_id;
        true
    }

    /// Records whether a part of a source-control section is collapsed;
    /// returns whether the stored value changed.
    pub fn set_sc_collapsed(&mut self, key: &ScKey, part: Part, collapsed: bool) -> bool {
        self.ui.source_control.set_collapsed(key, part, collapsed)
    }

    /// Drops the source-control pin and collapse entries of `host`'s repos
    /// not in `repos`, its list; returns whether any went.
    pub fn prune_source_control(&mut self, host: &HostKey, repos: &[RepoEntry]) -> bool {
        self.ui.source_control.prune(host, repos)
    }

    /// Sets the source-control changes area's height, already clamped.
    pub fn set_sc_changes_height(&mut self, height: f32) {
        self.ui.source_control.changes_height = Some(height);
    }

    /// Sets a section's commit-list height, already clamped, by section key
    /// id.
    pub fn set_sc_history_list_height(&mut self, key_id: &str, height: f32) {
        self.ui
            .source_control
            .history_list_height
            .insert(key_id.to_owned(), height);
    }

    /// The sidebar width to lay out in a window this wide.
    pub fn width(&self, window_width: f32) -> f32 {
        clamp_width(self.ui.sidebar_width, window_width)
    }

    pub fn set_width(&mut self, width: f32, window_width: f32) {
        self.ui.sidebar_width = clamp_width(width, window_width);
    }

    pub fn ui_state(&self) -> &UiState {
        &self.ui
    }

    pub fn set_terminal_font(&mut self, font: FontSettings) {
        self.ui.terminal_font = font;
    }

    /// Sets the app's terminal frame width; `None`, a width outside
    /// [`protocol::TERMINAL_FRAME_WIDTHS`] or the default width itself
    /// stores nothing, which reads as the default.
    pub fn set_terminal_frame_width(&mut self, width: Option<u16>) {
        self.ui.terminal_frame_width = width.filter(|width| {
            protocol::TERMINAL_FRAME_WIDTHS.contains(width)
                && *width != appearance::DEFAULT_FRAME_WIDTH
        });
    }

    /// The app's terminal frame width: the stored one, else
    /// [`appearance::DEFAULT_FRAME_WIDTH`].
    pub fn app_frame_width(&self) -> u16 {
        self.ui
            .terminal_frame_width
            .unwrap_or(appearance::DEFAULT_FRAME_WIDTH)
    }

    /// Sets the family the interface draws in; `None` is the default.
    pub fn set_ui_font_family(&mut self, family: Option<String>) {
        self.ui.ui_font_family = family;
    }

    /// Sets the whole pixels added to every UI text size, clamped to
    /// [`crate::fonts::UI_TEXT_SIZE_OFFSETS`].
    pub fn set_ui_text_size(&mut self, offset: i8) {
        self.ui.ui_text_size = crate::fonts::clamped_ui_text_size(i64::from(offset));
    }

    /// Makes `weight` the interface's body weight; one the setting does not
    /// offer is [`crate::fonts::DEFAULT_UI_WEIGHT`].
    pub fn set_ui_font_weight(&mut self, weight: u16) {
        self.ui.ui_font_weight = if crate::fonts::UI_WEIGHTS.contains(&weight) {
            weight
        } else {
            crate::fonts::DEFAULT_UI_WEIGHT
        };
    }

    /// Sets the theme the interface draws in; `None` is the built-in theme.
    pub fn set_theme_id(&mut self, id: Option<String>) {
        self.ui.theme = id;
    }

    /// Saves the phone's Quick replies for `set`; `None` restores the
    /// built-in set.
    pub fn set_phone_replies(&mut self, set: ReplySet, groups: Option<Vec<ReplyGroup>>) {
        match set {
            ReplySet::Agent => self.ui.phone_agent_replies = groups,
            ReplySet::Shell => self.ui.phone_shell_replies = groups,
        }
    }

    /// Saves the phone's key grid; `None` restores the built-in grid.
    pub fn set_phone_keys(&mut self, keys: Option<Vec<GridKey>>) {
        self.ui.phone_keys = keys;
    }

    /// Saves how the phone's Home orders its sessions.
    pub fn set_phone_order(&mut self, order: PhoneOrder) {
        self.ui.phone_order = order;
    }

    /// Saves whether the phone's Home gathers the sessions waiting on the
    /// owner at each host's top.
    pub fn set_phone_needs_you_first(&mut self, on: bool) {
        self.ui.phone_needs_you_first = on;
    }

    /// Saves whether the phone in two panes hides Home's list beside a
    /// shown session.
    pub fn set_phone_list_collapsed(&mut self, on: bool) {
        self.ui.phone_list_collapsed = on;
    }

    /// The look the interface draws in now: the six appearance fields.
    pub(crate) fn look(&self) -> SavedAppearance {
        SavedAppearance {
            terminal_font: self.ui.terminal_font.clone(),
            ui_font_family: self.ui.ui_font_family.clone(),
            ui_text_size: self.ui.ui_text_size,
            ui_font_weight: self.ui.ui_font_weight,
            terminal_frame_width: self.ui.terminal_frame_width,
            theme: self.ui.theme.clone(),
        }
    }

    /// Swaps the six appearance fields with `other`'s, the rest of the
    /// layout untouched.
    pub(crate) fn swap_appearance(&mut self, other: &mut SavedAppearance) {
        std::mem::swap(&mut self.ui.terminal_font, &mut other.terminal_font);
        std::mem::swap(&mut self.ui.ui_font_family, &mut other.ui_font_family);
        std::mem::swap(&mut self.ui.ui_text_size, &mut other.ui_text_size);
        std::mem::swap(&mut self.ui.ui_font_weight, &mut other.ui_font_weight);
        std::mem::swap(
            &mut self.ui.terminal_frame_width,
            &mut other.terminal_frame_width,
        );
        std::mem::swap(&mut self.ui.theme, &mut other.theme);
    }

    /// Whether the diff tabs show whitespace-only changes.
    pub fn set_diff_include_whitespace(&mut self, include: bool) {
        self.ui.diff_include_whitespace = include;
    }

    /// Whether the diff tabs colour code by the file's language.
    pub fn set_diff_highlight(&mut self, highlight: bool) {
        self.ui.diff_highlight = highlight;
    }

    /// Whether a Markdown file opens in the viewer rendered, not as source.
    pub fn set_viewer_markdown_rendered(&mut self, rendered: bool) {
        self.ui.viewer_markdown_rendered = rendered;
    }

    /// Whether a terminal selection is copied on release.
    pub fn set_copy_on_select(&mut self, on: bool) {
        self.ui.general.copy_on_select = on;
    }

    /// Whether a press on a pane that isn't focused also acts in it.
    pub fn set_click_through_inactive_pane(&mut self, on: bool) {
        self.ui.general.click_through_inactive_pane = on;
    }

    /// Whether the client checks for updates on its own.
    pub fn set_check_updates(&mut self, on: bool) {
        self.ui.general.check_updates = on;
    }

    /// Whether the client logs why each session changes status.
    pub fn set_detailed_logging(&mut self, on: bool) {
        self.ui.general.detailed_logging = on;
    }

    /// How much room each session leaf takes.
    pub fn leaf_density(&self) -> LeafDensity {
        self.ui.general.leaf_density
    }

    /// Records how much room each session leaf takes; returns whether it
    /// changed.
    pub fn set_leaf_density(&mut self, density: LeafDensity) -> bool {
        if self.ui.general.leaf_density == density {
            return false;
        }
        self.ui.general.leaf_density = density;
        true
    }

    /// Whether finished and failed subagent rows show in the sidebar.
    pub fn show_finished_subagents(&self) -> bool {
        self.ui.general.show_finished_subagents
    }

    /// Records whether finished and failed subagent rows show; returns
    /// whether it changed.
    pub fn set_show_finished_subagents(&mut self, show: bool) -> bool {
        if self.ui.general.show_finished_subagents == show {
            return false;
        }
        self.ui.general.show_finished_subagents = show;
        true
    }

    /// How subagent rows and dispatch run rows draw.
    pub fn subagent_rows(&self) -> SubagentRows {
        self.ui.general.subagent_rows
    }

    /// Records how subagent rows and dispatch run rows draw; returns whether
    /// it changed.
    pub fn set_subagent_rows(&mut self, rows: SubagentRows) -> bool {
        if self.ui.general.subagent_rows == rows {
            return false;
        }
        self.ui.general.subagent_rows = rows;
        true
    }

    /// How many of a repo or workspace's sessions show under its row.
    pub fn sessions_under_repos(&self) -> SessionsUnderRepos {
        self.ui.general.sessions_under_repos
    }

    /// Records how many of a repo or workspace's sessions show under its row;
    /// returns whether it changed.
    pub fn set_sessions_under_repos(&mut self, mode: SessionsUnderRepos) -> bool {
        if self.ui.general.sessions_under_repos == mode {
            return false;
        }
        self.ui.general.sessions_under_repos = mode;
        true
    }

    /// How the repos view orders its repo and workspace rows.
    pub fn repo_sort(&self) -> RepoSort {
        self.ui.general.repo_sort
    }

    /// Records how the repos view orders its repo and workspace rows;
    /// returns whether it changed.
    pub fn set_repo_sort(&mut self, sort: RepoSort) -> bool {
        if self.ui.general.repo_sort == sort {
            return false;
        }
        self.ui.general.repo_sort = sort;
        true
    }

    /// Whether the main window's taskbar badge shows the count.
    pub fn set_title_show_count(&mut self, on: bool) {
        self.ui.title.show_count = on;
    }

    /// Records what the tab pills and the taskbar badge count; returns
    /// whether it changed.
    pub fn set_count_mode(&mut self, mode: CountMode) -> bool {
        if self.ui.title.count == mode {
            return false;
        }
        self.ui.title.count = mode;
        true
    }

    /// Whether the window title ends with the product name.
    pub fn set_title_suffix(&mut self, on: bool) {
        self.ui.title.suffix = on;
    }

    /// Whether a session awaiting input raises Needs you.
    pub fn set_notification(&mut self, on: bool) {
        self.ui.notifications.awaiting_input = on;
    }

    /// Whether a session whose turn ended raises Finished.
    pub fn set_finished_notification(&mut self, on: bool) {
        self.ui.notifications.finished = on;
    }

    /// Whether an account event raises an account toast.
    pub fn set_account_switches_notification(&mut self, on: bool) {
        self.ui.notifications.account_switches = on;
    }

    /// Records when a notification for a session on screen is skipped;
    /// returns whether it changed.
    pub fn set_notify_skip(&mut self, skip: NotifySkip) -> bool {
        if self.ui.notifications.skip_when == skip {
            return false;
        }
        self.ui.notifications.skip_when = skip;
        true
    }

    /// Records the sound a Needs you notification plays; returns whether it
    /// changed.
    pub fn set_needs_you_sound(&mut self, sound: ToastSound) -> bool {
        if self.ui.notifications.needs_you_sound == sound {
            return false;
        }
        self.ui.notifications.needs_you_sound = sound;
        true
    }

    /// Records the sound a Finished notification plays; returns whether it
    /// changed.
    pub fn set_finished_sound(&mut self, sound: ToastSound) -> bool {
        if self.ui.notifications.finished_sound == sound {
            return false;
        }
        self.ui.notifications.finished_sound = sound;
        true
    }

    /// Records which toasts the client raises; returns whether it changed.
    pub fn set_toast_style(&mut self, style: ToastStyle) -> bool {
        if self.ui.notifications.toast_style == style {
            return false;
        }
        self.ui.notifications.toast_style = style;
        true
    }

    /// Records where the app's own toasts stack; returns whether it changed.
    pub fn set_toast_anchor(&mut self, anchor: ToastAnchor) -> bool {
        if self.ui.notifications.toast_anchor == anchor {
            return false;
        }
        self.ui.notifications.toast_anchor = anchor;
        true
    }

    /// Records how long a Finished toast is held; returns whether it changed.
    pub fn set_finished_grace(&mut self, secs: u32) -> bool {
        if self.ui.notifications.finished_grace_secs == secs {
            return false;
        }
        self.ui.notifications.finished_grace_secs = secs;
        true
    }

    /// Records that `host`'s agent Settings took the saved Trusted launch
    /// choice; returns whether it was not recorded yet.
    pub fn mark_trusted_moved(&mut self, host: &HostKey) -> bool {
        self.ui.spawn.trusted_moved.insert(trusted_move_key(host))
    }

    /// Records the main window's place; returns whether it changed.
    pub fn set_window_state(&mut self, state: WindowState) -> bool {
        if self.ui.window.as_ref() == Some(&state) {
            return false;
        }
        self.ui.window = Some(state);
        true
    }

    /// The view session `session_id` of host `host` was last switched to.
    #[must_use]
    pub fn session_view(&self, host: &str, session_id: &str) -> PaneView {
        self.ui.session_views.get(host, session_id)
    }

    /// How chat panes draw tool calls.
    #[must_use]
    pub fn chat_mode(&self) -> ChatMode {
        self.ui.chat_mode
    }

    /// The widest a chat pane's column draws, in logical px; `0` for no
    /// cap.
    #[must_use]
    pub fn chat_max_width(&self) -> u32 {
        self.ui.chat_max_width
    }

    /// Sets how chat panes draw tool calls; returns whether that changed it.
    pub fn set_chat_mode(&mut self, mode: ChatMode) -> bool {
        if self.ui.chat_mode == mode {
            return false;
        }
        self.ui.chat_mode = mode;
        true
    }

    /// Sets the widest a chat pane's column draws, in logical px, `0` for
    /// no cap; returns whether that changed it.
    pub fn set_chat_max_width(&mut self, width: u32) -> bool {
        if self.ui.chat_max_width == width {
            return false;
        }
        self.ui.chat_max_width = width;
        true
    }

    /// Remembers `view` as session `session_id`'s last on host `host`;
    /// returns whether that changed what is saved.
    pub fn remember_session_view(&mut self, host: &str, session_id: &str, view: PaneView) -> bool {
        self.ui.session_views.remember(host, session_id, view)
    }

    /// Moves the remembered views of `session_ids` from host `from` to host
    /// `to`, keeping the view `to` already has for a session; returns
    /// whether that changed what is saved.
    pub fn move_session_views(
        &mut self,
        from: &HostKey,
        to: &HostKey,
        session_ids: &[String],
    ) -> bool {
        self.ui.session_views.move_sessions(
            &session_view_key(from),
            &session_view_key(to),
            session_ids,
        )
    }

    /// Forgets the view of every session of host `host`, the one whose
    /// list this is, that the list no longer holds; another host's views
    /// stay. Returns whether one went.
    pub fn drop_ended_session_views(&mut self, host: &HostKey) -> bool {
        let live: HashSet<String> = self
            .sessions_of(host)
            .iter()
            .map(|s| s.id.clone())
            .collect();
        self.ui
            .session_views
            .retain(&session_view_key(host), |session_id| {
                live.contains(session_id)
            })
    }

    /// How pane `pane_id` was last switched to draw its transcript.
    #[must_use]
    pub fn transcript_view(&self, pane_id: &str) -> TranscriptView {
        self.ui.transcript_views.get(pane_id)
    }

    /// Remembers `view` as pane `pane_id`'s; returns whether that changed
    /// what is saved.
    pub fn remember_transcript_view(&mut self, pane_id: &str, view: TranscriptView) -> bool {
        self.ui.transcript_views.remember(pane_id, view)
    }

    /// Forgets the transcript view of every pane `keep` refuses; returns
    /// whether one went.
    pub fn retain_transcript_views(&mut self, keep: impl FnMut(&str) -> bool) -> bool {
        self.ui.transcript_views.retain(keep)
    }

    /// Drops what restores views (the active tab, pop-outs, session views and
    /// the Dashboard's view), keeping every other setting.
    pub(crate) fn drop_restored_views(&mut self) {
        crate::start_guard_view::drop_restored_views(&mut self.ui);
    }

    /// Hands over the saved pop-outs, leaving none saved.
    pub fn take_saved_popouts(&mut self) -> Vec<SavedPopout> {
        std::mem::take(&mut self.ui.popouts)
    }

    /// Replaces the saved pop-outs with `popouts`.
    pub fn set_saved_popouts(&mut self, popouts: Vec<SavedPopout>) {
        self.ui.popouts = popouts;
    }

    /// Records an opened pop-out, last, with the place its window opens at;
    /// returns whether it was not already saved.
    pub fn save_popout(&mut self, key: PopoutKey, window: Option<WindowState>) -> bool {
        if self.ui.popouts.iter().any(|saved| saved.key == key) {
            return false;
        }
        self.ui.popouts.push(SavedPopout { key, window });
        true
    }

    /// Records where `key`'s pop-out window now is; returns whether the
    /// saved entry changed.
    pub fn set_popout_window(&mut self, key: &PopoutKey, state: WindowState) -> bool {
        let Some(saved) = self.ui.popouts.iter_mut().find(|saved| saved.key == *key) else {
            return false;
        };
        if saved.window.as_ref() == Some(&state) {
            return false;
        }
        saved.window = Some(state);
        true
    }

    /// Gives the saved pop-out `old` the key `new`; when `new` is already
    /// saved, `clash` says which entry stays, so no key is saved twice.
    /// Returns whether the saved list changed. `old` onto itself changes
    /// nothing.
    pub fn rekey_saved_popout(
        &mut self,
        old: &PopoutKey,
        new: PopoutKey,
        clash: SavedKeyClash,
    ) -> bool {
        if *old == new || !self.ui.popouts.iter().any(|saved| saved.key == *old) {
            return false;
        }
        if self.ui.popouts.iter().any(|saved| saved.key == new) {
            match clash {
                SavedKeyClash::KeepExisting => return self.forget_saved_popout(old),
                SavedKeyClash::KeepMoved => self.ui.popouts.retain(|saved| saved.key != new),
            }
        }
        let Some(saved) = self.ui.popouts.iter_mut().find(|saved| saved.key == *old) else {
            return false;
        };
        saved.key = new;
        true
    }

    /// Forgets the saved pop-out `key`; returns whether it was saved.
    pub fn forget_saved_popout(&mut self, key: &PopoutKey) -> bool {
        let before = self.ui.popouts.len();
        self.ui.popouts.retain(|saved| saved.key != *key);
        self.ui.popouts.len() != before
    }

    /// Forgets the saved pop-out `key` as its window closes, keeping it to
    /// save again should a quit start before the layout is next written;
    /// returns whether it was saved.
    pub fn close_saved_popout(&mut self, key: &PopoutKey) -> bool {
        let Some(index) = self.ui.popouts.iter().position(|saved| saved.key == *key) else {
            return false;
        };
        let entry = self.ui.popouts.remove(index);
        self.closed_popouts.push((index, entry));
        true
    }

    /// Saves again, each in its old place, the pop-outs whose windows closed
    /// since the layout was last written, as a quit closing every window
    /// must; one saved again since is left as it is. Returns whether any
    /// came back.
    pub fn keep_closed_popouts(&mut self) -> bool {
        let mut kept = false;
        while let Some((index, entry)) = self.closed_popouts.pop() {
            if self.ui.popouts.iter().any(|saved| saved.key == entry.key) {
                continue;
            }
            let index = index.min(self.ui.popouts.len());
            self.ui.popouts.insert(index, entry);
            kept = true;
        }
        kept
    }

    /// The layout was written: the pop-outs closed before it stay forgotten.
    pub fn popouts_written(&mut self) {
        self.closed_popouts.clear();
    }

    /// The size stored for `tab_id`, if the tab has an override.
    pub fn tab_font_size(&self, tab_id: &str) -> Option<f32> {
        self.ui.tab_font_sizes.get(tab_id).copied()
    }

    /// Records `size` as `tab_id`'s override.
    pub fn set_tab_font_size(&mut self, tab_id: &str, size: f32) {
        self.ui
            .tab_font_sizes
            .insert(tab_id.to_owned(), fonts::clamp_size(size));
    }

    /// Drops `tab_id`'s override; returns whether there was one.
    pub fn clear_tab_font_size(&mut self, tab_id: &str) -> bool {
        self.ui.tab_font_sizes.remove(tab_id).is_some()
    }

    /// Drops the overrides of the tabs that are not in `live`; returns
    /// whether any went.
    pub fn prune_tab_font_sizes(&mut self, live: &HashSet<&str>) -> bool {
        let before = self.ui.tab_font_sizes.len();
        self.ui
            .tab_font_sizes
            .retain(|tab_id, _| live.contains(tab_id.as_str()));
        self.ui.tab_font_sizes.len() != before
    }

    /// The size a pane of `session_id` in a tab overridden to `tab_size`
    /// draws at: the tab's override, else the session's size, else its
    /// container's, else the app's.
    pub fn resolved_font_size(&self, tab_size: Option<f32>, session_id: Option<&str>) -> f32 {
        self.appearance(session_id)
            .with_tab_size(tab_size)
            .font_size
            .value
    }

    /// Every appearance field of `session_id` (or of a pane showing none)
    /// as it resolves through the session, its container and the app.
    pub fn appearance(&self, session_id: Option<&str>) -> Resolved {
        self.resolve(session_id.and_then(|id| self.session(id)))
    }

    /// Every appearance field of `session_id` as it resolves when its own
    /// overrides are `own` rather than those it holds; `None` for a
    /// session the list does not hold.
    pub fn appearance_with(&self, session_id: &str, own: &AppearanceOverrides) -> Option<Resolved> {
        let mut session = self.session(session_id)?.clone();
        session.appearance.clone_from(own);
        Some(self.resolve(Some(&session)))
    }

    /// Each session's resolved accent, `0xRRGGBB`, by session id.
    pub fn session_accents(&self) -> HashMap<&str, u32> {
        self.all_sessions()
            .map(|session| {
                (
                    session.id.as_str(),
                    self.resolve(Some(session)).accent.value,
                )
            })
            .collect()
    }

    /// The accent a repo or workspace header's stripe draws in, `0xRRGGBB`:
    /// its own, else the app's, else the built-in one. `None` for every other
    /// row, a plain folder, and a container its host no longer lists.
    pub fn container_accent(&self, container: &Container) -> Option<u32> {
        let slice = self.slice(&container.host)?;
        let overrides = match container.kind {
            ContainerKind::Repo if !container.plain => {
                &slice
                    .repos
                    .iter()
                    .find(|repo| repo.id == container.id)?
                    .appearance
            }
            ContainerKind::Workspace => {
                &slice
                    .workspaces
                    .iter()
                    .find(|ws| ws.id == container.id)?
                    .appearance
            }
            ContainerKind::Repo
            | ContainerKind::Dir
            | ContainerKind::Shell
            | ContainerKind::Detached
            | ContainerKind::Tab
            | ContainerKind::Unbound => return None,
        };
        let app = AppLevel {
            font: &self.ui.terminal_font,
            theme: self.theme_base,
            frame_width: self.app_frame_width(),
        };
        Some(appearance::resolve_container(overrides, app).accent.value)
    }

    /// The accent of `host`'s repo `repo_id`, which the repo's own header
    /// draws ([`Self::container_accent`]) and a repo that only a workspace
    /// holds takes by the same rule: its own, else the app's. `None` for a
    /// plain folder and a repo the host does not list.
    pub(crate) fn repo_accent(&self, host: &HostKey, repo_id: &str) -> Option<u32> {
        let repo = self.repos_of(host).iter().find(|repo| repo.id == repo_id)?;
        self.container_accent(&Container {
            key: container_key(ContainerKind::Repo, repo_id),
            id: repo_id.to_owned(),
            kind: ContainerKind::Repo,
            plain: !repo.is_git,
            name: repo.name.clone(),
            summary: None,
            hover: None,
            path: None,
            leaves: Vec::new(),
            attention: false,
            collapsed: false,
            host: host.clone(),
        })
    }

    /// `session`'s appearance through the containers of the host that lists
    /// it (This PC's for none).
    fn resolve(&self, session: Option<&SessionSnapshot>) -> Resolved {
        let slice = session.map_or(&self.local, |s| self.slice_of_session(&s.id));
        appearance::resolve(
            session,
            &slice.repos,
            &slice.workspaces,
            AppLevel {
                font: &self.ui.terminal_font,
                theme: self.theme_base,
                frame_width: self.app_frame_width(),
            },
        )
    }

    /// The recent custom colours to offer, `0xRRGGBB`, newest first.
    pub fn recent_colors(&self) -> Vec<u32> {
        appearance::recent_swatches(&self.ui.recent_colors)
    }

    /// Puts `color` first among the recent custom colours; returns whether
    /// it went in.
    pub fn push_recent_color(&mut self, color: &str) -> bool {
        appearance::push_recent(&mut self.ui.recent_colors, color)
    }

    /// Records the active tab; returns whether it changed.
    pub fn set_active_tab(&mut self, tab_id: Option<&str>) -> bool {
        if self.ui.active_tab_id.as_deref() == tab_id {
            return false;
        }
        self.ui.active_tab_id = tab_id.map(str::to_owned);
        true
    }

    /// The folder a quick shell opens in, when the user picked one.
    pub fn quick_shell_dir(&self) -> Option<&str> {
        self.ui.quick_shell_dir.as_deref()
    }

    /// Records the quick shell's folder; returns whether it changed, so the
    /// caller knows whether there is anything to save.
    pub fn set_quick_shell_dir(&mut self, dir: Option<&str>) -> bool {
        if self.ui.quick_shell_dir.as_deref() == dir {
            return false;
        }
        self.ui.quick_shell_dir = dir.map(str::to_owned);
        true
    }

    /// Records the client version this launch runs as.
    pub fn set_last_installed_version(&mut self, version: &str) {
        self.ui.last_installed_version = Some(version.to_owned());
    }

    /// The folder Add repo's picker opens at, once a repo was added.
    pub fn last_repo_dir(&self) -> Option<&str> {
        self.ui.last_repo_dir.as_deref()
    }

    /// Records the folder Add repo's picker opens at next; returns whether
    /// it changed, so the caller knows whether there is anything to save.
    pub fn set_last_repo_dir(&mut self, dir: &str) -> bool {
        if self.ui.last_repo_dir.as_deref() == Some(dir) {
            return false;
        }
        self.ui.last_repo_dir = Some(dir.to_owned());
        true
    }

    /// The folder the workspace creator's file picker opens at, once a
    /// `.code-workspace` file was picked.
    pub fn last_vscode_dir(&self) -> Option<&str> {
        self.ui.last_vscode_dir.as_deref()
    }

    /// Records the folder the workspace creator's file picker opens at next;
    /// returns whether it changed, so the caller knows whether to save.
    pub fn set_last_vscode_dir(&mut self, dir: &str) -> bool {
        if self.ui.last_vscode_dir.as_deref() == Some(dir) {
            return false;
        }
        self.ui.last_vscode_dir = Some(dir.to_owned());
        true
    }

    /// Replaces the tailnet hosts the host picker offers.
    pub fn set_saved_hosts(&mut self, hosts: Vec<SavedHost>) {
        self.ui.saved_hosts = hosts;
    }

    /// The session count last recorded for the tailnet host `host`.
    pub fn host_session_count(&self, host: &str) -> Option<u32> {
        self.ui.host_session_counts.get(host).copied()
    }

    /// Records `host`'s session count; returns whether it changed, so the
    /// caller knows whether to save.
    pub fn set_host_session_count(&mut self, host: &str, count: u32) -> bool {
        self.ui.host_session_counts.insert(host.to_owned(), count) != Some(count)
    }

    /// Drops `host`'s recorded session count; returns whether it had one.
    pub fn forget_host_session_count(&mut self, host: &str) -> bool {
        self.ui.host_session_counts.remove(host).is_some()
    }
}

/// The sidebar width kept between the minimum and the window width less the
/// terminal's minimum; a non-finite width falls back to the default.
pub fn clamp_width(width: f32, window_width: f32) -> f32 {
    let width = if width.is_finite() {
        width
    } else {
        DEFAULT_WIDTH
    };
    let max = (window_width - MIN_WIDTH).max(MIN_WIDTH);
    width.clamp(MIN_WIDTH, max)
}

/// Sessions grouped by the container that will hold them.
#[derive(Default)]
struct Groups<'a> {
    workspaces: HashMap<&'a str, Vec<&'a SessionSnapshot>>,
    repos: HashMap<&'a str, Vec<&'a SessionSnapshot>>,
    dirs: BTreeMap<String, Vec<&'a SessionSnapshot>>,
    shells: Vec<&'a SessionSnapshot>,
    detached: Vec<&'a SessionSnapshot>,
    /// Dispatch runs by the key of the container that holds them.
    runs: HashMap<String, Vec<&'a DispatchRunSnapshot>>,
}

impl<'a> Groups<'a> {
    /// Files dispatch run `run` under its repo or workspace, else under a
    /// Dir container for its folder, which is made when no session sits
    /// there.
    fn place_run(
        &mut self,
        run: &'a DispatchRunSnapshot,
        inputs: &TreeInputs<'a>,
        members: &HashSet<&str>,
    ) {
        let key = match run_container(run, inputs.repos, inputs.workspaces, members) {
            CwdHome::Workspace(id) => container_key(ContainerKind::Workspace, &id),
            CwdHome::Repo(id) => container_key(ContainerKind::Repo, &id),
            CwdHome::Dir(path) => {
                let key = container_key(ContainerKind::Dir, &path);
                self.dirs.entry(path).or_default();
                key
            }
        };
        self.runs.entry(key).or_default().push(run);
    }

    fn place(&mut self, s: &'a SessionSnapshot, inputs: &TreeInputs<'a>, members: &HashSet<&str>) {
        match session_home(s, inputs.repos, inputs.workspaces, members) {
            SessionHome::Workspace(id) => self.workspaces.entry(id).or_default().push(s),
            SessionHome::Repo(id) => self.repos.entry(id).or_default().push(s),
            SessionHome::Dir(path) => self.dirs.entry(path).or_default().push(s),
            SessionHome::Shell => self.shells.push(s),
            SessionHome::Detached => self.detached.push(s),
        }
    }
}

/// The repos-view container a session's leaf sits in.
enum SessionHome<'r> {
    Workspace(&'r str),
    Repo(&'r str),
    Dir(String),
    Shell,
    Detached,
}

impl SessionHome<'_> {
    /// The key [`active_container_keys`] gives this home; `None` for a
    /// shell, folder or Detached row, which no filter cuts.
    fn active_key(&self) -> Option<String> {
        match self {
            Self::Workspace(id) => Some(container_key(ContainerKind::Workspace, id)),
            Self::Repo(id) => Some(container_key(ContainerKind::Repo, id)),
            Self::Dir(_) | Self::Shell | Self::Detached => None,
        }
    }
}

/// Where session `s`'s leaf sits: a plain shell by its folder, a standalone
/// session among the shells, any other under the workspace or repo it was
/// spawned for; one whose workspace or repo is no longer registered under
/// Detached.
fn session_home<'r>(
    s: &SessionSnapshot,
    repos: &'r [RepoEntry],
    workspaces: &'r [WorkspaceEntry],
    members: &HashSet<&str>,
) -> SessionHome<'r> {
    let workspace = |id: &str| {
        workspaces
            .iter()
            .find(|w| w.id == id)
            .map_or(SessionHome::Detached, |w| SessionHome::Workspace(&w.id))
    };
    let repo = |id: &str| {
        repos
            .iter()
            .find(|r| r.id == id)
            .map_or(SessionHome::Detached, |r| SessionHome::Repo(&r.id))
    };
    if s.mode == SessionMode::PlainShell
        && let Some(cwd) = s.current_cwd.as_deref().filter(|cwd| !cwd.is_empty())
    {
        return match find_container_for_cwd(cwd, repos, workspaces, members) {
            CwdHome::Workspace(id) => workspace(&id),
            CwdHome::Repo(id) => repo(&id),
            CwdHome::Dir(_) if s.kind == SessionKind::Standalone => SessionHome::Shell,
            CwdHome::Dir(path) => SessionHome::Dir(path),
        };
    }
    if s.kind == SessionKind::Standalone {
        return SessionHome::Shell;
    }
    if let Some(id) = s.workspace_id.as_deref() {
        return workspace(id);
    }
    s.members
        .first()
        .map(|m| m.repo_id.as_str())
        .filter(|id| !members.contains(id))
        .map_or(SessionHome::Detached, repo)
}

/// The repos view: workspaces and repos (manual order first, the rest
/// alphabetically), then standalone shells, then unregistered directories,
/// then Detached when it holds anything. A dispatch run a listed session
/// dispatched nests right after that session's leaf ([`nest_runs`]); each
/// container's other runs follow its sessions, newest first.
pub fn build_containers(inputs: &TreeInputs<'_>) -> Vec<Container> {
    let members = member_repo_ids(inputs.workspaces);
    let conversations = conversation_ids(inputs.sessions);
    let mut groups = Groups::default();
    for s in inputs.sessions {
        groups.place(s, inputs, &members);
    }
    for run in inputs.runs {
        if host_conversation(run, &conversations).is_none() {
            groups.place_run(run, inputs, &members);
        }
    }
    let mut out = apply_container_order(
        workspace_containers(inputs, &mut groups),
        repo_containers(inputs, &mut groups, &members),
        inputs.container_order,
    );
    let mut shells: Vec<Container> = groups
        .shells
        .iter()
        .map(|s| {
            container(
                inputs,
                ContainerKind::Shell,
                &s.id,
                display_label(s, inputs.label_agents),
                vec![s],
            )
        })
        .collect();
    shells.sort_by(|a, b| cmp_ci(&a.name, &b.name));
    out.append(&mut shells);
    let mut dirs: Vec<Container> = std::mem::take(&mut groups.dirs)
        .into_iter()
        .map(|(path, sessions)| {
            container(
                inputs,
                ContainerKind::Dir,
                &path,
                path_leaf_name(&path),
                sessions,
            )
        })
        .collect();
    dirs.sort_by(|a, b| cmp_ci(&a.name, &b.name));
    out.append(&mut dirs);
    if !groups.detached.is_empty() {
        let detached = std::mem::take(&mut groups.detached);
        out.push(container(
            inputs,
            ContainerKind::Detached,
            "",
            "Detached".to_owned(),
            detached,
        ));
    }
    for container in &mut out {
        if let Some(runs) = groups.runs.remove(&container.key) {
            append_runs(container, runs, inputs.show_finished_subagents);
        }
    }
    nest_runs(&mut out, inputs, &conversations);
    out
}

/// The agent conversations `sessions` run.
fn conversation_ids(sessions: &[SessionSnapshot]) -> HashSet<&str> {
    sessions
        .iter()
        .filter_map(|s| s.conversation_id.as_deref())
        .collect()
}

/// The conversation of the listed session that dispatched `run`; `None`
/// when no session of `conversations` did.
fn host_conversation<'a>(
    run: &'a DispatchRunSnapshot,
    conversations: &HashSet<&str>,
) -> Option<&'a str> {
    run.session_id
        .as_deref()
        .filter(|id| conversations.contains(id))
}

/// What the nested-row builders fold by and which subagent rows they keep.
#[derive(Clone, Copy)]
struct NestOptions<'a> {
    /// The containers the user folded.
    collapsed: &'a BTreeSet<String>,
    /// Whether a finished subagent row shows.
    show_finished: bool,
}

/// Nests each subagent a listed session started, then each run it
/// dispatched, under the first session leaf of `containers`, in their order,
/// that runs its conversation.
fn nest_runs<'a>(
    containers: &mut [Container],
    inputs: &TreeInputs<'a>,
    conversations: &HashSet<&str>,
) {
    let mut runs: HashMap<&'a str, Vec<&'a DispatchRunSnapshot>> = HashMap::new();
    for run in inputs.runs {
        if let Some(conversation) = host_conversation(run, conversations) {
            runs.entry(conversation).or_default().push(run);
        }
    }
    let sessions: HashMap<&str, &'a SessionSnapshot> =
        inputs.sessions.iter().map(|s| (s.id.as_str(), s)).collect();
    for container in containers {
        let mut at = 0;
        while at < container.leaves.len() {
            let host = if container.leaves[at].kind == LeafKind::Session {
                sessions.get(container.leaves[at].id.as_str()).copied()
            } else {
                None
            };
            if let Some(host) = host {
                let host_runs = host
                    .conversation_id
                    .as_deref()
                    .and_then(|conversation| runs.remove(conversation))
                    .unwrap_or_default();
                let shown =
                    crate::subagents::shown(&host.subagents, inputs.show_finished_subagents);
                if !shown.is_empty() || !host_runs.is_empty() {
                    at += nest_after(
                        &mut container.leaves,
                        at,
                        host,
                        host_runs,
                        NestOptions {
                            collapsed: inputs.collapsed,
                            show_finished: inputs.show_finished_subagents,
                        },
                    );
                }
            }
            at += 1;
        }
    }
}

/// Puts a leaf per subagent of `host_session` in its list's order, then a
/// leaf per run of `runs`, oldest first, each run's own subagents right
/// after it, right after the session leaf at `at`, and sets that leaf's
/// nested counts and fold from `collapsed`; returns how many went in.
fn nest_after(
    leaves: &mut Vec<Leaf>,
    at: usize,
    host_session: &SessionSnapshot,
    mut runs: Vec<&DispatchRunSnapshot>,
    options: NestOptions<'_>,
) -> usize {
    let Some(host) = leaves.get_mut(at) else {
        return 0;
    };
    runs.sort_by(|a, b| {
        a.started_at
            .cmp(&b.started_at)
            .then_with(|| a.run_id.cmp(&b.run_id))
    });
    let subagents = crate::subagents::shown(&host_session.subagents, options.show_finished);
    let run_subagents: usize = runs
        .iter()
        .map(|run| crate::subagents::shown(&run.subagents, options.show_finished).len())
        .sum();
    host.nested_subagents = subagents.len() + run_subagents;
    host.nested = host.nested_subagents + runs.len();
    host.collapsed = options
        .collapsed
        .contains(&session_fold_key(&host.host, &host.id));
    let (host_key, host_id) = (host.host.clone(), host.id.clone());
    let mut nested: Vec<Leaf> = subagents
        .into_iter()
        .map(|snapshot| crate::subagents::subagent_leaf(&host_key, &host_id, snapshot))
        .collect();
    for run in runs {
        nested.push(Leaf {
            depth: 1,
            host_session: Some(host_id.clone()),
            ..crate::dispatch_runs::dispatch_leaf(run, &host_key)
        });
        nested.extend(run_subagent_leaves(
            &host_key,
            run,
            Some(&host_id),
            1,
            options.show_finished,
        ));
    }
    let count = nested.len();
    let after = at + 1;
    leaves.splice(after..after, nested);
    count
}

/// One leaf per subagent `run` lists, in its order, each drawing
/// `run_depth` levels below the run's own row.
fn run_subagent_leaves(
    host: &HostKey,
    run: &DispatchRunSnapshot,
    host_session: Option<&str>,
    run_depth: u8,
    show_finished: bool,
) -> Vec<Leaf> {
    crate::subagents::shown(&run.subagents, show_finished)
        .into_iter()
        .map(|snapshot| {
            crate::subagents::run_subagent_leaf(host, run, host_session, run_depth, snapshot)
        })
        .collect()
}

/// Appends a leaf per dispatch run to `container`, after its sessions,
/// newest first; the manual session order never moves them.
fn append_runs(
    container: &mut Container,
    mut runs: Vec<&DispatchRunSnapshot>,
    show_finished: bool,
) {
    crate::dispatch_runs::sort_newest_first(&mut runs);
    for run in runs {
        container
            .leaves
            .push(crate::dispatch_runs::dispatch_leaf(run, &HostKey::Local));
        container.leaves.extend(run_subagent_leaves(
            &HostKey::Local,
            run,
            None,
            0,
            show_finished,
        ));
    }
}

fn workspace_containers(inputs: &TreeInputs<'_>, groups: &mut Groups<'_>) -> Vec<Container> {
    let mut workspaces: Vec<&WorkspaceEntry> = inputs.workspaces.iter().collect();
    workspaces.sort_by(|a, b| cmp_ci(&a.name, &b.name));
    workspaces
        .into_iter()
        .map(|w| {
            let sessions = groups.workspaces.remove(w.id.as_str()).unwrap_or_default();
            container(
                inputs,
                ContainerKind::Workspace,
                &w.id,
                w.name.clone(),
                sessions,
            )
        })
        .collect()
}

fn repo_containers(
    inputs: &TreeInputs<'_>,
    groups: &mut Groups<'_>,
    members: &HashSet<&str>,
) -> Vec<Container> {
    let mut repos: Vec<&RepoEntry> = inputs
        .repos
        .iter()
        .filter(|r| !members.contains(r.id.as_str()))
        .collect();
    repos.sort_by(|a, b| cmp_ci(&a.name, &b.name));
    repos
        .into_iter()
        .map(|r| {
            let sessions = groups.repos.remove(r.id.as_str()).unwrap_or_default();
            container(inputs, ContainerKind::Repo, &r.id, r.name.clone(), sessions)
        })
        .collect()
}

/// A container whose sessions are sorted by label, then by the container's
/// manual order.
fn container(
    inputs: &TreeInputs<'_>,
    kind: ContainerKind,
    id: &str,
    name: String,
    mut sessions: Vec<&SessionSnapshot>,
) -> Container {
    let path = match kind {
        ContainerKind::Dir => Some(id.to_owned()),
        ContainerKind::Shell => sessions
            .first()
            .and_then(|s| s.current_cwd.as_deref())
            .filter(|cwd| !cwd.is_empty())
            .map(normalize_fs_path),
        ContainerKind::Workspace
        | ContainerKind::Repo
        | ContainerKind::Detached
        | ContainerKind::Tab
        | ContainerKind::Unbound => None,
    };
    sessions.sort_by(|a, b| cmp_ci(&a.label, &b.label));
    let leaves: Vec<Leaf> = apply_session_order(sessions, inputs.session_order.get(id))
        .into_iter()
        .map(|s| {
            leaf(
                s,
                inputs.attention,
                inputs.unseen,
                false,
                inputs.label_agents,
            )
        })
        .collect();
    let key = container_key(kind, id);
    let plain = kind == ContainerKind::Repo
        && inputs
            .repos
            .iter()
            .any(|repo| repo.id == id && !repo.is_git);
    let summary = match kind {
        ContainerKind::Repo => inputs
            .repos
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| launch_summary(r.last_spawn_config.as_ref(), inputs.agents)),
        ContainerKind::Workspace => inputs
            .workspaces
            .iter()
            .find(|w| w.id == id)
            .and_then(|w| launch_summary(w.last_spawn_config.as_ref(), inputs.agents)),
        ContainerKind::Shell
        | ContainerKind::Dir
        | ContainerKind::Detached
        | ContainerKind::Tab
        | ContainerKind::Unbound => None,
    };
    Container {
        collapsed: inputs.collapsed.contains(&key),
        attention: leaves.iter().any(Leaf::shows_attention),
        host: HostKey::Local,
        key,
        id: id.to_owned(),
        kind,
        plain,
        name,
        summary,
        hover: None,
        path,
        leaves,
    }
}

/// The user's home folder, which a shell's subline shows as `~`.
static HOME: LazyLock<Option<String>> =
    LazyLock::new(|| std::env::home_dir().map(|home| home.to_string_lossy().into_owned()));

/// Session `s`'s leaf; `tabs_view` names the repo beside a single repo's
/// branch, since no repo container above it does.
fn leaf(
    s: &SessionSnapshot,
    attention: &HashSet<String>,
    unseen: &HashSet<String>,
    tabs_view: bool,
    label_agents: &[AgentDescriptor],
) -> Leaf {
    let runtime = runtime_label(s, label_agents);
    let up = agent_up_given(s, runtime.as_deref(), label_agents);
    Leaf {
        id: s.id.clone(),
        kind: LeafKind::Session,
        // This PC's, as a built container's; a remote host's caller sets
        // its own.
        host: HostKey::Local,
        status: s.status,
        mode: s.mode,
        agent: s.agent.clone(),
        label: display_label(s, label_agents),
        account_login: s.role == SessionRole::AccountLogin,
        agent_up: up,
        subline: subline(s, HOME.as_deref(), tabs_view),
        icon: runtime_icon(s, runtime.as_deref(), label_agents),
        runtime,
        chips: s.agent_chips.clone(),
        attention: attention.contains(&s.id),
        busy_excluded: s.busy_excluded,
        unseen: unseen.contains(&s.id),
        background: s.background,
        state: LeafState::of(s),
        tooltip: leaf_tooltip(s, label_agents),
        depth: 0,
        host_session: None,
        run_id: None,
        run_status: None,
        nested: 0,
        nested_subagents: 0,
        collapsed: false,
    }
}

/// One line naming a container's last launch: the agent and run mode, the
/// target, each field the launch set away from its default in the agent's
/// order (a choice's label, a typed value, a toggle's label), and the env
/// rows it carried. Parts that are absent are left out; no config,
/// no line.
#[must_use]
pub fn launch_summary(config: Option<&SpawnConfig>, agents: &[AgentDescriptor]) -> Option<String> {
    let config = config?;
    let mut parts: Vec<String> = agent_summary_label(config, agents).into_iter().collect();
    match config.mode {
        SessionMode::Interactive => parts.push("Interactive".to_owned()),
        SessionMode::Headless => parts.push("Headless".to_owned()),
        SessionMode::PlainShell => {}
    }
    parts.push(match &config.target {
        SpawnTarget::Single {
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
        } => {
            if *use_worktree {
                format!(
                    "new worktree from {}",
                    base_branch.as_deref().unwrap_or(branch_name)
                )
            } else {
                branch_name.clone()
            }
        }
        SpawnTarget::Standalone { .. } => "standalone".to_owned(),
    });
    if config.mode != SessionMode::PlainShell
        && let Some(selection) = &config.agent
        && let Some(descriptor) = descriptor_for(agents, &selection.agent)
    {
        let options = AgentOptions::new(descriptor.clone(), Some(&selection.options));
        parts.extend(options.summary_fields());
    }
    if !config.extra_env.is_empty() {
        parts.push(format!("{} env", config.extra_env.len()));
    }
    parts.extend(args_summary(config.extra_args.len()));
    Some(parts.join(" · "))
}

/// A launch summary's count of the spawn's own extra arguments: `1 arg`,
/// `{n} args`; `None` without any.
fn args_summary(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 arg".to_owned()),
        n => Some(format!("{n} args")),
    }
}

/// The agent's name in a launch summary: a plain-shell config names the
/// shell, an agent session its descriptor's label, and a launch that names
/// no agent the default descriptor's. `None` only when nothing names it.
fn agent_summary_label(config: &SpawnConfig, agents: &[AgentDescriptor]) -> Option<String> {
    if config.mode == SessionMode::PlainShell {
        return Some("Shell".to_owned());
    }
    match &config.agent {
        Some(selection) => Some(descriptor_for(agents, &selection.agent).map_or_else(
            || selection.agent.0.clone(),
            |descriptor| descriptor.label.clone(),
        )),
        None => agents.first().map(|descriptor| descriptor.label.clone()),
    }
}

/// The ⋯ menu's bulk-resume row while two or more sessions are abandoned.
#[must_use]
pub fn resume_all_label(count: usize) -> Option<String> {
    (count >= 2).then(|| format!("Resume all abandoned ({count})"))
}

/// The container row drawn as hovered: the one under the pointer, while the
/// pointer is still in the window.
#[must_use]
pub fn shown_hovered_row(hovered: Option<&str>, window_hovered: bool) -> Option<&str> {
    hovered.filter(|_| window_hovered)
}

/// The key focused row navigation moves to: `delta` rows from `current`
/// among `keys`, clamped to the ends; with no current row, the first for a
/// forward move and the last for a backward one.
#[must_use]
pub fn move_row_focus(keys: &[String], current: Option<&str>, delta: isize) -> Option<String> {
    let last = keys.len().checked_sub(1)?.cast_signed();
    let index = match current.and_then(|key| keys.iter().position(|k| k == key)) {
        Some(index) => (index.cast_signed() + delta).clamp(0, last),
        None if delta < 0 => last,
        None => 0,
    };
    keys.get(index.cast_unsigned()).cloned()
}

/// The key a container folds by.
fn container_key(kind: ContainerKind, id: &str) -> String {
    match kind {
        ContainerKind::Workspace => format!("ws:{id}"),
        ContainerKind::Repo => format!("repo:{id}"),
        ContainerKind::Shell => format!("standalone:{id}"),
        ContainerKind::Dir => format!("cwd:{id}"),
        ContainerKind::Detached => "detached".to_owned(),
        ContainerKind::Tab => format!("tab:{id}"),
        ContainerKind::Unbound => "unbound".to_owned(),
    }
}

/// The key the rows nested under `host`'s session `id` fold by in the
/// collapsed set: `session:<id>`, a remote host's carrying its host key in
/// front as [`host_container_key`] does.
#[must_use]
pub fn session_fold_key(host: &HostKey, id: &str) -> String {
    host_container_key(host, &format!("session:{id}"))
}

/// Every session row with rows nested under it, in the containers the
/// sidebar draws, as the key its fold saves under ([`session_fold_key`]) and
/// whether that fold is closed. A folded container draws no leaf, so the
/// sessions under it offer no fold.
#[must_use]
pub fn session_fold_states(containers: &[Container]) -> Vec<(String, bool)> {
    containers
        .iter()
        .filter(|container| !container.collapsed)
        .flat_map(|container| container.leaves.iter())
        .filter(|leaf| leaf.kind == LeafKind::Session && leaf.nested > 0)
        .map(|leaf| (session_fold_key(&leaf.host, &leaf.id), leaf.collapsed))
        .collect()
}

/// Which way a fold-all click moves: `Some(true)` closes every session
/// fold while any is open, `Some(false)` opens them all when every one is
/// closed, and `None` while no session has rows nested under it.
#[must_use]
pub fn fold_all_target(states: &[(String, bool)]) -> Option<bool> {
    if states.is_empty() {
        return None;
    }
    Some(states.iter().any(|&(_, closed)| !closed))
}

/// The per-session state the tabs view orders and marks its leaves by: each
/// tab's manual session order, and the sessions that need attention or have
/// output not yet seen.
#[derive(Clone, Copy)]
pub struct TabRollups<'a> {
    pub session_order: &'a HashMap<String, Vec<String>>,
    pub attention: &'a HashSet<String>,
    pub unseen: &'a HashSet<String>,
}

/// One host's part of the tabs view: the sessions it lists, the agents its
/// labels read, and its rollups. Only This PC's `session_order` applies, as
/// the tabs are This PC's layout.
#[derive(Clone, Copy)]
pub struct TabHost<'a> {
    pub host: &'a HostKey,
    pub sessions: &'a [SessionSnapshot],
    /// The dispatch runs the host's daemon lists.
    pub runs: &'a [DispatchRunSnapshot],
    pub label_agents: &'a [AgentDescriptor],
    pub rollups: TabRollups<'a>,
}

impl TabHost<'_> {
    /// Session `s`'s tabs-view leaf, marked by this host's sets.
    fn leaf(&self, s: &SessionSnapshot) -> Leaf {
        let TabRollups {
            attention, unseen, ..
        } = self.rollups;
        Leaf {
            host: self.host.clone(),
            ..leaf(s, attention, unseen, true, self.label_agents)
        }
    }
}

/// The tabs view: one container per tab in the daemon's order, holding the
/// listed sessions its panes show, each once per host, This PC's in the
/// tab's manual order from This PC's `session_order` and then pane order,
/// then the other hosts' in pane order, then the dispatch runs its panes
/// follow in pane order (a diff tab's is empty); then Unbound when it
/// holds anything: This PC's sessions no pane shows sorted by label, then
/// every host's dispatch runs no tab follows, in `hosts` order, each
/// host's newest first and each leaf carrying its own host. A run a session
/// of its own host dispatched is never listed there or as followed: it nests
/// under that session's leaf in each tab that shows it ([`nest_tab_runs`]),
/// and shows nowhere while no tab does. `hosts` holds every host's part,
/// each pane's session looked up in its own host's. A finished subagent row
/// shows only when `show_finished_subagents`.
pub fn build_tab_containers(
    tabs: &[TabEntry],
    hosts: &[TabHost<'_>],
    collapsed: &BTreeSet<String>,
    show_finished_subagents: bool,
) -> Vec<Container> {
    let local = hosts.iter().find(|h| *h.host == HostKey::Local);
    let mut shown: HashSet<&str> = HashSet::new();
    let mut runs_shown: HashSet<(HostKey, String)> = HashSet::new();
    let mut out = Vec::new();
    for tab in tabs {
        let mut leaves = tab_leaves(
            tab,
            hosts,
            &mut shown,
            &mut runs_shown,
            show_finished_subagents,
        );
        nest_tab_runs(&mut leaves, hosts, collapsed, show_finished_subagents);
        out.push(tab_view_container(
            ContainerKind::Tab,
            &tab.id,
            tab.name.clone(),
            leaves,
            collapsed,
        ));
    }
    let mut leaves: Vec<Leaf> = Vec::new();
    if let Some(local) = local {
        let mut unbound: Vec<&SessionSnapshot> = local
            .sessions
            .iter()
            .filter(|s| !shown.contains(s.id.as_str()))
            .collect();
        unbound.sort_by(|a, b| cmp_ci(&a.label, &b.label));
        leaves.extend(unbound.into_iter().map(|s| local.leaf(s)));
    }
    for host in hosts {
        let mut runs: Vec<&DispatchRunSnapshot> = host
            .runs
            .iter()
            .filter(|run| {
                !runs_shown.contains(&(host.host.clone(), run.run_id.clone()))
                    && !linked_on(run, host)
            })
            .collect();
        crate::dispatch_runs::sort_newest_first(&mut runs);
        leaves.extend(
            runs.into_iter()
                .map(|run| crate::dispatch_runs::dispatch_leaf(run, host.host)),
        );
    }
    if !leaves.is_empty() {
        out.push(tab_view_container(
            ContainerKind::Unbound,
            "",
            "Unbound".to_owned(),
            leaves,
            collapsed,
        ));
    }
    out
}

/// `tab`'s leaves: each session its panes show, once per host and id, This
/// PC's in its manual order then the other hosts' in pane order, then the
/// dispatch runs its panes follow, once per run per tab, in pane order.
/// This PC's session ids join `shown`, and every followed run's host and
/// id join `runs_shown` however many tabs follow it.
fn tab_leaves<'a>(
    tab: &TabEntry,
    hosts: &[TabHost<'a>],
    shown: &mut HashSet<&'a str>,
    runs_shown: &mut HashSet<(HostKey, String)>,
    show_finished: bool,
) -> Vec<Leaf> {
    let mut seen: HashSet<SessionRef> = HashSet::new();
    let mut followed: HashSet<(HostKey, String)> = HashSet::new();
    let mut local: Vec<&'a SessionSnapshot> = Vec::new();
    let mut remote: Vec<Leaf> = Vec::new();
    let mut runs: Vec<Leaf> = Vec::new();
    for pane in tab.grid().map(collect_panes).unwrap_or_default() {
        let Some(host) = hosts.iter().find(|h| *h.host == pane.host) else {
            continue;
        };
        if let Some(id) = pane.session {
            let Some(s) = host.sessions.iter().find(|s| s.id == id) else {
                continue;
            };
            if !seen.insert(SessionRef::new(pane.host.clone(), id)) {
                continue;
            }
            if pane.host == HostKey::Local {
                local.push(s);
            } else {
                remote.push(host.leaf(s));
            }
        } else if let Some(run_id) = followed_run(pane.follow) {
            let Some(run) = host
                .runs
                .iter()
                .find(|run| run.run_id == run_id && !linked_on(run, host))
            else {
                continue;
            };
            let followed_run = (pane.host.clone(), run_id.to_owned());
            runs_shown.insert(followed_run.clone());
            if followed.insert(followed_run) {
                runs.push(crate::dispatch_runs::dispatch_leaf(run, &pane.host));
                runs.extend(run_subagent_leaves(&pane.host, run, None, 0, show_finished));
            }
        }
    }
    let this_pc = hosts.iter().find(|h| *h.host == HostKey::Local);
    let mut leaves: Vec<Leaf> = match this_pc {
        Some(this_pc) => {
            let order = this_pc.rollups.session_order.get(&tab.id);
            apply_session_order(local, order)
                .into_iter()
                .map(|s| {
                    shown.insert(s.id.as_str());
                    this_pc.leaf(s)
                })
                .collect()
        }
        None => Vec::new(),
    };
    leaves.extend(remote);
    leaves.extend(runs);
    leaves
}

/// Whether a session `host` lists dispatched `run`, which then shows only
/// nested under that session ([`nest_tab_runs`]).
fn linked_on(run: &DispatchRunSnapshot, host: &TabHost<'_>) -> bool {
    run.session_id.as_deref().is_some_and(|id| {
        host.sessions
            .iter()
            .any(|s| s.conversation_id.as_deref() == Some(id))
    })
}

/// Nests the subagents and runs each session leaf of a tab's `leaves`
/// started right after it, as [`nest_after`] does; the first leaf of a host
/// and conversation takes its runs.
fn nest_tab_runs(
    leaves: &mut Vec<Leaf>,
    hosts: &[TabHost<'_>],
    collapsed: &BTreeSet<String>,
    show_finished: bool,
) {
    let mut taken: HashSet<(HostKey, String)> = HashSet::new();
    let mut at = 0;
    while at < leaves.len() {
        if let Some((session, runs)) = tab_host_rows(&leaves[at], hosts, &mut taken)
            && (!crate::subagents::shown(&session.subagents, show_finished).is_empty()
                || !runs.is_empty())
        {
            at += nest_after(
                leaves,
                at,
                session,
                runs,
                NestOptions {
                    collapsed,
                    show_finished,
                },
            );
        }
        at += 1;
    }
}

/// The session `leaf` stands for on its own host, and the runs that session
/// dispatched there; none for a subagent or run leaf, or a session no host
/// lists, and no runs for a conversation an earlier leaf in `taken` took.
fn tab_host_rows<'a>(
    leaf: &Leaf,
    hosts: &[TabHost<'a>],
    taken: &mut HashSet<(HostKey, String)>,
) -> Option<(&'a SessionSnapshot, Vec<&'a DispatchRunSnapshot>)> {
    if leaf.kind != LeafKind::Session {
        return None;
    }
    let host = hosts.iter().find(|h| *h.host == leaf.host)?;
    let session = host.sessions.iter().find(|s| s.id == leaf.id)?;
    let runs = match session.conversation_id.as_deref() {
        Some(conversation) if taken.insert((leaf.host.clone(), conversation.to_owned())) => host
            .runs
            .iter()
            .filter(|run| run.session_id.as_deref() == Some(conversation))
            .collect(),
        _ => Vec::new(),
    };
    Some((session, runs))
}

/// The run `follow` names, when it follows a dispatch run.
fn followed_run(follow: Option<&PaneFollow>) -> Option<&str> {
    match follow {
        Some(PaneFollow::DispatchRun { run_id }) => Some(run_id.as_str()),
        _ => None,
    }
}

fn tab_view_container(
    kind: ContainerKind,
    id: &str,
    name: String,
    leaves: Vec<Leaf>,
    collapsed: &BTreeSet<String>,
) -> Container {
    let key = container_key(kind, id);
    let hover = match kind {
        ContainerKind::Unbound => UNBOUND_HOVER.to_owned(),
        _ => format!("Tab \"{name}\""),
    };
    Container {
        collapsed: collapsed.contains(&key),
        attention: leaves.iter().any(Leaf::shows_attention),
        host: HostKey::Local,
        key,
        id: id.to_owned(),
        kind,
        plain: false,
        name,
        summary: None,
        hover: Some(hover),
        path: None,
        leaves,
    }
}

/// Sessions named in `order` first, in that order; the rest keep their
/// place after them. Ids of sessions that are gone are skipped.
fn apply_session_order<'a>(
    sessions: Vec<&'a SessionSnapshot>,
    order: Option<&Vec<String>>,
) -> Vec<&'a SessionSnapshot> {
    let Some(order) = order.filter(|o| !o.is_empty()) else {
        return sessions;
    };
    let mut out: Vec<&SessionSnapshot> = order
        .iter()
        .filter_map(|id| sessions.iter().copied().find(|s| &s.id == id))
        .collect();
    out.extend(sessions.iter().copied().filter(|s| !order.contains(&s.id)));
    out
}

/// Containers named in `order` first, in that order; unlisted workspaces
/// and then unlisted repos follow in their incoming order.
fn apply_container_order(
    workspaces: Vec<Container>,
    repos: Vec<Container>,
    order: &[ContainerRef],
) -> Vec<Container> {
    let mut workspaces: Vec<Option<Container>> = workspaces.into_iter().map(Some).collect();
    let mut repos: Vec<Option<Container>> = repos.into_iter().map(Some).collect();
    let mut out = Vec::new();
    for entry in order {
        let (pool, id) = match entry {
            ContainerRef::Workspace(id) => (&mut workspaces, id),
            ContainerRef::Repo(id) => (&mut repos, id),
        };
        if let Some(slot) = pool
            .iter_mut()
            .find(|c| c.as_ref().is_some_and(|c| &c.id == id))
        {
            out.extend(slot.take());
        }
    }
    out.extend(workspaces.into_iter().flatten());
    out.extend(repos.into_iter().flatten());
    out
}

/// The keys of the repo and workspace containers a live session counts for
/// ([`crate::repo_remove::is_live`]: orphans, headless runs and plain shells
/// count). A repo is active when a session's member names it, or a member's
/// start folder, one of the session's worktrees or its current folder is the
/// repo's folder or under it; a workspace when a session was spawned for it
/// or any of its member repos is active. A dispatch run that can still work
/// marks the repo or workspace it is placed in active.
#[must_use]
pub(crate) fn active_container_keys(
    repos: &[RepoEntry],
    workspaces: &[WorkspaceEntry],
    sessions: &[SessionSnapshot],
    runs: &[DispatchRunSnapshot],
) -> HashSet<String> {
    let members = member_repo_ids(workspaces);
    let run_keys: Vec<String> = runs
        .iter()
        .filter(|run| crate::dispatch_runs::marks_active(run.status))
        .filter_map(|run| run_active_key(run, repos, workspaces, sessions, &members))
        .collect();
    let mut keys = session_container_keys(repos, workspaces, sessions);
    keys.extend(run_keys);
    keys
}

/// The container working run `run` keeps active: its host session's, the
/// one it nests in ([`nest_runs`]), when a listed session dispatched it,
/// else its own ([`run_container`]).
fn run_active_key(
    run: &DispatchRunSnapshot,
    repos: &[RepoEntry],
    workspaces: &[WorkspaceEntry],
    sessions: &[SessionSnapshot],
    members: &HashSet<&str>,
) -> Option<String> {
    let host = run.session_id.as_deref().and_then(|conversation| {
        sessions
            .iter()
            .find(|s| s.conversation_id.as_deref() == Some(conversation))
    });
    if let Some(host) = host {
        return session_home(host, repos, workspaces, members).active_key();
    }
    match run_container(run, repos, workspaces, members) {
        CwdHome::Workspace(id) => Some(container_key(ContainerKind::Workspace, &id)),
        CwdHome::Repo(id) => Some(container_key(ContainerKind::Repo, &id)),
        CwdHome::Dir(_) => None,
    }
}

/// The ids of every workspace's member repos.
fn member_repo_ids(workspaces: &[WorkspaceEntry]) -> HashSet<&str> {
    workspaces
        .iter()
        .flat_map(|w| w.member_repo_ids.iter().map(String::as_str))
        .collect()
}

/// Where dispatch run `run` belongs: the container of its main checkout,
/// else of its worktree, found as a plain shell's folder is.
fn run_container(
    run: &DispatchRunSnapshot,
    repos: &[RepoEntry],
    workspaces: &[WorkspaceEntry],
    members: &HashSet<&str>,
) -> CwdHome {
    find_container_for_cwd(
        crate::dispatch_runs::run_home(run),
        repos,
        workspaces,
        members,
    )
}

/// [`active_container_keys`]' part a live session counts for.
fn session_container_keys(
    repos: &[RepoEntry],
    workspaces: &[WorkspaceEntry],
    sessions: &[SessionSnapshot],
) -> HashSet<String> {
    let live: Vec<&SessionSnapshot> = sessions
        .iter()
        .filter(|s| crate::repo_remove::is_live(s))
        .collect();
    let active_repos: HashSet<&str> = repos
        .iter()
        .filter(|repo| live.iter().any(|s| counts_for_repo(s, repo)))
        .map(|repo| repo.id.as_str())
        .collect();
    let mut keys: HashSet<String> = active_repos
        .iter()
        .map(|id| container_key(ContainerKind::Repo, id))
        .collect();
    for w in workspaces {
        let spawned_for = live
            .iter()
            .any(|s| s.workspace_id.as_deref() == Some(w.id.as_str()));
        let member_active = w
            .member_repo_ids
            .iter()
            .any(|id| active_repos.contains(id.as_str()));
        if spawned_for || member_active {
            keys.insert(container_key(ContainerKind::Workspace, &w.id));
        }
    }
    keys
}

/// Whether `s` counts for `repo`: a member names it, or a member's start
/// folder, one of its worktrees or its current folder is the repo's folder or
/// under it.
fn counts_for_repo(s: &SessionSnapshot, repo: &RepoEntry) -> bool {
    let under = |path: &str| !path.is_empty() && path_contains(&repo.path, path);
    s.members
        .iter()
        .any(|m| m.repo_id == repo.id || under(&m.worktree_path))
        || s.worktree_paths.iter().any(|path| under(path))
        || s.current_cwd.as_deref().is_some_and(under)
}

/// Whether a session of `container` needs the owner: the Needs You list
/// shows it.
fn needs_you(container: &Container) -> bool {
    container.leaves.iter().any(crate::needs_you::is_listed)
}

/// The group `container` sorts into under `sort`, lower first: under Needs
/// you on top 0 for needing the owner, 1 for active, 2 for the rest; under
/// Active first 0 for active, 1 for the rest; under Manual 0. A shell, folder
/// or Detached row is always 3, after every repo and workspace.
#[must_use]
pub fn sort_group(container: &Container, sort: RepoSort, active: &HashSet<String>) -> u8 {
    if !matches!(
        container.kind,
        ContainerKind::Repo | ContainerKind::Workspace
    ) {
        return 3;
    }
    let inactive = u8::from(!active.contains(&container.key));
    match sort {
        RepoSort::Manual => 0,
        RepoSort::Active => inactive,
        RepoSort::NeedsYou if needs_you(container) => 0,
        RepoSort::NeedsYou => 1 + inactive,
    }
}

/// `containers` in `sort`'s order: the repo and workspace rows sorted into
/// its groups ([`sort_group`]), each group keeping their incoming manual
/// order, and every other row after them in its own order.
#[must_use]
pub fn sort_containers(
    mut containers: Vec<Container>,
    sort: RepoSort,
    active: &HashSet<String>,
) -> Vec<Container> {
    containers.sort_by_key(|c| sort_group(c, sort, active));
    containers
}

fn cmp_ci(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

/// The container a plain shell's working directory belongs to: the longest
/// registered repo path containing it, or the workspace that repo is a member
/// of, or else its own directory.
pub fn find_container_for_cwd(
    cwd: &str,
    repos: &[RepoEntry],
    workspaces: &[WorkspaceEntry],
    members: &HashSet<&str>,
) -> CwdHome {
    let best = deepest_repo_for_cwd(cwd, repos);
    if let Some(repo) = best {
        if let Some(w) = workspaces
            .iter()
            .find(|w| w.member_repo_ids.contains(&repo.id))
        {
            return CwdHome::Workspace(w.id.clone());
        }
        if !members.contains(repo.id.as_str()) {
            return CwdHome::Repo(repo.id.clone());
        }
    }
    CwdHome::Dir(normalize_fs_path(cwd))
}

/// The registered repo whose path holds `cwd` most deeply, by
/// [`path_contains`]; of two repos whose paths are the same length, the first
/// of them wins.
pub(crate) fn deepest_repo_for_cwd<'r>(cwd: &str, repos: &'r [RepoEntry]) -> Option<&'r RepoEntry> {
    repos
        .iter()
        .filter(|repo| path_contains(&repo.path, cwd))
        .fold(None::<&RepoEntry>, |best, repo| match best {
            Some(best)
                if normalize_fs_path(&repo.path).len() <= normalize_fs_path(&best.path).len() =>
            {
                Some(best)
            }
            _ => Some(repo),
        })
}

fn path_contains(parent: &str, child: &str) -> bool {
    let parent = normalize_fs_path(parent).to_lowercase();
    let child = normalize_fs_path(child).to_lowercase();
    if parent == child {
        return true;
    }
    let sep = if parent.contains('\\') { '\\' } else { '/' };
    child
        .strip_prefix(&parent)
        .is_some_and(|rest| rest.starts_with(sep))
}

/// Windows-looking paths (a drive prefix or any backslash) get backslashes;
/// trailing separators go, except on a root of three characters or fewer.
pub(crate) fn normalize_fs_path(path: &str) -> String {
    let drive = matches!(
        path.as_bytes(),
        [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic()
    );
    let windows_like = drive || path.contains('\\');
    let normalized = if windows_like {
        path.replace('/', "\\")
    } else {
        path.to_owned()
    };
    if normalized.chars().count() <= 3 {
        return normalized;
    }
    let sep = if windows_like { '\\' } else { '/' };
    normalized.trim_end_matches(sep).to_owned()
}

fn path_leaf_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rsplit(['\\', '/']).next() {
        Some(leaf) if !leaf.is_empty() => leaf.to_owned(),
        _ => path.to_owned(),
    }
}

/// The name a session shows: its user label, a plain shell's directory, a
/// meaningful terminal title, its label, its runtime (an agent's tag from
/// its descriptor in `agents`), then its id. A session whose agent has
/// ended back into its shell skips the title, which is then the shell's own.
pub fn display_label(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> String {
    let cwd_leaf = || {
        (s.mode == SessionMode::PlainShell)
            .then(|| non_empty(s.current_cwd.as_deref()))
            .flatten()
            .map(path_leaf_name)
    };
    let title = || {
        if agent_exited(s, agents) {
            return None;
        }
        session_title(s, agents).filter(|t| !is_noisy_shell_title(t))
    };
    non_empty(s.user_label.as_deref())
        .map(str::to_owned)
        .or_else(cwd_leaf)
        .or_else(|| title().map(str::to_owned))
        .or_else(|| non_empty(Some(&s.label)).map(str::to_owned))
        .or_else(|| runtime_label(s, agents))
        .unwrap_or_else(|| s.id.clone())
}

/// A session name's hover text: the name, then the daemon's label and the
/// terminal title where they say something else, then the working directory.
/// It is the pane header's title tip as well as part of a leaf's hover.
/// `agents` names an agent session's runtime, as [`display_label`] says.
pub fn label_tooltip(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> String {
    let display = display_label(s, agents);
    let mut lines = vec![display.clone()];
    if let Some(label) = non_empty(Some(&s.label)).filter(|l| *l != display) {
        lines.push(format!("Session: {label}"));
    }
    if let Some(title) = session_title(s, agents).filter(|t| *t != display) {
        lines.push(format!("Terminal title: {title}"));
    }
    if let Some(cwd) = non_empty(s.current_cwd.as_deref()) {
        lines.push(format!("Cwd: {cwd}"));
    }
    lines.join("\n")
}

/// The session's terminal title as its agent means it, trimmed: without a
/// leading title glyph from the agent's descriptor in `agents` and the
/// whitespace after it, and `None` when what is left is blank or only the
/// agent's placeholder. A session with no agent, or whose descriptor is not
/// at hand, keeps its title as it stands.
pub(crate) fn session_title<'a>(
    s: &'a SessionSnapshot,
    agents: &[AgentDescriptor],
) -> Option<&'a str> {
    let title = non_empty(s.terminal_title.as_deref())?;
    let Some(rules) = s
        .agent
        .as_ref()
        .and_then(|agent| descriptor_for(agents, agent))
        .map(|descriptor| &descriptor.title)
    else {
        return Some(title);
    };
    let name = strip_title_glyph(title, &rules.glyphs);
    (!name.is_empty() && rules.placeholder.as_deref() != Some(name)).then_some(name)
}

/// `title` without a leading glyph from `glyphs` and the whitespace after
/// it; a glyph with no whitespace after it, and not the whole title, stays.
fn strip_title_glyph<'a>(title: &'a str, glyphs: &[CharRange]) -> &'a str {
    let mut chars = title.chars();
    let Some(first) = chars.next() else {
        return title;
    };
    let rest = chars.as_str();
    let leads = glyphs.iter().any(|range| range.contains(first));
    if leads && (rest.is_empty() || rest.starts_with(char::is_whitespace)) {
        rest.trim_start()
    } else {
        title
    }
}

/// A leaf's hover text: [`label_tooltip`], then a line per agent chip, its
/// tip (else its text). Only the leaf carries them, since its pane header
/// already shows the chips saying the same.
pub fn leaf_tooltip(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> String {
    let mut text = label_tooltip(s, agents);
    for chip in &s.agent_chips {
        text.push('\n');
        text.push_str(chip_tip(chip));
    }
    text
}

/// What an agent chip says on hover: its tip, else its text.
pub fn chip_tip(chip: &SessionChip) -> &str {
    chip.tip.as_deref().unwrap_or(&chip.text)
}

/// The line under a leaf's label: a plain shell's folder with `home` shown
/// as `~`; a single repo's branch, as `repo:branch` when `with_repo`; every
/// member as `repo:branch`, joined by ` · `, for a workspace. A blank repo
/// name or branch is left out, and a member with both blank is skipped.
/// `None` when there is nothing to show.
pub fn subline(s: &SessionSnapshot, home: Option<&str>, with_repo: bool) -> Option<String> {
    if s.mode == SessionMode::PlainShell {
        return non_empty(s.current_cwd.as_deref()).map(|cwd| home_as_tilde(cwd, home));
    }
    let parts: Vec<String> = match s.members.as_slice() {
        [only] if !with_repo && s.workspace_id.is_none() => non_empty(Some(&only.branch))
            .map(str::to_owned)
            .into_iter()
            .collect(),
        members => members
            .iter()
            .filter_map(|m| repo_and_branch(&m.repo_name, &m.branch))
            .collect(),
    };
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// `repo:branch`, or whichever of the two is not blank; `None` when both are.
fn repo_and_branch(repo: &str, branch: &str) -> Option<String> {
    match (non_empty(Some(repo)), non_empty(Some(branch))) {
        (Some(repo), Some(branch)) => Some(format!("{repo}:{branch}")),
        (Some(part), None) | (None, Some(part)) => Some(part.to_owned()),
        (None, None) => None,
    }
}

/// `path` normalised, with a leading `home` folder written as `~`.
fn home_as_tilde(path: &str, home: Option<&str>) -> String {
    let path = normalize_fs_path(path);
    let Some(home) = home.map(normalize_fs_path).filter(|home| !home.is_empty()) else {
        return path;
    };
    let under_home = path.get(..home.len()).is_some_and(|head| {
        let rest = &path[home.len()..];
        head.eq_ignore_ascii_case(&home) && (rest.is_empty() || rest.starts_with(['\\', '/']))
    });
    if under_home {
        format!("~{}", &path[home.len()..])
    } else {
        path
    }
}

/// The runtime tag: the program the pane runs — the session's
/// `program_name` when the daemon knows one, else the agent's tag for an
/// agent session (its id when no descriptor is at hand) — and nothing for a
/// plain shell with no known program.
pub fn runtime_label(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> Option<String> {
    s.program_name
        .clone()
        .filter(|p| !p.is_empty())
        .or_else(|| {
            s.agent
                .as_ref()
                .filter(|_| s.mode != SessionMode::PlainShell)
                .map(|agent| {
                    descriptor_for(agents, agent)
                        .map_or_else(|| agent.0.clone(), |descriptor| descriptor.tag.clone())
                })
        })
}

/// The agent driving `s`, when it is the program up in the pane: the session
/// names one, its descriptor is at hand, and the runtime tag showing
/// (`runtime`) is the descriptor's own tag — not the shell's label that sits
/// on screen after a hosted agent ends. A spawn names the agent's tag from
/// the start, so an agent still being typed in counts as up.
#[must_use]
pub(crate) fn agent_up<'a>(
    s: &SessionSnapshot,
    runtime: Option<&str>,
    agents: &'a [AgentDescriptor],
) -> Option<&'a AgentDescriptor> {
    let descriptor = descriptor_for(agents, s.agent.as_ref()?)?;
    (runtime == Some(descriptor.tag.as_str())).then_some(descriptor)
}

/// Whether the agent that drove `s` has ended and left its shell in the
/// pane: the session is interactive and names an agent, the daemon reports a
/// program of its own there, and that program is not the agent's tag. A
/// session whose program the daemon does not know, or whose agent the
/// descriptor list does not hold, is not one.
pub(crate) fn agent_exited(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> bool {
    s.mode == SessionMode::Interactive
        && s.agent.is_some()
        && non_empty(s.program_name.as_deref()).is_some()
        && !agent_is_up(s, agents)
}

/// Whether `s`'s agent is the program up in its pane: the session names an
/// agent and, when the descriptor list `agents` holds it, the runtime tag
/// showing is the agent's own ([`agent_up`]). Ending needs evidence: an
/// agent the list does not hold, or an empty list, counts as up unless the
/// session is a plain shell. A session naming no agent is never up.
#[must_use]
pub fn agent_is_up(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> bool {
    agent_up_given(s, runtime_label(s, agents).as_deref(), agents)
}

/// [`agent_is_up`] with the runtime tag (`runtime`) already worked out.
fn agent_up_given(s: &SessionSnapshot, runtime: Option<&str>, agents: &[AgentDescriptor]) -> bool {
    let Some(agent) = s.agent.as_ref() else {
        return false;
    };
    match descriptor_for(agents, agent) {
        Some(_) => agent_up(s, runtime, agents).is_some(),
        None => s.mode != SessionMode::PlainShell,
    }
}

/// Whether a leaf click may attach the terminal to the session: only
/// sessions with a PTY, stopped or errored ones included so their
/// scrollback can be read.
pub fn can_attach(s: &SessionSnapshot) -> bool {
    matches!(s.mode, SessionMode::Interactive | SessionMode::PlainShell)
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// A title that only names the shell executable says nothing about the
/// session.
fn is_noisy_shell_title(title: &str) -> bool {
    let normalized = title.trim().to_lowercase().replace('\\', "/");
    let basename = normalized.rsplit('/').next().unwrap_or(&normalized);
    matches!(
        basename,
        "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "bash.exe"
            | "sh.exe"
            | "bash"
            | "zsh"
            | "sh"
            | "pwsh"
    ) || matches!(
        normalized.as_str(),
        "windows powershell" | "administrator: windows powershell"
    )
}

/// Moves v0.18.0-alpha's "Needs you first" order, saved as the order itself,
/// to Manual with the switch on; a file that already saved the switch keeps
/// its value.
fn migrate_needs_you_first_order(file: &mut serde_json::Map<String, serde_json::Value>) {
    let saved = file.get("phone_order").and_then(serde_json::Value::as_str);
    if saved != Some("needs_you_first") {
        return;
    }
    file.insert(
        "phone_order".to_owned(),
        serde_json::Value::String("manual".to_owned()),
    );
    if !file.contains_key("phone_needs_you_first") {
        file.insert(
            "phone_needs_you_first".to_owned(),
            serde_json::Value::Bool(true),
        );
    }
}

/// The persisted layout in `dir`; the defaults when the file is missing or
/// unreadable. A file that does not parse keeps a copy beside it and what still
/// reads, and the salvaged state is saved back.
pub fn load_ui_state(dir: &Path) -> UiState {
    let path = dir.join(UI_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return UiState::default(),
        Err(err) => {
            tracing::warn!(
                "reading {}: {err}; using the default sidebar layout",
                path.display()
            );
            return UiState::default();
        }
    };
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(err) => {
            tracing::warn!(
                "{} is not valid UTF-8; keeping a copy and what still reads",
                path.display()
            );
            return keep_and_salvage(dir, &String::from_utf8_lossy(err.as_bytes()));
        }
    };
    let mut parsed = match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(parsed) => parsed,
        Err(err) => {
            tracing::warn!(
                "{} is not valid at line {}; keeping a copy and what still reads",
                path.display(),
                err.line()
            );
            return keep_and_salvage(dir, &text);
        }
    };
    if let Some(file) = parsed.as_object_mut() {
        migrate_needs_you_first_order(file);
    }
    serde_json::from_value(parsed).unwrap_or_else(|err| {
        tracing::warn!(
            "{} does not read ({err}); keeping a copy and what still reads",
            path.display()
        );
        keep_and_salvage(dir, &text)
    })
}

/// What the unparsable `text` of the layout file in `dir` still holds, saved
/// back once a copy of the file is kept. Without a copy the file stays as it
/// is.
fn keep_and_salvage(dir: &Path, text: &str) -> UiState {
    let path = dir.join(UI_FILE);
    let kept = crate::start_guard::keep_copy(
        &path,
        crate::start_guard::UI_COPY_PREFIX,
        chrono::Utc::now(),
    );
    if let Err(err) = kept {
        tracing::warn!("keeping a copy of {}: {err:#}", path.display());
        return salvage_ui_state(text);
    }
    let state = salvage_ui_state(text);
    if let Err(err) = save_ui_state(dir, &state) {
        tracing::warn!("saving the salvaged sidebar layout: {err:#}");
    }
    state
}

/// Every top-level field of `text` that still parses, the others at their
/// defaults. A field that fails is named in the log, its value never is.
fn salvage_ui_state(text: &str) -> UiState {
    let Ok(serde_json::Value::Object(mut file)) = serde_json::from_str::<serde_json::Value>(text)
    else {
        return UiState::default();
    };
    migrate_needs_you_first_order(&mut file);
    let mut kept = serde_json::Map::new();
    for (key, value) in file {
        kept.insert(key.clone(), value);
        if serde_json::from_value::<UiState>(serde_json::Value::Object(kept.clone())).is_err() {
            tracing::warn!(%key, "a saved setting did not read; using its default");
            kept.remove(&key);
        }
    }
    serde_json::from_value(serde_json::Value::Object(kept)).unwrap_or_default()
}

/// The key in the layout file listing the network hosts a terminal link may
/// open a `\\host\…` path on besides those behind a mapped drive. The user
/// edits it by hand; the client reads it afresh on each use and never writes
/// its own copy.
const UNC_HOSTS_KEY: &str = "unc_hosts";

/// The hosts listed under `unc_hosts` in `dir`'s layout file right now;
/// none when the file or the key is missing or unreadable.
pub fn load_unc_hosts(dir: &Path) -> Vec<String> {
    #[derive(Deserialize)]
    struct Listed {
        #[serde(default)]
        unc_hosts: Vec<String>,
    }
    let path = dir.join(UI_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => {
            tracing::warn!(
                "reading {}: {err}; no network host is listed",
                path.display()
            );
            return Vec::new();
        }
    };
    serde_json::from_str::<Listed>(&text).map_or_else(
        |err| {
            tracing::warn!(
                "{} has no valid {UNC_HOSTS_KEY}: {err}; no network host is listed",
                path.display()
            );
            Vec::new()
        },
        |listed| listed.unc_hosts,
    )
}

/// Whatever `unc_hosts` the layout file at `path` holds right now, as it is.
fn file_unc_hosts(path: &Path) -> Option<serde_json::Value> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            tracing::warn!(
                "reading {}: {err}; its {UNC_HOSTS_KEY} is not kept",
                path.display()
            );
            return None;
        }
    };
    let mut file: serde_json::Value = serde_json::from_str(&text)
        .inspect_err(|err| {
            tracing::warn!(
                "{} is not valid: {err}; its {UNC_HOSTS_KEY} is not kept",
                path.display()
            );
        })
        .ok()?;
    file.as_object_mut()?.remove(UNC_HOSTS_KEY)
}

/// Write the layout to `dir` through a temporary file, so a crash mid-write
/// never leaves a torn file. The `unc_hosts` the file holds is written back
/// as it is; a file without one gets none.
pub fn save_ui_state(dir: &Path, state: &UiState) -> anyhow::Result<()> {
    use anyhow::Context as _;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(UI_FILE);
    let tmp = dir.join(format!("{UI_FILE}.tmp"));
    let mut layout = serde_json::to_value(state).context("serializing the sidebar layout")?;
    if let Some(hosts) = file_unc_hosts(&path)
        && let Some(object) = layout.as_object_mut()
    {
        object.insert(UNC_HOSTS_KEY.to_owned(), hosts);
    }
    let json = serde_json::to_vec_pretty(&layout).context("serializing the sidebar layout")?;
    std::fs::write(&tmp, json).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("replacing {}", path.display()))
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
pub(crate) mod tests {
    use super::*;
    use crate::agent_options::test_selection as agent_selection;
    use crate::phone::key_grid::{GridKey, KeyAction, NamedKey, Step, StepKey};
    use crate::phone::quick_replies::ReplyGroup;
    use crate::tabs::tests::{follow_pane, pane, tab};
    use protocol::{
        AgentSelection, AgentState, AttentionReason, GridNode, OptionValue, PaneFollow,
        SessionMember, SplitDirection, SubagentSnapshot,
    };
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};

    #[test]
    fn swap_appearance_swaps_only_the_six_fields() {
        let mut model = SidebarModel::new(UiState {
            sidebar_width: 333.0,
            tab_font_sizes: BTreeMap::from([("t1".to_owned(), 17.0)]),
            ..UiState::default()
        });
        let live = model.look();
        let mut other = SavedAppearance {
            terminal_font: FontSettings {
                family: Some("Fira Code".to_owned()),
                size: 15.0,
                weight: 600,
            },
            ui_font_family: Some("Geist".to_owned()),
            ui_text_size: 2,
            ui_font_weight: 500,
            terminal_frame_width: Some(3),
            theme: Some("dracula".to_owned()),
        };
        let swapped_in = other.clone();

        model.swap_appearance(&mut other);

        assert_eq!(model.look(), swapped_in, "the six fields came in");
        assert_eq!(other, live, "the live six went out");
        assert!((model.ui_state().sidebar_width - 333.0).abs() < f32::EPSILON);
        assert_eq!(
            model.ui_state().tab_font_sizes.get("t1").copied(),
            Some(17.0),
            "the rest of the layout stays"
        );
    }

    #[test]
    fn no_hovered_row_once_the_pointer_has_left_the_window() {
        assert_eq!(shown_hovered_row(Some("repo:r1"), false), None);
        assert_eq!(shown_hovered_row(None, false), None);
    }

    #[test]
    fn the_hovered_row_shows_while_the_window_is_hovered() {
        assert_eq!(shown_hovered_row(Some("repo:r1"), true), Some("repo:r1"));
        assert_eq!(shown_hovered_row(None, true), None);
    }

    pub(crate) fn repo(id: &str, path: &str) -> RepoEntry {
        serde_json::from_value(json!({ "id": id, "name": id, "path": path })).expect("repo fixture")
    }

    #[test]
    fn sidebar_keeps_repos_and_workspaces_in_daemon_order() {
        let mut model = SidebarModel::default();
        assert!(model.repos().is_empty() && model.workspaces().is_empty());
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![repo("zeta", "C:/z"), repo("alpha", "C:/a")],
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Workspaces {
                workspaces: vec![workspace("w2", &["zeta"]), workspace("w1", &["alpha"])],
            },
        );
        let repos: Vec<&str> = model.repos().iter().map(|r| r.id.as_str()).collect();
        let workspaces: Vec<&str> = model.workspaces().iter().map(|w| w.id.as_str()).collect();
        assert_eq!(repos, ["zeta", "alpha"], "not sorted by name");
        assert_eq!(workspaces, ["w2", "w1"]);
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Repos { repos: Vec::new() },
        );
        assert!(model.repos().is_empty(), "a new snapshot replaces the old");
    }

    #[test]
    fn clear_daemon_state_keeps_the_ui_state() {
        let mut model = SidebarModel::default();
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![repo("r1", "C:/r1")],
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Workspaces {
                workspaces: vec![workspace("w1", &["r1"])],
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![in_repo("s1", "r1")],
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionsReordered {
                container_id: "r1".to_owned(),
                ordered_ids: vec!["s1".to_owned()],
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Attention {
                session_id: "s1".to_owned(),
                reason: AttentionReason::AwaitingInput,
            },
        );
        model.set_focused_session(Some("s1"));
        assert!(model.set_active_tab(Some("t1")), "the UI value is set");

        model.clear_host(&crate::target::HostKey::Local);

        assert!(model.repos().is_empty(), "the old daemon's repos are gone");
        assert!(!model.repos_loaded(), "the next host's list is awaited");
        assert!(model.workspaces().is_empty(), "and its workspaces");
        assert!(model.local_sessions().is_empty(), "and its sessions");
        assert!(
            model.local.session_order.is_empty(),
            "and its session order"
        );
        assert!(model.local.attention.is_empty(), "and its attention marks");
        assert!(model.focused.is_none());
        assert_eq!(
            model.ui_state().active_tab_id.as_deref(),
            Some("t1"),
            "the layout is this PC's and stays"
        );
    }

    fn remote_host(name: &str) -> crate::target::HostKey {
        crate::target::HostKey::Remote(name.to_owned())
    }

    fn sessions_msg(ids: &[&str]) -> DaemonMessage {
        DaemonMessage::Sessions {
            sessions: ids.iter().map(|id| session(id)).collect(),
        }
    }

    fn ids<'a>(sessions: impl Iterator<Item = &'a SessionSnapshot>) -> Vec<&'a str> {
        sessions.map(|s| s.id.as_str()).collect()
    }

    #[test]
    fn a_hosts_session_list_replaces_only_its_own_slice() {
        let local = crate::target::HostKey::Local;
        let remote = remote_host("box");
        let mut model = SidebarModel::default();
        model.apply(&local, &sessions_msg(&["a1", "a2"]));
        model.apply(&remote, &sessions_msg(&["b1"]));
        model.apply(&remote, &sessions_msg(&["b2"]));
        model.apply(
            &remote,
            &DaemonMessage::SessionRemoved {
                session_id: "a1".to_owned(),
            },
        );

        assert_eq!(ids(model.local_sessions().iter()), ["a1", "a2"]);
        assert_eq!(ids(model.all_sessions()), ["a1", "a2", "b2"]);
    }

    #[test]
    fn a_hosts_repo_list_leaves_the_other_hosts_repos() {
        let remote = remote_host("box");
        let mut model = SidebarModel::default();
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![repo("r1", "C:/r1")],
            },
        );
        model.apply(
            &remote,
            &DaemonMessage::Repos {
                repos: vec![repo("r2", "C:/r2")],
            },
        );

        assert_eq!(model.repos().len(), 1, "This PC's list stays");
        assert_eq!(
            model.find_repo("r1").map(|(host, _)| host),
            Some(crate::target::HostKey::Local)
        );
        assert_eq!(model.find_repo("r2").map(|(host, _)| host), Some(remote));
        assert!(model.find_repo("r3").is_none());
    }

    #[test]
    fn a_remote_hosts_repos_are_loaded_only_once_its_list_arrives() {
        let remote = remote_host("box");
        let mut model = SidebarModel::default();
        model.apply(&remote, &sessions_msg(&["b1"]));

        assert!(
            !model.repos_loaded_of(&remote),
            "a slice made by its session list awaits its repo list"
        );
        model.apply(&remote, &DaemonMessage::Repos { repos: Vec::new() });
        assert!(
            model.repos_loaded_of(&remote),
            "an empty list is still a list that arrived"
        );
        assert!(
            !model.repos_loaded_of(&remote_host("other")),
            "a host that sent nothing has loaded nothing"
        );
    }

    #[test]
    fn find_names_the_host_that_lists_the_item() {
        let remote = remote_host("box");
        let mut model = SidebarModel::default();
        model.apply(&crate::target::HostKey::Local, &sessions_msg(&["a1"]));
        model.apply(&remote, &sessions_msg(&["b1"]));
        model.apply(
            &remote,
            &DaemonMessage::Workspaces {
                workspaces: vec![workspace("w2", &["r2"])],
            },
        );

        assert_eq!(
            model
                .find_session("a1")
                .map(|(host, s)| (host, s.id.as_str())),
            Some((crate::target::HostKey::Local, "a1"))
        );
        assert_eq!(
            model.find_session("b1").map(|(host, _)| host),
            Some(remote.clone())
        );
        assert_eq!(model.session("b1").map(|s| s.id.as_str()), Some("b1"));
        assert_eq!(
            model.find_workspace("w2").map(|(host, _)| host),
            Some(remote)
        );
        assert!(model.find_session("zz").is_none());
    }

    #[test]
    fn all_sessions_go_local_first_then_remotes_in_the_order_they_came() {
        let mut model = SidebarModel::default();
        model.apply(&remote_host("second"), &sessions_msg(&["c1"]));
        model.apply(&remote_host("third"), &sessions_msg(&["d1"]));
        model.apply(&crate::target::HostKey::Local, &sessions_msg(&["a1"]));
        model.apply(&remote_host("second"), &sessions_msg(&["c2"]));

        assert_eq!(ids(model.all_sessions()), ["a1", "c2", "d1"]);
    }

    #[test]
    fn clear_host_forgets_only_that_hosts_slice() {
        let remote = remote_host("box");
        let mut model = SidebarModel::default();
        model.apply(&crate::target::HostKey::Local, &sessions_msg(&["a1"]));
        model.apply(&remote, &sessions_msg(&["b1"]));
        model.apply(&remote_host("other"), &sessions_msg(&["c1"]));
        model.set_agents(&remote, agent_registry::descriptors());

        model.clear_host(&remote);

        assert_eq!(ids(model.all_sessions()), ["a1", "c1"]);
        assert_eq!(model.agents(&remote), [], "its agents went too");
        model.apply(&remote, &sessions_msg(&["b2"]));
        assert_eq!(
            ids(model.all_sessions()),
            ["a1", "b2", "c1"],
            "it keeps its place"
        );
    }

    #[test]
    fn each_host_keeps_its_own_agents() {
        let mut model = SidebarModel::default();
        model.set_agents(
            &crate::target::HostKey::Local,
            agent_registry::descriptors(),
        );

        assert_ne!(model.agents(&crate::target::HostKey::Local), []);
        assert_eq!(model.agents(&remote_host("box")), []);
    }

    #[test]
    fn label_agents_keeps_the_last_list_across_a_disconnect() {
        let host = remote_host("box");
        let mut model = SidebarModel::default();
        let claude = claude_descriptor();
        let test = test_descriptor();

        model.set_agents(&host, vec![claude.clone()]);
        model.set_agents(&host, Vec::new());
        assert_eq!(model.agents(&host), [], "the connection's list is empty");
        assert_eq!(
            model.label_agents(&host),
            [claude],
            "labels keep the last list"
        );

        model.set_agents(&host, vec![test.clone()]);
        assert_eq!(
            model.label_agents(&host),
            [test],
            "a new connection's list wins"
        );

        model.clear_host(&host);
        assert_eq!(model.agents(&host), [], "its agents went too");
        assert_eq!(model.label_agents(&host), [], "and the last list with them");
    }

    #[test]
    fn a_remote_hosts_container_keys_carry_its_host_key() {
        let remote = remote_host("box");
        let mut model = SidebarModel::default();
        let detached = DaemonMessage::Sessions {
            sessions: vec![in_repo("a1", "gone")],
        };
        model.apply(&crate::target::HostKey::Local, &detached);
        model.apply(
            &remote,
            &DaemonMessage::Sessions {
                sessions: vec![in_repo("b1", "gone")],
            },
        );
        model.toggle_container("box::detached");

        let containers = model.containers();
        assert_eq!(keys(&containers), ["detached", "box::detached"]);
        let folded: Vec<bool> = containers.iter().map(|c| c.collapsed).collect();
        assert_eq!(
            folded,
            [false, true],
            "each host's row folds by its own key"
        );
        assert_eq!(
            host_container_key(&crate::target::HostKey::Local, "cwd:C:/x"),
            "cwd:C:/x"
        );
        assert_eq!(host_container_key(&remote, "cwd:C:/x"), "box::cwd:C:/x");
    }

    /// A Repos-view header of `kind` for This PC's container `id`.
    fn header(kind: ContainerKind, id: &str) -> Container {
        Container {
            key: format!("{kind:?}:{id}"),
            id: id.to_owned(),
            kind,
            plain: false,
            name: id.to_owned(),
            summary: None,
            hover: None,
            path: None,
            leaves: Vec::new(),
            attention: false,
            collapsed: false,
            host: crate::target::HostKey::Local,
        }
    }

    /// Repo `r1` tinted `#38bdf8`, plain repo `r2`, workspace `w1` tinted
    /// `#f472b6`, and session `s1` in neither, which draws the app accent.
    fn tinted_model() -> SidebarModel {
        let tinted: RepoEntry = serde_json::from_value(json!({
            "id": "r1", "name": "r1", "path": "D:/r1",
            "appearance": { "accent_color": "#38bdf8" },
        }))
        .expect("repo fixture");
        let tinted_workspace: WorkspaceEntry = serde_json::from_value(json!({
            "id": "w1", "name": "w1", "member_repo_ids": ["r1"],
            "appearance": { "accent_color": "#f472b6" },
        }))
        .expect("workspace fixture");
        let local = crate::target::HostKey::Local;
        let mut model = SidebarModel::default();
        model.apply(
            &local,
            &DaemonMessage::Repos {
                repos: vec![tinted, repo("r2", "D:/r2")],
            },
        );
        model.apply(
            &local,
            &DaemonMessage::Workspaces {
                workspaces: vec![tinted_workspace],
            },
        );
        model.apply(
            &local,
            &DaemonMessage::Sessions {
                sessions: vec![session("s1")],
            },
        );
        model
    }

    #[test]
    fn a_repo_header_takes_its_own_accent_else_the_apps() {
        let model = tinted_model();
        let app = model.session_accents()["s1"];
        assert_eq!(
            model.container_accent(&header(ContainerKind::Repo, "r1")),
            Some(0x0038_bdf8)
        );
        assert_eq!(
            model.container_accent(&header(ContainerKind::Repo, "r2")),
            Some(app),
            "a repo with no accent of its own takes the app's"
        );
    }

    #[test]
    fn a_repo_with_a_header_has_that_headers_accent() {
        let model = tinted_model();
        let local = crate::target::HostKey::Local;
        let containers = model.containers();
        let header = containers
            .iter()
            .find(|c| c.kind == ContainerKind::Repo && c.id == "r2")
            .expect("r2 has a container of its own");
        let accent = model.repo_accent(&local, "r2");
        assert!(accent.is_some());
        assert_eq!(accent, model.container_accent(header));
        assert_eq!(model.repo_accent(&local, "gone"), None);
    }

    #[test]
    fn a_repo_only_a_workspace_holds_has_its_own_accent() {
        let model = tinted_model();
        assert!(
            !model
                .containers()
                .iter()
                .any(|c| c.kind == ContainerKind::Repo && c.id == "r1"),
            "w1 holds r1"
        );
        let local = crate::target::HostKey::Local;
        assert_eq!(model.repo_accent(&local, "r1"), Some(0x0038_bdf8));
    }

    #[test]
    fn the_plan_filter_reports_only_a_change() {
        let mut model = SidebarModel::default();
        let filter = PlanFilter {
            repo: Some("r1".to_owned()),
            active_only: true,
            detail_width: None,
        };
        assert!(model.set_plan_filter(filter.clone()));
        assert!(!model.set_plan_filter(filter.clone()));
        assert_eq!(model.plan_filter(), &filter);
    }

    #[test]
    fn a_workspace_header_takes_its_own_accent() {
        let model = tinted_model();
        assert_eq!(
            model.container_accent(&header(ContainerKind::Workspace, "w1")),
            Some(0x00f4_72b6)
        );
    }

    #[test]
    fn a_plain_folder_or_an_unlisted_container_has_no_header_accent() {
        let model = tinted_model();
        let plain = Container {
            plain: true,
            ..header(ContainerKind::Repo, "r2")
        };
        assert_eq!(model.container_accent(&plain), None, "a plain folder");
        assert_eq!(
            model.container_accent(&header(ContainerKind::Repo, "gone")),
            None,
            "a repo the registry does not list"
        );
        assert_eq!(
            model.container_accent(&header(ContainerKind::Workspace, "gone")),
            None,
            "a workspace the registry does not list"
        );
    }

    pub(crate) fn workspace(id: &str, members: &[&str]) -> WorkspaceEntry {
        serde_json::from_value(json!({ "id": id, "name": id, "member_repo_ids": members }))
            .expect("workspace fixture")
    }

    pub(crate) fn session(id: &str) -> SessionSnapshot {
        serde_json::from_value(json!({
            "id": id,
            "label": id,
            "kind": "single",
            "members": [],
            "status": "idle",
            "mode": "interactive",
            "started_at": "2026-01-01T00:00:00Z",
            "exit_code": null,
            "metrics": { "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "last_activity_at": null },
            "recent_actions": [],
            "agent": "claude",
        }))
        .expect("session fixture")
    }

    pub(crate) fn in_repo(id: &str, repo_id: &str) -> SessionSnapshot {
        let mut s = session(id);
        s.members = vec![SessionMember {
            repo_id: repo_id.to_owned(),
            repo_name: repo_id.to_owned(),
            branch: "main".to_owned(),
            worktree_path: String::new(),
            start_sha: None,
        }];
        s
    }

    pub(crate) fn shell(id: &str, cwd: Option<&str>, kind: SessionKind) -> SessionSnapshot {
        let mut s = session(id);
        s.mode = SessionMode::PlainShell;
        s.kind = kind;
        s.current_cwd = cwd.map(str::to_owned);
        s
    }

    struct Fixture {
        repos: Vec<RepoEntry>,
        workspaces: Vec<WorkspaceEntry>,
        sessions: Vec<SessionSnapshot>,
        container_order: Vec<ContainerRef>,
        session_order: HashMap<String, Vec<String>>,
        runs: Vec<DispatchRunSnapshot>,
        collapsed: BTreeSet<String>,
    }

    impl Fixture {
        fn new(
            repos: Vec<RepoEntry>,
            workspaces: Vec<WorkspaceEntry>,
            sessions: Vec<SessionSnapshot>,
        ) -> Self {
            Self {
                repos,
                workspaces,
                sessions,
                container_order: Vec::new(),
                session_order: HashMap::new(),
                runs: Vec::new(),
                collapsed: BTreeSet::new(),
            }
        }

        fn build(&self) -> Vec<Container> {
            build_containers(&TreeInputs {
                repos: &self.repos,
                workspaces: &self.workspaces,
                sessions: &self.sessions,
                agents: &[],
                label_agents: &[],
                container_order: &self.container_order,
                session_order: &self.session_order,
                attention: &HashSet::new(),
                unseen: &HashSet::new(),
                collapsed: &self.collapsed,
                runs: &self.runs,
                show_finished_subagents: true,
            })
        }
    }

    fn keys(containers: &[Container]) -> Vec<&str> {
        containers.iter().map(|c| c.key.as_str()).collect()
    }

    fn leaf_ids<'a>(containers: &'a [Container], key: &str) -> Vec<&'a str> {
        containers
            .iter()
            .find(|c| c.key == key)
            .map(|c| c.leaves.iter().map(|l| l.id.as_str()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn workspace_member_repo_gets_no_container() {
        let tree = Fixture::new(
            vec![repo("r1", "D:\\src\\r1"), repo("r2", "D:\\src\\r2")],
            vec![workspace("w1", &["r1"])],
            vec![],
        )
        .build();
        assert_eq!(keys(&tree), ["ws:w1", "repo:r2"]);
    }

    #[test]
    fn a_plain_folder_repo_is_tagged_dir() {
        let mut plain = repo("r3", "D:\\src\\r3");
        plain.is_git = false;
        let tree = Fixture::new(vec![repo("r1", "D:\\src\\r1"), plain], vec![], vec![]).build();
        let tag = |key: &str| {
            tree.iter()
                .find(|c| c.key == key)
                .map(|c| (c.kind, c.tag()))
        };
        assert_eq!(tag("repo:r1"), Some((ContainerKind::Repo, "REPO")));
        assert_eq!(
            tag("repo:r3"),
            Some((ContainerKind::Repo, "DIR")),
            "a plain folder keeps the repo kind but reads DIR"
        );
    }

    #[test]
    fn plain_shell_in_repo_cwd_lands_in_repo() {
        let tree = Fixture::new(
            vec![repo("r1", "D:\\src\\r1")],
            vec![],
            vec![shell(
                "s",
                Some("D:\\src\\r1\\sub"),
                SessionKind::Standalone,
            )],
        )
        .build();
        assert_eq!(keys(&tree), ["repo:r1"]);
        assert_eq!(leaf_ids(&tree, "repo:r1"), ["s"]);
    }

    #[test]
    fn plain_shell_in_member_repo_cwd_lands_in_workspace() {
        let tree = Fixture::new(
            vec![repo("r1", "D:\\src\\r1")],
            vec![workspace("w1", &["r1"])],
            vec![shell("s", Some("D:\\src\\r1"), SessionKind::Single)],
        )
        .build();
        assert_eq!(leaf_ids(&tree, "ws:w1"), ["s"]);
    }

    #[test]
    fn longest_repo_prefix_wins() {
        let repos = [repo("outer", "D:\\src"), repo("inner", "D:\\src\\inner")];
        let home = find_container_for_cwd("D:\\src\\inner\\x", &repos, &[], &HashSet::new());
        assert_eq!(home, CwdHome::Repo("inner".to_owned()));
        let sibling = find_container_for_cwd("D:\\src\\innerx", &repos, &[], &HashSet::new());
        assert_eq!(sibling, CwdHome::Repo("outer".to_owned()));
    }

    #[test]
    fn cwd_match_ignores_case_and_separator_style() {
        let repos = [repo("r1", "D:\\Src\\R1")];
        let home = find_container_for_cwd("d:/src/r1/deep", &repos, &[], &HashSet::new());
        assert_eq!(home, CwdHome::Repo("r1".to_owned()));
    }

    #[test]
    fn unmatched_standalone_shell_gets_sh() {
        let tree = Fixture::new(
            vec![repo("r1", "D:\\src\\r1")],
            vec![],
            vec![shell("s", Some("C:\\elsewhere"), SessionKind::Standalone)],
        )
        .build();
        let sh = tree.iter().find(|c| c.key == "standalone:s").expect("SH");
        assert_eq!(sh.kind, ContainerKind::Shell);
        assert_eq!(sh.name, "elsewhere");
    }

    #[test]
    fn standalone_session_without_cwd_gets_sh() {
        let tree = Fixture::new(
            vec![],
            vec![],
            vec![shell("s", None, SessionKind::Standalone)],
        )
        .build();
        assert_eq!(keys(&tree), ["standalone:s"]);
    }

    #[test]
    fn unmatched_non_standalone_shell_gets_dir() {
        let tree = Fixture::new(
            vec![],
            vec![],
            vec![shell("s", Some("C:/elsewhere/proj/"), SessionKind::Single)],
        )
        .build();
        let dir = tree.first().expect("DIR");
        assert_eq!(dir.key, "cwd:C:\\elsewhere\\proj");
        assert_eq!(dir.kind, ContainerKind::Dir);
        assert_eq!(dir.name, "proj");
        assert_eq!(dir.id, "C:\\elsewhere\\proj");
    }

    #[test]
    fn dir_container_banner_path_is_its_normalized_id() {
        let tree = Fixture::new(
            vec![],
            vec![],
            vec![shell("s", Some("C:/elsewhere/proj/"), SessionKind::Single)],
        )
        .build();
        let dir = tree.first().expect("DIR");
        assert_eq!(dir.kind, ContainerKind::Dir);
        assert_eq!(dir.path.as_deref(), Some("C:\\elsewhere\\proj"));
    }

    #[test]
    fn shell_container_banner_path_is_its_session_cwd() {
        let tree = Fixture::new(
            vec![],
            vec![],
            vec![shell("s", Some("C:\\elsewhere"), SessionKind::Standalone)],
        )
        .build();
        let sh = tree.first().expect("SH");
        assert_eq!(sh.kind, ContainerKind::Shell);
        assert_eq!(sh.path.as_deref(), Some("C:\\elsewhere"));

        let forward = Fixture::new(
            vec![],
            vec![],
            vec![shell(
                "s",
                Some("C:/elsewhere/proj"),
                SessionKind::Standalone,
            )],
        )
        .build();
        assert_eq!(
            forward.first().expect("SH").path.as_deref(),
            Some("C:\\elsewhere\\proj"),
            "a forward-slash cwd is normalized like a DIR's id"
        );
    }

    #[test]
    fn shell_container_without_a_cwd_has_no_banner_path() {
        let tree = Fixture::new(
            vec![],
            vec![],
            vec![shell("s", None, SessionKind::Standalone)],
        )
        .build();
        assert_eq!(tree.first().expect("SH").path, None);
    }

    #[test]
    fn repo_workspace_and_tab_containers_have_no_banner_path() {
        let tree = Fixture::new(
            vec![repo("r1", "D:\\src\\r1")],
            vec![workspace("w1", &[])],
            vec![],
        )
        .build();
        assert_eq!(keys(&tree), ["ws:w1", "repo:r1"]);
        assert!(tree.iter().all(|c| c.path.is_none()));

        let tabs = [tab("t1", &pane("p1", Some("s1")))];
        let tab_tree = build_tab_containers(
            &tabs,
            &[TabHost {
                host: &HostKey::Local,
                sessions: &[session("s1")],
                runs: &[],
                label_agents: &[],
                rollups: TabRollups {
                    session_order: &HashMap::new(),
                    attention: &HashSet::new(),
                    unseen: &HashSet::new(),
                },
            }],
            &BTreeSet::new(),
            true,
        );
        let tab_container = tab_tree.first().expect("TAB");
        assert_eq!(tab_container.kind, ContainerKind::Tab);
        assert_eq!(tab_container.path, None);
    }

    #[test]
    fn unregistered_workspace_goes_to_detached() {
        let mut s = session("s");
        s.kind = SessionKind::Workspace;
        s.workspace_id = Some("gone".to_owned());
        let tree = Fixture::new(vec![], vec![workspace("w1", &[])], vec![s]).build();
        assert_eq!(keys(&tree), ["ws:w1", "detached"]);
        assert_eq!(leaf_ids(&tree, "detached"), ["s"]);
    }

    #[test]
    fn registered_workspace_session_lands_in_workspace() {
        let mut s = session("s");
        s.workspace_id = Some("w1".to_owned());
        let tree = Fixture::new(vec![], vec![workspace("w1", &[])], vec![s]).build();
        assert_eq!(leaf_ids(&tree, "ws:w1"), ["s"]);
    }

    #[test]
    fn unregistered_repo_goes_to_detached() {
        let tree = Fixture::new(
            vec![repo("r1", "D:\\r1")],
            vec![],
            vec![in_repo("a", "r1"), in_repo("b", "gone")],
        )
        .build();
        assert_eq!(leaf_ids(&tree, "repo:r1"), ["a"]);
        assert_eq!(leaf_ids(&tree, "detached"), ["b"]);
    }

    #[test]
    fn session_of_workspace_member_repo_goes_to_detached() {
        let tree = Fixture::new(
            vec![repo("r1", "D:\\r1")],
            vec![workspace("w1", &["r1"])],
            vec![in_repo("a", "r1")],
        )
        .build();
        assert_eq!(leaf_ids(&tree, "detached"), ["a"]);
    }

    #[test]
    fn sessions_sort_by_label_then_manual_order() {
        let mut beta = in_repo("b", "r1");
        beta.label = "beta".to_owned();
        let mut alpha = in_repo("a", "r1");
        alpha.label = "Alpha".to_owned();
        let mut gamma = in_repo("g", "r1");
        gamma.label = "gamma".to_owned();
        let mut fixture =
            Fixture::new(vec![repo("r1", "D:\\r1")], vec![], vec![beta, alpha, gamma]);
        assert_eq!(leaf_ids(&fixture.build(), "repo:r1"), ["a", "b", "g"]);
        fixture
            .session_order
            .insert("r1".to_owned(), vec!["g".to_owned(), "stale".to_owned()]);
        assert_eq!(leaf_ids(&fixture.build(), "repo:r1"), ["g", "a", "b"]);
    }

    #[test]
    fn default_container_order_is_workspaces_then_repos_alphabetically() {
        let tree = Fixture::new(
            vec![repo("rb", "D:\\rb"), repo("Ra", "D:\\ra")],
            vec![workspace("wz", &[]), workspace("wa", &[])],
            vec![],
        )
        .build();
        assert_eq!(keys(&tree), ["ws:wa", "ws:wz", "repo:Ra", "repo:rb"]);
    }

    #[test]
    fn manual_container_order_then_unlisted_appended() {
        let mut fixture = Fixture::new(
            vec![repo("ra", "D:\\ra"), repo("rb", "D:\\rb")],
            vec![workspace("wz", &[])],
            vec![],
        );
        fixture.container_order = vec![
            ContainerRef::Repo("rb".to_owned()),
            ContainerRef::Workspace("wz".to_owned()),
            ContainerRef::Repo("rb".to_owned()),
            ContainerRef::Repo("gone".to_owned()),
        ];
        assert_eq!(keys(&fixture.build()), ["repo:rb", "ws:wz", "repo:ra"]);
    }

    #[test]
    fn sh_then_dir_then_detached_come_last() {
        let tree = Fixture::new(
            vec![repo("r1", "D:\\r1")],
            vec![],
            vec![
                in_repo("gone", "missing"),
                shell("d1", Some("C:\\z\\bbb"), SessionKind::Single),
                shell("d2", Some("C:\\a\\ccc"), SessionKind::Single),
                shell("d3", Some("C:\\m\\aaa"), SessionKind::Single),
                shell("sz", Some("C:\\x\\zed"), SessionKind::Standalone),
                shell("sa", Some("C:\\x\\abc"), SessionKind::Standalone),
                in_repo("a", "r1"),
            ],
        )
        .build();
        assert_eq!(
            keys(&tree),
            [
                "repo:r1",
                "standalone:sa",
                "standalone:sz",
                "cwd:C:\\m\\aaa",
                "cwd:C:\\z\\bbb",
                "cwd:C:\\a\\ccc",
                "detached",
            ]
        );
    }

    #[test]
    fn detached_is_omitted_when_empty() {
        let tree =
            Fixture::new(vec![repo("r1", "D:\\r1")], vec![], vec![in_repo("a", "r1")]).build();
        assert!(tree.iter().all(|c| c.kind != ContainerKind::Detached));
    }

    #[test]
    fn label_prefers_user_label() {
        let mut s = shell("id", Some("C:\\work\\proj"), SessionKind::Single);
        s.user_label = Some("  mine  ".to_owned());
        assert_eq!(display_label(&s, &[]), "mine");
    }

    #[test]
    fn label_uses_cwd_leaf_for_plain_shell_only() {
        let mut s = shell("id", Some("C:\\work\\proj\\"), SessionKind::Single);
        s.terminal_title = Some("vim".to_owned());
        assert_eq!(display_label(&s, &[]), "proj");
        let mut agent = session("id");
        agent.current_cwd = Some("C:\\work\\proj".to_owned());
        assert_eq!(display_label(&agent, &[]), "id");
    }

    #[test]
    fn label_uses_terminal_title_when_not_noisy() {
        let mut s = session("id");
        s.terminal_title = Some("Fixing the bug".to_owned());
        assert_eq!(display_label(&s, &[]), "Fixing the bug");
    }

    #[test]
    fn label_skips_noisy_shell_titles() {
        for title in [
            "C:\\WINDOWS\\system32\\cmd.exe",
            "/usr/bin/bash",
            "pwsh",
            "Administrator: Windows PowerShell",
            "windows powershell",
            "zsh",
        ] {
            let mut s = session("id");
            s.label = "fallback".to_owned();
            s.terminal_title = Some(title.to_owned());
            assert_eq!(display_label(&s, &[]), "fallback", "title {title}");
        }
    }

    #[test]
    fn label_falls_back_to_session_label() {
        let mut s = session("id");
        s.label = "repo · main".to_owned();
        assert_eq!(display_label(&s, &[]), "repo · main");
    }

    #[test]
    fn label_falls_back_to_runtime_then_id() {
        let mut s = shell("id", None, SessionKind::Standalone);
        s.label = "   ".to_owned();
        s.program_name = Some("pwsh".to_owned());
        assert_eq!(display_label(&s, &[]), "pwsh");
        s.program_name = None;
        assert_eq!(display_label(&s, &[]), "id");
    }

    #[test]
    fn display_label_falls_back_to_the_descriptor_tag() {
        let mut s = session("id");
        s.agent = Some(AgentId("test-agent".to_owned()));
        s.label = String::new();
        s.user_label = None;
        s.terminal_title = None;
        s.program_name = None;
        assert_eq!(
            display_label(&s, &[test_descriptor()]),
            "test",
            "the descriptor's tag, not the agent's id"
        );
        assert_eq!(label_tooltip(&s, &[test_descriptor()]), "test");
        assert_eq!(
            display_label(&s, &[]),
            "test-agent",
            "no descriptor at hand: the agent id"
        );
    }

    #[test]
    fn tooltip_is_the_label_alone_when_nothing_differs() {
        assert_eq!(label_tooltip(&session("id"), &[]), "id");
    }

    #[test]
    fn tooltip_names_the_session_label_when_it_differs() {
        let mut s = session("id");
        s.user_label = Some("mine".to_owned());
        s.label = "repo · main".to_owned();
        assert_eq!(label_tooltip(&s, &[]), "mine\nSession: repo · main");
    }

    #[test]
    fn tooltip_names_the_terminal_title_when_it_differs() {
        let mut s = session("id");
        s.label = "repo · main".to_owned();
        s.terminal_title = Some("pwsh".to_owned());
        assert_eq!(label_tooltip(&s, &[]), "repo · main\nTerminal title: pwsh");
        s.terminal_title = Some("Building".to_owned());
        assert_eq!(
            label_tooltip(&s, &[]),
            "Building\nSession: repo · main",
            "a title that is the label is not repeated"
        );
    }

    #[test]
    fn tooltip_ends_with_the_cwd() {
        let mut s = shell("id", Some("D:/src/app"), SessionKind::Standalone);
        s.terminal_title = Some("vim".to_owned());
        assert_eq!(
            label_tooltip(&s, &[]),
            "app\nSession: id\nTerminal title: vim\nCwd: D:/src/app"
        );
    }

    /// A Claude session labelled `repo · main` whose terminal title is `title`.
    fn titled(title: &str) -> SessionSnapshot {
        let mut s = session("id");
        s.label = "repo · main".to_owned();
        s.terminal_title = Some(title.to_owned());
        s
    }

    #[test]
    fn label_strips_the_agents_title_glyph() {
        let agents = [claude_descriptor()];
        for (title, name) in [
            ("◑ main.rs greet function", "main.rs greet function"),
            ("⠋ Fixing", "Fixing"),
            ("✳  Two spaces\tand a tab", "Two spaces\tand a tab"),
            ("  ◐\tLeading blanks  ", "Leading blanks"),
        ] {
            assert_eq!(
                display_label(&titled(title), &agents),
                name,
                "title {title:?}"
            );
        }
    }

    #[test]
    fn label_strips_every_glyph_in_the_descriptor_ranges() {
        let descriptor = claude_descriptor();
        let ends = descriptor
            .title
            .glyphs
            .iter()
            .flat_map(|range| [range.first, range.last]);
        let agents = [descriptor.clone()];
        for glyph in ends.chain(['◐', '◒', '⡀']) {
            let title = format!("{glyph} Fixing");
            assert_eq!(
                display_label(&titled(&title), &agents),
                "Fixing",
                "title {title:?}"
            );
            assert_eq!(
                display_label(&titled(&glyph.to_string()), &agents),
                "repo · main",
                "a glyph alone names nothing: {glyph:?}"
            );
        }
    }

    #[test]
    fn label_falls_through_when_the_title_is_only_the_placeholder() {
        let agents = [claude_descriptor()];
        for title in [
            "✳ Claude Code",
            "◐ Claude Code",
            "Claude Code",
            "  ✳   Claude Code  ",
        ] {
            assert_eq!(
                display_label(&titled(title), &agents),
                "repo · main",
                "title {title:?}"
            );
        }
        let mut unlabelled = titled("✳ Claude Code");
        unlabelled.label = String::new();
        assert_eq!(
            display_label(&unlabelled, &agents),
            "claude",
            "then the runtime tag"
        );
        for (title, name) in [
            ("✳ Claude Code rocks", "Claude Code rocks"),
            ("✳ claude code", "claude code"),
        ] {
            assert_eq!(
                display_label(&titled(title), &agents),
                name,
                "title {title:?}"
            );
        }
    }

    #[test]
    fn label_keeps_a_glyph_lead_title_for_an_agent_without_title_rules() {
        let mut s = titled("✳ Claude Code");
        s.agent = Some(AgentId("test-agent".to_owned()));
        assert_eq!(display_label(&s, &[test_descriptor()]), "✳ Claude Code");
        let unknown = titled("◑ Fixing");
        assert_eq!(
            display_label(&unknown, &[]),
            "◑ Fixing",
            "no descriptor at hand"
        );
        let mut no_agent = titled("◑ Fixing");
        no_agent.agent = None;
        assert_eq!(display_label(&no_agent, &[claude_descriptor()]), "◑ Fixing");
    }

    #[test]
    fn label_does_not_strip_a_glyph_without_the_following_space() {
        let agents = [claude_descriptor()];
        for title in ["✳x", "◑main.rs", "⠋-Fixing"] {
            assert_eq!(
                display_label(&titled(title), &agents),
                title,
                "title {title:?}"
            );
        }
    }

    #[test]
    fn label_keeps_the_label_after_the_agent_exits_into_the_shell() {
        let agents = [claude_descriptor()];
        let mut s = session("id");
        s.label = "nu-hosted".to_owned();
        s.terminal_title = Some("C:\\Program Files\\nu\\nu.exe".to_owned());
        s.program_name = Some("nu".to_owned());
        assert_eq!(
            display_label(&s, &agents),
            "nu-hosted",
            "the title is the shell's own once the agent is gone"
        );
        assert_eq!(
            label_tooltip(&s, &agents),
            "nu-hosted\nTerminal title: C:\\Program Files\\nu\\nu.exe",
            "the hover still lists the title"
        );
        s.program_name = Some(agents[0].tag.clone());
        assert_eq!(
            display_label(&s, &agents),
            "C:\\Program Files\\nu\\nu.exe",
            "while the agent is up its title still names the session"
        );
    }

    #[test]
    fn a_leaf_knows_whether_its_agent_is_up() {
        let agents = [claude_descriptor()];
        let mut s = session("id");
        let listed = leaf(&s, &HashSet::new(), &HashSet::new(), false, &agents);
        assert!(listed.agent_up, "no known program: the agent is up");
        s.program_name = Some("nu".to_owned());
        let listed = leaf(&s, &HashSet::new(), &HashSet::new(), false, &agents);
        assert!(!listed.agent_up, "the shell around the agent is up");
    }

    #[test]
    fn a_user_named_shell_reads_its_label_in_the_row_and_the_group() {
        let mut login = shell("run-7", Some("C:\\login\\run-7"), SessionKind::Standalone);
        login.user_label = Some("Log in a new account".to_owned());
        assert_eq!(display_label(&login, &[]), "Log in a new account");
        let tree = Fixture::new(vec![], vec![], vec![login]).build();
        let group = tree.first().expect("the shell's group");
        assert_eq!(group.kind, ContainerKind::Shell);
        assert_eq!(group.name, "Log in a new account", "the group header");
        assert_eq!(group.leaves[0].label, "Log in a new account", "the row");
    }

    #[test]
    fn tooltip_leaves_out_a_placeholder_title() {
        let agents = [claude_descriptor()];
        assert_eq!(
            label_tooltip(&titled("✳ Claude Code"), &agents),
            "repo · main"
        );
        assert_eq!(
            label_tooltip(&titled("◑ Fixing"), &agents),
            "Fixing\nSession: repo · main",
            "the stripped title is the name, so it is not repeated"
        );
        let mut named = titled("◑ Fixing");
        named.user_label = Some("mine".to_owned());
        assert_eq!(
            label_tooltip(&named, &agents),
            "mine\nSession: repo · main\nTerminal title: Fixing"
        );
    }

    /// The chip the daemon evaluates for a `DeepSeek` Claude session.
    fn deepseek_chip() -> SessionChip {
        SessionChip {
            text: "DeepSeek".to_owned(),
            tip: Some("Runs on DeepSeek".to_owned()),
        }
    }

    #[test]
    fn a_leaf_shows_the_snapshots_agent_chips() {
        let mut s = session("id");
        s.agent_chips = vec![deepseek_chip()];
        let listed = leaf(&s, &HashSet::new(), &HashSet::new(), false, &[]);
        assert_eq!(listed.chips, [deepseek_chip()]);
        assert_eq!(listed.tooltip, "id\nRuns on DeepSeek");
        assert_eq!(
            label_tooltip(&s, &[]),
            "id",
            "the pane header says it in its chip, not in the title tip"
        );

        let sh = shell("sh", Some("D:/src/app"), SessionKind::Standalone);
        let listed = leaf(&sh, &HashSet::new(), &HashSet::new(), false, &[]);
        assert_eq!(listed.chips, [], "a shell shows none");
    }

    #[test]
    fn an_anthropic_claude_leaf_has_no_provider() {
        let s = session("id");
        assert_eq!(s.agent_chips, []);
        let listed = leaf(&s, &HashSet::new(), &HashSet::new(), false, &[]);
        assert_eq!(listed.chips, []);
        assert_eq!(listed.tooltip, "id", "no line is added");
        assert_eq!(leaf_tooltip(&s, &[]), label_tooltip(&s, &[]));
    }

    #[test]
    fn a_chip_without_a_tip_hovers_as_its_text() {
        let mut s = session("id");
        s.agent_chips = vec![SessionChip {
            text: "mistral".to_owned(),
            tip: None,
        }];
        let listed = leaf(&s, &HashSet::new(), &HashSet::new(), false, &[]);
        assert_eq!(listed.tooltip, "id\nmistral");
    }

    #[test]
    fn only_pty_sessions_can_attach() {
        assert!(can_attach(&session("interactive")));
        assert!(can_attach(&shell("shell", None, SessionKind::Standalone)));
        let mut headless = session("headless");
        headless.mode = SessionMode::Headless;
        assert!(!can_attach(&headless));
        let mut stopped = session("stopped");
        stopped.status = SessionStatus::Stopped;
        assert!(can_attach(&stopped));
    }

    #[test]
    fn runtime_tag_is_agent_or_program() {
        let mut agent = session("a");
        agent.agent = Some(protocol::AgentId("claude".to_owned()));
        agent.program_name = Some("node".to_owned());
        assert_eq!(runtime_label(&agent, &[]).as_deref(), Some("node"));
        let mut sh = shell("s", None, SessionKind::Standalone);
        assert_eq!(runtime_label(&sh, &[]), None);
        sh.program_name = Some("pwsh".to_owned());
        assert_eq!(runtime_label(&sh, &[]).as_deref(), Some("pwsh"));
    }

    #[test]
    fn runtime_label_follows_program_name_for_an_agent_session() {
        let mut agent = session("a");
        agent.agent = Some(protocol::AgentId("claude".to_owned()));
        agent.program_name = Some("pwsh".to_owned());
        assert_eq!(
            runtime_label(&agent, &[claude_descriptor()]).as_deref(),
            Some("pwsh"),
            "the shell Claude left behind"
        );
        agent.program_name = None;
        assert_eq!(
            runtime_label(&agent, &[claude_descriptor()]).as_deref(),
            Some("claude"),
            "no known program: the agent"
        );
        let mut sh = shell("s", None, SessionKind::Standalone);
        sh.program_name = Some("pwsh".to_owned());
        assert_eq!(runtime_label(&sh, &[]).as_deref(), Some("pwsh"));
        let programless = shell("s2", None, SessionKind::Standalone);
        assert_eq!(
            runtime_label(&programless, &[]),
            None,
            "a shell with no program"
        );
    }

    #[test]
    fn runtime_label_falls_back_to_the_descriptor_tag() {
        let mut agent = session("a");
        agent.agent = Some(AgentId("test-agent".to_owned()));
        assert_eq!(
            runtime_label(&agent, &[test_descriptor()]).as_deref(),
            Some("test"),
            "the descriptor's tag names the runtime"
        );
        assert_eq!(
            runtime_label(&agent, &[]).as_deref(),
            Some("test-agent"),
            "no descriptor at hand: the agent id"
        );
    }

    #[test]
    fn icon_follows_the_agent_only_while_it_is_up() {
        const SVG: &str = "<svg viewBox=\"0 0 16 16\"></svg>";
        let mut agent = session("a");
        agent.agent = Some(AgentId("test-agent".to_owned()));
        let mut iconed = test_descriptor();
        iconed.icon = Some(SVG.to_owned());
        let agents = [iconed];
        let listed = leaf(&agent, &HashSet::new(), &HashSet::new(), false, &agents);
        assert_eq!(listed.runtime.as_deref(), Some("test"), "the tag names it");
        assert_eq!(
            listed.icon,
            Some(RuntimeIcon::Agent(SVG.into())),
            "the agent up wears its descriptor's icon"
        );
        agent.program_name = Some("pwsh".to_owned());
        let listed = leaf(&agent, &HashSet::new(), &HashSet::new(), false, &agents);
        assert_eq!(listed.runtime.as_deref(), Some("pwsh"));
        assert_eq!(
            listed.icon,
            Some(RuntimeIcon::Pwsh),
            "the shell around the agent wears the shell's icon"
        );
    }

    fn model_with(sessions: Vec<SessionSnapshot>) -> SidebarModel {
        let mut model = SidebarModel::new(UiState::default());
        model.set_agents(&crate::target::HostKey::Local, vec![claude_descriptor()]);
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![repo("r1", "D:\\r1")],
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions { sessions },
        );
        model
    }

    fn attention_of(model: &SidebarModel, id: &str) -> bool {
        model
            .containers()
            .iter()
            .flat_map(|c| c.leaves.iter())
            .find(|l| l.id == id)
            .is_some_and(|l| l.attention)
    }

    fn flag(model: &mut SidebarModel, id: &str) {
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Attention {
                session_id: id.to_owned(),
                reason: AttentionReason::AwaitingInput,
            },
        );
    }

    #[test]
    fn attention_message_flags_the_session() {
        let mut model = model_with(vec![in_repo("a", "r1")]);
        assert!(!attention_of(&model, "a"));
        flag(&mut model, "a");
        assert!(attention_of(&model, "a"));
    }

    #[test]
    fn calm_status_update_clears_attention() {
        for (status, cleared) in [
            (SessionStatus::Working, true),
            (SessionStatus::Idle, true),
            (SessionStatus::Spawning, true),
            (SessionStatus::AwaitingInput, false),
            (SessionStatus::Stopped, false),
            (SessionStatus::Error, false),
        ] {
            let mut model = model_with(vec![in_repo("a", "r1")]);
            flag(&mut model, "a");
            let mut updated = in_repo("a", "r1");
            updated.status = status;
            model.apply(
                &crate::target::HostKey::Local,
                &DaemonMessage::SessionUpdated {
                    session: updated,
                    request_id: None,
                },
            );
            assert_eq!(attention_of(&model, "a"), !cleared, "status {status:?}");
        }
    }

    fn excluded_in_repo(id: &str) -> SessionSnapshot {
        let mut s = in_repo(id, "r1");
        s.busy_excluded = true;
        s
    }

    #[test]
    fn an_excluded_session_leaf_has_no_attention_highlight() {
        let mut model = model_with(vec![excluded_in_repo("a")]);
        flag(&mut model, "a");
        let leaf = model
            .containers()
            .into_iter()
            .flat_map(|c| c.leaves)
            .find(|l| l.id == "a")
            .expect("a is listed");
        assert!(leaf.busy_excluded, "the leaf carries the flag");
        assert!(leaf.attention, "the raw attention stays for Needs You");
        assert!(!leaf.shows_attention(), "no `!` on an excluded leaf");
    }

    #[test]
    fn an_excluded_leaf_does_not_roll_attention_up_to_its_container() {
        let mut model = model_with(vec![excluded_in_repo("a"), in_repo("b", "r1")]);
        flag(&mut model, "a");
        let rolled = |m: &SidebarModel| m.containers().first().is_some_and(|c| c.attention);
        assert!(!rolled(&model), "the excluded leaf's attention stays put");
        flag(&mut model, "b");
        assert!(rolled(&model), "a counted leaf still rolls up");

        let mut excluded = session("s1");
        excluded.busy_excluded = true;
        let tabs = [tab("t1", &pane("p1", Some("s1")))];
        let attention: HashSet<String> = ["s1".to_owned()].into();
        let tree = build_tab_containers(
            &tabs,
            &[TabHost {
                host: &HostKey::Local,
                sessions: &[excluded],
                runs: &[],
                label_agents: &[],
                rollups: TabRollups {
                    session_order: &HashMap::new(),
                    attention: &attention,
                    unseen: &HashSet::new(),
                },
            }],
            &BTreeSet::new(),
            true,
        );
        assert!(
            tree.iter().all(|c| !c.attention),
            "the tab container skips it too"
        );
    }

    #[test]
    fn leaf_click_clears_attention() {
        let mut model = model_with(vec![in_repo("a", "r1")]);
        flag(&mut model, "a");
        model.clear_attention("a");
        assert!(!attention_of(&model, "a"));
    }

    fn unseen_of(model: &SidebarModel, id: &str) -> bool {
        model
            .containers()
            .iter()
            .flat_map(|c| c.leaves.iter())
            .find(|l| l.id == id)
            .is_some_and(|l| l.unseen)
    }

    fn set_status(model: &mut SidebarModel, session: &SessionSnapshot, status: SessionStatus) {
        let mut updated = session.clone();
        updated.status = status;
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionUpdated {
                session: updated,
                request_id: None,
            },
        );
    }

    /// `session` works, then its turn ends.
    fn finish_turn(model: &mut SidebarModel, session: &SessionSnapshot) {
        set_status(model, session, SessionStatus::Working);
        set_status(model, session, SessionStatus::Idle);
    }

    #[test]
    fn background_agent_turn_ending_is_unseen() {
        for mode in [SessionMode::Interactive, SessionMode::Headless] {
            let mut a = in_repo("a", "r1");
            a.mode = mode;
            let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
            model.set_focused_session(Some("b"));
            finish_turn(&mut model, &a);
            assert!(unseen_of(&model, "a"), "{mode:?}");
            assert!(!unseen_of(&model, "b"), "{mode:?}: b never worked");
        }
    }

    /// `session` goes idle, with `background` work still running or not.
    fn set_idle(model: &mut SidebarModel, session: &SessionSnapshot, background: bool) {
        let mut updated = session.clone();
        updated.status = SessionStatus::Idle;
        updated.background = background;
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionUpdated {
                session: updated,
                request_id: None,
            },
        );
    }

    fn leaf_background(model: &SidebarModel, id: &str) -> Option<bool> {
        model
            .containers()
            .iter()
            .flat_map(|c| c.leaves.iter())
            .find(|l| l.id == id)
            .map(|l| l.background)
    }

    #[test]
    fn a_turn_ending_with_background_is_not_unseen() {
        let a = in_repo("a", "r1");
        let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
        model.set_focused_session(Some("b"));
        set_status(&mut model, &a, SessionStatus::Working);
        set_idle(&mut model, &a, true);
        assert!(!model.is_unseen("a"), "the turn's work is still running");
        assert_eq!(leaf_background(&model, "a"), Some(true));
    }

    #[test]
    fn background_ending_marks_the_session_unseen() {
        let a = in_repo("a", "r1");
        let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
        model.set_focused_session(Some("b"));
        set_status(&mut model, &a, SessionStatus::Working);
        set_idle(&mut model, &a, true);
        set_idle(&mut model, &a, false);
        assert!(model.is_unseen("a"), "the background work ended the turn");
        assert_eq!(leaf_background(&model, "a"), Some(false));

        let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
        model.set_focused_session(Some("a"));
        set_status(&mut model, &a, SessionStatus::Working);
        set_idle(&mut model, &a, true);
        set_idle(&mut model, &a, false);
        assert!(!model.is_unseen("a"), "it ended in the focused pane");
    }

    #[test]
    fn turn_ending_across_a_relist_is_unseen() {
        let a = in_repo("a", "r1");
        let mut model = model_with(vec![a.clone()]);
        set_status(&mut model, &a, SessionStatus::Working);
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![a.clone()],
            },
        );
        assert!(unseen_of(&model, "a"));
    }

    #[test]
    fn shell_turn_is_never_unseen() {
        let sh = shell("s", Some("D:\\r1"), SessionKind::Standalone);
        let mut model = model_with(vec![sh.clone()]);
        finish_turn(&mut model, &sh);
        assert!(!model.is_unseen("s"));
    }

    #[test]
    fn a_turn_ending_after_the_agent_exited_is_not_unseen() {
        let mut a = in_repo("a", "r1");
        a.program_name = Some("nu".to_owned());
        let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
        model.set_focused_session(Some("b"));
        finish_turn(&mut model, &a);
        assert!(!unseen_of(&model, "a"), "its agent had left the shell");
    }

    #[test]
    fn an_agent_exiting_drops_its_unseen_mark() {
        let a = in_repo("a", "r1");
        let mut model = model_with(vec![a.clone(), in_repo("b", "r1")]);
        model.set_focused_session(Some("b"));
        finish_turn(&mut model, &a);
        assert!(
            unseen_of(&model, "a"),
            "precondition: the turn ended unseen"
        );
        let mut exited = a.clone();
        exited.program_name = Some("nu".to_owned());
        set_status(&mut model, &exited, SessionStatus::Idle);
        assert!(!unseen_of(&model, "a"), "the agent is gone, nothing waits");
    }

    /// Session `id` of the Claude agent with `program` as the daemon's
    /// program name.
    fn running(id: &str, program: Option<&str>) -> SessionSnapshot {
        let mut s = session(id);
        s.program_name = program.map(str::to_owned);
        s
    }

    #[test]
    fn an_agent_running_its_tag_is_up_and_not_exited() {
        let agents = [claude_descriptor()];
        let s = running("a", Some(agents[0].tag.as_str()));
        assert!(agent_is_up(&s, &agents));
        assert!(!agent_exited(&s, &agents));
    }

    #[test]
    fn an_agent_whose_shell_runs_again_is_not_up_and_exited() {
        let agents = [claude_descriptor()];
        let s = running("a", Some("nu"));
        assert!(!agent_is_up(&s, &agents));
        assert!(agent_exited(&s, &agents));
    }

    #[test]
    fn an_agent_missing_from_the_list_is_up_and_not_exited() {
        let agents = [test_descriptor()];
        let s = running("a", Some("nu"));
        assert!(agent_is_up(&s, &agents), "nothing says the agent ended");
        assert!(!agent_exited(&s, &agents));
    }

    #[test]
    fn an_agent_with_an_empty_list_is_up_and_not_exited() {
        let s = running("a", Some("nu"));
        assert!(agent_is_up(&s, &[]), "nothing says the agent ended");
        assert!(!agent_exited(&s, &[]));
    }

    #[test]
    fn an_interactive_session_with_no_agent_reads_as_a_shell() {
        let mut s = running("a", Some("nu"));
        s.agent = None;
        for agents in [vec![], vec![claude_descriptor()]] {
            assert!(!agent_is_up(&s, &agents), "no agent to be up");
            assert!(!agent_exited(&s, &agents), "no agent to exit");
        }
    }

    #[test]
    fn the_agent_up_cache_follows_agents_arriving_after_sessions() {
        let host = crate::target::HostKey::Local;
        let shell = running("a", Some("nu"));
        let live = running("b", None);
        let mut model = SidebarModel::new(UiState::default());
        model.apply(
            &host,
            &DaemonMessage::Sessions {
                sessions: vec![shell.clone(), live.clone()],
            },
        );
        for s in [&shell, &live] {
            assert_eq!(
                model.session_agent_up(s),
                agent_is_up(s, &[]),
                "{}: no list yet",
                s.id
            );
        }
        model.set_agents(&host, vec![claude_descriptor()]);
        let agents = [claude_descriptor()];
        for s in [&shell, &live] {
            assert_eq!(
                model.session_agent_up(s),
                agent_is_up(s, &agents),
                "{}: the list arrived",
                s.id
            );
        }
        assert!(!model.session_agent_up(&shell), "the shell runs again");
        assert!(model.session_agent_up(&live), "the agent runs");
    }

    #[test]
    fn a_session_update_refreshes_the_agent_up_cache() {
        let a = running("a", None);
        let mut model = model_with(vec![a.clone()]);
        assert!(model.session_agent_up(&a), "precondition: the agent runs");
        let exited = running("a", Some("nu"));
        set_status(&mut model, &exited, SessionStatus::Idle);
        assert!(!model.session_agent_up(&exited), "the agent ended");
    }

    #[test]
    fn a_removed_session_leaves_the_agent_up_cache() {
        let a = running("a", None);
        let mut model = model_with(vec![a.clone()]);
        assert!(model.local.agent_up.contains("a"), "precondition: cached");
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionRemoved {
                session_id: "a".to_owned(),
            },
        );
        assert!(!model.local.agent_up.contains("a"), "it left the cache");
    }

    #[test]
    fn focused_session_turn_is_seen() {
        let a = in_repo("a", "r1");
        let mut model = model_with(vec![a.clone()]);
        model.set_focused_session(Some("a"));
        finish_turn(&mut model, &a);
        assert!(!model.is_unseen("a"));
    }

    #[test]
    fn unseen_clears_on_any_other_status_seen_or_removal() {
        for clear in [
            "working", "stopped", "asking", "seen", "removed", "relisted",
        ] {
            let a = in_repo("a", "r1");
            let mut model = model_with(vec![a.clone()]);
            finish_turn(&mut model, &a);
            assert!(model.is_unseen("a"), "{clear}: joined first");
            match clear {
                "working" => set_status(&mut model, &a, SessionStatus::Working),
                "stopped" => set_status(&mut model, &a, SessionStatus::Stopped),
                "asking" => set_status(&mut model, &a, SessionStatus::AwaitingInput),
                "seen" => model.mark_seen("a"),
                "removed" => model.apply(
                    &crate::target::HostKey::Local,
                    &DaemonMessage::SessionRemoved {
                        session_id: "a".to_owned(),
                    },
                ),
                _ => model.apply(
                    &crate::target::HostKey::Local,
                    &DaemonMessage::Sessions {
                        sessions: Vec::new(),
                    },
                ),
            }
            assert!(!model.is_unseen("a"), "{clear}");
        }
    }

    #[test]
    fn attention_rolls_up_to_container() {
        let mut model = model_with(vec![in_repo("a", "r1"), in_repo("b", "r1")]);
        let rolled = |m: &SidebarModel| m.containers().first().is_some_and(|c| c.attention);
        assert!(!rolled(&model));
        flag(&mut model, "b");
        assert!(rolled(&model));
    }

    #[test]
    fn session_messages_update_the_session_list() {
        let mut model = model_with(vec![in_repo("a", "r1")]);
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionUpdated {
                session: in_repo("b", "r1"),
                request_id: None,
            },
        );
        assert_eq!(model.local_sessions().len(), 2);
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionRemoved {
                session_id: "a".to_owned(),
            },
        );
        assert_eq!(leaf_ids(&model.containers(), "repo:r1"), ["b"]);
    }

    #[test]
    fn toggling_a_container_collapses_it() {
        let mut model = model_with(vec![in_repo("a", "r1")]);
        model.toggle_container("repo:r1");
        assert!(model.containers().first().is_some_and(|c| c.collapsed));
        assert!(model.ui_state().collapsed_containers.contains("repo:r1"));
        model.toggle_container("repo:r1");
        assert!(model.containers().first().is_some_and(|c| !c.collapsed));
    }

    #[test]
    fn expand_container_opens_a_folded_row_and_leaves_an_open_one_open() {
        let mut model = model_with(vec![in_repo("a", "r1")]);
        model.toggle_container("repo:r1");
        assert!(model.expand_container("repo:r1"), "it was folded");
        assert!(model.containers().first().is_some_and(|c| !c.collapsed));
        assert!(!model.expand_container("repo:r1"), "it was open");
        assert!(model.containers().first().is_some_and(|c| !c.collapsed));
        let host = crate::target::HostKey::Remote("box".to_owned());
        model.toggle_host(&host);
        assert!(model.expand_host(&host));
        assert!(!model.expand_host(&host));
        assert!(
            !model
                .ui_state()
                .collapsed_containers
                .contains(&host_fold_key(&host))
        );
    }

    #[test]
    fn toggling_the_sidebar_flips_collapsed() {
        let mut model = SidebarModel::new(UiState::default());
        model.toggle_sidebar();
        assert!(model.is_collapsed());
        model.toggle_sidebar();
        assert!(!model.is_collapsed());
    }

    #[test]
    fn set_sc_collapsed_returns_whether_the_value_changed() {
        use crate::source_control::{Part, ScKey};
        let mut model = SidebarModel::new(UiState::default());
        let key = ScKey {
            repo_id: "r1".to_owned(),
            worktree: None,
        };
        assert!(model.set_sc_collapsed(&key, Part::Changes, true));
        assert!(
            !model.set_sc_collapsed(&key, Part::Changes, true),
            "the same value again changes nothing"
        );
        assert!(model.set_sc_collapsed(&key, Part::Changes, false));
        assert!(
            !model
                .source_control()
                .is_collapsed(&key, Part::Changes, Some(0)),
            "the stored value beats the collapsed-when-empty default"
        );
    }

    #[test]
    fn width_is_clamped() {
        assert!((clamp_width(100.0, 1000.0) - MIN_WIDTH).abs() < f32::EPSILON);
        assert!((clamp_width(950.0, 1000.0) - 800.0).abs() < f32::EPSILON);
        assert!((clamp_width(300.0, 1000.0) - 300.0).abs() < f32::EPSILON);
        assert!((clamp_width(300.0, 300.0) - MIN_WIDTH).abs() < f32::EPSILON);
        assert!((clamp_width(f32::NAN, 1000.0) - DEFAULT_WIDTH).abs() < f32::EPSILON);
        let mut model = SidebarModel::new(UiState::default());
        model.set_width(5000.0, 1000.0);
        assert!((model.width(1000.0) - 800.0).abs() < f32::EPSILON);
        assert!((model.width(600.0) - 400.0).abs() < f32::EPSILON);
    }

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, AtomicOrdering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("rt-native-ui-{}-{tag}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create test dir");
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_ui_file_gives_defaults() {
        let dir = TestDir::new("missing");
        assert_eq!(load_ui_state(&dir.0), UiState::default());
    }

    #[test]
    fn corrupt_ui_file_gives_defaults() {
        let dir = TestDir::new("corrupt");
        let state = UiState {
            sidebar_width: 432.0,
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        std::fs::write(dir.0.join(UI_FILE), "{ not json").expect("write corrupt file");
        assert_eq!(load_ui_state(&dir.0), UiState::default());
    }

    #[test]
    fn a_ui_file_that_is_not_utf8_keeps_a_copy() {
        let dir = TestDir::new("not-utf8");
        let raw = b"{\"a\":\"\xFF\xFE\"}".to_vec();
        std::fs::write(dir.0.join(UI_FILE), &raw).expect("write the file");

        assert_eq!(load_ui_state(&dir.0), UiState::default());

        let copies = kept_ui_copies(&dir);
        assert_eq!(copies.len(), 1, "{copies:?}");
        assert_eq!(
            std::fs::read(&copies[0]).expect("read the copy"),
            raw,
            "the copy holds the exact bytes"
        );
        let saved = std::fs::read(dir.0.join(UI_FILE)).expect("read the file");
        assert!(
            String::from_utf8(saved).is_ok(),
            "the file is valid UTF-8 again"
        );
    }

    #[test]
    fn partial_ui_file_fills_defaults() {
        let dir = TestDir::new("partial");
        std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(loaded.sidebar_collapsed);
        assert!((loaded.sidebar_width - DEFAULT_WIDTH).abs() < f32::EPSILON);
        assert!(
            loaded.quick_shell_dir.is_none(),
            "an older file has no folder"
        );
    }

    #[test]
    fn ui_font_family_round_trips_and_defaults_to_none() {
        assert_eq!(UiState::default().ui_font_family, None);
        let dir = TestDir::new("ui-font");
        let state = UiState {
            ui_font_family: Some("Inter".to_owned()),
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(
            load_ui_state(&dir.0).ui_font_family.as_deref(),
            Some("Inter")
        );

        let older: UiState = serde_json::from_value(json!({ "sidebar_width": 300.0 }))
            .expect("a file from before the UI font was saved");
        assert_eq!(older.ui_font_family, None, "absent: the default family");
    }

    #[test]
    fn ui_state_without_ui_text_size_loads_0() {
        assert_eq!(UiState::default().ui_text_size, 0);
        let older: UiState = serde_json::from_value(json!({ "sidebar_width": 300.0 }))
            .expect("a file from before the UI text size was saved");
        assert_eq!(older.ui_text_size, 0, "absent: no offset");
    }

    #[test]
    fn ui_state_round_trips_ui_text_size() {
        let dir = TestDir::new("ui-text-size");
        let state = UiState {
            ui_text_size: -2,
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0).ui_text_size, -2);
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(saved["ui_text_size"], -2, "saved as an integer");
    }

    #[test]
    fn an_out_of_range_ui_text_size_clamps_on_load() {
        let load = |value: serde_json::Value| -> UiState {
            serde_json::from_value(json!({ "sidebar_width": 300.0, "ui_text_size": value }))
                .expect("a UI text size never fails the file")
        };
        assert_eq!(load(json!(9)).ui_text_size, 4, "above: the largest");
        assert_eq!(load(json!(-50)).ui_text_size, -2, "below: the smallest");
        assert_eq!(load(json!(100_000)).ui_text_size, 4, "past an i8");
        assert_eq!(load(json!(u64::MAX)).ui_text_size, 4, "past an i64");
        assert_eq!(load(json!(3)).ui_text_size, 3, "in range: kept");
        let bad = load(json!("big"));
        assert_eq!(bad.ui_text_size, 0, "not a whole number: no offset");
        assert!(
            (bad.sidebar_width - 300.0).abs() < f32::EPSILON,
            "the rest of the file loads"
        );
    }

    #[test]
    fn ui_state_without_ui_font_weight_loads_400() {
        assert_eq!(UiState::default().ui_font_weight, 400);
        let older: UiState = serde_json::from_value(json!({ "sidebar_width": 300.0 }))
            .expect("a file from before the UI weight was saved");
        assert_eq!(older.ui_font_weight, 400, "absent: Regular");
    }

    #[test]
    fn ui_state_round_trips_ui_font_weight() {
        let dir = TestDir::new("ui-font-weight");
        let state = UiState {
            ui_font_weight: 600,
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0).ui_font_weight, 600);
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(saved["ui_font_weight"], 600, "saved as a number");
    }

    #[test]
    fn an_unknown_ui_font_weight_loads_400() {
        let load = |value: serde_json::Value| -> UiState {
            serde_json::from_value(json!({ "sidebar_width": 300.0, "ui_font_weight": value }))
                .expect("a UI weight never fails the file")
        };
        assert_eq!(load(json!(500)).ui_font_weight, 500, "offered: kept");
        for bad in [
            json!(450),
            json!(700),
            json!(-400),
            json!(100_000),
            json!(500.5),
            json!("bold"),
            serde_json::Value::Null,
        ] {
            assert_eq!(load(bad.clone()).ui_font_weight, 400, "{bad}");
        }
        assert!(
            (load(json!("bold")).sidebar_width - 300.0).abs() < f32::EPSILON,
            "the rest of the file loads"
        );
    }

    #[test]
    fn ui_state_round_trips_terminal_frame_width() {
        let dir = TestDir::new("frame-width");
        let state = UiState {
            terminal_frame_width: Some(2),
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0).terminal_frame_width, Some(2));
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(saved["terminal_frame_width"], 2, "saved as a number");
    }

    #[test]
    fn set_terminal_frame_width_stores_only_an_offered_width_other_than_the_default() {
        let mut model = SidebarModel::default();
        model.set_terminal_frame_width(Some(4));
        assert_eq!(model.ui_state().terminal_frame_width, Some(4));
        model.set_terminal_frame_width(Some(0));
        assert_eq!(
            model.ui_state().terminal_frame_width,
            Some(0),
            "Off is kept"
        );
        model.set_terminal_frame_width(Some(appearance::DEFAULT_FRAME_WIDTH));
        assert_eq!(
            model.ui_state().terminal_frame_width,
            None,
            "the default width stores nothing, so it reads as built-in"
        );
        assert_eq!(model.app_frame_width(), appearance::DEFAULT_FRAME_WIDTH);
        model.set_terminal_frame_width(Some(4));
        model.set_terminal_frame_width(Some(7));
        assert_eq!(model.ui_state().terminal_frame_width, None, "out of range");
        model.set_terminal_frame_width(Some(4));
        model.set_terminal_frame_width(None);
        assert_eq!(model.ui_state().terminal_frame_width, None);
    }

    #[test]
    fn ui_state_without_terminal_frame_width_loads_none() {
        assert_eq!(UiState::default().terminal_frame_width, None);
        let older: UiState = serde_json::from_value(json!({ "sidebar_width": 300.0 }))
            .expect("a file from before the frame width was saved");
        assert_eq!(older.terminal_frame_width, None, "absent: the default");
        let null: UiState =
            serde_json::from_value(json!({ "sidebar_width": 300.0, "terminal_frame_width": null }))
                .expect("a null frame width");
        assert_eq!(null.terminal_frame_width, None);
    }

    #[test]
    fn an_unoffered_terminal_frame_width_loads_none() {
        let load = |value: serde_json::Value| -> UiState {
            serde_json::from_value(json!({ "sidebar_width": 300.0, "terminal_frame_width": value }))
                .expect("a frame width never fails the file")
        };
        assert_eq!(
            load(json!(0)).terminal_frame_width,
            Some(0),
            "offered: kept"
        );
        assert_eq!(
            load(json!(6)).terminal_frame_width,
            Some(6),
            "offered: kept"
        );
        for bad in [json!(7), json!(-1), json!("x"), json!(2.5), json!(100_000)] {
            let loaded = load(bad.clone());
            assert_eq!(loaded.terminal_frame_width, None, "{bad}");
            assert!(
                (loaded.sidebar_width - 300.0).abs() < f32::EPSILON,
                "the rest of the file loads: {bad}"
            );
        }
    }

    #[test]
    fn ui_state_without_a_theme_key_loads_none() {
        assert_eq!(UiState::default().theme, None);
        let older: UiState = serde_json::from_value(json!({ "sidebar_width": 300.0 }))
            .expect("a file without a theme key");
        assert_eq!(older.theme, None, "absent: the built-in theme");
    }

    #[test]
    fn ui_state_round_trips_its_theme_key() {
        let dir = TestDir::new("theme-key");
        let state = UiState {
            theme: Some("late-night".to_owned()),
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0).theme.as_deref(), Some("late-night"));
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(saved["theme"], "late-night");
    }

    /// Reply groups as the phone's Quick reply tests write them.
    fn reply_groups(entries: &[(&str, &[&str])]) -> Vec<ReplyGroup> {
        entries
            .iter()
            .map(|(title, replies)| ReplyGroup {
                title: (*title).to_owned(),
                replies: replies.iter().map(|reply| (*reply).to_owned()).collect(),
            })
            .collect()
    }

    #[test]
    fn phone_replies_absent_from_a_v0_5_1_alpha_file_load_as_defaults() {
        let dir = TestDir::new("phone-replies-absent");
        let ui = load_released(&dir, &v0_5_1_alpha_ui_file());

        assert_eq!(
            ui.phone_agent_replies, None,
            "absent: the agent defaults show"
        );
        assert_eq!(
            ui.phone_shell_replies, None,
            "absent: the shell defaults show"
        );
    }

    #[test]
    fn phone_replies_round_trip() {
        let dir = TestDir::new("phone-replies-round-trip");
        let state = UiState {
            phone_agent_replies: Some(reply_groups(&[("mine", &["run the tests"])])),
            phone_shell_replies: Some(Vec::new()),
            ..UiState::default()
        };

        save_ui_state(&dir.0, &state).expect("save");

        assert_eq!(load_ui_state(&dir.0), state);
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(saved["phone_agent_replies"][0]["title"], "mine");
        assert_eq!(
            saved["phone_shell_replies"],
            json!([]),
            "an empty set is kept"
        );
    }

    #[test]
    fn phone_replies_null_loads_as_absent() {
        let state: UiState = serde_json::from_value(json!({
            "phone_agent_replies": null,
            "phone_shell_replies": null,
        }))
        .expect("null reply sets");

        assert_eq!(state.phone_agent_replies, None);
        assert_eq!(state.phone_shell_replies, None);
    }

    #[test]
    fn phone_replies_that_are_not_a_list_load_as_absent() {
        for bad in [
            json!(5),
            json!("yes"),
            json!(true),
            json!({ "title": "confirm" }),
        ] {
            let state: UiState = serde_json::from_value(json!({
                "sidebar_collapsed": true,
                "phone_agent_replies": bad,
            }))
            .expect("a reply set never fails the file");

            assert_eq!(state.phone_agent_replies, None, "{bad}");
            assert!(state.sidebar_collapsed, "{bad}: the rest of the file loads");
        }
    }

    #[test]
    fn phone_reply_group_that_does_not_decode_is_dropped() {
        let state: UiState = serde_json::from_value(json!({
            "phone_agent_replies": [
                { "title": "mine", "replies": ["ok"] },
                { "title": "bad", "replies": "yes" },
                "not a group",
                { "replies": ["no title"] },
                { "title": "more" },
            ],
        }))
        .expect("a group never fails the file");

        assert_eq!(
            state.phone_agent_replies,
            Some(reply_groups(&[("mine", &["ok"]), ("more", &[])])),
            "only the groups that decode stay, in their order"
        );
    }

    #[test]
    fn phone_replies_load_normalised() {
        let state: UiState = serde_json::from_value(json!({
            "phone_agent_replies": [
                { "title": "  mine ", "replies": ["run the tests", " ", "a\nb"] },
                { "title": "mine", "replies": ["again"] },
                { "title": "", "replies": [] },
            ],
        }))
        .expect("a reply set loads");

        assert_eq!(
            state.phone_agent_replies,
            Some(reply_groups(&[
                ("mine", &["run the tests"]),
                ("mine 2", &["again"]),
                ("Group", &[]),
            ]))
        );
    }

    /// Every named key this build's key grid knows, in the picker's order.
    const EVERY_NAMED: [NamedKey; 24] = [
        NamedKey::Esc,
        NamedKey::Tab,
        NamedKey::Enter,
        NamedKey::Backspace,
        NamedKey::Up,
        NamedKey::Down,
        NamedKey::Left,
        NamedKey::Right,
        NamedKey::Home,
        NamedKey::End,
        NamedKey::PageUp,
        NamedKey::PageDown,
        NamedKey::F1,
        NamedKey::F2,
        NamedKey::F3,
        NamedKey::F4,
        NamedKey::F5,
        NamedKey::F6,
        NamedKey::F7,
        NamedKey::F8,
        NamedKey::F9,
        NamedKey::F10,
        NamedKey::F11,
        NamedKey::F12,
    ];

    /// The grid the phone key tests save: a chord, a sequence, every named
    /// key, and the three protected kinds.
    fn phone_keys_fixture() -> Vec<GridKey> {
        let press = |key: StepKey| Step {
            ctrl: false,
            alt: false,
            shift: false,
            key,
        };
        let sequence = EVERY_NAMED
            .iter()
            .map(|name| press(StepKey::Named { name: *name }))
            .collect();
        vec![
            GridKey {
                id: "ctrl-b".to_owned(),
                label: "Ctrl+B".to_owned(),
                action: KeyAction::Send {
                    steps: vec![Step {
                        ctrl: true,
                        alt: false,
                        shift: false,
                        key: StepKey::Char { value: 'b' },
                    }],
                },
            },
            GridKey {
                id: "vim-save".to_owned(),
                label: "vim save".to_owned(),
                action: KeyAction::Send {
                    steps: vec![
                        press(StepKey::Named {
                            name: NamedKey::Esc,
                        }),
                        press(StepKey::Char { value: ':' }),
                        press(StepKey::Char { value: 'w' }),
                        press(StepKey::Named {
                            name: NamedKey::Enter,
                        }),
                    ],
                },
            },
            GridKey {
                id: "all-named".to_owned(),
                label: "All".to_owned(),
                action: KeyAction::Send { steps: sequence },
            },
            GridKey {
                id: "ctrl".to_owned(),
                label: "Ctrl".to_owned(),
                action: KeyAction::Ctrl,
            },
            GridKey {
                id: "paste".to_owned(),
                label: "Paste".to_owned(),
                action: KeyAction::Paste,
            },
            GridKey {
                id: "quick".to_owned(),
                label: "Quick".to_owned(),
                action: KeyAction::Quick,
            },
        ]
    }

    /// The steps one press of `key` can make of a save the tests load.
    fn loaded_step(key: StepKey) -> Step {
        Step {
            ctrl: false,
            alt: false,
            shift: false,
            key,
        }
    }

    #[test]
    fn phone_keys_absent_from_a_v0_5_1_alpha_file_load_as_defaults() {
        let dir = TestDir::new("phone-keys-absent");
        let ui = load_released(&dir, &v0_5_1_alpha_ui_file());

        assert_eq!(ui.phone_keys, None, "absent: the built-in grid shows");
    }

    #[test]
    fn phone_keys_round_trip() {
        let dir = TestDir::new("phone-keys-round-trip");
        let state = UiState {
            phone_keys: Some(phone_keys_fixture()),
            ..UiState::default()
        };

        save_ui_state(&dir.0, &state).expect("save");

        assert_eq!(load_ui_state(&dir.0), state);
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(saved["phone_keys"][0]["id"], "ctrl-b");
        assert_eq!(saved["phone_keys"][0]["action"]["kind"], "send");
        assert_eq!(saved["phone_keys"][3]["action"]["kind"], "ctrl");
        assert_eq!(saved["phone_keys"][5]["action"]["kind"], "quick");
    }

    #[test]
    fn phone_keys_with_an_unknown_kind_load_as_unknown() {
        let state: UiState = serde_json::from_value(json!({
            "phone_keys": [
                { "id": "macro", "label": "Macro", "action": { "kind": "macro" } },
                { "id": "mouse", "label": "Mouse", "action": { "kind": "send", "steps": [
                    { "ctrl": false, "alt": false, "shift": false, "key": { "kind": "mouse" } }
                ] } },
                { "id": "f13", "label": "F13", "action": { "kind": "send", "steps": [
                    { "ctrl": false, "alt": false, "shift": false, "key": { "kind": "named", "name": "f13" } }
                ] } },
            ],
        }))
        .expect("a key kind never fails the file");
        let keys = state.phone_keys.expect("the grid loads");

        assert_eq!(keys[0].action, KeyAction::Unknown);
        assert_eq!(keys[0].label, "Macro", "kept, drawn dimmed");
        assert_eq!(
            keys[1].action,
            KeyAction::Send {
                steps: vec![loaded_step(StepKey::Unknown)]
            }
        );
        assert_eq!(
            keys[2].action,
            KeyAction::Send {
                steps: vec![loaded_step(StepKey::Named {
                    name: NamedKey::Unknown
                })]
            }
        );
        assert_eq!(keys.len(), 6, "Ctrl, Paste and Quick join them");
    }

    #[test]
    fn phone_keys_that_are_not_a_list_load_as_absent() {
        for bad in [json!(5), json!("esc"), json!(true), json!({ "id": "esc" })] {
            let state: UiState = serde_json::from_value(json!({
                "sidebar_collapsed": true,
                "phone_keys": bad,
            }))
            .expect("a key grid never fails the file");

            assert_eq!(state.phone_keys, None, "{bad}");
            assert!(state.sidebar_collapsed, "{bad}: the rest of the file loads");
        }
    }

    #[test]
    fn phone_key_that_does_not_decode_is_dropped() {
        let state: UiState = serde_json::from_value(json!({
            "phone_keys": [
                { "id": "esc", "label": "Esc", "action": { "kind": "send", "steps": [
                    { "ctrl": false, "alt": false, "shift": false, "key": { "kind": "char", "value": "ab" } }
                ] } },
                { "id": "tab", "label": "Tab", "action": { "kind": "send", "steps": [
                    { "ctrl": false, "alt": false, "shift": false, "key": { "kind": "named", "name": "tab" } }
                ] } },
                { "label": "No action" },
            ],
        }))
        .expect("a key never fails the file");

        let keys = state.phone_keys.expect("the grid loads");
        assert_eq!(keys[0].id, "tab", "only the key that decodes stays");
    }

    #[test]
    fn phone_keys_load_normalised() {
        let state: UiState = serde_json::from_value(json!({
            "phone_keys": [
                { "id": "esc", "label": " ", "action": { "kind": "send", "steps": [
                    { "ctrl": true, "alt": false, "shift": false, "key": { "kind": "char", "value": "b" } }
                ] } },
                { "id": "Bad Id", "label": "Bad", "action": { "kind": "unknown" } },
                { "id": "esc", "label": "Again", "action": { "kind": "unknown" } },
                { "id": "paste", "label": "Paste", "action": { "kind": "paste" } },
                { "id": "paste-2", "label": "Paste again", "action": { "kind": "paste" } },
            ],
        }))
        .expect("a key grid loads");

        let keys = state.phone_keys.expect("the grid loads");
        let ids: Vec<&str> = keys.iter().map(|key| key.id.as_str()).collect();
        assert_eq!(ids, ["esc", "key-1", "key-2", "paste", "ctrl", "quick"]);
        assert_eq!(
            keys[0].label, "Ctrl+B",
            "a blank label takes the derived one"
        );
        assert_eq!(keys[3].action, KeyAction::Paste, "the first Paste stays");
    }

    #[test]
    fn ui_state_round_trips() {
        let dir = TestDir::new("round-trip");
        let state = UiState {
            sidebar_width: 333.0,
            sidebar_collapsed: true,
            activity: Activity::SourceControl,
            sidebar_view: SidebarView::Tabs,
            repo_filter: RepoFilter::Active,
            collapsed_containers: ["repo:r1".to_owned(), "detached".to_owned()].into(),
            active_tab_id: Some("t1".to_owned()),
            quick_shell_dir: Some("C:\\work".to_owned()),
            last_repo_dir: Some("D:\\src".to_owned()),
            last_vscode_dir: Some("E:\\workspaces".to_owned()),
            terminal_font: FontSettings {
                family: Some("JetBrains Mono".to_owned()),
                size: 15.0,
                weight: 700,
            },
            ui_font_family: Some("Inter".to_owned()),
            ui_text_size: 3,
            ui_font_weight: 500,
            terminal_frame_width: Some(2),
            theme: Some("my-theme".to_owned()),
            phone_agent_replies: None,
            phone_shell_replies: None,
            phone_keys: None,
            phone_order: PhoneOrder::Manual,
            phone_needs_you_first: false,
            phone_list_collapsed: false,
            tab_font_sizes: [("t1".to_owned(), 20.0)].into(),
            source_control: ScUiState {
                pinned_repo: Some("r1".to_owned()),
                ..ScUiState::default()
            },
            app_appearance: AppColors {
                accent_color: Some("#38bdf8".to_owned()),
                terminal_background_color: Some("#f6f4ef".to_owned()),
                terminal_frame_color: None,
            },
            recent_colors: vec!["#abcdef".to_owned()],
            diff_include_whitespace: false,
            diff_highlight: false,
            viewer_markdown_rendered: false,
            window: None,
            popouts: Vec::new(),
            general: GeneralSettings {
                copy_on_select: false,
                click_through_inactive_pane: false,
                leaf_density: LeafDensity::Compact,
                show_finished_subagents: false,
                subagent_rows: SubagentRows::FinishedCompact,
                sessions_under_repos: SessionsUnderRepos::Busy,
                repo_sort: RepoSort::Active,
                check_updates: false,
                detailed_logging: false,
            },
            title: TitleSettings {
                show_count: false,
                suffix: false,
                count: CountMode::Idle,
            },
            notifications: NotificationSettings {
                awaiting_input: false,
                finished: false,
                skip_when: NotifySkip::Never,
                needs_you_sound: ToastSound::Off,
                finished_sound: ToastSound::Default,
                toast_style: ToastStyle::Os,
                toast_anchor: ToastAnchor::BottomRight,
                finished_grace_secs: 10,
                account_switches: false,
            },
            spawn: SpawnDefaults {
                trusted: true,
                last_trusted: None,
                trusted_moved: BTreeSet::new(),
            },
            saved_hosts: Vec::new(),
            host_session_counts: BTreeMap::new(),
            dashboard: DashboardSettings {
                view: DashboardView::ByStatus,
            },
            plan: PlanFilter::default(),
            session_views: SessionViews {
                hosts: BTreeMap::from([(
                    "local".to_owned(),
                    BTreeMap::from([("s1".to_owned(), PaneView::Summary)]),
                )]),
            },
            transcript_views: TranscriptViews {
                panes: BTreeMap::from([("f2".to_owned(), TranscriptView::Log)]),
            },
            chat_mode: ChatMode::Comfortable,
            chat_max_width: 720,
            last_installed_version: Some("0.8.1-alpha".to_owned()),
            perf_tracked: Some(vec!["box.tail1234.ts.net".to_owned()]),
        };
        save_ui_state(&dir.0, &state).expect("first save");
        save_ui_state(&dir.0, &state).expect("save over the existing file");
        assert_eq!(load_ui_state(&dir.0), state);
        assert!(!dir.0.join(format!("{UI_FILE}.tmp")).exists());
    }

    /// The kept copies of the layout file in `dir`.
    fn kept_ui_copies(dir: &TestDir) -> Vec<PathBuf> {
        std::fs::read_dir(&dir.0)
            .expect("list the config dir")
            .map(|entry| entry.expect("an entry").path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(crate::start_guard::UI_COPY_PREFIX))
            })
            .collect()
    }

    #[test]
    fn a_malformed_ui_file_gives_the_defaults_and_keeps_a_copy() {
        let dir = TestDir::new("malformed");
        std::fs::write(dir.0.join(UI_FILE), "{ not json").expect("write");

        assert_eq!(load_ui_state(&dir.0), UiState::default());

        let copies = kept_ui_copies(&dir);
        assert_eq!(copies.len(), 1);
        assert_eq!(
            std::fs::read_to_string(&copies[0]).expect("read the copy"),
            "{ not json"
        );
    }

    #[test]
    fn a_wrong_typed_field_keeps_the_other_fields() {
        let dir = TestDir::new("wrong-type");
        std::fs::write(
            dir.0.join(UI_FILE),
            json!({"sidebar_width": "wide", "active_tab_id": "t1", "sidebar_collapsed": true})
                .to_string(),
        )
        .expect("write");

        let state = load_ui_state(&dir.0);

        assert_eq!(state.active_tab_id.as_deref(), Some("t1"));
        assert!(state.sidebar_collapsed);
        assert!((state.sidebar_width - UiState::default().sidebar_width).abs() < f32::EPSILON);
        assert_eq!(kept_ui_copies(&dir).len(), 1);
    }

    #[test]
    fn a_salvaged_file_reads_the_same_twice() {
        let dir = TestDir::new("twice");
        std::fs::write(
            dir.0.join(UI_FILE),
            json!({"sidebar_width": "wide", "active_tab_id": "t1"}).to_string(),
        )
        .expect("write");

        let first = load_ui_state(&dir.0);
        let second = load_ui_state(&dir.0);

        assert_eq!(first, second);
        assert_eq!(first.active_tab_id.as_deref(), Some("t1"));
        assert_eq!(kept_ui_copies(&dir).len(), 1);
    }

    #[test]
    fn a_salvaged_file_keeps_its_unc_hosts() {
        let dir = TestDir::new("unc");
        std::fs::write(
            dir.0.join(UI_FILE),
            json!({"sidebar_width": "wide", "unc_hosts": ["nas"]}).to_string(),
        )
        .expect("write");

        let _ = load_ui_state(&dir.0);

        assert_eq!(load_unc_hosts(&dir.0), ["nas"]);
        assert_eq!(kept_ui_copies(&dir).len(), 1, "the file was salvaged");
    }

    #[test]
    fn an_old_release_ui_file_is_not_salvaged() {
        let dir = TestDir::new("released");
        let text = v0_5_1_alpha_ui_file().to_string();
        std::fs::write(dir.0.join(UI_FILE), &text).expect("write");

        let state = load_ui_state(&dir.0);

        assert!(state.sidebar_collapsed);
        assert_eq!(kept_ui_copies(&dir), Vec::<PathBuf>::new());
        assert_eq!(
            std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read the file"),
            text
        );
    }

    /// `native-ui.json` as v0.5.1-alpha wrote it for the state its
    /// `ui_state_round_trips` built: every key that release saved, each
    /// away from its default, with a custom app accent and background.
    fn v0_5_1_alpha_ui_file() -> serde_json::Value {
        serde_json::json!({
            "sidebar_width": 333.0,
            "sidebar_collapsed": true,
            "activity": "source_control",
            "sidebar_view": "tabs",
            "repo_filter": "active",
            "collapsed_containers": ["detached", "repo:r1"],
            "active_tab_id": "t1",
            "quick_shell_dir": "C:\\work",
            "last_repo_dir": "D:\\src",
            "last_vscode_dir": "E:\\workspaces",
            "terminal_font": { "family": "JetBrains Mono", "size": 15.0, "bold": true },
            "ui_font_family": "Inter",
            "tab_font_sizes": { "t1": 20.0 },
            "source_control": {
                "pinned_repo": "r1",
                "collapsed": {},
                "changes_height": null,
                "history_list_height": {}
            },
            "app_appearance": {
                "accent_color": "#38bdf8",
                "terminal_background_color": "#f6f4ef",
                "terminal_frame_color": null
            },
            "recent_colors": ["#abcdef"],
            "diff_include_whitespace": false,
            "diff_highlight": false,
            "viewer_markdown_rendered": false,
            "window": null,
            "popouts": [],
            "general": {
                "copy_on_select": false,
                "leaf_density": "compact",
                "sessions_under_repos": "busy",
                "repo_sort": "active",
                "open_text_externally": true
            },
            "title": { "show_count": false, "suffix": false },
            "notifications": { "awaiting_input": false, "finished": false, "skip_when": "never" },
            "spawn": { "trusted": true },
            "last_target": null,
            "saved_hosts": [],
            "host_session_counts": {}
        })
    }

    /// The state `file` loads and migrates to, with its themes in `dir`.
    fn load_released(dir: &TestDir, file: &serde_json::Value) -> UiState {
        std::fs::create_dir_all(&dir.0).expect("create the config dir");
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let mut ui = load_ui_state(&dir.0);
        let store = crate::theme_store::ThemeStore::new(dir.0.join(crate::theme_store::THEMES_DIR));
        assert!(
            crate::theme_store::migrate_app_colors(&mut ui, &store),
            "the colours move"
        );
        ui
    }

    /// Every value v0.5.1-alpha's file sets, as main holds it once the app
    /// colours moved into the theme `theme`.
    fn released_values(theme: Option<String>, general: GeneralSettings) -> UiState {
        UiState {
            sidebar_width: 333.0,
            sidebar_collapsed: true,
            activity: Activity::SourceControl,
            sidebar_view: SidebarView::Tabs,
            repo_filter: RepoFilter::Active,
            collapsed_containers: ["repo:r1".to_owned(), "detached".to_owned()].into(),
            active_tab_id: Some("t1".to_owned()),
            quick_shell_dir: Some("C:\\work".to_owned()),
            last_repo_dir: Some("D:\\src".to_owned()),
            last_vscode_dir: Some("E:\\workspaces".to_owned()),
            terminal_font: FontSettings {
                family: Some("JetBrains Mono".to_owned()),
                size: 15.0,
                weight: 700,
            },
            ui_font_family: Some("Inter".to_owned()),
            theme,
            tab_font_sizes: [("t1".to_owned(), 20.0)].into(),
            source_control: ScUiState {
                pinned_repo: Some("r1".to_owned()),
                ..ScUiState::default()
            },
            recent_colors: vec!["#abcdef".to_owned()],
            diff_include_whitespace: false,
            diff_highlight: false,
            viewer_markdown_rendered: false,
            general,
            title: TitleSettings {
                show_count: false,
                suffix: false,
                ..TitleSettings::default()
            },
            notifications: NotificationSettings {
                awaiting_input: false,
                finished: false,
                skip_when: NotifySkip::Never,
                needs_you_sound: ToastSound::Default,
                finished_sound: ToastSound::Default,
                toast_style: ToastStyle::Os,
                toast_anchor: ToastAnchor::BottomRight,
                finished_grace_secs: DEFAULT_FINISHED_GRACE_SECS,
                account_switches: true,
            },
            spawn: SpawnDefaults {
                trusted: true,
                last_trusted: None,
                trusted_moved: BTreeSet::new(),
            },
            ..UiState::default()
        }
    }

    fn released_general() -> GeneralSettings {
        GeneralSettings {
            copy_on_select: false,
            leaf_density: LeafDensity::Compact,
            subagent_rows: SubagentRows::Compact,
            sessions_under_repos: SessionsUnderRepos::Busy,
            repo_sort: RepoSort::Active,
            ..GeneralSettings::default()
        }
    }

    #[test]
    fn ui_file_written_by_v0_5_1_alpha_loads_with_every_set_value_kept() {
        let dir = TestDir::new("v0-5-1-alpha");
        let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
        let id = ui.theme.clone().expect("the migrated theme is selected");
        assert_eq!(ui, released_values(Some(id.clone()), released_general()));
        assert_eq!(ui.terminal_font.weight, 700, "bold: true reads as Bold");
        assert_eq!(
            ui.chat_mode,
            ChatMode::Compact,
            "a file without the mode is Compact"
        );

        let store = crate::theme_store::ThemeStore::new(dir.0.join(crate::theme_store::THEMES_DIR));
        assert_eq!(store.name_of(&id).as_deref(), Some("My colours"));
        let theme = store.load(&id).expect("the migrated theme loads");
        assert_eq!(theme.accent, 0x38_bdf8);
        assert_eq!(appearance::packed(theme.terminal.bg), 0xf6_f4ef);

        save_ui_state(&dir.0, &ui).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert!(saved.get("app_appearance").is_none(), "{saved}");
        assert_eq!(saved["theme"], id.as_str());
    }

    #[test]
    fn ui_file_written_by_v0_5_2_alpha_keeps_its_update_check_choice() {
        let dir = TestDir::new("v0-5-2-alpha");
        let mut file = v0_5_1_alpha_ui_file();
        file["general"]["check_updates"] = serde_json::Value::Bool(false);
        let ui = load_released(&dir, &file);
        let general = GeneralSettings {
            check_updates: false,
            ..released_general()
        };
        assert_eq!(ui, released_values(ui.theme.clone(), general));
        assert!(ui.theme.is_some());
    }

    fn pane_popout(tab_id: &str, pane_id: &str) -> SavedPopout {
        SavedPopout {
            key: PopoutKey::Pane {
                tab_id: tab_id.to_owned(),
                pane_id: pane_id.to_owned(),
            },
            window: None,
        }
    }

    fn placed_at(x: f32) -> WindowState {
        WindowState {
            x,
            y: 50.0,
            width: 900.0,
            height: 600.0,
            maximized: false,
            display_uuid: None,
        }
    }

    #[test]
    fn rekeying_onto_a_saved_key_drops_the_old_one() {
        let old = SavedPopout {
            window: Some(placed_at(40.0)),
            ..pane_popout("t1", "p1")
        };
        let new = SavedPopout {
            window: Some(placed_at(700.0)),
            ..pane_popout("t2", "p1")
        };
        let mut model = SidebarModel::default();
        model.set_saved_popouts(vec![old.clone(), new.clone()]);

        assert!(model.rekey_saved_popout(&old.key, new.key.clone(), SavedKeyClash::KeepMoved));

        assert_eq!(
            model.take_saved_popouts(),
            [SavedPopout {
                key: new.key,
                window: old.window,
            }],
            "the key is saved once, with the moved window's placement"
        );
    }

    #[test]
    fn a_waiting_popout_rekeyed_onto_an_open_window_keeps_the_open_windows_place() {
        let open = SavedPopout {
            key: PopoutKey::session(&crate::target::HostKey::Remote("e".to_owned()), "s"),
            window: Some(placed_at(40.0)),
        };
        let waiting = SavedPopout {
            key: PopoutKey::session(&crate::target::HostKey::Remote("k".to_owned()), "s"),
            window: Some(placed_at(700.0)),
        };
        let mut model = SidebarModel::default();
        model.set_saved_popouts(vec![open.clone(), waiting.clone()]);

        assert!(model.rekey_saved_popout(
            &waiting.key,
            open.key.clone(),
            SavedKeyClash::KeepExisting
        ));

        assert_eq!(
            model.take_saved_popouts(),
            [open],
            "the open window's saved place stays; the waiting entry goes"
        );
    }

    #[test]
    fn rekeying_a_key_onto_itself_changes_nothing() {
        let saved = SavedPopout {
            window: Some(placed_at(40.0)),
            ..pane_popout("t1", "p1")
        };
        let mut model = SidebarModel::default();
        model.set_saved_popouts(vec![saved.clone()]);

        for clash in [SavedKeyClash::KeepMoved, SavedKeyClash::KeepExisting] {
            assert!(!model.rekey_saved_popout(&saved.key, saved.key.clone(), clash));
        }

        assert_eq!(model.take_saved_popouts(), [saved]);
    }

    #[test]
    fn ui_state_round_trips_its_popouts() {
        let dir = TestDir::new("popouts");
        let state = UiState {
            popouts: vec![
                SavedPopout {
                    key: PopoutKey::Session {
                        session_id: "s1".to_owned(),
                        host: None,
                    },
                    window: Some(WindowState {
                        x: 40.0,
                        y: 50.0,
                        width: 900.0,
                        height: 600.0,
                        maximized: false,
                        display_uuid: Some("secondary".to_owned()),
                    }),
                },
                pane_popout("t1", "p1"),
            ],
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0), state);
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
                .expect("JSON");
        assert_eq!(
            file["popouts"][1],
            json!({ "key": { "kind": "pane", "tab_id": "t1", "pane_id": "p1" }, "window": null })
        );
    }

    #[test]
    fn a_v0_5_1_alpha_file_without_a_chat_mode_loads_compact() {
        let dir = TestDir::new("chat-mode-v0-5-1-alpha");
        let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
        assert_eq!(ui.chat_mode, ChatMode::Compact);
    }

    #[test]
    fn a_v0_5_1_alpha_file_without_a_chat_max_width_loads_960() {
        let dir = TestDir::new("chat-max-width-v0-5-1-alpha");
        let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
        assert_eq!(ui.chat_max_width, 960);
    }

    #[test]
    fn a_chat_max_width_round_trips_and_an_invalid_one_loads_960() {
        let dir = TestDir::new("chat-max-width");
        for width in [0, 1200] {
            let state = UiState {
                chat_max_width: width,
                ..UiState::default()
            };
            save_ui_state(&dir.0, &state).expect("save");
            let file: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
                    .expect("JSON");
            assert_eq!(file["chat_max_width"], width);
            assert_eq!(load_ui_state(&dir.0).chat_max_width, width);
        }
        for width in [
            json!("wide"),
            json!(-5),
            json!(800.5),
            json!(null),
            json!(u64::from(u32::MAX) + 1),
            json!([960]),
        ] {
            let file = json!({ "sidebar_collapsed": true, "chat_max_width": width });
            std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
            let loaded = load_ui_state(&dir.0);
            assert!(
                loaded.sidebar_collapsed,
                "{width}: the rest of the file loads"
            );
            assert_eq!(loaded.chat_max_width, 960, "{width}");
        }
    }

    #[test]
    fn a_chat_mode_round_trips_and_an_unknown_one_loads_compact() {
        let dir = TestDir::new("chat-mode");
        let state = UiState {
            chat_mode: ChatMode::Comfortable,
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
                .expect("JSON");
        assert_eq!(file["chat_mode"], "comfortable");
        assert_eq!(load_ui_state(&dir.0).chat_mode, ChatMode::Comfortable);
        for mode in [json!("dense"), json!(3), json!(null), json!(["compact"])] {
            let file = json!({ "sidebar_collapsed": true, "chat_mode": mode });
            std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
            let loaded = load_ui_state(&dir.0);
            assert!(
                loaded.sidebar_collapsed,
                "{mode}: the rest of the file loads"
            );
            assert_eq!(loaded.chat_mode, ChatMode::Compact, "{mode}");
        }
    }

    #[test]
    fn session_views_without_the_key_or_with_a_malformed_one_load_empty() {
        let older: UiState = serde_json::from_value(json!({ "sidebar_collapsed": true }))
            .expect("a file from before views were remembered");
        assert_eq!(older.session_views, SessionViews::default());
        let dir = TestDir::new("bad-session-views");
        for views in [json!(null), json!(5), json!("s1"), json!(["s1"])] {
            let file = json!({ "sidebar_collapsed": true, "session_views": views });
            std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
            let loaded = load_ui_state(&dir.0);
            assert!(
                loaded.sidebar_collapsed,
                "{views}: the rest of the file loads"
            );
            assert_eq!(
                loaded.session_views,
                SessionViews::default(),
                "{views}: no view is remembered"
            );
        }
    }

    #[test]
    fn session_views_keep_only_chat_and_summary_entries_of_well_formed_hosts() {
        let loaded: UiState = serde_json::from_value(json!({
            "session_views": {
                "local": { "s1": "chat", "s2": "terminal", "s3": "summary", "s4": 7, "s6": "Summary" },
                "box.tail.ts.net": { "s9": "chat" },
                "ssh:dev": "chat",
                "ssh:old": ["s1"],
            },
        }))
        .expect("a layout");
        let views = &loaded.session_views;
        assert_eq!(views.get("local", "s1"), PaneView::Chat);
        assert_eq!(views.get("local", "s3"), PaneView::Summary);
        for other in ["s2", "s4", "s5", "s6", "s9"] {
            assert_eq!(views.get("local", other), PaneView::Terminal, "{other}");
        }
        assert_eq!(views.get("box.tail.ts.net", "s9"), PaneView::Chat);
        assert_eq!(views.get("box.tail.ts.net", "s1"), PaneView::Terminal);
        assert_eq!(
            serde_json::to_value(views).expect("serialize"),
            json!({ "box.tail.ts.net": { "s9": "chat" }, "local": { "s1": "chat", "s3": "summary" } })
        );
    }

    #[test]
    fn a_remembered_summary_replaces_the_chat_and_a_terminal_forgets_it() {
        let mut views = SessionViews::default();
        assert!(views.remember("local", "s1", PaneView::Chat));
        assert!(views.remember("local", "s1", PaneView::Summary));
        assert!(
            !views.remember("local", "s1", PaneView::Summary),
            "no change"
        );
        assert_eq!(views.get("local", "s1"), PaneView::Summary);
        assert_eq!(
            serde_json::to_value(&views).expect("serialize"),
            json!({ "local": { "s1": "summary" } })
        );
        assert!(views.remember("local", "s1", PaneView::Terminal));
        assert_eq!(
            views,
            SessionViews::default(),
            "a host with none is left out"
        );
    }

    #[test]
    fn a_remembered_view_round_trips_through_the_file() {
        let dir = TestDir::new("session-views");
        let mut model = model_with(vec![session("s1"), session("s2")]);
        assert!(model.remember_session_view("local", "s1", PaneView::Chat));
        assert!(
            !model.remember_session_view("local", "s1", PaneView::Chat),
            "no change"
        );
        assert!(model.remember_session_view("local", "s2", PaneView::Chat));
        assert!(model.remember_session_view("local", "s2", PaneView::Terminal));
        assert!(model.remember_session_view("local", "s3", PaneView::Summary));
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.session_views.get("local", "s1"), PaneView::Chat);
        assert_eq!(loaded.session_views.get("local", "s2"), PaneView::Terminal);
        assert_eq!(loaded.session_views.get("local", "s3"), PaneView::Summary);
    }

    #[test]
    fn dropping_ended_sessions_forgets_only_the_current_hosts() {
        let mut model = model_with(vec![session("s1")]);
        model.remember_session_view("local", "s1", PaneView::Chat);
        model.remember_session_view("local", "gone", PaneView::Chat);
        model.remember_session_view("ssh:dev", "gone", PaneView::Chat);
        assert!(model.drop_ended_session_views(&HostKey::Local));
        assert!(
            !model.drop_ended_session_views(&HostKey::Local),
            "nothing more to drop"
        );
        assert_eq!(model.session_view("local", "s1"), PaneView::Chat);
        assert_eq!(model.session_view("local", "gone"), PaneView::Terminal);
        assert_eq!(
            model.session_view("ssh:dev", "gone"),
            PaneView::Chat,
            "another host's sessions are not judged by this host's list"
        );
        assert_eq!(
            serde_json::to_value(&model.ui_state().session_views).expect("serialize"),
            json!({ "local": { "s1": "chat" }, "ssh:dev": { "gone": "chat" } })
        );
    }

    #[test]
    fn transcript_views_load_empty_from_a_file_without_them() {
        let older: UiState = serde_json::from_value(json!({
            "sidebar_collapsed": true,
            "session_views": { "local": { "s1": "chat" } },
        }))
        .expect("a file from before transcript views were saved");
        assert!(older.sidebar_collapsed, "the rest of the file loads");
        assert_eq!(older.transcript_views, TranscriptViews::default());
        assert_eq!(older.transcript_views.get("p1"), TranscriptView::Chat);
    }

    #[test]
    fn a_malformed_transcript_views_value_or_entry_is_dropped() {
        let dir = TestDir::new("bad-transcript-views");
        for views in [
            json!("x"),
            json!([1]),
            json!({ "p1": "chat" }),
            json!({ "p1": 3 }),
        ] {
            let file = json!({ "sidebar_collapsed": true, "transcript_views": views });
            std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
            let loaded = load_ui_state(&dir.0);
            assert!(
                loaded.sidebar_collapsed,
                "{views}: the rest of the file loads"
            );
            assert_eq!(
                loaded.transcript_views,
                TranscriptViews::default(),
                "{views}: no view is remembered"
            );
        }
        let loaded: UiState = serde_json::from_value(json!({
            "transcript_views": { "p1": "log", "p2": "Log", "p3": null },
        }))
        .expect("a layout");
        assert_eq!(loaded.transcript_views.get("p1"), TranscriptView::Log);
        assert_eq!(
            serde_json::to_value(&loaded.transcript_views).expect("serialize"),
            json!({ "p1": "log" })
        );
    }

    #[test]
    fn a_log_choice_round_trips_and_chat_is_never_written() {
        let dir = TestDir::new("transcript-views");
        let mut model = model_with(vec![session("s1")]);
        assert!(model.remember_transcript_view("p1", TranscriptView::Log));
        assert!(
            !model.remember_transcript_view("p1", TranscriptView::Log),
            "no change"
        );
        assert!(
            !model.remember_transcript_view("p2", TranscriptView::Chat),
            "Chat is what a pane not named opens in"
        );
        assert!(model.remember_transcript_view("p3", TranscriptView::Log));
        assert!(model.remember_transcript_view("p3", TranscriptView::Chat));
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(file["transcript_views"], json!({ "p1": "log" }));
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.transcript_views.get("p1"), TranscriptView::Log);
        for pane in ["p2", "p3"] {
            assert_eq!(
                loaded.transcript_views.get(pane),
                TranscriptView::Chat,
                "{pane}"
            );
        }
    }

    #[test]
    fn retain_transcript_views_drops_panes_it_refuses() {
        let mut model = model_with(vec![session("s1")]);
        model.remember_transcript_view("p1", TranscriptView::Log);
        model.remember_transcript_view("p2", TranscriptView::Log);
        assert!(model.retain_transcript_views(|pane| pane == "p1"));
        assert!(
            !model.retain_transcript_views(|pane| pane == "p1"),
            "nothing more to drop"
        );
        assert_eq!(model.transcript_view("p1"), TranscriptView::Log);
        assert_eq!(model.transcript_view("p2"), TranscriptView::Chat);
    }

    #[test]
    fn move_sessions_moves_a_view_to_the_target_host() {
        let mut views = SessionViews::default();
        assert!(views.remember("ssh:dev", "d1", PaneView::Chat));
        assert!(views.remember("ssh:dev", "d2", PaneView::Summary));
        assert!(views.move_sessions("ssh:dev", "box.tail.ts.net", &["d1".to_owned()]));
        assert_eq!(views.get("box.tail.ts.net", "d1"), PaneView::Chat);
        assert_eq!(
            views.get("ssh:dev", "d1"),
            PaneView::Terminal,
            "moved, not copied"
        );
        assert_eq!(
            views.get("ssh:dev", "d2"),
            PaneView::Summary,
            "an id not named stays under its host"
        );
        assert_eq!(
            serde_json::to_value(&views).expect("serialize"),
            json!({
                "box.tail.ts.net": { "d1": "chat" },
                "ssh:dev": { "d2": "summary" },
            })
        );
    }

    #[test]
    fn move_sessions_keeps_the_targets_own_view() {
        let mut views = SessionViews::default();
        assert!(views.remember("ssh:dev", "d1", PaneView::Chat));
        assert!(views.remember("box.tail.ts.net", "d1", PaneView::Summary));
        assert!(views.move_sessions("ssh:dev", "box.tail.ts.net", &["d1".to_owned()]));
        assert_eq!(views.get("box.tail.ts.net", "d1"), PaneView::Summary);
        assert_eq!(
            serde_json::to_value(&views).expect("serialize"),
            json!({ "box.tail.ts.net": { "d1": "summary" } }),
            "the target's own view wins and the old one is dropped"
        );
    }

    #[test]
    fn move_sessions_leaves_ids_not_named_under_the_old_host() {
        let mut views = SessionViews::default();
        assert!(views.remember("ssh:dev", "d1", PaneView::Chat));
        assert!(
            !views.move_sessions("ssh:dev", "local", &["s9".to_owned()]),
            "an id the old host does not hold moves nothing"
        );
        assert!(
            !views.move_sessions("gone", "local", &["d1".to_owned()]),
            "a host with no views moves nothing"
        );
        assert!(
            !views.move_sessions("ssh:dev", "ssh:dev", &["d1".to_owned()]),
            "moving a host onto itself changes nothing"
        );
        assert_eq!(
            serde_json::to_value(&views).expect("serialize"),
            json!({ "ssh:dev": { "d1": "chat" } })
        );
    }

    #[test]
    fn move_sessions_drops_an_emptied_host() {
        let mut views = SessionViews::default();
        assert!(views.remember("ssh:dev", "d1", PaneView::Chat));
        assert!(views.move_sessions("ssh:dev", "local", &["d1".to_owned()]));
        assert_eq!(
            serde_json::to_value(&views).expect("serialize"),
            json!({ "local": { "d1": "chat" } }),
            "the emptied host key is not written"
        );
    }

    #[test]
    fn a_hosts_views_survive_a_switch_to_another_host_and_a_save_there() {
        let dir = TestDir::new("session-views-hosts");
        let mut model = model_with(vec![session("a1")]);
        model.remember_session_view("local", "a1", PaneView::Chat);
        let remote = HostKey::Remote("ssh:dev".to_owned());
        model.apply(
            &remote,
            &DaemonMessage::Sessions {
                sessions: vec![session("b1")],
            },
        );
        model.remember_session_view("ssh:dev", "b1", PaneView::Chat);
        model.drop_ended_session_views(&remote);
        save_ui_state(&dir.0, model.ui_state()).expect("save on host B");
        let mut back = SidebarModel::new(load_ui_state(&dir.0));
        back.apply(
            &HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![session("a1")],
            },
        );
        back.drop_ended_session_views(&HostKey::Local);
        assert_eq!(back.session_view("local", "a1"), PaneView::Chat);
        assert_eq!(back.session_view("ssh:dev", "b1"), PaneView::Chat);
    }

    #[test]
    fn ui_state_without_popouts_loads_empty() {
        let older: UiState = serde_json::from_value(json!({ "sidebar_collapsed": true }))
            .expect("a file from before pop-outs were saved");
        assert_eq!(older.popouts, Vec::<SavedPopout>::new());
        let null: UiState =
            serde_json::from_value(json!({ "popouts": null })).expect("a null list");
        assert_eq!(null.popouts, Vec::<SavedPopout>::new());
    }

    #[test]
    fn ui_state_skips_an_undecodable_popout() {
        let dir = TestDir::new("bad-popouts");
        let file = json!({
            "sidebar_collapsed": true,
            "popouts": [
                { "key": { "kind": "pane", "tab_id": "t1", "pane_id": "p1" }, "window": null },
                { "key": { "kind": "window", "id": "w1" } },
                { "key": { "kind": "tab" } },
                "not a pop-out",
                { "key": { "kind": "pane", "tab_id": "t2", "pane_id": "p2" } },
            ],
        });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(loaded.sidebar_collapsed, "the rest of the file still loads");
        assert_eq!(
            loaded.popouts,
            vec![pane_popout("t1", "p1"), pane_popout("t2", "p2")],
            "only the entries that decode stay, in their order"
        );
    }

    #[test]
    fn ui_state_with_a_non_list_popouts_keeps_every_other_setting() {
        let dir = TestDir::new("non-list-popouts");
        let not_lists = [
            json!(5),
            json!("t1"),
            json!(true),
            json!({ "key": { "kind": "tab", "tab_id": "t1" } }),
        ];
        for popouts in not_lists {
            let file = json!({ "sidebar_collapsed": true, "popouts": popouts });
            std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
            let loaded = load_ui_state(&dir.0);
            assert!(
                loaded.sidebar_collapsed,
                "{popouts}: the rest of the file loads"
            );
            assert_eq!(
                loaded.popouts,
                Vec::<SavedPopout>::new(),
                "{popouts}: no pop-out reopens"
            );
        }
    }

    #[test]
    fn a_saved_popout_with_a_bad_place_keeps_its_key() {
        let dir = TestDir::new("bad-popout-place");
        let file = json!({
            "popouts": [
                { "key": { "kind": "pane", "tab_id": "t1", "pane_id": "p1" }, "window": "nowhere" },
                { "key": { "kind": "pane", "tab_id": "t2", "pane_id": "p2" }, "window": { "x": "left" } },
                { "key": { "kind": "nowhere" }, "window": null },
            ],
        });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        assert_eq!(
            load_ui_state(&dir.0).popouts,
            vec![pane_popout("t1", "p1"), pane_popout("t2", "p2")],
            "a bad place loads as none; only the entry whose key does not decode is dropped"
        );
    }

    fn tailnet_host(name: &str, port: u16) -> SavedHost {
        SavedHost {
            kind: crate::connection_picker::HostKind::Tailnet,
            name: name.to_owned(),
            port,
            remote_command: None,
            host_fingerprint: None,
            enabled: true,
        }
    }

    fn ssh_host(name: &str, remote_command: Option<&str>) -> SavedHost {
        SavedHost {
            kind: crate::connection_picker::HostKind::Ssh,
            name: name.to_owned(),
            port: 0,
            remote_command: remote_command.map(str::to_owned),
            host_fingerprint: None,
            enabled: true,
        }
    }

    #[test]
    fn a_disabled_saved_host_round_trips() {
        let dir = TestDir::new("disabled-saved-host");
        let off = SavedHost {
            enabled: false,
            ..tailnet_host("box.tail1234.ts.net", 9443)
        };
        let state = UiState {
            saved_hosts: vec![off, ssh_host("devbox", None)],
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0), state, "the flag survives the load");
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
                .expect("JSON");
        assert_eq!(
            file["saved_hosts"],
            json!([
                { "name": "box.tail1234.ts.net", "port": 9443, "enabled": false },
                { "kind": "ssh", "name": "devbox" },
            ]),
            "only a disabled host writes the flag"
        );
    }

    #[test]
    fn ssh_saved_host_round_trips_with_kind_and_remote_command() {
        let dir = TestDir::new("ssh-saved-hosts");
        let devbox = ssh_host("Me@DevBox:2222", Some("C:\\rt\\rustling-tulipd.exe bridge"));
        let state = UiState {
            saved_hosts: vec![devbox, ssh_host("devbox", None)],
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0), state, "kept exactly as typed");
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
                .expect("JSON");
        assert_eq!(
            file["saved_hosts"][0],
            json!({
                "kind": "ssh",
                "name": "Me@DevBox:2222",
                "remote_command": "C:\\rt\\rustling-tulipd.exe bridge",
            })
        );
        assert_eq!(
            file["saved_hosts"][1],
            json!({ "kind": "ssh", "name": "devbox" }),
            "no port and no remote command"
        );
    }

    #[test]
    fn an_unknown_kind_is_dropped_on_load() {
        let dir = TestDir::new("unknown-host-kind");
        let file = json!({
            "saved_hosts": [
                { "kind": "mosh", "name": "devbox" },
                { "kind": "ssh", "name": "devbox" },
                { "kind": "ssh", "name": "-oProxyCommand=calc" },
                { "kind": "ssh", "name": "devbox", "port": 22, "remote_command": " " },
            ],
        });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(
            loaded.saved_hosts,
            [ssh_host("devbox", None), ssh_host("devbox", None)],
            "an unknown kind and a refused host string are dropped; a stray port and a blank command are not kept"
        );
    }

    #[test]
    fn a_record_without_kind_is_tailnet() {
        let dir = TestDir::new("host-kind-default");
        let host = json!({ "name": "box.tail1234.ts.net", "port": 9443 });
        let file = json!({ "saved_hosts": [host.clone()] });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        let tailnet = tailnet_host("box.tail1234.ts.net", 9443);
        assert_eq!(loaded.saved_hosts, std::slice::from_ref(&tailnet));
        save_ui_state(&dir.0, &loaded).expect("save");
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
                .expect("JSON");
        assert_eq!(
            saved["saved_hosts"][0], host,
            "a tailnet record is written without a kind"
        );
    }

    #[test]
    fn a_saved_ssh_host_without_a_host_fingerprint_loads_and_resaves_unchanged() {
        let dir = TestDir::new("ssh-host-without-fingerprint");
        let file = json!({ "saved_hosts": [{ "kind": "ssh", "name": "me@box" }] });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(
            loaded.saved_hosts,
            [ssh_host("me@box", None)],
            "a record without a host key loads with none"
        );
        save_ui_state(&dir.0, &loaded).expect("save");
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
                .expect("JSON");
        assert!(
            saved["saved_hosts"][0].get("host_fingerprint").is_none(),
            "a record without one writes no key: {saved}"
        );
    }

    #[test]
    fn a_saved_ssh_host_fingerprint_round_trips() {
        let dir = TestDir::new("ssh-host-fingerprint");
        let file = json!({
            "saved_hosts": [{ "kind": "ssh", "name": "me@box", "host_fingerprint": "SHA256:abc" }],
        });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        let record = SavedHost {
            host_fingerprint: Some("SHA256:abc".to_owned()),
            ..ssh_host("me@box", None)
        };
        assert_eq!(loaded.saved_hosts, [record]);
        save_ui_state(&dir.0, &loaded).expect("save");
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
                .expect("JSON");
        assert_eq!(saved["saved_hosts"][0], file["saved_hosts"][0]);
    }

    #[test]
    fn saved_hosts_round_trip() {
        let dir = TestDir::new("saved-hosts");
        let state = UiState {
            saved_hosts: vec![
                tailnet_host("box.tail1234.ts.net", 9443),
                tailnet_host("laptop.tail1234.ts.net", 8787),
            ],
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0), state);
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
                .expect("JSON");
        assert_eq!(
            file["saved_hosts"][1],
            json!({ "name": "laptop.tail1234.ts.net", "port": 8787 })
        );

        std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
        assert_eq!(
            load_ui_state(&dir.0).saved_hosts,
            [] as [SavedHost; 0],
            "absent is no saved host"
        );
    }

    #[test]
    fn ui_state_without_perf_tracked_loads_as_default() {
        let dir = TestDir::new("perf-tracked-v0-5-1-alpha");
        let file = v0_5_1_alpha_ui_file();
        assert!(file.get("perf_tracked").is_none(), "a released shape");
        let ui = load_released(&dir, &file);
        assert_eq!(ui.perf_tracked, None, "absent is This PC alone");
    }

    #[test]
    fn perf_tracked_round_trips() {
        for (name, tracked) in [
            (
                "perf-tracked-two",
                vec!["local".to_owned(), "box".to_owned()],
            ),
            ("perf-tracked-none", Vec::new()),
        ] {
            let dir = TestDir::new(name);
            let state = UiState {
                perf_tracked: Some(tracked.clone()),
                ..UiState::default()
            };
            save_ui_state(&dir.0, &state).expect("save");
            assert_eq!(load_ui_state(&dir.0).perf_tracked, Some(tracked));
        }
    }

    #[test]
    fn host_session_counts_round_trip() {
        let dir = TestDir::new("host-session-counts");
        let state = UiState {
            host_session_counts: BTreeMap::from([
                ("box.tail1234.ts.net".to_owned(), 3),
                ("laptop.tail1234.ts.net".to_owned(), 0),
            ]),
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0), state);
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
                .expect("JSON");
        assert_eq!(
            file["host_session_counts"],
            json!({ "box.tail1234.ts.net": 3, "laptop.tail1234.ts.net": 0 })
        );
        std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
        assert!(
            load_ui_state(&dir.0).host_session_counts.is_empty(),
            "absent is no host recorded"
        );
    }

    #[test]
    fn set_host_session_count_reports_a_change_only() {
        let mut model = SidebarModel::default();
        let host = "box.tail1234.ts.net";
        assert_eq!(model.host_session_count(host), None);
        assert!(model.set_host_session_count(host, 2), "first record");
        assert!(!model.set_host_session_count(host, 2), "same value");
        assert!(model.set_host_session_count(host, 0), "changed");
        assert_eq!(model.host_session_count(host), Some(0));
        assert_eq!(model.host_session_count("other.tail1234.ts.net"), None);
        assert!(model.forget_host_session_count(host), "dropped");
        assert!(!model.forget_host_session_count(host), "nothing left");
        assert_eq!(model.host_session_count(host), None);
    }

    #[test]
    fn a_hand_edited_bad_saved_host_is_dropped_on_load() {
        let dir = TestDir::new("bad-saved-hosts");
        let file = json!({
            "sidebar_collapsed": true,
            "saved_hosts": [
                { "name": "box.tail1234.ts.net", "port": 9443 },
                { "name": "evil.example/ws", "port": 8787 },
                { "name": "user@box.tail1234.ts.net", "port": 8787 },
                { "name": "box", "port": 8787 },
                { "name": "zero.tail1234.ts.net", "port": 0 },
                { "name": "big.tail1234.ts.net", "port": 70000 },
                { "name": "Up.Tail1234.ts.net.", "port": 8787 },
                "not a host",
            ],
        });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(loaded.sidebar_collapsed, "the rest of the file still loads");
        assert_eq!(
            loaded.saved_hosts,
            [
                tailnet_host("box.tail1234.ts.net", 9443),
                tailnet_host("up.tail1234.ts.net", 8787),
            ],
            "only the hosts whose name passes the DNS check and whose port is 1 to 65535 stay"
        );
    }

    #[test]
    fn spawn_defaults_from_released_files_still_load() {
        let dir = TestDir::new("spawn-defaults");
        let load = |text: &str| {
            std::fs::write(dir.0.join(UI_FILE), text).expect("write");
            load_ui_state(&dir.0).spawn
        };
        let v0_5_1 = load(r#"{ "sidebar_collapsed": true, "spawn": { "trusted": true } }"#);
        assert!(v0_5_1.trusted, "the v0.5.1-alpha default loads");
        assert!(v0_5_1.bypass_owed(), "a trusted default is owed");

        let v0_7_0 = load(r#"{ "spawn": { "trusted": true, "last_trusted": false } }"#);
        assert_eq!(
            v0_7_0.last_trusted,
            Some(false),
            "the v0.7.0 last choice loads"
        );
        assert!(!v0_7_0.bypass_owed(), "an untrusted last choice wins");

        let last = load(r#"{ "spawn": { "last_trusted": true } }"#);
        assert!(last.bypass_owed(), "a trusted last choice is owed");

        let retired = load(
            r#"{ "spawn": { "trusted": true, "permission_mode": "plan", "claude_provider": "deepseek" } }"#,
        );
        assert_eq!(retired, v0_5_1, "the retired Claude keys load ignored");

        let none = load(r#"{ "sidebar_collapsed": true }"#);
        assert_eq!(none, SpawnDefaults::default(), "a file without the key");
        assert!(!none.bypass_owed());

        save_ui_state(&dir.0, &UiState::default()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        assert!(
            !text.contains("\"trusted"),
            "a default save writes no trusted key: {text}"
        );

        let moved = SpawnDefaults {
            trusted: true,
            last_trusted: None,
            trusted_moved: BTreeSet::from(["@local".to_owned()]),
        };
        let state = UiState {
            spawn: moved.clone(),
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0).spawn, moved, "round trips");
    }

    #[test]
    fn mark_trusted_moved_records_each_host_once() {
        let mut model = SidebarModel::new(UiState::default());
        assert!(model.mark_trusted_moved(&HostKey::Local));
        assert!(model.mark_trusted_moved(&HostKey::Remote("ssh:box".to_owned())));
        assert!(
            !model.mark_trusted_moved(&HostKey::Local),
            "a second call records nothing"
        );
        assert_eq!(
            model.ui_state().spawn.trusted_moved,
            BTreeSet::from(["@local".to_owned(), "ssh:box".to_owned()])
        );
    }

    #[test]
    fn settings_groups_missing_from_an_older_file_default_on() {
        let dir = TestDir::new("settings-groups");
        std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(loaded.general.copy_on_select);
        assert!(loaded.title.show_count);
        assert!(loaded.title.suffix);
        assert_eq!(loaded.title.count, CountMode::NeedsYou);

        std::fs::write(dir.0.join(UI_FILE), r#"{ "title": { "suffix": false } }"#).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(loaded.title.show_count, "a group missing a field fills it");
        assert!(!loaded.title.suffix);
    }

    #[test]
    fn count_mode_loads_needs_you_when_missing_or_unknown() {
        let dir = TestDir::new("count-mode");
        let mut model = SidebarModel::new(UiState::default());
        assert_eq!(
            model.ui_state().title.count,
            CountMode::NeedsYou,
            "the default"
        );
        for (mode, saved) in [
            (CountMode::Busy, "busy"),
            (CountMode::Idle, "idle"),
            (CountMode::NeedsYou, "needs_you"),
        ] {
            assert!(model.set_count_mode(mode), "{saved}");
            assert!(!model.set_count_mode(mode), "unchanged");
            save_ui_state(&dir.0, model.ui_state()).expect("save");
            let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
            let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(written["title"]["count"], saved);
            assert_eq!(load_ui_state(&dir.0).title.count, mode);
        }

        for older in [
            r#"{ "sidebar_collapsed": true }"#,
            r#"{ "title": { "suffix": false } }"#,
        ] {
            std::fs::write(dir.0.join(UI_FILE), older).expect("write");
            assert_eq!(
                load_ui_state(&dir.0).title.count,
                CountMode::NeedsYou,
                "{older}"
            );
        }

        let unknown = r#"{ "title": { "suffix": false, "count": "newest" } }"#;
        std::fs::write(dir.0.join(UI_FILE), unknown).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.title.count, CountMode::NeedsYou);
        assert!(!loaded.title.suffix, "the rest of the group loads");
    }

    #[test]
    fn viewer_markdown_rendered_defaults_on() {
        assert!(UiState::default().viewer_markdown_rendered);
    }

    #[test]
    fn a_file_without_the_key_loads_rendered() {
        let dir = TestDir::new("viewer-markdown-rendered");
        std::fs::write(dir.0.join(UI_FILE), r#"{ "diff_highlight": false }"#).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(
            !loaded.diff_highlight,
            "the file was read: its highlight toggle is not the default"
        );
        assert!(loaded.viewer_markdown_rendered);
    }

    /// The Ctrl+click gestures replaced the `open_text_externally` setting:
    /// a released file carrying it, either way, loads every other value,
    /// and a save leaves it out.
    #[test]
    fn a_released_file_with_open_text_externally_still_loads() {
        for value in [true, false] {
            let dir = TestDir::new(&format!("open-text-externally-{value}"));
            let mut file = v0_5_1_alpha_ui_file();
            file["general"]["open_text_externally"] = serde_json::json!(value);
            let ui = load_released(&dir, &file);
            let id = ui.theme.clone().expect("the migrated theme is selected");
            assert_eq!(ui, released_values(Some(id), released_general()), "{value}");

            save_ui_state(&dir.0, &ui).expect("save");
            let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read the save");
            let saved: serde_json::Value = serde_json::from_str(&text).expect("the save is JSON");
            assert_eq!(
                saved["general"].get("open_text_externally"),
                None,
                "a save no longer writes the key: {saved}"
            );
        }
    }

    #[test]
    fn leaf_density_round_trips_and_loads_comfortable_when_missing_or_unknown() {
        let dir = TestDir::new("leaf-density");
        let mut model = SidebarModel::new(UiState::default());
        assert_eq!(
            model.leaf_density(),
            LeafDensity::Comfortable,
            "the default"
        );
        assert!(model.set_leaf_density(LeafDensity::Compact));
        assert!(!model.set_leaf_density(LeafDensity::Compact), "unchanged");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(saved["general"]["leaf_density"], "compact");
        assert_eq!(
            load_ui_state(&dir.0).general.leaf_density,
            LeafDensity::Compact
        );

        for older in [
            r#"{ "sidebar_collapsed": true }"#,
            r#"{ "general": { "copy_on_select": false } }"#,
        ] {
            std::fs::write(dir.0.join(UI_FILE), older).expect("write");
            let loaded = load_ui_state(&dir.0);
            assert_eq!(
                loaded.general.leaf_density,
                LeafDensity::Comfortable,
                "{older}"
            );
        }

        let unknown = r#"{ "general": { "copy_on_select": false, "leaf_density": "dense" } }"#;
        std::fs::write(dir.0.join(UI_FILE), unknown).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.general.leaf_density, LeafDensity::Comfortable);
        assert!(
            !loaded.general.copy_on_select,
            "the rest of the group loads"
        );
    }

    #[test]
    fn an_old_native_ui_json_loads_with_detailed_logging_off() {
        let dir = TestDir::new("detailed-logging");
        for older in [
            r#"{ "sidebar_collapsed": true }"#,
            r#"{ "general": { "copy_on_select": false } }"#,
        ] {
            std::fs::write(dir.0.join(UI_FILE), older).expect("write");
            assert!(!load_ui_state(&dir.0).general.detailed_logging, "{older}");
        }

        std::fs::write(
            dir.0.join(UI_FILE),
            r#"{ "general": { "detailed_logging": true } }"#,
        )
        .expect("write");
        assert!(load_ui_state(&dir.0).general.detailed_logging);
    }

    #[test]
    fn sessions_under_repos_round_trips_and_loads_every_when_missing_or_unknown() {
        let dir = TestDir::new("sessions-under-repos");
        let mut model = SidebarModel::new(UiState::default());
        assert_eq!(
            model.sessions_under_repos(),
            SessionsUnderRepos::Every,
            "the default"
        );
        for (mode, saved) in [
            (SessionsUnderRepos::Busy, "busy"),
            (SessionsUnderRepos::None, "none"),
            (SessionsUnderRepos::Every, "every"),
        ] {
            assert!(model.set_sessions_under_repos(mode), "{saved}");
            assert!(!model.set_sessions_under_repos(mode), "unchanged");
            save_ui_state(&dir.0, model.ui_state()).expect("save");
            let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
            let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(written["general"]["sessions_under_repos"], saved);
            assert_eq!(load_ui_state(&dir.0).general.sessions_under_repos, mode);
        }

        for older in [
            r#"{ "sidebar_collapsed": true }"#,
            r#"{ "general": { "copy_on_select": false } }"#,
        ] {
            std::fs::write(dir.0.join(UI_FILE), older).expect("write");
            assert_eq!(
                load_ui_state(&dir.0).general.sessions_under_repos,
                SessionsUnderRepos::Every,
                "{older}"
            );
        }

        let unknown =
            r#"{ "general": { "copy_on_select": false, "sessions_under_repos": "all" } }"#;
        std::fs::write(dir.0.join(UI_FILE), unknown).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(
            loaded.general.sessions_under_repos,
            SessionsUnderRepos::Every
        );
        assert!(
            !loaded.general.copy_on_select,
            "the rest of the group loads"
        );
    }

    #[test]
    fn show_finished_subagents_round_trips_and_loads_true_when_missing() {
        let dir = TestDir::new("show-finished-subagents");
        let mut model = SidebarModel::new(UiState::default());
        assert!(model.show_finished_subagents(), "the default shows them");
        assert!(model.set_show_finished_subagents(false));
        assert!(!model.set_show_finished_subagents(false), "unchanged");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(saved["general"]["show_finished_subagents"], json!(false));
        assert!(!load_ui_state(&dir.0).general.show_finished_subagents);

        for older in [
            r#"{ "sidebar_collapsed": true }"#,
            r#"{ "general": { "copy_on_select": false } }"#,
        ] {
            std::fs::write(dir.0.join(UI_FILE), older).expect("write");
            assert!(
                load_ui_state(&dir.0).general.show_finished_subagents,
                "{older}"
            );
        }
    }

    #[test]
    fn subagent_rows_round_trips_and_never_writes_the_old_key() {
        let dir = TestDir::new("subagent-rows");
        let mut model = SidebarModel::new(UiState::default());
        assert_eq!(
            model.subagent_rows(),
            SubagentRows::Comfortable,
            "the default"
        );
        for (rows, saved) in [
            (SubagentRows::Compact, "compact"),
            (SubagentRows::FinishedCompact, "finished_compact"),
            (SubagentRows::Comfortable, "comfortable"),
        ] {
            assert!(model.set_subagent_rows(rows), "{saved}");
            assert!(!model.set_subagent_rows(rows), "unchanged");
            save_ui_state(&dir.0, model.ui_state()).expect("save");
            let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
            let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(written["general"]["subagent_rows"], saved);
            assert!(
                written["general"].get("finished_subagent_rows").is_none(),
                "the old key is not written: {text}"
            );
            assert_eq!(load_ui_state(&dir.0).general.subagent_rows, rows);
        }
    }

    #[test]
    fn a_file_with_neither_rows_key_loads_comfortable() {
        let dir = TestDir::new("subagent-rows-missing");
        for older in [
            r#"{ "sidebar_collapsed": true }"#,
            r#"{ "general": { "copy_on_select": false } }"#,
        ] {
            std::fs::write(dir.0.join(UI_FILE), older).expect("write");
            assert_eq!(
                load_ui_state(&dir.0).general.subagent_rows,
                SubagentRows::Comfortable,
                "{older}"
            );
        }
    }

    /// `native-ui.json` as v0.15.0-alpha wrote it, its General group holding
    /// `leaf_density` and, when `Some`, `finished_subagent_rows`; every other
    /// General key away from its default.
    fn v0_15_0_alpha_ui_file(leaf_density: &str, rows: Option<&str>) -> serde_json::Value {
        let mut general = serde_json::json!({
            "copy_on_select": false,
            "click_through_inactive_pane": false,
            "leaf_density": leaf_density,
            "show_finished_subagents": false,
            "sessions_under_repos": "busy",
            "repo_sort": "active",
            "check_updates": false,
            "detailed_logging": true
        });
        if let Some(rows) = rows {
            general["finished_subagent_rows"] = serde_json::json!(rows);
        }
        serde_json::json!({ "sidebar_collapsed": true, "general": general })
    }

    /// The General group the v0.15.0-alpha file of `leaf_density` and `rows`
    /// loads as; the rest of the group is checked to load too.
    fn loaded_v0_15_0_alpha(name: &str, leaf_density: &str, rows: Option<&str>) -> SubagentRows {
        let dir = TestDir::new(name);
        let file = v0_15_0_alpha_ui_file(leaf_density, rows);
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let ui = load_ui_state(&dir.0);
        assert!(ui.sidebar_collapsed, "the rest of the file loads");
        let general = ui.general;
        assert!(!general.copy_on_select, "the rest of the group loads");
        assert!(!general.click_through_inactive_pane);
        assert!(!general.show_finished_subagents);
        assert_eq!(general.sessions_under_repos, SessionsUnderRepos::Busy);
        assert_eq!(general.repo_sort, RepoSort::Active);
        assert!(!general.check_updates);
        assert!(general.detailed_logging);
        general.subagent_rows
    }

    #[test]
    fn a_v0_15_0_alpha_comfortable_follow_file_loads_comfortable() {
        assert_eq!(
            loaded_v0_15_0_alpha("v0-15-comfortable-follow", "comfortable", Some("follow")),
            SubagentRows::Comfortable
        );
    }

    #[test]
    fn a_v0_15_0_alpha_comfortable_compact_file_loads_finished_compact() {
        assert_eq!(
            loaded_v0_15_0_alpha("v0-15-comfortable-compact", "comfortable", Some("compact")),
            SubagentRows::FinishedCompact
        );
    }

    #[test]
    fn a_v0_15_0_alpha_compact_follow_file_loads_compact() {
        assert_eq!(
            loaded_v0_15_0_alpha("v0-15-compact-follow", "compact", Some("follow")),
            SubagentRows::Compact
        );
    }

    #[test]
    fn a_v0_15_0_alpha_compact_compact_file_loads_compact() {
        assert_eq!(
            loaded_v0_15_0_alpha("v0-15-compact-compact", "compact", Some("compact")),
            SubagentRows::Compact
        );
    }

    #[test]
    fn a_v0_15_0_alpha_comfortable_file_without_the_rows_key_loads_comfortable() {
        assert_eq!(
            loaded_v0_15_0_alpha("v0-15-comfortable-missing", "comfortable", None),
            SubagentRows::Comfortable
        );
    }

    #[test]
    fn an_unknown_old_rows_value_reads_as_follow() {
        assert_eq!(
            loaded_v0_15_0_alpha("v0-15-comfortable-dense", "comfortable", Some("dense")),
            SubagentRows::Comfortable
        );
        assert_eq!(
            loaded_v0_15_0_alpha("v0-15-compact-dense", "compact", Some("dense")),
            SubagentRows::Compact
        );
    }

    #[test]
    fn an_unknown_new_rows_value_derives_from_the_old_key() {
        let dir = TestDir::new("subagent-rows-unknown");
        let file = r#"{ "general": { "copy_on_select": false, "subagent_rows": "dense",
            "finished_subagent_rows": "compact" } }"#;
        std::fs::write(dir.0.join(UI_FILE), file).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.general.subagent_rows, SubagentRows::FinishedCompact);
        assert!(
            !loaded.general.copy_on_select,
            "the rest of the group loads"
        );
    }

    #[test]
    fn a_saved_new_rows_value_wins_over_the_old_key() {
        let dir = TestDir::new("subagent-rows-both");
        let file = r#"{ "general": { "leaf_density": "compact", "subagent_rows": "comfortable",
            "finished_subagent_rows": "compact" } }"#;
        std::fs::write(dir.0.join(UI_FILE), file).expect("write");
        assert_eq!(
            load_ui_state(&dir.0).general.subagent_rows,
            SubagentRows::Comfortable
        );
    }

    #[test]
    fn a_v0_5_1_alpha_ui_file_loads_show_finished_subagents_and_compact_rows() {
        let dir = TestDir::new("released-subagent-rows");
        let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
        assert!(ui.general.show_finished_subagents, "it shows them");
        assert_eq!(
            ui.general.subagent_rows,
            SubagentRows::Compact,
            "its compact leaf density drew every subagent row compact"
        );
    }

    /// The leaf of a session with `status`, `background`, `unseen` and
    /// `attention` set.
    fn busy_leaf(status: SessionStatus, background: bool, unseen: bool, attention: bool) -> Leaf {
        let mut s = session("s1");
        s.status = status;
        s.background = background;
        let id = s.id.clone();
        let marked = |on: bool| -> HashSet<String> { on.then(|| id.clone()).into_iter().collect() };
        leaf(&s, &marked(attention), &marked(unseen), false, &[])
    }

    #[test]
    fn sessions_under_repos_every_shows_every_leaf() {
        for status in [
            SessionStatus::Working,
            SessionStatus::AwaitingInput,
            SessionStatus::Idle,
            SessionStatus::Stopped,
        ] {
            assert!(SessionsUnderRepos::Every.shows(&busy_leaf(status, false, false, false)));
        }
    }

    #[test]
    fn sessions_under_repos_busy_shows_only_the_sessions_still_at_work() {
        let busy = SessionsUnderRepos::Busy;
        assert!(busy.shows(&busy_leaf(SessionStatus::Working, false, false, false)));
        assert!(busy.shows(&busy_leaf(
            SessionStatus::AwaitingInput,
            false,
            false,
            false
        )));
        assert!(busy.shows(&busy_leaf(SessionStatus::Spawning, false, false, false)));
        assert!(busy.shows(&busy_leaf(SessionStatus::Error, false, false, false)));
        assert!(
            busy.shows(&busy_leaf(SessionStatus::Idle, true, false, false)),
            "background work still runs"
        );
        assert!(
            busy.shows(&busy_leaf(SessionStatus::Idle, false, true, false)),
            "its finish is unseen"
        );
        assert!(
            busy.shows(&busy_leaf(SessionStatus::Idle, false, false, true)),
            "it needs the owner"
        );
        assert!(
            !busy.shows(&busy_leaf(SessionStatus::Idle, false, false, false)),
            "an idle session"
        );
        assert!(
            !busy.shows(&busy_leaf(SessionStatus::Stopped, false, false, false)),
            "an ended one"
        );
        assert!(
            busy.shows(&busy_leaf(SessionStatus::Stopped, false, false, true)),
            "an ended one still needing the owner"
        );
    }

    #[test]
    fn sessions_under_repos_none_hides_every_leaf() {
        for status in [
            SessionStatus::Working,
            SessionStatus::AwaitingInput,
            SessionStatus::Idle,
            SessionStatus::Stopped,
            SessionStatus::Error,
        ] {
            assert!(
                !SessionsUnderRepos::None.shows(&busy_leaf(status, true, true, true)),
                "no leaf shows"
            );
        }
    }

    #[test]
    fn repo_sort_round_trips_and_loads_needs_you_when_missing_or_unknown() {
        let dir = TestDir::new("repo-sort");
        let mut model = SidebarModel::new(UiState::default());
        assert_eq!(model.repo_sort(), RepoSort::NeedsYou, "the default");
        for (sort, saved) in [
            (RepoSort::Manual, "manual"),
            (RepoSort::Active, "active"),
            (RepoSort::NeedsYou, "needs_you"),
        ] {
            assert!(model.set_repo_sort(sort), "{saved}");
            assert!(!model.set_repo_sort(sort), "unchanged");
            save_ui_state(&dir.0, model.ui_state()).expect("save");
            let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
            let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(written["general"]["repo_sort"], saved);
            assert_eq!(load_ui_state(&dir.0).general.repo_sort, sort);
        }

        for older in [
            r#"{ "sidebar_collapsed": true }"#,
            r#"{ "general": { "copy_on_select": false } }"#,
        ] {
            std::fs::write(dir.0.join(UI_FILE), older).expect("write");
            assert_eq!(
                load_ui_state(&dir.0).general.repo_sort,
                RepoSort::NeedsYou,
                "{older}"
            );
        }

        let unknown = r#"{ "general": { "copy_on_select": false, "repo_sort": "newest" } }"#;
        std::fs::write(dir.0.join(UI_FILE), unknown).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.general.repo_sort, RepoSort::NeedsYou);
        assert!(
            !loaded.general.copy_on_select,
            "the rest of the group loads"
        );
    }

    #[test]
    fn phone_order_round_trips_and_loads_manual_when_missing_or_unknown() {
        let dir = TestDir::new("phone-order");
        // A file from before the order was saved has no `phone_order`.
        std::fs::write(
            dir.0.join(UI_FILE),
            r#"{ "sidebar_collapsed": true, "saved_hosts": [] }"#,
        )
        .expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.phone_order, PhoneOrder::Manual, "a file without it");
        assert!(loaded.sidebar_collapsed, "the rest loads");

        std::fs::write(dir.0.join(UI_FILE), r#"{ "phone_order": "by_colour" }"#).expect("write");
        assert_eq!(
            load_ui_state(&dir.0).phone_order,
            PhoneOrder::Manual,
            "an unknown value"
        );

        let mut model = SidebarModel::new(UiState::default());
        assert_eq!(
            model.ui_state().phone_order,
            PhoneOrder::Manual,
            "the default"
        );
        for (order, saved) in [
            (PhoneOrder::Alphabetical, "alphabetical"),
            (PhoneOrder::DesktopTabs, "desktop_tabs"),
            (PhoneOrder::Manual, "manual"),
        ] {
            model.set_phone_order(order);
            save_ui_state(&dir.0, model.ui_state()).expect("save");
            let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
            let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(written["phone_order"], saved);
            assert_eq!(load_ui_state(&dir.0).phone_order, order, "{saved}");
        }
    }

    #[test]
    fn a_v0_18_needs_you_first_order_loads_as_manual_with_the_switch_on() {
        let dir = TestDir::new("needs-you-v018");
        std::fs::write(
            dir.0.join(UI_FILE),
            r#"{ "phone_order": "needs_you_first" }"#,
        )
        .expect("write");

        let loaded = load_ui_state(&dir.0);

        assert_eq!(
            loaded.phone_order,
            PhoneOrder::Manual,
            "the order is Manual"
        );
        assert!(
            loaded.phone_needs_you_first,
            "the old order is the switch now"
        );
    }

    #[test]
    fn an_explicit_needs_you_switch_wins_over_the_old_order() {
        let dir = TestDir::new("needs-you-explicit");
        std::fs::write(
            dir.0.join(UI_FILE),
            r#"{ "phone_order": "needs_you_first", "phone_needs_you_first": false }"#,
        )
        .expect("write");

        let loaded = load_ui_state(&dir.0);

        assert_eq!(loaded.phone_order, PhoneOrder::Manual);
        assert!(!loaded.phone_needs_you_first, "the saved switch wins");
    }

    #[test]
    fn the_needs_you_switch_round_trips() {
        let dir = TestDir::new("needs-you-round-trip");
        let mut model = SidebarModel::new(UiState::default());
        assert!(
            !model.ui_state().phone_needs_you_first,
            "off unless saved on"
        );

        model.set_phone_needs_you_first(true);
        save_ui_state(&dir.0, model.ui_state()).expect("save");

        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        assert!(
            text.contains(r#""phone_needs_you_first": true"#),
            "saved on: {text}"
        );
        assert!(
            !text.contains(r#""needs_you_first""#),
            "no order is named that: {text}"
        );
        assert!(load_ui_state(&dir.0).phone_needs_you_first, "and loads on");
    }

    #[test]
    fn an_older_file_loads_the_list_shown() {
        let dir = TestDir::new("list-collapsed-old");
        std::fs::write(dir.0.join(UI_FILE), r#"{ "phone_needs_you_first": true }"#).expect("write");

        let loaded = load_ui_state(&dir.0);

        assert!(
            !loaded.phone_list_collapsed,
            "a file without it shows the list"
        );
    }

    #[test]
    fn the_list_collapsed_switch_round_trips() {
        let dir = TestDir::new("list-collapsed-round-trip");
        let mut model = SidebarModel::new(UiState::default());
        assert!(
            !model.ui_state().phone_list_collapsed,
            "off unless saved on"
        );

        model.set_phone_list_collapsed(true);
        save_ui_state(&dir.0, model.ui_state()).expect("save");

        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        assert!(
            text.contains(r#""phone_list_collapsed": true"#),
            "saved on: {text}"
        );
        assert!(load_ui_state(&dir.0).phone_list_collapsed, "and loads on");
    }

    #[test]
    fn a_salvaged_v0_18_file_keeps_the_switch_and_the_order() {
        let dir = TestDir::new("needs-you-salvage");
        std::fs::write(
            dir.0.join(UI_FILE),
            json!({ "phone_order": "needs_you_first", "sidebar_width": "wide" }).to_string(),
        )
        .expect("write");

        let loaded = load_ui_state(&dir.0);

        assert_eq!(loaded.phone_order, PhoneOrder::Manual);
        assert!(
            loaded.phone_needs_you_first,
            "the migration runs before the salvage"
        );
        assert_eq!(kept_ui_copies(&dir).len(), 1, "the file was salvaged");
    }

    #[test]
    fn repo_filter_round_trips_and_loads_all_when_missing_or_unknown() {
        let dir = TestDir::new("repo-filter");
        let mut model = SidebarModel::new(UiState::default());
        assert_eq!(model.repo_filter(), RepoFilter::All, "the default");
        assert!(model.set_repo_filter(RepoFilter::Active));
        assert!(!model.set_repo_filter(RepoFilter::Active), "unchanged");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(written["repo_filter"], "active");
        assert_eq!(load_ui_state(&dir.0).repo_filter, RepoFilter::Active);

        assert!(model.set_repo_filter(RepoFilter::All), "back to every row");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(written["repo_filter"], "all");

        for older in [
            r#"{ "sidebar_collapsed": true }"#,
            r#"{ "repo_filter": "pinned", "sidebar_collapsed": true }"#,
        ] {
            std::fs::write(dir.0.join(UI_FILE), older).expect("write");
            let loaded = load_ui_state(&dir.0);
            assert_eq!(loaded.repo_filter, RepoFilter::All, "{older}");
            assert!(
                loaded.sidebar_collapsed,
                "{older} keeps the rest of the file"
            );
        }
    }

    #[test]
    fn active_filter_leaves_out_the_repos_and_workspaces_with_no_live_session() {
        let mut model = SidebarModel::new(UiState::default());
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")],
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Workspaces {
                workspaces: vec![workspace("w1", &["r3"]), workspace("w2", &[])],
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![
                    in_repo("busy", "r1"),
                    shell("sh", None, SessionKind::Standalone),
                ],
            },
        );

        let shown = model.display_containers();
        let mut all = keys(&shown);
        all.sort_unstable();
        assert_eq!(
            all,
            ["repo:r1", "repo:r2", "standalone:sh", "ws:w1", "ws:w2"],
            "All leaves every row in"
        );

        assert!(model.set_repo_filter(RepoFilter::Active));
        assert_eq!(
            keys(&model.display_containers()),
            ["repo:r1", "standalone:sh"],
            "the repo a live session works in stays, and so does the shell"
        );
    }

    #[test]
    fn active_filter_note_waits_for_the_registry_and_never_shows_in_the_tabs_view() {
        let mut model = SidebarModel::new(UiState::default());
        assert!(model.set_repo_filter(RepoFilter::Active));
        assert!(
            !model.active_filter_empty(&model.display_containers()),
            "before the daemon's registry arrives the view shows what All shows"
        );

        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![repo("r1", "D:/src/r1")],
            },
        );
        let shown = model.display_containers();
        assert!(
            model.active_filter_empty(&shown),
            "no live session leaves the note"
        );

        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![in_repo("busy", "r1")],
            },
        );
        let shown = model.display_containers();
        assert!(!model.active_filter_empty(&shown), "the repo shows");

        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: Vec::new(),
            },
        );
        let shown = model.display_containers();
        assert!(model.active_filter_empty(&shown));
        assert!(model.set_sidebar_view(SidebarView::Tabs));
        assert!(
            !model.active_filter_empty(&shown),
            "the note is the repos view's"
        );
    }

    #[test]
    fn active_filter_keeps_a_row_the_needs_you_list_shows() {
        let mut model = SidebarModel::new(UiState::default());
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")],
            },
        );
        let mut failed = in_repo("failed", "r2");
        failed.status = SessionStatus::Error;
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![failed],
            },
        );
        flag(&mut model, "failed");
        assert!(model.set_repo_filter(RepoFilter::Active));

        assert_eq!(
            keys(&model.display_containers()),
            ["repo:r2"],
            "the ended session needing the owner keeps its row"
        );
    }

    /// The container keys in `active`, sorted.
    fn sorted_keys(active: &HashSet<String>) -> Vec<&str> {
        let mut keys: Vec<&str> = active.iter().map(String::as_str).collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn a_repo_is_active_when_a_live_session_names_it_or_works_under_it() {
        let repos = vec![
            repo("r1", "D:/src/r1"),
            repo("r2", "D:/src/r2"),
            repo("r3", "D:/src/r3"),
            repo("r4", "D:/src/r4"),
            repo("r5", "D:/src/r5"),
        ];
        let by_member = in_repo("a", "r1");
        let mut by_worktree = session("b");
        by_worktree.worktree_paths = vec!["D:\\src\\r2\\.wt\\feat".to_owned()];
        let by_cwd = shell("c", Some("d:/SRC/r3/sub"), SessionKind::Standalone);
        let mut by_start_folder = in_repo("d", "elsewhere");
        by_start_folder.members[0].worktree_path = "D:/src/r4/nested".to_owned();
        let mut beside = session("e");
        beside.current_cwd = Some("D:/src/r55".to_owned());

        let active = active_container_keys(
            &repos,
            &[],
            &[by_member, by_worktree, by_cwd, by_start_folder, beside],
            &[],
        );

        assert_eq!(
            sorted_keys(&active),
            ["repo:r1", "repo:r2", "repo:r3", "repo:r4"],
            "a folder beside r5 that only shares its name's start does not count"
        );
    }

    #[test]
    fn a_repo_is_not_active_when_its_only_session_has_ended_is_abandoned_or_parked() {
        let repos = vec![repo("r1", "D:/src/r1")];
        let mut stopped = in_repo("s", "r1");
        stopped.status = SessionStatus::Stopped;
        let mut errored = in_repo("s", "r1");
        errored.status = SessionStatus::Error;
        let mut abandoned = in_repo("s", "r1");
        abandoned.is_abandoned = true;
        let mut parked = in_repo("s", "r1");
        parked.is_inactive = true;
        for (why, s) in [
            ("stopped", stopped),
            ("errored", errored),
            ("abandoned", abandoned),
            ("parked", parked),
        ] {
            assert!(
                active_container_keys(&repos, &[], &[s], &[]).is_empty(),
                "{why}"
            );
        }

        let mut orphan = in_repo("s", "r1");
        orphan.is_orphan = true;
        assert_eq!(
            sorted_keys(&active_container_keys(&repos, &[], &[orphan], &[])),
            ["repo:r1"],
            "an orphan still runs"
        );
    }

    #[test]
    fn a_workspace_is_active_when_a_session_is_spawned_for_it_or_a_member_is_active() {
        let repos = vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")];
        let workspaces = vec![
            workspace("w1", &["r1"]),
            workspace("w2", &["r2"]),
            workspace("w3", &[]),
        ];
        let mut spawned_for = session("s1");
        spawned_for.workspace_id = Some("w3".to_owned());
        let member = in_repo("s2", "r1");

        let active = active_container_keys(&repos, &workspaces, &[spawned_for, member], &[]);

        assert_eq!(sorted_keys(&active), ["repo:r1", "ws:w1", "ws:w3"]);
    }

    /// Repos `ra` (a working session), `rb` (a stopped one), `rc` (one
    /// awaiting input), `rd` (none) and workspace `wz` (an idle one), in the
    /// manual order rd, ra, wz, rc, rb; then a shell, a folder and Detached.
    fn mixed_fixture() -> Fixture {
        let mut working = in_repo("working", "ra");
        working.status = SessionStatus::Working;
        let mut stopped = in_repo("stopped", "rb");
        stopped.status = SessionStatus::Stopped;
        let mut waiting = in_repo("waiting", "rc");
        waiting.status = SessionStatus::AwaitingInput;
        let mut idle = session("idle");
        idle.workspace_id = Some("wz".to_owned());
        let mut fixture = Fixture::new(
            vec![
                repo("ra", "D:/src/ra"),
                repo("rb", "D:/src/rb"),
                repo("rc", "D:/src/rc"),
                repo("rd", "D:/src/rd"),
            ],
            vec![workspace("wz", &[])],
            vec![
                working,
                stopped,
                waiting,
                idle,
                shell("sh", None, SessionKind::Standalone),
                shell("dir", Some("E:/elsewhere"), SessionKind::Single),
                in_repo("gone", "unregistered"),
            ],
        );
        fixture.container_order = refs(&[
            ("rd", true),
            ("ra", true),
            ("wz", false),
            ("rc", true),
            ("rb", true),
        ]);
        fixture
    }

    #[test]
    fn each_repo_sort_groups_repos_and_workspaces_and_keeps_other_rows_last() {
        let fixture = mixed_fixture();
        let manual = fixture.build();
        assert_eq!(
            keys(&manual)[..5],
            ["repo:rd", "repo:ra", "ws:wz", "repo:rc", "repo:rb"]
        );
        let rest = keys(&manual)[5..].to_vec();
        assert_eq!(rest.len(), 3, "a shell, a folder and Detached");
        let active = active_container_keys(
            &fixture.repos,
            &fixture.workspaces,
            &fixture.sessions,
            &fixture.runs,
        );

        for (sort, expected) in [
            (
                RepoSort::Manual,
                ["repo:rd", "repo:ra", "ws:wz", "repo:rc", "repo:rb"],
            ),
            (
                RepoSort::Active,
                ["repo:ra", "ws:wz", "repo:rc", "repo:rd", "repo:rb"],
            ),
            (
                RepoSort::NeedsYou,
                ["repo:rc", "repo:ra", "ws:wz", "repo:rd", "repo:rb"],
            ),
        ] {
            let sorted = sort_containers(fixture.build(), sort, &active);
            assert_eq!(keys(&sorted)[..5], expected, "{sort:?}");
            assert_eq!(
                keys(&sorted)[5..],
                rest,
                "{sort:?} keeps the other rows last"
            );
        }
    }

    #[test]
    fn needs_you_on_top_floats_a_row_whose_ended_session_the_needs_you_list_shows() {
        for excluded in [false, true] {
            let mut fixture = mixed_fixture();
            let mut asked = in_repo("asked", "rd");
            asked.status = SessionStatus::Stopped;
            asked.busy_excluded = excluded;
            fixture.sessions.push(asked);
            let attention: HashSet<String> = ["asked".to_owned()].into();
            let containers = build_containers(&TreeInputs {
                repos: &fixture.repos,
                workspaces: &fixture.workspaces,
                sessions: &fixture.sessions,
                agents: &[],
                label_agents: &[],
                container_order: &fixture.container_order,
                session_order: &fixture.session_order,
                attention: &attention,
                unseen: &HashSet::new(),
                collapsed: &BTreeSet::new(),
                runs: &fixture.runs,
                show_finished_subagents: true,
            });
            let active = active_container_keys(
                &fixture.repos,
                &fixture.workspaces,
                &fixture.sessions,
                &fixture.runs,
            );

            let sorted = sort_containers(containers, RepoSort::NeedsYou, &active);

            assert_eq!(
                keys(&sorted)[..5],
                ["repo:rd", "repo:rc", "repo:ra", "ws:wz", "repo:rb"],
                "the Needs You list shows rd's ended session (busy excluded: {excluded}), \
                 so rd joins rc on top in manual order"
            );
        }
    }

    #[test]
    fn needs_you_on_top_ignores_an_abandoned_session_awaiting_input() {
        let mut fixture = mixed_fixture();
        let mut left = in_repo("left", "rd");
        left.status = SessionStatus::AwaitingInput;
        left.is_abandoned = true;
        fixture.sessions.push(left);
        let active = active_container_keys(
            &fixture.repos,
            &fixture.workspaces,
            &fixture.sessions,
            &fixture.runs,
        );

        let sorted = sort_containers(fixture.build(), RepoSort::NeedsYou, &active);

        assert_eq!(
            keys(&sorted)[..5],
            ["repo:rc", "repo:ra", "ws:wz", "repo:rd", "repo:rb"],
            "the Needs You list never shows an abandoned session, so rd stays with the rest"
        );
    }

    fn member(repo: &str, branch: &str) -> SessionMember {
        SessionMember {
            repo_id: format!("id-{repo}"),
            repo_name: repo.to_owned(),
            branch: branch.to_owned(),
            worktree_path: String::new(),
            start_sha: None,
        }
    }

    #[test]
    fn subline_of_a_single_repo_is_its_branch_prefixed_by_the_repo_in_the_tabs_view() {
        let mut s = session("s1");
        s.members = vec![member("tulip", "feat/petal")];
        assert_eq!(subline(&s, None, false).as_deref(), Some("feat/petal"));
        assert_eq!(subline(&s, None, true).as_deref(), Some("tulip:feat/petal"));
        s.members = vec![member("tulip", " ")];
        assert_eq!(subline(&s, None, false), None, "no branch to show");
        assert_eq!(
            subline(&s, None, true).as_deref(),
            Some("tulip"),
            "the repo alone when the branch is blank"
        );
        s.members = vec![member("", "main")];
        assert_eq!(
            subline(&s, None, true).as_deref(),
            Some("main"),
            "the branch alone when the repo name is blank"
        );
        s.members = vec![member(" ", " ")];
        assert_eq!(subline(&s, None, true), None, "nothing left to show");
    }

    #[test]
    fn subline_of_a_workspace_drops_blank_parts_and_blank_members() {
        let mut s = session("s1");
        s.kind = SessionKind::Workspace;
        s.workspace_id = Some("ws1".to_owned());
        s.members = vec![
            member("repo-a", "main"),
            member("repo-b", ""),
            member(" ", "feat/x"),
            member("", " "),
        ];
        assert_eq!(
            subline(&s, None, false).as_deref(),
            Some("repo-a:main · repo-b · feat/x")
        );
        s.members = vec![member("", ""), member(" ", " ")];
        assert_eq!(subline(&s, None, false), None, "every member blank");
    }

    #[test]
    fn subline_of_a_workspace_lists_every_member_as_repo_and_branch() {
        let mut s = session("s1");
        s.kind = SessionKind::Workspace;
        s.workspace_id = Some("ws1".to_owned());
        s.members = vec![
            member("deck-server", "proto-v24"),
            member("deck-client", "main"),
        ];
        let expected = Some("deck-server:proto-v24 · deck-client:main");
        assert_eq!(subline(&s, None, false).as_deref(), expected);
        assert_eq!(subline(&s, None, true).as_deref(), expected, "tabs view");

        s.members.truncate(1);
        assert_eq!(
            subline(&s, None, false).as_deref(),
            Some("deck-server:proto-v24"),
            "a one-member workspace still names its repo"
        );
    }

    #[test]
    fn subline_of_an_agent_with_no_members_is_none() {
        assert_eq!(subline(&session("s1"), Some("C:\\Users\\me"), true), None);
    }

    #[test]
    fn subline_of_a_shell_is_its_folder_with_home_as_tilde() {
        let home = Some("C:\\Users\\me");
        let sh = |cwd: Option<&str>| shell("sh", cwd, SessionKind::Standalone);
        assert_eq!(subline(&sh(None), home, false), None, "no folder");
        assert_eq!(
            subline(&sh(Some("  ")), home, false),
            None,
            "a blank folder"
        );
        assert_eq!(
            subline(&sh(Some("D:/scratch/dir")), home, false).as_deref(),
            Some("D:\\scratch\\dir")
        );
        assert_eq!(
            subline(&sh(Some("c:/users/me/src/tulip/")), home, true).as_deref(),
            Some("~\\src\\tulip"),
            "home matched whatever the case and separators"
        );
        assert_eq!(
            subline(&sh(Some("C:\\Users\\me")), home, false).as_deref(),
            Some("~")
        );
        assert_eq!(
            subline(&sh(Some("C:\\Users\\meg\\src")), home, false).as_deref(),
            Some("C:\\Users\\meg\\src"),
            "a sibling that shares the home's prefix"
        );
        assert_eq!(
            subline(&sh(Some("/home/me/src")), Some("/home/me"), false).as_deref(),
            Some("~/src")
        );
    }

    #[test]
    fn compact_hover_adds_the_subline_except_on_a_shell() {
        let mut s = in_repo("s1", "r1");
        s.members[0].branch = "feat/x".to_owned();
        let agent = leaf(&s, &HashSet::new(), &HashSet::new(), false, &[]);
        assert_eq!(agent.hover(LeafDensity::Comfortable), agent.tooltip);
        assert_eq!(
            agent.hover(LeafDensity::Compact),
            format!("{}\nfeat/x", agent.tooltip)
        );
        let sh = shell("sh", Some("D:/work"), SessionKind::Standalone);
        let sh = leaf(&sh, &HashSet::new(), &HashSet::new(), false, &[]);
        assert_eq!(sh.hover(LeafDensity::Compact), sh.tooltip, "Cwd: says it");
    }

    #[test]
    fn needs_you_toggle_defaults_on_when_missing() {
        let dir = TestDir::new("notifications");
        std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.notifications, NotificationSettings::default());
        assert!(loaded.notifications.awaiting_input, "Needs you is on");
    }

    #[test]
    fn finished_notification_defaults_on() {
        let dir = TestDir::new("notifications-finished-default");
        std::fs::write(
            dir.0.join(UI_FILE),
            r#"{ "notifications": { "awaiting_input": false } }"#,
        )
        .expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(
            !loaded.notifications.awaiting_input,
            "the saved choice survives"
        );
        assert!(loaded.notifications.finished, "Finished is on");
    }

    #[test]
    fn finished_notification_round_trips() {
        let dir = TestDir::new("notifications-finished-round-trip");
        let mut model = SidebarModel::default();
        assert!(model.ui_state().notifications.finished, "on by default");
        model.set_finished_notification(false);
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(saved["notifications"]["finished"], false);
        assert!(!load_ui_state(&dir.0).notifications.finished);
    }

    #[test]
    fn old_stopped_and_error_keys_are_dropped_on_load() {
        let dir = TestDir::new("notifications-old-keys");
        std::fs::write(
            dir.0.join(UI_FILE),
            r#"{"notifications":{"awaiting_input":false,"stopped":false,"error":true}}"#,
        )
        .expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(
            !loaded.notifications.awaiting_input,
            "the saved choice survives"
        );

        save_ui_state(&dir.0, &loaded).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        let notifications = &saved["notifications"];
        assert_eq!(notifications["awaiting_input"], false);
        assert!(notifications.get("stopped").is_none(), "no stopped key");
        assert!(notifications.get("error").is_none(), "no error key");
    }

    #[test]
    fn skip_when_defaults_to_on_screen_when_absent() {
        let dir = TestDir::new("notify-skip-absent");
        std::fs::write(
            dir.0.join(UI_FILE),
            r#"{"notifications":{"awaiting_input":false}}"#,
        )
        .expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.notifications.skip_when, NotifySkip::OnScreen);
        assert!(!loaded.notifications.awaiting_input);
    }

    #[test]
    fn unknown_skip_when_loads_as_on_screen_and_keeps_the_rest() {
        let dir = TestDir::new("notify-skip-unknown");
        for skip_when in [json!("sometimes"), json!(null), json!(3), json!({})] {
            let ui = json!({
                "sidebar_width": 333.0,
                "sidebar_collapsed": true,
                "notifications": { "awaiting_input": false, "skip_when": skip_when },
            });
            std::fs::write(dir.0.join(UI_FILE), ui.to_string()).expect("write");
            let loaded = load_ui_state(&dir.0);
            assert_eq!(
                loaded.notifications.skip_when,
                NotifySkip::OnScreen,
                "{skip_when} loads as on_screen"
            );
            assert!(
                !loaded.notifications.awaiting_input,
                "{skip_when}: the toggle still loads"
            );
            assert!(
                loaded.sidebar_collapsed,
                "{skip_when}: the rest of the file still loads"
            );
            assert!(
                (loaded.sidebar_width - 333.0).abs() < f32::EPSILON,
                "{skip_when}: the sidebar width still loads"
            );
        }
    }

    #[test]
    fn each_skip_choice_round_trips() {
        let dir = TestDir::new("notify-skip-round-trip");
        let mut model = SidebarModel::default();
        for (choice, word) in [
            (NotifySkip::Focused, "focused"),
            (NotifySkip::Never, "never"),
            (NotifySkip::OnScreen, "on_screen"),
        ] {
            assert!(model.set_notify_skip(choice), "{word} is a change");
            assert!(!model.set_notify_skip(choice), "{word} again is not");
            save_ui_state(&dir.0, model.ui_state()).expect("save");
            let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
            let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(saved["notifications"]["skip_when"], word);
            assert_eq!(load_ui_state(&dir.0).notifications.skip_when, choice);
        }
    }

    #[test]
    fn a_released_notifications_block_without_a_sound_key_loads_as_default() {
        let dir = TestDir::new("notify-sound-released");
        let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
        assert_eq!(ui.notifications.needs_you_sound, ToastSound::Default);
        assert!(
            !ui.notifications.awaiting_input,
            "the saved toggle survives"
        );
        assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
    }

    #[test]
    fn the_needs_you_sound_choices_round_trip() {
        let dir = TestDir::new("notify-sound-round-trip");
        let mut model = SidebarModel::default();
        let custom = PathBuf::from("C:\\sounds\\ding.wav");
        for (choice, saved) in [
            (ToastSound::Off, json!("off")),
            (
                ToastSound::Custom(custom.clone()),
                json!({ "custom": "C:\\sounds\\ding.wav" }),
            ),
            (ToastSound::Default, json!("default")),
        ] {
            assert!(
                model.set_needs_you_sound(choice.clone()),
                "{saved} is a change"
            );
            assert!(
                !model.set_needs_you_sound(choice.clone()),
                "{saved} again is not"
            );
            save_ui_state(&dir.0, model.ui_state()).expect("save");
            let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
            let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(file["notifications"]["needs_you_sound"], saved);
            assert_eq!(load_ui_state(&dir.0).notifications.needs_you_sound, choice);
        }
    }

    #[test]
    fn a_sound_saved_in_a_released_shape_loads_as_it_did() {
        let dir = TestDir::new("notify-sound-released-shapes");
        for (saved, want) in [
            (json!("default"), ToastSound::Default),
            (json!("off"), ToastSound::Off),
            (
                json!({ "custom": "x.ogg" }),
                ToastSound::Custom(PathBuf::from("x.ogg")),
            ),
        ] {
            let mut file = v0_5_1_alpha_ui_file();
            file["notifications"]["needs_you_sound"] = saved.clone();
            file["notifications"]["finished_sound"] = saved;
            let ui = load_released(&dir, &file);
            assert_eq!(ui.notifications.needs_you_sound, want);
            assert_eq!(ui.notifications.finished_sound, want);
        }
        let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
        assert_eq!(ui.notifications.needs_you_sound, ToastSound::Default);
        assert_eq!(ui.notifications.finished_sound, ToastSound::Default);
    }

    #[test]
    fn a_bundled_sound_choice_round_trips() {
        let dir = TestDir::new("notify-sound-bundled-round-trip");
        let mut model = SidebarModel::default();
        let choice = ToastSound::Bundled(crate::sound::BundledSound::BellRisingFifth);
        assert!(model.set_finished_sound(choice.clone()));
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(
            file["notifications"]["finished_sound"],
            json!({ "bundled": "bell_rising_fifth" })
        );
        assert_eq!(load_ui_state(&dir.0).notifications.finished_sound, choice);
    }

    #[test]
    fn an_unknown_bundled_sound_loads_as_default_and_the_rest_of_the_file_loads() {
        let dir = TestDir::new("notify-sound-unknown-bundled");
        let mut file = v0_5_1_alpha_ui_file();
        file["notifications"]["needs_you_sound"] = json!({ "bundled": "not_a_sound" });
        file["notifications"]["finished_sound"] = json!("off");
        let ui = load_released(&dir, &file);
        assert_eq!(ui.notifications.needs_you_sound, ToastSound::Default);
        assert_eq!(
            ui.notifications.finished_sound,
            ToastSound::Off,
            "the other sound survives"
        );
        assert!(
            !ui.notifications.awaiting_input,
            "the saved toggle survives"
        );
    }

    #[test]
    fn a_file_without_finished_sound_loads_the_default() {
        let dir = TestDir::new("notify-finished-sound-released");
        let mut file = v0_5_1_alpha_ui_file();
        file["notifications"]["needs_you_sound"] = json!("off");
        assert!(
            file["notifications"].get("finished_sound").is_none(),
            "no release before this one wrote a Finished sound"
        );
        let ui = load_released(&dir, &file);
        assert_eq!(ui.notifications.finished_sound, ToastSound::Default);
        assert_eq!(
            ui.notifications.needs_you_sound,
            ToastSound::Off,
            "the saved Needs you sound survives"
        );
        assert!(
            !ui.notifications.awaiting_input,
            "the saved toggle survives"
        );
        assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
    }

    #[test]
    fn an_unknown_finished_sound_loads_the_default() {
        let dir = TestDir::new("notify-finished-sound-unknown");
        let mut file = v0_5_1_alpha_ui_file();
        file["notifications"]["finished_sound"] = json!("chime");
        let ui = load_released(&dir, &file);
        assert_eq!(ui.notifications.finished_sound, ToastSound::Default);
    }

    #[test]
    fn the_finished_sound_choices_round_trip() {
        let dir = TestDir::new("notify-finished-sound-round-trip");
        let mut model = SidebarModel::default();
        let custom = PathBuf::from("C:\\sounds\\done.ogg");
        for (choice, saved) in [
            (ToastSound::Off, json!("off")),
            (
                ToastSound::Custom(custom.clone()),
                json!({ "custom": "C:\\sounds\\done.ogg" }),
            ),
            (ToastSound::Default, json!("default")),
        ] {
            assert!(
                model.set_finished_sound(choice.clone()),
                "{saved} is a change"
            );
            assert!(
                !model.set_finished_sound(choice.clone()),
                "{saved} again is not"
            );
            save_ui_state(&dir.0, model.ui_state()).expect("save");
            let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
            let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(file["notifications"]["finished_sound"], saved);
            assert_eq!(load_ui_state(&dir.0).notifications.finished_sound, choice);
        }
    }

    #[test]
    fn a_file_without_toast_style_loads_os_toasts() {
        let dir = TestDir::new("notify-toast-style-released");
        let file = v0_5_1_alpha_ui_file();
        for key in ["needs_you_sound", "finished_sound", "toast_style"] {
            assert!(
                file["notifications"].get(key).is_none(),
                "no release before this one wrote {key}"
            );
        }
        let ui = load_released(&dir, &file);
        assert_eq!(ui.notifications.toast_style, ToastStyle::Os);
        assert!(
            !ui.notifications.awaiting_input,
            "the saved toggle survives"
        );
        assert!(!ui.notifications.finished, "the saved toggle survives");
        assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
    }

    #[test]
    fn a_file_without_toast_anchor_loads_bottom_right() {
        let dir = TestDir::new("notify-toast-anchor-released");
        let file = v0_5_1_alpha_ui_file();
        assert!(
            file["notifications"].get("toast_anchor").is_none(),
            "no release before this one wrote toast_anchor"
        );
        let ui = load_released(&dir, &file);
        assert_eq!(ui.notifications.toast_anchor, ToastAnchor::BottomRight);
        assert!(
            !ui.notifications.awaiting_input,
            "the saved toggle survives"
        );
        assert!(!ui.notifications.finished, "the saved toggle survives");
        assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
    }

    #[test]
    fn an_unknown_toast_anchor_reads_as_bottom_right() {
        let dir = TestDir::new("notify-toast-anchor-unknown");
        for value in [
            json!("centre"),
            json!("middle_middle"),
            json!(7),
            serde_json::Value::Null,
        ] {
            let mut file = v0_5_1_alpha_ui_file();
            file["notifications"]["toast_anchor"] = value.clone();
            let ui = load_released(&dir, &file);
            assert_eq!(
                ui.notifications.toast_anchor,
                ToastAnchor::BottomRight,
                "{value}"
            );
            assert_eq!(ui.notifications.skip_when, NotifySkip::Never, "{value}");
            assert!(!ui.notifications.finished, "{value}");
        }
    }

    #[test]
    fn a_missing_dashboard_view_loads_as_by_repo() {
        let dir = TestDir::new("dashboard-view-missing");
        let file = v0_5_1_alpha_ui_file();
        assert!(file.get("dashboard").is_none(), "no release wrote it");
        let ui = load_released(&dir, &file);
        assert_eq!(ui.dashboard.view, DashboardView::ByRepo);
        assert_eq!(ui.sidebar_view, SidebarView::Tabs, "the rest still loads");
        for dashboard in [json!({}), json!(3)] {
            let mut file = v0_5_1_alpha_ui_file();
            file["dashboard"] = dashboard.clone();
            let ui = load_released(&dir, &file);
            assert_eq!(ui.dashboard.view, DashboardView::ByRepo, "{dashboard}");
            assert_eq!(ui.sidebar_view, SidebarView::Tabs, "{dashboard}");
        }
    }

    #[test]
    fn an_unknown_dashboard_view_loads_as_by_repo() {
        let dir = TestDir::new("dashboard-view-unknown");
        for view in [
            json!("by_repo"),
            json!("lanes"),
            json!(7),
            serde_json::Value::Null,
        ] {
            let mut file = v0_5_1_alpha_ui_file();
            file["dashboard"] = json!({ "view": view });
            let ui = load_released(&dir, &file);
            assert_eq!(ui.dashboard.view, DashboardView::ByRepo, "{view}");
            assert_eq!(ui.sidebar_view, SidebarView::Tabs, "{view}");
        }
    }

    #[test]
    fn a_saved_compact_or_by_status_view_still_loads() {
        let dir = TestDir::new("dashboard-view-released-values");
        std::fs::create_dir_all(&dir.0).expect("create the config dir");
        for (text, view) in [
            (
                r#"{"dashboard":{"view":"compact"}}"#,
                DashboardView::Compact,
            ),
            (
                r#"{"dashboard":{"view":"by_status"}}"#,
                DashboardView::ByStatus,
            ),
        ] {
            std::fs::write(dir.0.join(UI_FILE), text).expect("write");
            assert_eq!(load_ui_state(&dir.0).dashboard.view, view, "{text}");
        }
    }

    #[test]
    fn by_repo_saves_as_repo() {
        let dir = TestDir::new("dashboard-view-saves-repo");
        let mut model = SidebarModel::default();
        assert_eq!(model.dashboard_view(), DashboardView::ByRepo, "the default");
        assert!(model.set_dashboard_view(DashboardView::Compact));
        assert!(model.set_dashboard_view(DashboardView::ByRepo));
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("the file is JSON");
        assert_eq!(saved["dashboard"]["view"], json!("repo"));
        assert_eq!(load_ui_state(&dir.0).dashboard.view, DashboardView::ByRepo);
    }

    /// The `plan` a v0.5.1-alpha file loads with once it holds `plan`; the
    /// rest of the file must still load.
    fn loaded_plan(dir: &TestDir, plan: &serde_json::Value) -> PlanFilter {
        let mut file = v0_5_1_alpha_ui_file();
        file["plan"] = plan.clone();
        let ui = load_released(dir, &file);
        assert_eq!(ui.sidebar_view, SidebarView::Tabs, "{plan}");
        ui.plan
    }

    #[test]
    fn a_v0_5_1_alpha_file_without_a_plan_loads_all_repos() {
        let dir = TestDir::new("plan-v0-5-1-alpha");
        let file = v0_5_1_alpha_ui_file();
        assert!(file.get("plan").is_none(), "no release wrote it");
        let ui = load_released(&dir, &file);
        assert_eq!(ui.plan.repo, None);
        assert!(!ui.plan.active_only);
    }

    #[test]
    fn a_plan_that_is_not_an_object_loads_as_the_default() {
        let dir = TestDir::new("plan-not-an-object");
        for plan in [
            json!(3),
            json!("r1"),
            json!(["r1", true]),
            serde_json::Value::Null,
        ] {
            assert_eq!(loaded_plan(&dir, &plan), PlanFilter::default(), "{plan}");
        }
    }

    #[test]
    fn a_plan_repo_that_is_not_text_loads_as_none_and_keeps_active_only() {
        let dir = TestDir::new("plan-bad-repo");
        for repo in [json!(7), json!(["r1"]), serde_json::Value::Null] {
            let plan = json!({ "repo": repo, "active_only": true });
            let loaded = loaded_plan(&dir, &plan);
            assert_eq!(loaded.repo, None, "{plan}");
            assert!(loaded.active_only, "{plan}");
        }
    }

    #[test]
    fn a_plan_active_only_that_is_not_a_bool_loads_off_and_keeps_the_repo() {
        let dir = TestDir::new("plan-bad-active-only");
        for active_only in [json!("yes"), json!(1), serde_json::Value::Null] {
            let plan = json!({ "repo": "r1", "active_only": active_only });
            let loaded = loaded_plan(&dir, &plan);
            assert_eq!(loaded.repo.as_deref(), Some("r1"), "{plan}");
            assert!(!loaded.active_only, "{plan}");
        }
    }

    #[test]
    fn a_plan_filter_round_trips() {
        let dir = TestDir::new("plan-round-trip");
        let state = UiState {
            plan: PlanFilter {
                repo: Some("r1".to_owned()),
                active_only: true,
                detail_width: Some(512.0),
            },
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        assert_eq!(load_ui_state(&dir.0).plan, state.plan);
    }

    #[test]
    fn the_toast_style_choices_round_trip() {
        let dir = TestDir::new("notify-toast-style-round-trip");
        let mut model = SidebarModel::default();
        for (choice, saved) in [
            (ToastStyle::App, json!("app")),
            (ToastStyle::Os, json!("os")),
        ] {
            assert!(model.set_toast_style(choice), "{saved} is a change");
            assert!(!model.set_toast_style(choice), "{saved} again is not");
            save_ui_state(&dir.0, model.ui_state()).expect("save");
            let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
            let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(file["notifications"]["toast_style"], saved);
            assert_eq!(load_ui_state(&dir.0).notifications.toast_style, choice);
        }
    }

    #[test]
    fn an_unknown_toast_style_loads_os_toasts() {
        let dir = TestDir::new("notify-toast-style-unknown");
        for value in [json!("banner"), json!(7), serde_json::Value::Null] {
            let mut file = v0_5_1_alpha_ui_file();
            file["notifications"]["toast_style"] = value.clone();
            let ui = load_released(&dir, &file);
            assert_eq!(ui.notifications.toast_style, ToastStyle::Os, "{value}");
            assert_eq!(ui.notifications.skip_when, NotifySkip::Never, "{value}");
            assert!(!ui.notifications.finished, "{value}");
        }
    }

    #[test]
    fn a_file_without_a_finished_grace_loads_five_seconds() {
        let dir = TestDir::new("notify-finished-grace-released");
        let file = v0_5_1_alpha_ui_file();
        assert!(
            file["notifications"].get("finished_grace_secs").is_none(),
            "no release before this one wrote finished_grace_secs"
        );
        let ui = load_released(&dir, &file);
        assert_eq!(
            ui.notifications.finished_grace_secs,
            DEFAULT_FINISHED_GRACE_SECS
        );
        assert!(
            !ui.notifications.awaiting_input,
            "the saved toggle survives"
        );
        assert!(!ui.notifications.finished, "the saved toggle survives");
        assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
    }

    #[test]
    fn notification_settings_without_account_switches_reads_on() {
        let dir = TestDir::new("notify-account-switches-released");
        let mut file = v0_5_1_alpha_ui_file();
        file["notifications"] = json!({
            "awaiting_input": false,
            "finished": false,
            "skip_when": "never",
            "needs_you_sound": "off",
            "finished_sound": "off",
            "toast_style": "app",
            "finished_grace_secs": 2,
        });
        let ui = load_released(&dir, &file);
        assert!(
            ui.notifications.account_switches,
            "no release before this one wrote account_switches"
        );
        assert!(
            !ui.notifications.awaiting_input,
            "the saved toggle survives"
        );
        assert!(!ui.notifications.finished, "the saved toggle survives");
        assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
        assert_eq!(ui.notifications.needs_you_sound, ToastSound::Off);
        assert_eq!(ui.notifications.finished_sound, ToastSound::Off);
        assert_eq!(ui.notifications.toast_style, ToastStyle::App);
        assert_eq!(ui.notifications.finished_grace_secs, 2);
    }

    #[test]
    fn an_unknown_finished_grace_loads_five_seconds() {
        let dir = TestDir::new("notify-finished-grace-unknown");
        for value in [json!(7), json!(-1), json!("5"), serde_json::Value::Null] {
            let mut file = v0_5_1_alpha_ui_file();
            file["notifications"]["finished_grace_secs"] = value.clone();
            let ui = load_released(&dir, &file);
            assert_eq!(
                ui.notifications.finished_grace_secs, DEFAULT_FINISHED_GRACE_SECS,
                "{value}"
            );
            assert_eq!(ui.notifications.skip_when, NotifySkip::Never, "{value}");
            assert!(!ui.notifications.finished, "{value}");
        }
    }

    #[test]
    fn the_finished_grace_round_trips() {
        let dir = TestDir::new("notify-finished-grace-round-trip");
        let mut model = SidebarModel::default();
        for secs in FINISHED_GRACE_CHOICES {
            assert!(model.set_finished_grace(secs), "{secs} s is a change");
            assert!(!model.set_finished_grace(secs), "{secs} s again is not");
            save_ui_state(&dir.0, model.ui_state()).expect("save");
            let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
            let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert_eq!(file["notifications"]["finished_grace_secs"], json!(secs));
            assert_eq!(
                load_ui_state(&dir.0).notifications.finished_grace_secs,
                secs
            );
        }
    }

    #[test]
    fn quick_shell_dir_is_set_and_round_trips() {
        let mut model = SidebarModel::default();
        assert_eq!(model.quick_shell_dir(), None);
        assert!(model.set_quick_shell_dir(Some("C:\\work\\deep")));
        assert!(
            !model.set_quick_shell_dir(Some("C:\\work\\deep")),
            "unchanged"
        );
        assert_eq!(model.quick_shell_dir(), Some("C:\\work\\deep"));

        let dir = TestDir::new("quick-shell");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        assert_eq!(&load_ui_state(&dir.0), model.ui_state());

        assert!(model.set_quick_shell_dir(None));
        assert_eq!(model.quick_shell_dir(), None);
    }

    #[test]
    fn last_repo_dir_round_trips_through_native_ui_json() {
        let mut model = SidebarModel::default();
        assert_eq!(model.last_repo_dir(), None);
        assert!(model.set_last_repo_dir("D:\\src"));
        assert!(!model.set_last_repo_dir("D:\\src"), "unchanged");
        assert_eq!(model.last_vscode_dir(), None);
        assert!(model.set_last_vscode_dir("E:\\workspaces"));
        assert!(!model.set_last_vscode_dir("E:\\workspaces"), "unchanged");

        let dir = TestDir::new("last-repo-dir");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.last_repo_dir.as_deref(), Some("D:\\src"));
        assert_eq!(
            loaded.last_vscode_dir.as_deref(),
            Some("E:\\workspaces"),
            "the file picker's own folder round-trips too"
        );
        assert_eq!(&loaded, model.ui_state());
    }

    #[test]
    fn an_old_ui_file_has_no_last_installed_version() {
        let dir = TestDir::new("no-last-installed-version");
        std::fs::write(
            dir.0.join(UI_FILE),
            r#"{ "sidebar_collapsed": true, "quick_shell_dir": "C:\\work" }"#,
        )
        .expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(loaded.sidebar_collapsed, "the rest of the file still loads");
        assert_eq!(
            loaded.last_installed_version, None,
            "an older file names no last installed version"
        );
    }

    #[test]
    fn an_old_ui_file_without_last_repo_dir_loads() {
        let dir = TestDir::new("no-last-repo-dir");
        std::fs::write(
            dir.0.join(UI_FILE),
            r#"{ "sidebar_collapsed": true, "quick_shell_dir": "C:\\work" }"#,
        )
        .expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(loaded.sidebar_collapsed, "the rest of the file still loads");
        assert_eq!(loaded.quick_shell_dir.as_deref(), Some("C:\\work"));
        assert_eq!(
            loaded.last_repo_dir, None,
            "an older file has no repo folder"
        );
        assert_eq!(
            loaded.last_vscode_dir, None,
            "an older file has no VS Code folder either"
        );
    }

    #[test]
    fn tab_font_sizes_clamp_clear_and_prune() {
        let mut model = SidebarModel::default();
        assert_eq!(model.tab_font_size("t1"), None);
        model.set_tab_font_size("t1", 20.4);
        model.set_tab_font_size("t2", 100.0);
        assert_eq!(model.tab_font_size("t1"), Some(20.0), "stored rounded");
        assert_eq!(model.tab_font_size("t2"), Some(32.0), "stored clamped");

        let live: std::collections::HashSet<&str> = ["t2"].into_iter().collect();
        assert!(model.prune_tab_font_sizes(&live), "t1's override went");
        assert_eq!(model.tab_font_size("t1"), None);
        assert!(!model.prune_tab_font_sizes(&live), "nothing left to prune");

        assert!(model.clear_tab_font_size("t2"));
        assert_eq!(model.tab_font_size("t2"), None);
        assert!(!model.clear_tab_font_size("t2"), "already clear");
    }

    fn split2(first: GridNode, second: GridNode) -> GridNode {
        GridNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: 0.5,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn named_tab(id: &str, name: &str, grid: &GridNode) -> TabEntry {
        let mut entry = tab(id, grid);
        name.clone_into(&mut entry.name);
        entry
    }

    fn diff_tab(id: &str) -> TabEntry {
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "content": { "kind": "diff", "repo_id": "r", "path": "a.rs", "against": null },
            "created_at": "2026-01-01T00:00:00Z",
        }))
        .expect("diff tab fixture")
    }

    fn tab_view(tabs: &[TabEntry], sessions: &[SessionSnapshot]) -> Vec<Container> {
        tab_view_with_runs(tabs, sessions, &[])
    }

    /// [`tab_view`], This PC also listing `runs`.
    fn tab_view_with_runs(
        tabs: &[TabEntry],
        sessions: &[SessionSnapshot],
        runs: &[DispatchRunSnapshot],
    ) -> Vec<Container> {
        build_tab_containers(
            tabs,
            &[TabHost {
                host: &HostKey::Local,
                sessions,
                runs,
                label_agents: &[],
                rollups: TabRollups {
                    session_order: &HashMap::new(),
                    attention: &HashSet::new(),
                    unseen: &HashSet::new(),
                },
            }],
            &BTreeSet::new(),
            true,
        )
    }

    #[test]
    fn tab_view_lists_one_container_per_tab_in_daemon_order() {
        let tabs = [
            named_tab("t2", "zeta", &pane("p1", Some("s1"))),
            named_tab("t1", "alpha", &pane("p2", Some("s2"))),
        ];
        let tree = tab_view(&tabs, &[session("s1"), session("s2")]);
        assert_eq!(keys(&tree), ["tab:t2", "tab:t1"], "not sorted by name");
        let first = &tree[0];
        assert_eq!(
            (first.kind, first.id.as_str(), first.name.as_str()),
            (ContainerKind::Tab, "t2", "zeta")
        );
        assert_eq!(first.kind.tag(), "TAB");
        assert_eq!(first.hover.as_deref(), Some("Tab \"zeta\""));
    }

    #[test]
    fn tab_container_lists_its_sessions_once_in_pane_order() {
        let grid = split2(
            pane("p1", Some("s2")),
            split2(pane("p2", Some("s1")), pane("p3", Some("s2"))),
        );
        let tree = tab_view(&[tab("t1", &grid)], &[session("s1"), session("s2")]);
        assert_eq!(leaf_ids(&tree, "tab:t1"), ["s2", "s1"]);
    }

    #[test]
    fn tabs_view_lists_a_followed_run_in_its_tab_not_unbound() {
        let grid = split2(pane("p1", Some("s1")), follow_pane("p2", "r1"));
        let runs = [
            run("r1", "X:\\w", None, 10, Run::Working),
            run("r2", "X:\\w", None, 20, Run::Working),
        ];
        let tree = tab_view_with_runs(&[tab("t1", &grid)], &[session("s1")], &runs);
        assert_eq!(
            leaf_kinds(&tree, "tab:t1"),
            kinds(&[("s1", LeafKind::Session), ("r1", LeafKind::Dispatch),]),
            "the followed run sits after the tab's sessions"
        );
        assert_eq!(
            leaf_ids(&tree, "unbound"),
            ["r2"],
            "only the run no pane follows is unbound"
        );
    }

    #[test]
    fn tabs_view_lists_a_run_in_every_tab_that_follows_it() {
        let runs = [run("r1", "X:\\w", None, 10, Run::Working)];
        let first = split2(follow_pane("p1", "r1"), follow_pane("p2", "r1"));
        let second = follow_pane("p3", "r1");
        let tree = tab_view_with_runs(&[tab("t1", &first), tab("t2", &second)], &[], &runs);
        assert_eq!(leaf_ids(&tree, "tab:t1"), ["r1"], "t1 lists it once");
        assert_eq!(
            leaf_ids(&tree, "tab:t2"),
            ["r1"],
            "the second tab that follows it lists it too"
        );
        assert!(
            leaf_ids(&tree, "unbound").is_empty(),
            "a followed run is never unbound"
        );
    }

    #[test]
    fn tabs_view_lists_a_remote_followed_run_by_its_pane_host() {
        let remote = remote_host(BOX);
        let wire = remote.wire().expect("a remote key").to_owned();
        let grid = GridNode::Pane {
            pane_id: "p1".to_owned(),
            session_id: None,
            host: Some(wire),
            follow: Some(PaneFollow::DispatchRun {
                run_id: "r1".to_owned(),
            }),
        };
        let local_runs = [run("r1", "X:\\w", None, 10, Run::Working)];
        let remote_runs = [run("r1", "X:\\w", None, 20, Run::Working)];
        let containers = build_tab_containers(
            &[tab("t1", &grid)],
            &[
                TabHost {
                    host: &HostKey::Local,
                    sessions: &[],
                    runs: &local_runs,
                    label_agents: &[],
                    rollups: TabRollups {
                        session_order: &HashMap::new(),
                        attention: &HashSet::new(),
                        unseen: &HashSet::new(),
                    },
                },
                TabHost {
                    host: &remote,
                    sessions: &[],
                    runs: &remote_runs,
                    label_agents: &[],
                    rollups: TabRollups {
                        session_order: &HashMap::new(),
                        attention: &HashSet::new(),
                        unseen: &HashSet::new(),
                    },
                },
            ],
            &BTreeSet::new(),
            true,
        );
        let in_tab = containers
            .iter()
            .find(|c| c.key == "tab:t1")
            .expect("the tab");
        assert_eq!(in_tab.leaves.len(), 1, "one run follows in the tab");
        assert_eq!(in_tab.leaves[0].id, "r1");
        assert_eq!(in_tab.leaves[0].kind, LeafKind::Dispatch);
        assert_eq!(in_tab.leaves[0].host, remote, "the pane's host lists it");
        let unbound = containers
            .iter()
            .find(|c| c.kind == ContainerKind::Unbound)
            .expect("Unbound holds This PC's run of the same id");
        assert_eq!(unbound.leaves.len(), 1);
        assert_eq!(unbound.leaves[0].id, "r1");
        assert_eq!(unbound.leaves[0].host, HostKey::Local);
    }

    #[test]
    fn tab_display_name_reads_repo_workspace_and_filed_shell() {
        let local = crate::target::HostKey::Local;
        let mut model = SidebarModel::default();
        model.apply(
            &local,
            &DaemonMessage::Repos {
                repos: vec![repo("r1", "D:\\r1")],
            },
        );
        let mut ws = workspace("w1", &[]);
        "ws-one".clone_into(&mut ws.name);
        model.apply(
            &local,
            &DaemonMessage::Workspaces {
                workspaces: vec![ws],
            },
        );
        let mut worktree = in_repo("s-wt", "repo-b");
        worktree.members[0].branch = "wt/x".to_owned();
        worktree.members[0].worktree_path = "C:/wt/x".to_owned();
        let mut in_ws = in_repo("s-ws", "r1");
        in_ws.kind = SessionKind::Workspace;
        in_ws.workspace_id = Some("w1".to_owned());
        let sessions = vec![
            in_repo("s-repo", "repo-a"),
            worktree,
            in_ws,
            shell("s-shell-in", Some("D:\\r1\\src"), SessionKind::Standalone),
            shell(
                "s-shell-out",
                Some("D:\\elsewhere"),
                SessionKind::Standalone,
            ),
        ];
        model.apply(&local, &DaemonMessage::Sessions { sessions });
        model.apply(
            &remote_host("box"),
            &DaemonMessage::Sessions {
                sessions: vec![in_repo("s-remote", "repo-c")],
            },
        );
        let at = |host: &crate::target::HostKey, id: &str| {
            model.session_group_name(&SessionRef::new(host.clone(), id))
        };
        assert_eq!(at(&local, "s-shell-out"), None, "a shell in no repo");
        assert_eq!(at(&local, "gone"), None, "a session not listed yet");
        assert_eq!(
            at(&remote_host("box"), "s-remote").as_deref(),
            Some("repo-c")
        );

        let grid = split2(
            split2(pane("p1", Some("s-repo")), pane("p2", Some("s-wt"))),
            split2(
                split2(pane("p3", Some("s-ws")), pane("p4", Some("s-shell-in"))),
                split2(
                    split2(pane("p5", Some("s-shell-out")), pane("p6", Some("gone"))),
                    split2(
                        crate::tabs::tests::pane_on("p7", Some("s-remote"), "box"),
                        pane("p8", Some("s-repo")),
                    ),
                ),
            ),
        );
        let unnamed = named_tab("t1", "Tab 2", &grid);
        assert_eq!(
            model.tab_display_name(&unnamed),
            "repo-a, repo-b, ws-one, r1, repo-c"
        );
        let renamed = named_tab("t1", "work", &grid);
        assert_eq!(model.tab_display_name(&renamed), "work");
        let empty = named_tab("t2", "Tab 3", &pane("p9", Some("s-shell-out")));
        assert_eq!(model.tab_display_name(&empty), "Tab 3");
    }

    #[test]
    fn tab_view_skips_pane_sessions_the_daemon_does_not_list() {
        let grid = split2(
            pane("p1", Some("gone")),
            split2(pane("p2", None), pane("p3", Some("s1"))),
        );
        let tree = tab_view(&[tab("t1", &grid)], &[session("s1")]);
        assert_eq!(leaf_ids(&tree, "tab:t1"), ["s1"]);
        assert_eq!(keys(&tree), ["tab:t1"], "s1 is bound, so no Unbound");
    }

    #[test]
    fn diff_tab_gets_an_empty_container() {
        let tabs = [diff_tab("d1"), tab("t1", &pane("p1", Some("s1")))];
        let tree = tab_view(&tabs, &[session("s1")]);
        assert_eq!(keys(&tree), ["tab:d1", "tab:t1"]);
        assert_eq!(tree[0].leaves, [] as [crate::sidebar::Leaf; 0]);
        assert_eq!(tree[0].kind, ContainerKind::Tab);
    }

    #[test]
    fn unbound_bucket_holds_unreferenced_sessions_sorted_by_label() {
        let mut beta = session("s-b");
        "Beta".clone_into(&mut beta.label);
        let mut alpha = session("s-a");
        "alpha".clone_into(&mut alpha.label);
        let tabs = [tab("t1", &pane("p1", Some("s1")))];
        let tree = tab_view(&tabs, &[beta, session("s1"), alpha]);
        assert_eq!(keys(&tree), ["tab:t1", "unbound"]);
        let unbound = &tree[1];
        assert_eq!(
            (unbound.kind, unbound.kind.tag(), unbound.name.as_str()),
            (ContainerKind::Unbound, "UNB", "Unbound")
        );
        assert_eq!(unbound.hover.as_deref(), Some(UNBOUND_HOVER));
        assert_eq!(
            leaf_ids(&tree, "unbound"),
            ["s-a", "s-b"],
            "by label, ignoring case"
        );
    }

    #[test]
    fn unbound_bucket_is_omitted_when_empty() {
        let tree = tab_view(&[tab("t1", &pane("p1", Some("s1")))], &[session("s1")]);
        assert_eq!(keys(&tree), ["tab:t1"]);
        assert_eq!(tab_view(&[], &[]), [] as [crate::sidebar::Container; 0]);
    }

    #[test]
    fn tab_and_unbound_containers_fold_by_their_own_keys() {
        let mut model = SidebarModel::default();
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![session("s1"), session("s2")],
            },
        );
        let tabs = [tab("t1", &pane("p1", Some("s1")))];
        let folds = |model: &SidebarModel| -> Vec<(String, bool)> {
            model
                .tab_containers(&tabs)
                .into_iter()
                .map(|c| (c.key, c.collapsed))
                .collect()
        };
        model.toggle_container("tab:t1");
        assert_eq!(
            folds(&model),
            [("tab:t1".to_owned(), true), ("unbound".to_owned(), false)]
        );
        model.toggle_container("tab:t1");
        model.toggle_container("unbound");
        assert_eq!(
            folds(&model),
            [("tab:t1".to_owned(), false), ("unbound".to_owned(), true)]
        );
    }

    #[test]
    fn tab_container_rolls_up_attention() {
        let tabs = [
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", Some("s2"))),
        ];
        let attention: HashSet<String> = ["s1".to_owned()].into();
        let tree = build_tab_containers(
            &tabs,
            &[TabHost {
                host: &HostKey::Local,
                sessions: &[session("s1"), session("s2")],
                runs: &[],
                label_agents: &[],
                rollups: TabRollups {
                    session_order: &HashMap::new(),
                    attention: &attention,
                    unseen: &HashSet::new(),
                },
            }],
            &BTreeSet::new(),
            true,
        );
        let marks: Vec<(bool, bool)> = tree
            .iter()
            .map(|c| (c.attention, c.leaves.iter().any(|l| l.attention)))
            .collect();
        assert_eq!(marks, [(true, true), (false, false)]);
    }

    #[test]
    fn sidebar_view_defaults_to_repos_and_round_trips() {
        assert_eq!(UiState::default().sidebar_view, SidebarView::Repos);
        let dir = TestDir::new("sidebar-view");
        std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
        assert_eq!(
            load_ui_state(&dir.0).sidebar_view,
            SidebarView::Repos,
            "an older file shows repos"
        );

        let mut model = SidebarModel::default();
        assert!(model.set_sidebar_view(SidebarView::Tabs));
        assert!(!model.set_sidebar_view(SidebarView::Tabs), "unchanged");
        assert_eq!(model.sidebar_view(), SidebarView::Tabs);
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(saved["sidebar_view"], "tabs");
        assert_eq!(load_ui_state(&dir.0).sidebar_view, SidebarView::Tabs);
    }

    #[test]
    fn closed_tab_fold_key_is_pruned() {
        let mut model = SidebarModel::default();
        for key in ["tab:t1", "tab:t2", "repo:r1", "unbound"] {
            model.toggle_container(key);
        }
        let live: HashSet<&str> = ["t2"].into_iter().collect();
        assert!(model.prune_tab_folds(&live), "t1's fold went");
        let kept: Vec<&str> = model
            .ui_state()
            .collapsed_containers
            .iter()
            .map(String::as_str)
            .collect();
        assert_eq!(kept, ["repo:r1", "tab:t2", "unbound"]);
        assert!(!model.prune_tab_folds(&live), "nothing left to prune");
    }

    #[test]
    fn unknown_sidebar_view_loads_as_repos() {
        let dir = TestDir::new("unknown-view");
        std::fs::write(
            dir.0.join(UI_FILE),
            r#"{ "sidebar_view": "timeline", "sidebar_collapsed": true }"#,
        )
        .expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.sidebar_view, SidebarView::Repos);
        assert!(loaded.sidebar_collapsed, "the rest of the file still loads");

        std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_view": "repos" }"#).expect("write");
        assert_eq!(load_ui_state(&dir.0).sidebar_view, SidebarView::Repos);
        std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_view": "tabs" }"#).expect("write");
        assert_eq!(load_ui_state(&dir.0).sidebar_view, SidebarView::Tabs);
    }

    #[test]
    fn activity_round_trips_needs_you() {
        let text = serde_json::to_string(&Activity::NeedsYou).expect("serialise");
        assert_eq!(text, r#""needs_you""#);
        let back: Activity = serde_json::from_str(&text).expect("deserialise");
        assert_eq!(back, Activity::NeedsYou);
        let source_control: Activity =
            serde_json::from_str(r#""source_control""#).expect("deserialise");
        assert_eq!(source_control, Activity::SourceControl);
    }

    #[test]
    fn activity_round_trips_gates() {
        let text = serde_json::to_string(&Activity::Gates).expect("serialise");
        assert_eq!(text, r#""gates""#);
        let back: Activity = serde_json::from_str(&text).expect("deserialise");
        assert_eq!(back, Activity::Gates);
    }

    #[test]
    fn showing_an_activity_unfolds_the_panel_and_never_folds_it() {
        let mut model = model_with(Vec::new());
        model.click_activity(Activity::Sessions);
        assert!(model.is_collapsed(), "a click on the active item folds");
        model.show_activity(Activity::Sessions);
        assert!(!model.is_collapsed());
        assert_eq!(model.activity(), Activity::Sessions);
        model.show_activity(Activity::Sessions);
        assert!(!model.is_collapsed(), "showing it again keeps it open");
        model.show_activity(Activity::NeedsYou);
        assert_eq!(model.activity(), Activity::NeedsYou);
        assert!(!model.is_collapsed());
    }

    #[test]
    fn unknown_activity_loads_as_sessions() {
        let dir = TestDir::new("unknown-activity");
        std::fs::write(
            dir.0.join(UI_FILE),
            r#"{ "activity": "timeline", "sidebar_width": 333.0 }"#,
        )
        .expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.activity, Activity::Sessions);
        assert!(
            (loaded.sidebar_width - 333.0).abs() < f32::EPSILON,
            "the rest of the file still loads"
        );
    }

    fn spawn_config(target: SpawnTarget, mode: SessionMode) -> SpawnConfig {
        SpawnConfig {
            target,
            mode,
            dangerously_skip_permissions: false,
            agent: (mode != SessionMode::PlainShell).then(|| agent_selection("claude", &[])),
            extra_args: Vec::new(),
            extra_env: Vec::new(),
        }
    }

    /// The registry's Claude descriptor, as the daemon sends it.
    fn claude_descriptor() -> AgentDescriptor {
        agent_registry::descriptors()
            .into_iter()
            .find(|descriptor| descriptor.id.0 == "claude")
            .expect("the registry has Claude")
    }

    /// The test agent's descriptor: label `Test agent`, tag `test`, no accent.
    fn test_descriptor() -> AgentDescriptor {
        agent_api::test_agent::DESCRIPTOR.clone()
    }

    /// A test-agent selection holding `options`.
    fn test_selection(options: &[(&str, OptionValue)]) -> AgentSelection {
        AgentSelection {
            agent: AgentId("test-agent".to_owned()),
            options: options
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        }
    }

    fn single_target(branch: &str, base: Option<&str>, use_worktree: bool) -> SpawnTarget {
        SpawnTarget::Single {
            repo_id: "r1".to_owned(),
            branch_name: branch.to_owned(),
            base_branch: base.map(str::to_owned),
            use_worktree,
            checkout_strategy: None,
            worktree_reuse: protocol::WorktreeReusePolicy::default(),
            existing_worktree: None,
        }
    }

    #[test]
    fn launch_summary_names_a_worktree_configs_parts() {
        let mut config = spawn_config(
            single_target("feat/x", Some("main"), true),
            SessionMode::Interactive,
        );
        config.agent = Some(agent_selection(
            "claude",
            &[
                (
                    "permission_mode",
                    OptionValue::Text("accept_edits".to_owned()),
                ),
                ("model", OptionValue::Text("opus".to_owned())),
            ],
        ));
        config.extra_env = vec![
            ("A".to_owned(), "1".to_owned()),
            ("B".to_owned(), "2".to_owned()),
        ];
        assert_eq!(
            launch_summary(Some(&config), &[claude_descriptor()]).as_deref(),
            Some("Claude · Interactive · new worktree from main · Accept edits · opus · 2 env")
        );
    }

    #[test]
    fn launch_summary_counts_the_extra_args_after_the_env() {
        let mut config = spawn_config(
            single_target("feat/x", None, false),
            SessionMode::Interactive,
        );
        config.extra_env = vec![("A".to_owned(), "1".to_owned())];
        let summary = |config: &SpawnConfig| launch_summary(Some(config), &[claude_descriptor()]);
        assert_eq!(
            summary(&config).as_deref(),
            Some("Claude · Interactive · feat/x · 1 env"),
            "no arguments, no count"
        );
        config.extra_args = vec!["--debug".to_owned()];
        assert_eq!(
            summary(&config).as_deref(),
            Some("Claude · Interactive · feat/x · 1 env · 1 arg")
        );
        config.extra_args.push("a b".to_owned());
        assert_eq!(
            summary(&config).as_deref(),
            Some("Claude · Interactive · feat/x · 1 env · 2 args")
        );
    }

    #[test]
    fn launch_summary_names_an_in_place_branch() {
        let config = spawn_config(
            single_target("feat/x", Some("main"), false),
            SessionMode::Interactive,
        );
        assert_eq!(
            launch_summary(Some(&config), &[claude_descriptor()]).as_deref(),
            Some("Claude · Interactive · feat/x"),
            "no base, model, authority or env is invented"
        );
    }

    #[test]
    fn launch_summary_names_a_standalone_shell() {
        let config = spawn_config(
            SpawnTarget::Standalone {
                cwd: None,
                add_dirs: Vec::new(),
            },
            SessionMode::PlainShell,
        );
        assert_eq!(
            launch_summary(Some(&config), &[]).as_deref(),
            Some("Shell · standalone")
        );
    }

    #[test]
    fn launch_summary_is_none_without_a_config() {
        assert_eq!(launch_summary(None, &[]), None);
    }

    #[test]
    fn last_spawn_config_reads_the_repo_and_workspace_records() {
        let mut model = model_with(Vec::new());
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Workspaces {
                workspaces: vec![workspace("w1", &["r1"])],
            },
        );
        let repo_config = spawn_config(
            single_target("feat/x", None, false),
            SessionMode::Interactive,
        );
        let mut launched = repo("r1", "D:\\r1");
        launched.last_spawn_config = Some(repo_config.clone());
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![launched],
            },
        );

        assert_eq!(
            model.last_spawn_config(
                &crate::target::HostKey::Local,
                launch_last::Container::Repo("r1")
            ),
            Some(repo_config),
            "the repo's stored config"
        );
        assert_eq!(
            model.last_spawn_config(
                &crate::target::HostKey::Local,
                launch_last::Container::Repo("r9")
            ),
            None,
            "an unknown repo has none"
        );

        let mut workspace_config = spawn_config(
            SpawnTarget::Workspace {
                workspace_id: "w1".to_owned(),
                branch_name: "feat/x".to_owned(),
                base_branch: None,
                use_worktree: false,
                worktree_reuse: protocol::WorktreeReusePolicy::default(),
                existing_worktrees: Vec::new(),
            },
            SessionMode::Interactive,
        );
        workspace_config.agent = Some(agent_selection(
            "claude",
            &[("model", OptionValue::Text("sonnet".to_owned()))],
        ));
        let mut launched = workspace("w1", &["r1"]);
        launched.last_spawn_config = Some(workspace_config.clone());
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Workspaces {
                workspaces: vec![launched],
            },
        );

        assert_eq!(
            model.last_spawn_config(
                &crate::target::HostKey::Local,
                launch_last::Container::Workspace("w1")
            ),
            Some(workspace_config),
            "the workspace's stored config"
        );
        assert_eq!(
            model.last_spawn_config(
                &crate::target::HostKey::Local,
                launch_last::Container::Workspace("w9")
            ),
            None,
            "an unknown workspace has none"
        );
    }

    #[test]
    fn abandoned_count_counts_the_abandoned_sessions() {
        let mut model = model_with(vec![in_repo("a", "r1"), in_repo("b", "r1")]);
        assert_eq!(model.abandoned_count(), 0);
        let mut abandoned = in_repo("b", "r1");
        abandoned.is_abandoned = true;
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionUpdated {
                session: abandoned,
                request_id: None,
            },
        );
        assert_eq!(model.abandoned_count(), 1);
    }

    #[test]
    fn row_focus_moves_and_clamps_at_the_ends() {
        let keys: Vec<String> = ["a", "b", "c"]
            .iter()
            .map(|key| (*key).to_owned())
            .collect();
        assert_eq!(move_row_focus(&keys, Some("b"), -1).as_deref(), Some("a"));
        assert_eq!(move_row_focus(&keys, Some("b"), 1).as_deref(), Some("c"));
        assert_eq!(
            move_row_focus(&keys, Some("a"), -1).as_deref(),
            Some("a"),
            "the top holds"
        );
        assert_eq!(
            move_row_focus(&keys, Some("c"), 1).as_deref(),
            Some("c"),
            "the bottom holds"
        );
        assert_eq!(
            move_row_focus(&keys, None, 1).as_deref(),
            Some("a"),
            "no current row starts at the first"
        );
        assert_eq!(
            move_row_focus(&keys, None, -1).as_deref(),
            Some("c"),
            "a backward move with no current row starts at the last"
        );
        assert_eq!(move_row_focus(&[], None, 1), None, "no rows, no focus");
    }

    #[test]
    fn launch_summary_names_bypass_permissions_and_no_trusted_word() {
        let mut config = spawn_config(
            single_target("feat/x", Some("main"), false),
            SessionMode::Interactive,
        );
        config.agent = Some(agent_selection(
            "claude",
            &[(
                "permission_mode",
                OptionValue::Text("bypass_permissions".to_owned()),
            )],
        ));
        config.dangerously_skip_permissions = true;
        assert_eq!(
            launch_summary(Some(&config), &[claude_descriptor()]).as_deref(),
            Some("Claude · Interactive · feat/x · Bypass permissions")
        );
    }

    #[test]
    fn launch_summary_names_the_approval_mode() {
        let mut config = spawn_config(
            single_target("feat/x", Some("main"), false),
            SessionMode::Interactive,
        );
        config.agent = Some(agent_selection(
            "claude",
            &[(
                "permission_mode",
                OptionValue::Text("accept_edits".to_owned()),
            )],
        ));
        assert_eq!(
            launch_summary(Some(&config), &[claude_descriptor()]).as_deref(),
            Some("Claude · Interactive · feat/x · Accept edits")
        );
    }

    #[test]
    fn launch_summary_names_the_descriptor_label() {
        let mut config = spawn_config(
            single_target("feat/x", None, false),
            SessionMode::Interactive,
        );
        config.agent = Some(test_selection(&[]));
        assert_eq!(
            launch_summary(Some(&config), &[test_descriptor()]).as_deref(),
            Some("Test agent · Interactive · feat/x"),
            "the descriptor's label, not the agent id"
        );
    }

    #[test]
    fn launch_summary_falls_back_to_the_agent_id() {
        let mut config = spawn_config(
            single_target("feat/x", None, false),
            SessionMode::Interactive,
        );
        config.agent = Some(test_selection(&[]));
        assert_eq!(
            launch_summary(Some(&config), &[]).as_deref(),
            Some("test-agent · Interactive · feat/x"),
            "no descriptor at hand: the id"
        );
    }

    #[test]
    fn launch_summary_shows_the_provider_choice_label() {
        let mut config = spawn_config(
            single_target("feat/x", None, false),
            SessionMode::Interactive,
        );
        config.agent = Some(agent_selection(
            "claude",
            &[("provider", OptionValue::Text("deepseek".to_owned()))],
        ));
        assert_eq!(
            launch_summary(Some(&config), &[claude_descriptor()]).as_deref(),
            Some("Claude · Interactive · feat/x · DeepSeek"),
            "the descriptor's choice label, not the stored value"
        );
    }

    #[test]
    fn launch_summary_lists_non_default_fields_in_descriptor_order() {
        let mut config = spawn_config(
            single_target("feat/x", None, false),
            SessionMode::Interactive,
        );
        config.agent = Some(test_selection(&[
            ("profile", OptionValue::Text("work".to_owned())),
            ("sandbox", OptionValue::Bool(true)),
            ("mode", OptionValue::Text("slow".to_owned())),
        ]));
        assert_eq!(
            launch_summary(Some(&config), &[test_descriptor()]).as_deref(),
            Some("Test agent · Interactive · feat/x · slow · sandbox · work"),
            "the descriptor's order: the choice, then the toggle, then the text"
        );
    }

    /// Repos `r1` and `r2` holding sessions `a`, `b` (in `r1`) and the empty
    /// workspace `w1`.
    fn ordered_model() -> SidebarModel {
        let mut model = SidebarModel::new(UiState::default());
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![repo("r1", "D:\\r1"), repo("r2", "D:\\r2")],
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Workspaces {
                workspaces: vec![workspace("w1", &[])],
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![in_repo("a", "r1"), in_repo("b", "r1")],
            },
        );
        model
    }

    fn refs(ids: &[(&str, bool)]) -> Vec<ContainerRef> {
        ids.iter()
            .map(|(id, is_repo)| {
                if *is_repo {
                    ContainerRef::Repo((*id).to_owned())
                } else {
                    ContainerRef::Workspace((*id).to_owned())
                }
            })
            .collect()
    }

    #[test]
    fn local_order_of_containers_shows_before_any_echo() {
        let mut model = ordered_model();
        assert_eq!(keys(&model.containers()), ["ws:w1", "repo:r1", "repo:r2"]);

        model.reorder_containers_local(
            &crate::target::HostKey::Local,
            &refs(&[("r2", true), ("w1", false), ("r1", true)]),
        );
        assert_eq!(
            keys(&model.containers()),
            ["repo:r2", "ws:w1", "repo:r1"],
            "the new order shows with no broadcast"
        );

        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![in_repo("a", "r1"), in_repo("b", "r1")],
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![repo("r1", "D:\\r1"), repo("r2", "D:\\r2")],
            },
        );
        assert_eq!(
            keys(&model.containers()),
            ["repo:r2", "ws:w1", "repo:r1"],
            "unrelated messages leave the local order"
        );
    }

    #[test]
    fn local_order_of_sessions_shows_before_any_echo() {
        let mut model = ordered_model();
        assert_eq!(leaf_ids(&model.containers(), "repo:r1"), ["a", "b"]);

        model.reorder_sessions_local(
            &crate::target::HostKey::Local,
            "r1",
            &["b".to_owned(), "a".to_owned()],
        );
        assert_eq!(
            leaf_ids(&model.containers(), "repo:r1"),
            ["b", "a"],
            "the new order shows with no broadcast"
        );

        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionUpdated {
                session: in_repo("a", "r1"),
                request_id: None,
            },
        );
        assert_eq!(
            leaf_ids(&model.containers(), "repo:r1"),
            ["b", "a"],
            "a session update leaves the local order"
        );
    }

    #[test]
    fn local_order_echo_with_the_same_order_changes_nothing() {
        let mut model = ordered_model();
        let ordered = refs(&[("r2", true), ("r1", true), ("w1", false)]);
        model.reorder_containers_local(&crate::target::HostKey::Local, &ordered);
        model.reorder_sessions_local(
            &crate::target::HostKey::Local,
            "r1",
            &["b".to_owned(), "a".to_owned()],
        );
        let before = model.containers();

        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::ContainersReordered { ordered },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionsReordered {
                container_id: "r1".to_owned(),
                ordered_ids: vec!["b".to_owned(), "a".to_owned()],
            },
        );
        assert_eq!(model.containers(), before);
    }

    #[test]
    fn local_order_gives_way_to_an_echo_that_disagrees() {
        let mut model = ordered_model();
        model.reorder_containers_local(
            &crate::target::HostKey::Local,
            &refs(&[("r2", true), ("r1", true)]),
        );
        model.reorder_sessions_local(
            &crate::target::HostKey::Local,
            "r1",
            &["b".to_owned(), "a".to_owned()],
        );

        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::ContainersReordered {
                ordered: refs(&[("r1", true), ("w1", false)]),
            },
        );
        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionsReordered {
                container_id: "r1".to_owned(),
                ordered_ids: vec!["a".to_owned(), "b".to_owned()],
            },
        );
        let containers = model.containers();
        assert_eq!(keys(&containers), ["repo:r1", "ws:w1", "repo:r2"]);
        assert_eq!(leaf_ids(&containers, "repo:r1"), ["a", "b"]);
    }

    #[test]
    fn local_order_tab_view_honours_the_session_order() {
        let mut model = ordered_model();
        let tabs = [tab(
            "t1",
            &crate::tabs::tests::split(
                SplitDirection::Horizontal,
                0.5,
                pane("p1", Some("a")),
                pane("p2", Some("b")),
            ),
        )];
        assert_eq!(
            leaf_ids(&model.tab_containers(&tabs), "tab:t1"),
            ["a", "b"],
            "pane order without a manual order"
        );

        model.reorder_sessions_local(
            &crate::target::HostKey::Local,
            "t1",
            &["b".to_owned(), "a".to_owned()],
        );
        assert_eq!(leaf_ids(&model.tab_containers(&tabs), "tab:t1"), ["b", "a"]);

        model.apply(
            &crate::target::HostKey::Local,
            &DaemonMessage::SessionsReordered {
                container_id: "t1".to_owned(),
                ordered_ids: vec!["a".to_owned(), "b".to_owned()],
            },
        );
        assert_eq!(
            leaf_ids(&model.tab_containers(&tabs), "tab:t1"),
            ["a", "b"],
            "the daemon's order applies by tab id"
        );
    }

    /// This PC listing `local` and [`BOX`] listing `remote`.
    fn two_host_model(local: &[&str], remote: &[&str]) -> SidebarModel {
        let mut model = SidebarModel::default();
        model.apply(&HostKey::Local, &sessions_msg(local));
        model.apply(&remote_host(BOX), &sessions_msg(remote));
        model
    }

    /// Each leaf of container `key` as its session id and host.
    fn leaf_hosts(containers: &[Container], key: &str) -> Vec<(String, HostKey)> {
        containers
            .iter()
            .find(|c| c.key == key)
            .map(|c| {
                c.leaves
                    .iter()
                    .map(|l| (l.id.clone(), l.host.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn tab_view_lists_a_remote_panes_session_with_its_host() {
        let model = two_host_model(&["a"], &["b"]);
        let t1 = tab(
            "t1",
            &split2(
                pane("p1", Some("a")),
                crate::tabs::tests::pane_on("p2", Some("b"), BOX),
            ),
        );
        let tree = model.tab_containers(&[t1]);
        assert_eq!(
            leaf_hosts(&tree, "tab:t1"),
            [
                ("a".to_owned(), HostKey::Local),
                ("b".to_owned(), remote_host(BOX))
            ]
        );
    }

    #[test]
    fn tab_view_keeps_two_hosts_sessions_with_one_id() {
        let model = two_host_model(&["a"], &["a"]);
        let t1 = tab(
            "t1",
            &split2(
                pane("p1", Some("a")),
                crate::tabs::tests::pane_on("p2", Some("a"), BOX),
            ),
        );
        let tree = model.tab_containers(&[t1]);
        assert_eq!(
            leaf_hosts(&tree, "tab:t1"),
            [
                ("a".to_owned(), HostKey::Local),
                ("a".to_owned(), remote_host(BOX))
            ],
            "one leaf per host"
        );
    }

    #[test]
    fn tab_container_rolls_up_a_remote_sessions_attention() {
        let mut model = two_host_model(&["a"], &["b"]);
        model.apply(
            &remote_host(BOX),
            &DaemonMessage::Attention {
                session_id: "b".to_owned(),
                reason: AttentionReason::AwaitingInput,
            },
        );
        let t1 = tab(
            "t1",
            &split2(
                pane("p1", Some("a")),
                crate::tabs::tests::pane_on("p2", Some("b"), BOX),
            ),
        );
        let tree = model.tab_containers(&[t1]);
        let t1 = tree.iter().find(|c| c.key == "tab:t1").expect("tab:t1");
        assert!(t1.attention, "the remote b's attention marks its tab");
    }

    #[test]
    fn tab_order_orders_local_leaves_and_puts_remote_ones_after() {
        let mut model = two_host_model(&["a", "c"], &["b"]);
        model.reorder_sessions_local(&HostKey::Local, "t1", &["c".to_owned(), "a".to_owned()]);
        let t1 = tab(
            "t1",
            &split2(
                crate::tabs::tests::pane_on("p1", Some("b"), BOX),
                split2(pane("p2", Some("a")), pane("p3", Some("c"))),
            ),
        );
        assert_eq!(
            leaf_hosts(&model.tab_containers(&[t1]), "tab:t1"),
            [
                ("c".to_owned(), HostKey::Local),
                ("a".to_owned(), HostKey::Local),
                ("b".to_owned(), remote_host(BOX))
            ]
        );
    }

    #[test]
    fn unbound_keeps_only_this_pcs_sessions() {
        let model = two_host_model(&["a", "u"], &["b", "r"]);
        let t1 = tab(
            "t1",
            &split2(
                pane("p1", Some("a")),
                crate::tabs::tests::pane_on("p2", Some("b"), BOX),
            ),
        );
        let tree = model.tab_containers(&[t1]);
        assert_eq!(leaf_ids(&tree, "unbound"), ["u"]);
        assert!(
            tree.iter()
                .flat_map(|c| &c.leaves)
                .all(|l| !(l.id == "r" && l.host == remote_host(BOX))),
            "the remote r no pane shows is in no container"
        );
    }

    /// The tailnet host the host-group tests save.
    const BOX: &str = "box.tail1234.ts.net";

    fn saved(name: &str) -> SavedHost {
        SavedHost::from_target(&Target::tailnet(name, Some(8787))).expect("a tailnet host")
    }

    fn group_names(groups: &[HostGroup]) -> Vec<(HostKey, &str)> {
        groups
            .iter()
            .map(|group| (group.host.clone(), group.label.as_str()))
            .collect()
    }

    fn repos_msg(ids: &[&str]) -> DaemonMessage {
        DaemonMessage::Repos {
            repos: ids.iter().map(|id| repo(id, &format!("C:/{id}"))).collect(),
        }
    }

    #[test]
    fn host_groups_are_empty_with_this_pc_alone() {
        let mut model = SidebarModel::default();
        model.apply(&HostKey::Local, &repos_msg(&["r1"]));
        assert!(model.host_groups().is_empty(), "no saved host: no groups");

        model.apply(&remote_host(BOX), &sessions_msg(&["b1"]));
        assert!(
            model.host_groups().is_empty(),
            "a connected host that is not saved does not make a second configured host"
        );
    }

    #[test]
    fn host_groups_leave_this_pc_out_once_it_is_hidden() {
        let mut model = SidebarModel::default();
        model.set_saved_hosts(vec![saved(BOX)]);
        model.apply(&remote_host(BOX), &sessions_msg(&["b1"]));
        model.apply(&HostKey::Local, &repos_msg(&["r1"]));
        model.hide_this_pc();

        assert_eq!(
            group_names(&model.host_groups()),
            [(remote_host(BOX), "box")]
        );
    }

    #[test]
    fn host_groups_put_this_pc_first_then_saved_order() {
        let den = "den.tail1234.ts.net";
        let mut off = saved("off.tail1234.ts.net");
        off.enabled = false;
        let mut model = SidebarModel::default();
        model.set_saved_hosts(vec![saved(den), saved(BOX), off]);
        model.apply(&remote_host(BOX), &sessions_msg(&["b1"]));
        model.apply(&remote_host(den), &sessions_msg(&["d1"]));

        let groups = model.host_groups();
        assert_eq!(
            group_names(&groups),
            [
                (HostKey::Local, "This PC"),
                (remote_host(den), "den"),
                (remote_host(BOX), "box"),
                (remote_host("off.tail1234.ts.net"), "off"),
            ],
            "saved order, not the order the hosts first sent a list"
        );
        assert!(
            groups[3].containers.is_empty(),
            "a switched-off host that never sent a list still has its header"
        );
    }

    #[test]
    fn an_unsaved_connected_host_comes_last_by_key() {
        let mut model = SidebarModel::default();
        model.set_saved_hosts(vec![saved(BOX)]);
        model.apply(&remote_host("zed.tail1234.ts.net"), &sessions_msg(&["z1"]));
        model.apply(
            &remote_host("alpha.tail1234.ts.net"),
            &sessions_msg(&["a1"]),
        );
        model.apply(&remote_host(BOX), &sessions_msg(&["b1"]));

        assert_eq!(
            group_names(&model.host_groups()),
            [
                (HostKey::Local, "This PC"),
                (remote_host(BOX), "box"),
                (remote_host("alpha.tail1234.ts.net"), "alpha"),
                (remote_host("zed.tail1234.ts.net"), "zed"),
            ]
        );
    }

    #[test]
    fn the_repo_sort_applies_within_each_host() {
        let remote = remote_host(BOX);
        let mut model = SidebarModel::default();
        model.set_saved_hosts(vec![saved(BOX)]);
        model.set_repo_sort(RepoSort::Active);
        model.apply(&HostKey::Local, &repos_msg(&["ra", "rb"]));
        model.apply(
            &HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![in_repo("a1", "rb")],
            },
        );
        model.apply(&remote, &repos_msg(&["rc", "rd"]));
        model.apply(
            &remote,
            &DaemonMessage::Sessions {
                sessions: vec![in_repo("b1", "rd")],
            },
        );

        let groups = model.host_groups();
        let shown: Vec<Vec<&str>> = groups.iter().map(|group| keys(&group.containers)).collect();
        let rd = format!("{BOX}::repo:rd");
        let rc = format!("{BOX}::repo:rc");
        assert_eq!(
            shown,
            [vec!["repo:rb", "repo:ra"], vec![rd.as_str(), rc.as_str()]],
            "each host's active repo leads its own group; no host's row moves into another's"
        );
    }

    #[test]
    fn a_folded_host_keeps_its_container_folds() {
        let remote = remote_host(BOX);
        let detached = format!("{BOX}::detached");
        let mut model = SidebarModel::default();
        model.set_saved_hosts(vec![saved(BOX)]);
        model.apply(
            &remote,
            &DaemonMessage::Sessions {
                sessions: vec![in_repo("b1", "gone")],
            },
        );
        model.toggle_container(&detached);

        model.toggle_host(&remote);
        let groups = model.host_groups();
        assert_eq!(
            groups
                .iter()
                .map(|group| group.collapsed)
                .collect::<Vec<_>>(),
            [false, true],
            "only the folded host's header folds"
        );
        assert!(
            model
                .ui_state()
                .collapsed_containers
                .contains(&format!("host:{BOX}")),
            "the fold is kept by the host's key"
        );
        assert!(
            groups[1].containers[0].collapsed,
            "its container stays folded"
        );

        model.toggle_host(&remote);
        let groups = model.host_groups();
        assert!(!groups[1].collapsed, "unfolded again");
        assert_eq!(
            groups[1]
                .containers
                .iter()
                .map(|c| (c.key.as_str(), c.collapsed))
                .collect::<Vec<_>>(),
            [(detached.as_str(), true)],
            "the container's own fold survived the host's"
        );

        model.toggle_host(&HostKey::Local);
        assert!(model.ui_state().collapsed_containers.contains("host:local"));
    }

    #[test]
    fn the_active_filter_keeps_an_empty_hosts_header() {
        let remote = remote_host(BOX);
        let mut model = SidebarModel::default();
        model.set_saved_hosts(vec![saved(BOX)]);
        model.apply(&HostKey::Local, &repos_msg(&["r1"]));
        model.apply(
            &HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![in_repo("a1", "r1")],
            },
        );
        model.apply(&remote, &repos_msg(&["r2"]));
        model.set_repo_filter(RepoFilter::Active);

        let groups = model.host_groups();
        assert_eq!(group_names(&groups).len(), 2, "both headers show");
        assert_eq!(keys(&groups[0].containers), ["repo:r1"]);
        assert_eq!(groups[1].host, remote);
        assert!(
            groups[1].containers.is_empty(),
            "the remote host's idle repo is filtered out, its header stays"
        );
    }

    /// Dispatch run `id` working in `worktree` of `main_checkout`, started
    /// `started_secs` after the epoch, titled `title {id}`.
    pub(crate) fn run(
        id: &str,
        worktree: &str,
        main_checkout: Option<&str>,
        started_secs: i64,
        status: protocol::DispatchRunStatus,
    ) -> DispatchRunSnapshot {
        DispatchRunSnapshot {
            run_id: id.to_owned(),
            title: format!("title {id}"),
            backend: "backend-x".to_owned(),
            tier: None,
            worktree: worktree.to_owned(),
            main_checkout: main_checkout.map(str::to_owned),
            run_dir: format!("X:\\runs\\{id}"),
            started_at: chrono::DateTime::from_timestamp(started_secs, 0).expect("run start"),
            status,
            metrics: protocol::SessionMetrics::default(),
            recent_actions: Vec::new(),
            agent_session_id: None,
            session_id: None,
            resumed_from: None,
            auto_resume: false,
            subagents: Vec::new(),
        }
    }

    use protocol::DispatchRunStatus as Run;

    /// Each leaf of container `key` as its id and kind.
    fn leaf_kinds(containers: &[Container], key: &str) -> Vec<(String, LeafKind)> {
        containers
            .iter()
            .find(|c| c.key == key)
            .map(|c| c.leaves.iter().map(|l| (l.id.clone(), l.kind)).collect())
            .unwrap_or_default()
    }

    fn kinds(list: &[(&str, LeafKind)]) -> Vec<(String, LeafKind)> {
        list.iter()
            .map(|(id, kind)| ((*id).to_owned(), *kind))
            .collect()
    }

    #[test]
    fn a_run_in_a_registered_repo_sits_in_its_repo_after_the_sessions() {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            Vec::new(),
            vec![in_repo("s1", "r1")],
        );
        fixture.runs = vec![run("d1", "X:\\r1.wt\\a", Some("X:\\r1"), 10, Run::Working)];
        let tree = fixture.build();
        assert_eq!(
            leaf_kinds(&tree, "repo:r1"),
            kinds(&[("s1", LeafKind::Session), ("d1", LeafKind::Dispatch)])
        );
        let leaf = tree
            .iter()
            .flat_map(|c| &c.leaves)
            .find(|l| l.id == "d1")
            .expect("the run's leaf");
        assert_eq!(leaf.runtime.as_deref(), Some("DS"));
        assert_eq!(leaf.label, "title d1");
    }

    /// Dispatch run `id` in `X:\r1`, dispatched by the session whose
    /// conversation is `session_id`, started `started_secs` after the epoch.
    fn run_of(id: &str, session_id: &str, started_secs: i64) -> DispatchRunSnapshot {
        DispatchRunSnapshot {
            session_id: Some(session_id.to_owned()),
            ..run(id, "X:\\r1", Some("X:\\r1"), started_secs, Run::Working)
        }
    }

    /// `s` running the agent conversation `conversation`.
    fn talking(mut s: SessionSnapshot, conversation: &str) -> SessionSnapshot {
        s.conversation_id = Some(conversation.to_owned());
        s
    }

    /// Subagent `id` at `depth`, described as `task {id}`.
    fn subagent(id: &str, depth: u8) -> SubagentSnapshot {
        SubagentSnapshot {
            agent_id: id.to_owned(),
            depth,
            description: Some(format!("task {id}")),
            ..SubagentSnapshot::default()
        }
    }

    /// `s` listing `subagents`.
    fn with_subagents(mut s: SessionSnapshot, subagents: Vec<SubagentSnapshot>) -> SessionSnapshot {
        s.subagents = subagents;
        s
    }

    /// A pane following subagent `agent_id` of session `session_id`, showing
    /// no session.
    fn follow_subagent_pane(id: &str, session_id: &str, agent_id: &str) -> GridNode {
        GridNode::Pane {
            pane_id: id.to_owned(),
            session_id: None,
            host: None,
            follow: Some(PaneFollow::Subagent {
                session_id: session_id.to_owned(),
                agent_id: agent_id.to_owned(),
            }),
        }
    }

    /// Each leaf of container `key` as its id, depth and host session.
    fn nesting(containers: &[Container], key: &str) -> Vec<(String, u8, Option<String>)> {
        containers
            .iter()
            .find(|c| c.key == key)
            .map(|c| {
                c.leaves
                    .iter()
                    .map(|l| (l.id.clone(), l.depth, l.host_session.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn row(id: &str, depth: u8, host: Option<&str>) -> (String, u8, Option<String>) {
        (id.to_owned(), depth, host.map(str::to_owned))
    }

    fn find_leaf<'a>(containers: &'a [Container], id: &str) -> &'a Leaf {
        containers
            .iter()
            .flat_map(|c| &c.leaves)
            .find(|l| l.id == id)
            .expect("the leaf")
    }

    #[test]
    fn a_run_nests_right_after_the_session_that_dispatched_it() {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            Vec::new(),
            vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
        );
        fixture.runs = vec![run_of("d1", "c1", 10)];
        assert_eq!(
            nesting(&fixture.build(), "repo:r1"),
            [
                row("s1", 0, None),
                row("d1", 1, Some("s1")),
                row("s2", 0, None)
            ]
        );
    }

    #[test]
    fn two_runs_of_one_session_nest_oldest_first() {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            Vec::new(),
            vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
        );
        fixture.runs = vec![run_of("new", "c1", 20), run_of("old", "c1", 10)];
        assert_eq!(
            nesting(&fixture.build(), "repo:r1"),
            [
                row("s1", 0, None),
                row("old", 1, Some("s1")),
                row("new", 1, Some("s1")),
                row("s2", 0, None),
            ]
        );
    }

    #[test]
    fn a_run_whose_session_id_matches_no_session_sits_after_the_sessions() {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            Vec::new(),
            vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
        );
        fixture.runs = vec![run_of("d1", "gone", 10)];
        assert_eq!(
            nesting(&fixture.build(), "repo:r1"),
            [row("s1", 0, None), row("s2", 0, None), row("d1", 0, None)]
        );
    }

    #[test]
    fn a_run_with_no_session_id_sits_after_the_sessions() {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            Vec::new(),
            vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
        );
        fixture.runs = vec![run("d1", "X:\\r1", Some("X:\\r1"), 10, Run::Working)];
        let tree = fixture.build();
        assert_eq!(
            nesting(&tree, "repo:r1"),
            [row("s1", 0, None), row("s2", 0, None), row("d1", 0, None)]
        );
        assert_eq!(find_leaf(&tree, "s1").nested, 0);
    }

    #[test]
    fn a_shared_conversation_id_nests_under_the_first_session() {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            Vec::new(),
            vec![
                talking(in_repo("s2", "r1"), "c1"),
                talking(in_repo("s1", "r1"), "c1"),
            ],
        );
        fixture.runs = vec![run_of("d1", "c1", 10)];
        fixture
            .session_order
            .insert("r1".to_owned(), vec!["s2".to_owned(), "s1".to_owned()]);
        assert_eq!(
            nesting(&fixture.build(), "repo:r1"),
            [
                row("s2", 0, None),
                row("d1", 1, Some("s2")),
                row("s1", 0, None)
            ]
        );
    }

    #[test]
    fn a_run_never_links_to_a_session_on_another_host() {
        let remote = remote_host(BOX);
        let mut model = SidebarModel::default();
        model.apply(
            &HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![talking(session("a"), "c1")],
            },
        );
        model.apply(
            &remote,
            &DaemonMessage::DispatchRuns {
                runs: vec![run_of("d1", "c1", 10)],
            },
        );
        let tree = model.containers();
        let leaf = find_leaf(&tree, "d1");
        assert_eq!((leaf.depth, leaf.host_session.as_deref()), (0, None));
        assert_eq!(leaf.host, remote);
        assert_eq!(find_leaf(&tree, "a").nested, 0);
    }

    /// This PC listing `s1` (conversation `c1`, subagents `a1` and `a2`) and
    /// `s2` in `r1`, and run `d1` that `s1` dispatched.
    fn subagent_fixture() -> Fixture {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            Vec::new(),
            vec![
                with_subagents(
                    talking(in_repo("s1", "r1"), "c1"),
                    vec![subagent("a1", 1), subagent("a2", 2)],
                ),
                in_repo("s2", "r1"),
            ],
        );
        fixture.runs = vec![run_of("d1", "c1", 10)];
        fixture
    }

    #[test]
    fn a_sessions_subagents_nest_under_it_before_its_runs() {
        let tree = subagent_fixture().build();
        assert_eq!(
            nesting(&tree, "repo:r1"),
            [
                row("s1", 0, None),
                row("a1", 1, Some("s1")),
                row("a2", 2, Some("s1")),
                row("d1", 1, Some("s1")),
                row("s2", 0, None),
            ]
        );
        let host = find_leaf(&tree, "s1");
        assert_eq!((host.nested, host.nested_subagents), (3, 2));
        assert_eq!(find_leaf(&tree, "a1").kind, LeafKind::Subagent);
        assert_eq!(find_leaf(&tree, "s2").nested_subagents, 0);
    }

    /// `fixture`'s tree, with finished subagent rows shown or hidden.
    fn build_with(fixture: &Fixture, show_finished: bool) -> Vec<Container> {
        build_containers(&TreeInputs {
            repos: &fixture.repos,
            workspaces: &fixture.workspaces,
            sessions: &fixture.sessions,
            agents: &[],
            label_agents: &[],
            container_order: &fixture.container_order,
            session_order: &fixture.session_order,
            attention: &HashSet::new(),
            unseen: &HashSet::new(),
            collapsed: &fixture.collapsed,
            runs: &fixture.runs,
            show_finished_subagents: show_finished,
        })
    }

    #[test]
    fn finished_subagents_hide_when_the_setting_is_off() {
        let mut fixture = subagent_fixture();
        fixture.sessions[0].subagents = vec![subagent("a1", 1)];
        fixture.sessions[0].subagents[0].state = AgentState::Finished;
        let tree = build_with(&fixture, false);
        assert_eq!(
            nesting(&tree, "repo:r1"),
            [
                row("s1", 0, None),
                row("d1", 1, Some("s1")),
                row("s2", 0, None),
            ]
        );
        let host = find_leaf(&tree, "s1");
        assert_eq!(
            (host.nested, host.nested_subagents),
            (1, 0),
            "only the run is nested and counted"
        );

        fixture.sessions[0].subagents[0].state = AgentState::Running;
        let tree = build_with(&fixture, false);
        assert_eq!(
            nesting(&tree, "repo:r1"),
            [
                row("s1", 0, None),
                row("a1", 1, Some("s1")),
                row("d1", 1, Some("s1")),
                row("s2", 0, None),
            ]
        );
        let host = find_leaf(&tree, "s1");
        assert_eq!(
            (host.nested, host.nested_subagents),
            (2, 1),
            "a running one stays and is counted"
        );
    }

    #[test]
    fn a_nested_subagent_keeps_its_depth_up_to_three() {
        let mut fixture = subagent_fixture();
        fixture.sessions[0].subagents =
            vec![subagent("a1", 1), subagent("a2", 2), subagent("a3", 3)];
        assert_eq!(
            nesting(&fixture.build(), "repo:r1"),
            [
                row("s1", 0, None),
                row("a1", 1, Some("s1")),
                row("a2", 2, Some("s1")),
                row("a3", 3, Some("s1")),
                row("d1", 1, Some("s1")),
                row("s2", 0, None),
            ]
        );
    }

    #[test]
    fn a_deeper_subagent_draws_at_depth_three() {
        let mut fixture = subagent_fixture();
        fixture.sessions[0].subagents = vec![subagent("a1", 1), subagent("deep", 5)];
        assert_eq!(
            nesting(&fixture.build(), "repo:r1"),
            [
                row("s1", 0, None),
                row("a1", 1, Some("s1")),
                row("deep", 3, Some("s1")),
                row("d1", 1, Some("s1")),
                row("s2", 0, None),
            ]
        );
    }

    #[test]
    fn the_hosts_fold_counts_and_hides_its_subagents_and_runs() {
        let mut fixture = subagent_fixture();
        fixture
            .collapsed
            .insert(session_fold_key(&HostKey::Local, "s1"));
        let tree = fixture.build();
        let host = find_leaf(&tree, "s1");
        assert_eq!((host.nested, host.nested_subagents), (3, 2));
        assert!(
            host.collapsed,
            "a folded host draws none of the rows nested under it"
        );
        assert!(
            !find_leaf(&tree, "s2").collapsed,
            "the other session stays open"
        );
        assert_eq!(
            nesting(&tree, "repo:r1").len(),
            5,
            "its subagents and its run both sit in its container"
        );
    }

    /// This PC listing `s1` (conversation `c1`, subagents `a1` and `a2`) and
    /// `s2`, and run `d1` that `s1` dispatched.
    fn subagent_tabs_model() -> SidebarModel {
        let mut model = SidebarModel::default();
        model.apply(
            &HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![
                    with_subagents(
                        talking(session("s1"), "c1"),
                        vec![subagent("a1", 1), subagent("a2", 1)],
                    ),
                    session("s2"),
                ],
            },
        );
        model.apply(
            &HostKey::Local,
            &DaemonMessage::DispatchRuns {
                runs: vec![run_of("d1", "c1", 10)],
            },
        );
        model
    }

    #[test]
    fn in_the_tabs_view_a_subagent_nests_under_its_bound_host() {
        let model = subagent_tabs_model();
        let tree = model.tab_containers(&[
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", Some("s1"))),
        ]);
        let want = [
            row("s1", 0, None),
            row("a1", 1, Some("s1")),
            row("a2", 1, Some("s1")),
            row("d1", 1, Some("s1")),
        ];
        assert_eq!(nesting(&tree, "tab:t1"), want, "each tab that shows it");
        assert_eq!(nesting(&tree, "tab:t2"), want);
        assert_eq!(nesting(&tree, "unbound"), [row("s2", 0, None)]);
        let host = find_leaf(&tree, "s1");
        assert_eq!((host.nested, host.nested_subagents), (3, 2));
    }

    #[test]
    fn in_the_tabs_view_a_subagent_of_an_unbound_host_is_not_listed() {
        let model = subagent_tabs_model();
        let grid = split2(
            pane("p1", Some("s2")),
            follow_subagent_pane("p2", "s1", "a1"),
        );
        let tree = model.tab_containers(&[tab("t1", &grid)]);
        assert!(
            tree.iter().flat_map(|c| &c.leaves).all(|l| l.id != "a1"),
            "the subagent is in no container, even while a pane follows it"
        );
        assert_eq!(nesting(&tree, "tab:t1"), [row("s2", 0, None)]);
        assert_eq!(nesting(&tree, "unbound"), [row("s1", 0, None)]);
    }

    /// This PC listing `s1` (conversation `c1`) and `s2` in `r1`, and run
    /// `d1` that `s1` dispatched, carrying `subagents`.
    fn run_subagent_fixture(subagents: Vec<SubagentSnapshot>) -> Fixture {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            Vec::new(),
            vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
        );
        let mut run = run_of("d1", "c1", 10);
        run.subagents = subagents;
        fixture.runs = vec![run];
        fixture
    }

    #[test]
    fn a_hosted_runs_subagents_follow_its_run_one_level_deeper() {
        let tree = run_subagent_fixture(vec![subagent("r1a", 1), subagent("r1b", 2)]).build();
        assert_eq!(
            nesting(&tree, "repo:r1"),
            [
                row("s1", 0, None),
                row("d1", 1, Some("s1")),
                row("r1a", 2, Some("s1")),
                row("r1b", 3, Some("s1")),
                row("s2", 0, None),
            ]
        );
        for id in ["r1a", "r1b"] {
            let leaf = find_leaf(&tree, id);
            assert_eq!(leaf.kind, LeafKind::Subagent);
            assert_eq!(leaf.run_id.as_deref(), Some("d1"));
            assert_eq!(leaf.host_session.as_deref(), Some("s1"));
        }
        assert_eq!(
            find_leaf(&tree, "d1").run_id,
            None,
            "the run's own row is no run's subagent"
        );
    }

    #[test]
    fn a_run_subagent_deeper_than_the_clamp_draws_at_three() {
        let tree = run_subagent_fixture(vec![subagent("deep", 3)]).build();
        assert_eq!(
            nesting(&tree, "repo:r1"),
            [
                row("s1", 0, None),
                row("d1", 1, Some("s1")),
                row("deep", 3, Some("s1")),
                row("s2", 0, None),
            ]
        );
    }

    #[test]
    fn the_hosts_counts_include_its_runs_subagents() {
        let tree = run_subagent_fixture(vec![subagent("r1a", 1), subagent("r1b", 2)]).build();
        let host = find_leaf(&tree, "s1");
        assert_eq!((host.nested, host.nested_subagents), (3, 2));
        assert_eq!(find_leaf(&tree, "s2").nested, 0);
    }

    #[test]
    fn folding_the_host_hides_its_runs_subagents() {
        let mut fixture = run_subagent_fixture(vec![subagent("r1a", 1), subagent("r1b", 2)]);
        fixture
            .collapsed
            .insert(session_fold_key(&HostKey::Local, "s1"));
        let tree = fixture.build();
        assert!(
            find_leaf(&tree, "s1").collapsed,
            "a folded host draws none of the rows nested under it"
        );
        let nested: Vec<&str> = tree
            .iter()
            .flat_map(|c| &c.leaves)
            .filter(|leaf| leaf.host_session.as_deref() == Some("s1"))
            .map(|leaf| leaf.id.as_str())
            .collect();
        assert_eq!(
            nested,
            ["d1", "r1a", "r1b"],
            "the run's subagents nest under the host's fold with its run"
        );
    }

    #[test]
    fn an_unhosted_runs_subagents_follow_it_at_depth_one() {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            Vec::new(),
            vec![in_repo("s1", "r1"), in_repo("s2", "r1")],
        );
        let mut run = run("d1", "X:\\r1", Some("X:\\r1"), 10, Run::Working);
        run.subagents = vec![subagent("r1a", 1), subagent("r1b", 2)];
        fixture.runs = vec![run];
        let tree = fixture.build();
        assert_eq!(
            nesting(&tree, "repo:r1"),
            [
                row("s1", 0, None),
                row("s2", 0, None),
                row("d1", 0, None),
                row("r1a", 1, None),
                row("r1b", 2, None),
            ]
        );
        let leaf = find_leaf(&tree, "r1a");
        assert_eq!(leaf.run_id.as_deref(), Some("d1"));
        assert_eq!(leaf.host_session, None);
    }

    #[test]
    fn the_tabs_view_nests_a_runs_subagents_under_a_bound_host() {
        let mut model = SidebarModel::default();
        model.apply(
            &HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![talking(session("s1"), "c1"), session("s2")],
            },
        );
        let mut run = run_of("d1", "c1", 10);
        run.subagents = vec![subagent("r1a", 1), subagent("r1b", 2)];
        model.apply(
            &HostKey::Local,
            &DaemonMessage::DispatchRuns { runs: vec![run] },
        );
        let tree = model.tab_containers(&[
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", Some("s1"))),
        ]);
        let want = [
            row("s1", 0, None),
            row("d1", 1, Some("s1")),
            row("r1a", 2, Some("s1")),
            row("r1b", 3, Some("s1")),
        ];
        assert_eq!(nesting(&tree, "tab:t1"), want, "each tab that shows it");
        assert_eq!(nesting(&tree, "tab:t2"), want);
        assert_eq!(nesting(&tree, "unbound"), [row("s2", 0, None)]);
        assert_eq!(find_leaf(&tree, "r1a").run_id.as_deref(), Some("d1"));
    }

    #[test]
    fn a_followed_unhosted_run_lists_its_subagents_in_its_tab() {
        let mut model = SidebarModel::default();
        model.apply(
            &HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![session("s1")],
            },
        );
        let mut run = run("d1", "X:\\r1", Some("X:\\r1"), 10, Run::Working);
        run.subagents = vec![subagent("r1a", 1), subagent("r1b", 2)];
        model.apply(
            &HostKey::Local,
            &DaemonMessage::DispatchRuns { runs: vec![run] },
        );
        let grid = GridNode::Pane {
            pane_id: "p1".to_owned(),
            session_id: None,
            host: None,
            follow: Some(PaneFollow::DispatchRun {
                run_id: "d1".to_owned(),
            }),
        };
        let tree = model.tab_containers(&[tab("t1", &grid)]);
        assert_eq!(
            nesting(&tree, "tab:t1"),
            [row("d1", 0, None), row("r1a", 1, None), row("r1b", 2, None),],
            "a followed run's subagents follow it in its tab"
        );
    }

    /// This PC listing `s1` (conversation `c1`) and `s2` in `r1`, and two
    /// runs `s1` dispatched.
    fn nested_model() -> SidebarModel {
        let mut model = model_with(vec![
            talking(in_repo("s1", "r1"), "c1"),
            in_repo("s2", "r1"),
        ]);
        model.apply(
            &HostKey::Local,
            &DaemonMessage::DispatchRuns {
                runs: vec![run_of("d1", "c1", 10), run_of("d2", "c1", 20)],
            },
        );
        model
    }

    #[test]
    fn a_session_with_nested_runs_counts_them_and_starts_open() {
        let tree = nested_model().containers();
        let host = find_leaf(&tree, "s1");
        assert_eq!(host.nested, 2);
        assert!(!host.collapsed, "nested rows start open");
        let other = find_leaf(&tree, "s2");
        assert_eq!((other.nested, other.collapsed), (0, false));
    }

    #[test]
    fn toggling_a_session_fold_collapses_it_and_stores_its_key() {
        let mut model = nested_model();
        model.toggle_session_fold(&HostKey::Local, "s1");
        assert!(find_leaf(&model.containers(), "s1").collapsed);
        assert!(model.ui_state().collapsed_containers.contains("session:s1"));
        model.toggle_session_fold(&HostKey::Local, "s1");
        assert!(!find_leaf(&model.containers(), "s1").collapsed);
        assert!(!model.ui_state().collapsed_containers.contains("session:s1"));
    }

    /// This PC listing `s1` (conversation `c1`, subagents `a1` and `a2`)
    /// and `s2` in `r1`, and run `d1` that `s1` dispatched.
    fn fold_all_model() -> SidebarModel {
        let mut model = model_with(vec![
            with_subagents(
                talking(in_repo("s1", "r1"), "c1"),
                vec![subagent("a1", 1), subagent("a2", 1)],
            ),
            in_repo("s2", "r1"),
        ]);
        model.apply(
            &HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![repo("r1", "D:\\r1"), repo("r2", "D:\\r2")],
            },
        );
        model.apply(
            &HostKey::Local,
            &DaemonMessage::DispatchRuns {
                runs: vec![run_of("d1", "c1", 10)],
            },
        );
        model
    }

    #[test]
    fn fold_all_target_is_none_without_nested_rows() {
        let model = model_with(vec![in_repo("s1", "r1")]);
        let states = session_fold_states(&model.containers());
        assert!(
            states.is_empty(),
            "a session with no runs or subagents offers no fold: {states:?}"
        );
        assert_eq!(fold_all_target(&states), None, "no fold to move");
    }

    #[test]
    fn fold_all_target_collapses_while_any_is_open() {
        let model = fold_all_model();
        assert_eq!(
            session_fold_states(&model.containers()),
            [(session_fold_key(&HostKey::Local, "s1"), false)],
            "only the session with rows nested under it folds"
        );
        let mixed = [
            (session_fold_key(&HostKey::Local, "s1"), true),
            (session_fold_key(&HostKey::Local, "s2"), false),
        ];
        assert_eq!(
            fold_all_target(&mixed),
            Some(true),
            "one open fold collapses them all"
        );
    }

    #[test]
    fn session_fold_states_skips_a_folded_container() {
        let mut model = fold_all_model();
        model.toggle_container("repo:r1");
        assert!(
            session_fold_states(&model.containers()).is_empty(),
            "a folded repo draws no leaf, so its sessions offer no fold"
        );
    }

    #[test]
    fn fold_all_target_expands_when_all_are_folded() {
        let states = [
            (session_fold_key(&HostKey::Local, "s1"), true),
            (session_fold_key(&HostKey::Local, "s2"), true),
        ];
        assert_eq!(
            fold_all_target(&states),
            Some(false),
            "every fold closed opens them all"
        );
    }

    #[test]
    fn set_session_folds_leaves_host_and_container_folds_alone() {
        let mut model = fold_all_model();
        model.toggle_container("repo:r2");
        model.toggle_host(&HostKey::Local);
        let keys: Vec<String> = session_fold_states(&model.containers())
            .into_iter()
            .map(|(key, _)| key)
            .collect();

        model.set_session_folds(&keys, true);

        assert!(
            model.ui_state().collapsed_containers.contains("session:s1"),
            "the session's fold is stored"
        );
        assert!(
            find_leaf(&model.containers(), "s1").collapsed,
            "the session's nested rows fold away"
        );
        assert!(
            !find_leaf(&model.containers(), "s2").collapsed,
            "a session with no nested rows is untouched"
        );
        assert!(
            model.ui_state().collapsed_containers.contains("repo:r2"),
            "the container keeps its fold"
        );
        assert!(
            model
                .ui_state()
                .collapsed_containers
                .contains(&host_fold_key(&HostKey::Local)),
            "the host keeps its fold"
        );

        model.set_session_folds(&keys, false);

        assert!(
            !model.ui_state().collapsed_containers.contains("session:s1"),
            "the session fold is gone"
        );
        assert!(
            model.ui_state().collapsed_containers.contains("repo:r2"),
            "unfolding the sessions leaves the container folded"
        );
        assert!(
            model
                .ui_state()
                .collapsed_containers
                .contains(&host_fold_key(&HostKey::Local)),
            "and the host folded"
        );
    }

    #[test]
    fn a_remote_session_fold_key_carries_the_host_prefix() {
        let remote = remote_host(BOX);
        assert_eq!(session_fold_key(&HostKey::Local, "s1"), "session:s1");
        assert_eq!(
            session_fold_key(&remote, "s1"),
            format!("{BOX}::session:s1")
        );
        let mut model = SidebarModel::default();
        model.apply(
            &remote,
            &DaemonMessage::Sessions {
                sessions: vec![talking(session("s1"), "c1")],
            },
        );
        model.apply(
            &remote,
            &DaemonMessage::DispatchRuns {
                runs: vec![run_of("d1", "c1", 10)],
            },
        );
        model.toggle_session_fold(&remote, "s1");
        assert!(
            model
                .ui_state()
                .collapsed_containers
                .contains(&format!("{BOX}::session:s1"))
        );
        let tree = model.containers();
        let host = find_leaf(&tree, "s1");
        assert_eq!((host.nested, host.collapsed), (1, true));
    }

    #[test]
    fn a_session_fold_key_is_pruned_once_its_connected_host_drops_the_session() {
        let mut model = nested_model();
        model.toggle_session_fold(&HostKey::Local, "s1");
        model.toggle_session_fold(&HostKey::Local, "gone");
        model.toggle_container("repo:r1");
        assert!(model.prune_tab_folds(&HashSet::new()), "gone's fold went");
        let kept: Vec<&str> = model
            .ui_state()
            .collapsed_containers
            .iter()
            .map(String::as_str)
            .collect();
        assert_eq!(kept, ["repo:r1", "session:s1"]);
        assert!(
            !model.prune_tab_folds(&HashSet::new()),
            "nothing left to prune"
        );
    }

    #[test]
    fn a_disconnected_hosts_session_fold_keys_are_kept() {
        let remote = remote_host(BOX);
        let mut model = two_host_model(&["a"], &["b"]);
        model.toggle_session_fold(&HostKey::Local, "gone");
        model.toggle_session_fold(&remote, "gone");
        assert!(
            !model.prune_tab_folds(&HashSet::new()),
            "no host is connected"
        );
        assert_eq!(model.ui_state().collapsed_containers.len(), 2);
    }

    /// This PC listing `s1` (conversation `c1`) and `s2`, and run `d1` that
    /// `s1` dispatched.
    fn tabs_model() -> SidebarModel {
        let mut model = SidebarModel::default();
        model.apply(
            &HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![talking(session("s1"), "c1"), session("s2")],
            },
        );
        model.apply(
            &HostKey::Local,
            &DaemonMessage::DispatchRuns {
                runs: vec![run_of("d1", "c1", 10)],
            },
        );
        model
    }

    #[test]
    fn in_the_tabs_view_a_run_nests_under_its_bound_host() {
        let model = tabs_model();
        let grid = GridNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: 0.5,
            first: Box::new(pane("p1", Some("s1"))),
            second: Box::new(follow_pane("p2", "d1")),
        };
        let tree = model.tab_containers(&[tab("t1", &grid)]);
        assert_eq!(
            nesting(&tree, "tab:t1"),
            [row("s1", 0, None), row("d1", 1, Some("s1"))]
        );
        assert_eq!(nesting(&tree, "unbound"), [row("s2", 0, None)]);
        assert_eq!(find_leaf(&tree, "s1").nested, 1);
    }

    #[test]
    fn in_the_tabs_view_a_run_whose_host_is_unbound_is_not_listed() {
        let model = tabs_model();
        let tree = model.tab_containers(&[tab("t1", &follow_pane("p1", "d1"))]);
        assert!(
            tree.iter().flat_map(|c| &c.leaves).all(|l| l.id != "d1"),
            "the run is in no container"
        );
        assert_eq!(
            nesting(&tree, "unbound"),
            [row("s1", 0, None), row("s2", 0, None)]
        );
    }

    #[test]
    fn the_container_count_is_unchanged_by_nesting() {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            Vec::new(),
            vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
        );
        fixture.runs = vec![run_of("d1", "gone", 10)];
        let flat = fixture.build();
        fixture.runs = vec![run_of("d1", "c1", 10)];
        let nested = fixture.build();
        let count = |tree: &[Container]| {
            tree.iter()
                .find(|c| c.key == "repo:r1")
                .map(|c| c.leaves.len())
        };
        assert_eq!(count(&nested), Some(3));
        assert_eq!(count(&nested), count(&flat));
    }

    #[test]
    fn a_run_in_a_workspace_member_sits_in_the_workspace() {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            vec![workspace("w1", &["r1"])],
            Vec::new(),
        );
        fixture.runs = vec![run("d1", "X:\\r1.wt\\a", Some("X:\\r1"), 10, Run::Working)];
        let tree = fixture.build();
        assert_eq!(
            leaf_kinds(&tree, "ws:w1"),
            kinds(&[("d1", LeafKind::Dispatch)])
        );
    }

    #[test]
    fn a_run_in_an_unregistered_folder_gets_a_dir_container() {
        let mut fixture = Fixture::new(Vec::new(), Vec::new(), Vec::new());
        fixture.runs = vec![run("d1", "X:\\elsewhere\\wt", None, 10, Run::Working)];
        let tree = fixture.build();
        let key = container_key(ContainerKind::Dir, &normalize_fs_path("X:\\elsewhere\\wt"));
        let dir = tree.iter().find(|c| c.key == key).expect("a Dir container");
        assert_eq!(dir.kind, ContainerKind::Dir);
        assert_eq!(
            leaf_kinds(&tree, &key),
            kinds(&[("d1", LeafKind::Dispatch)])
        );
    }

    #[test]
    fn a_run_without_a_main_checkout_is_placed_by_its_worktree() {
        let mut fixture = Fixture::new(vec![repo("r1", "X:\\r1")], Vec::new(), Vec::new());
        fixture.runs = vec![run("d1", "X:\\r1\\sub", None, 10, Run::Working)];
        let tree = fixture.build();
        assert_eq!(
            leaf_kinds(&tree, "repo:r1"),
            kinds(&[("d1", LeafKind::Dispatch)])
        );
    }

    #[test]
    fn runs_sort_newest_first_after_the_sessions_and_ignore_the_manual_order() {
        let mut fixture = Fixture::new(
            vec![repo("r1", "X:\\r1")],
            Vec::new(),
            vec![in_repo("s1", "r1"), in_repo("s2", "r1")],
        );
        fixture.runs = vec![
            run("old", "X:\\r1", None, 10, Run::Working),
            run("new", "X:\\r1", None, 20, Run::Working),
        ];
        fixture.session_order.insert(
            "r1".to_owned(),
            vec!["new".to_owned(), "s2".to_owned(), "s1".to_owned()],
        );
        let tree = fixture.build();
        assert_eq!(
            leaf_kinds(&tree, "repo:r1"),
            kinds(&[
                ("s2", LeafKind::Session),
                ("s1", LeafKind::Session),
                ("new", LeafKind::Dispatch),
                ("old", LeafKind::Dispatch),
            ])
        );
    }

    #[test]
    fn a_remote_hosts_run_is_keyed_and_hosted_by_its_host() {
        let remote = remote_host(BOX);
        let mut model = two_host_model(&["a"], &["b"]);
        model.apply(
            &remote,
            &DaemonMessage::DispatchRuns {
                runs: vec![run("d1", "X:\\wt", None, 10, Run::Working)],
            },
        );
        let tree = model.containers();
        let (container, leaf) = tree
            .iter()
            .find_map(|c| c.leaves.iter().find(|l| l.id == "d1").map(|l| (c, l)))
            .expect("the run's leaf");
        assert_eq!(leaf.kind, LeafKind::Dispatch);
        assert_eq!(leaf.host, remote);
        assert!(
            container.key.starts_with(&host_container_key(&remote, "")),
            "{}",
            container.key
        );
    }

    #[test]
    fn run_on_finds_a_run_only_on_the_host_that_lists_it() {
        let remote = remote_host(BOX);
        let mut model = two_host_model(&["a"], &["b"]);
        model.apply(
            &remote,
            &DaemonMessage::DispatchRuns {
                runs: vec![run("d1", "X:\\wt", None, 10, Run::Working)],
            },
        );
        assert_eq!(
            model.run_on(&remote, "d1").map(|run| run.run_id.as_str()),
            Some("d1")
        );
        assert!(
            model.run_on(&HostKey::Local, "d1").is_none(),
            "not This PC's"
        );
        assert!(model.run_on(&remote, "d2").is_none(), "no such run");
    }

    #[test]
    fn dispatch_runs_fold_update_and_remove() {
        let ids = |slice: &HostSlice| -> Vec<(String, Run)> {
            slice
                .dispatch_runs
                .iter()
                .map(|r| (r.run_id.clone(), r.status))
                .collect()
        };
        let pairs = |list: &[(&str, Run)]| -> Vec<(String, Run)> {
            list.iter().map(|(id, s)| ((*id).to_owned(), *s)).collect()
        };
        let mut slice = HostSlice::default();
        slice.apply(
            &DaemonMessage::DispatchRuns {
                runs: vec![
                    run("a", "X:\\w", None, 1, Run::Working),
                    run("b", "X:\\w", None, 2, Run::Starting),
                ],
            },
            None,
        );
        assert_eq!(
            ids(&slice),
            pairs(&[("a", Run::Working), ("b", Run::Starting)])
        );
        slice.apply(
            &DaemonMessage::DispatchRunUpdated {
                run: run("a", "X:\\w", None, 1, Run::Ended),
            },
            None,
        );
        slice.apply(
            &DaemonMessage::DispatchRunUpdated {
                run: run("c", "X:\\w", None, 3, Run::Working),
            },
            None,
        );
        assert_eq!(
            ids(&slice),
            pairs(&[("a", Run::Ended), ("b", Run::Starting), ("c", Run::Working)])
        );
        slice.apply(
            &DaemonMessage::DispatchRunRemoved {
                run_id: "b".to_owned(),
            },
            None,
        );
        assert_eq!(
            ids(&slice),
            pairs(&[("a", Run::Ended), ("c", Run::Working)])
        );
        slice.forget_runs();
        assert_eq!(ids(&slice), pairs(&[]));
    }

    #[test]
    fn a_working_run_marks_its_repo_active_and_an_ended_one_does_not() {
        let repos = [
            repo("r1", "X:\\r1"),
            repo("r2", "X:\\r2"),
            repo("r3", "X:\\r3"),
        ];
        let workspaces = [workspace("w1", &["r3"])];
        let runs = [
            run("d1", "X:\\r1.wt\\a", Some("X:\\r1"), 1, Run::Working),
            run("d2", "X:\\r2.wt\\a", Some("X:\\r2"), 1, Run::Ended),
            run("d3", "X:\\r3.wt\\a", Some("X:\\r3"), 1, Run::Starting),
        ];
        let active = active_container_keys(&repos, &workspaces, &[], &runs);
        assert_eq!(sorted_keys(&active), ["repo:r1", "ws:w1"]);
    }

    /// Under the Active filter: repos r1 at `X:\r1` and r2 at `X:\r2`,
    /// parked session s1 of conversation c1 filed under r1, and working run
    /// d1 of r2 dispatched from conversation `session_id`.
    fn active_filter_model(session_id: Option<&str>) -> SidebarModel {
        let mut model = SidebarModel::new(UiState::default());
        model.apply(
            &HostKey::Local,
            &DaemonMessage::Repos {
                repos: vec![repo("r1", "X:\\r1"), repo("r2", "X:\\r2")],
            },
        );
        let mut parked = talking(in_repo("s1", "r1"), "c1");
        parked.is_inactive = true;
        model.apply(
            &HostKey::Local,
            &DaemonMessage::Sessions {
                sessions: vec![parked],
            },
        );
        let working = DispatchRunSnapshot {
            session_id: session_id.map(str::to_owned),
            ..run("d1", "X:\\r2.wt\\a", Some("X:\\r2"), 1, Run::Working)
        };
        model.apply(
            &HostKey::Local,
            &DaemonMessage::DispatchRuns {
                runs: vec![working],
            },
        );
        model.set_repo_filter(RepoFilter::Active);
        model
    }

    #[test]
    fn a_working_linked_run_keeps_its_hosts_container_active_under_the_active_filter() {
        let shown = active_filter_model(Some("c1")).display_containers();
        assert_eq!(
            keys(&shown),
            ["repo:r1"],
            "the run's own repo is not listed"
        );
        assert_eq!(
            nesting(&shown, "repo:r1"),
            [
                ("s1".to_owned(), 0, None),
                ("d1".to_owned(), 1, Some("s1".to_owned())),
            ]
        );
    }

    #[test]
    fn an_unlinked_working_run_still_marks_its_own_repo_active() {
        let shown = active_filter_model(None).display_containers();
        assert_eq!(keys(&shown), ["repo:r2"]);
        assert_eq!(leaf_ids(&shown, "repo:r2"), ["d1"]);
    }

    #[test]
    fn the_busy_filter_shows_a_working_run_and_hides_an_ended_one() {
        let leaf = |status| {
            crate::dispatch_runs::dispatch_leaf(
                &run("d1", "X:\\w", None, 1, status),
                &HostKey::Local,
            )
        };
        assert!(SessionsUnderRepos::Busy.shows(&leaf(Run::Working)));
        assert!(!SessionsUnderRepos::Busy.shows(&leaf(Run::Ended)));
    }

    #[test]
    fn tabs_view_puts_every_hosts_runs_in_unbound() {
        let remote = remote_host(BOX);
        let mut model = two_host_model(&["a"], &[]);
        model.apply(
            &HostKey::Local,
            &DaemonMessage::DispatchRuns {
                runs: vec![run("d1", "X:\\w", None, 1, Run::Working)],
            },
        );
        model.apply(
            &remote,
            &DaemonMessage::DispatchRuns {
                runs: vec![run("d2", "X:\\w", None, 1, Run::Working)],
            },
        );
        let tree = model.tab_containers(&[tab("t1", &pane("p1", Some("a")))]);
        assert_eq!(
            leaf_hosts(&tree, "unbound"),
            [
                ("d1".to_owned(), HostKey::Local),
                ("d2".to_owned(), remote.clone())
            ]
        );

        let runs = [run("d3", "X:\\w", None, 1, Run::Working)];
        let tree = build_tab_containers(
            &[],
            &[TabHost {
                host: &remote,
                sessions: &[],
                runs: &runs,
                label_agents: &[],
                rollups: TabRollups {
                    session_order: &HashMap::new(),
                    attention: &HashSet::new(),
                    unseen: &HashSet::new(),
                },
            }],
            &BTreeSet::new(),
            true,
        );
        assert_eq!(leaf_hosts(&tree, "unbound"), [("d3".to_owned(), remote)]);
    }

    #[test]
    fn needs_you_and_the_dashboard_skip_a_dispatch_leaf() {
        let mut asking = in_repo("s1", "r1");
        asking.status = SessionStatus::AwaitingInput;
        let mut model = model_with(vec![asking]);
        model.apply(
            &HostKey::Local,
            &DaemonMessage::DispatchRuns {
                runs: vec![run("s1", "X:\\elsewhere", None, 1, Run::Working)],
            },
        );
        assert_eq!(crate::needs_you::rows(&model).len(), 1);
        let dashboard = crate::dashboard::model(&model, &BTreeMap::new());
        let listed: usize = crate::dashboard::GroupKind::ALL
            .into_iter()
            .map(|kind| dashboard.rows(kind).len())
            .sum();
        assert_eq!(listed, 1);
    }
}
