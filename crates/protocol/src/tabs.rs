//! Tabs, their grids of panes and the moves between them, and the prompt injectors.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Orientation of a split's two children.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SplitDirection {
    /// Children are laid out left/right; the divider is a vertical line.
    Horizontal,
    /// Children are laid out top/bottom; the divider is a horizontal line.
    Vertical,
}

/// Recursive tree describing a tab's layout: leaf panes (each referencing at
/// most one session) joined by binary splits with adjustable ratios.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GridNode {
    Pane {
        /// Daemon-allocated UUID; stable across sibling-close tree rotations.
        pane_id: String,
        /// `None` when the pane has no session attached (empty placeholder).
        /// Becomes `None` when the referenced session is removed.
        #[serde(default)]
        session_id: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// What the pane shows instead of a session. A pane holds a session
        /// or a follow, never both; `None` when it follows nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow: Option<PaneFollow>,
    },
    Split {
        direction: SplitDirection,
        /// Size of `first` as a fraction of the split (clamped 0.05..=0.95).
        ratio: f32,
        first: Box<GridNode>,
        second: Box<GridNode>,
    },
}

/// Something other than a session that a [`GridNode::Pane`] shows. The pane's
/// `host` names the daemon that owns what it follows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneFollow {
    /// The live view of a dispatch run, by its run id.
    DispatchRun { run_id: String },
    /// The read-only view of one subagent of the session `session_id`: the
    /// agent `agent_id` it started.
    Subagent {
        session_id: String,
        agent_id: String,
    },
    /// The read-only view of one subagent of the dispatch run `run_id`: the
    /// agent `agent_id` the run started.
    RunSubagent { run_id: String, agent_id: String },
    /// A follow kind this build does not know (a newer client's). It is written back as `{"kind":"unknown"}`, so the newer follow's fields are lost.
    #[serde(other)]
    Unknown,
}

/// What a transcript follow reads: the source whose [`crate::ChatEntry`] log a
/// [`crate::ClientMessage::FollowTranscript`] loads.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptSource {
    /// The transcript of a dispatch run, by its run id.
    DispatchRun { run_id: String },
    /// The transcript of one subagent of the session `session_id`, by the
    /// agent `agent_id` it started.
    Subagent {
        session_id: String,
        agent_id: String,
    },
    /// The transcript of one subagent of the dispatch run `run_id`, by the
    /// agent `agent_id` it started.
    RunSubagent { run_id: String, agent_id: String },
    /// A source this build does not know (a newer peer's).
    #[serde(other)]
    Unknown,
}

/// Which side of a [`SplitPane`](crate::ClientMessage::SplitPane) the newly created
/// pane occupies.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SplitPlace {
    /// New pane is the "first" child (left or top).
    First,
    /// New pane is the "second" child (right or bottom).
    Second,
}

/// Edge of a destination pane onto which a source pane is dropped.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PaneDropEdge {
    Left,
    Right,
    Top,
    Bottom,
    /// Replace the destination pane's `session_id` with the source pane's
    /// `session_id`; topology is unchanged and the source pane is removed.
    Replace,
    /// Promote source to a full-edge sibling of the *entire* destination
    /// tab grid, on the named outer edge. Emitted when the cursor drops in
    /// the narrow outermost band of a pane that touches that outer edge of
    /// the grid — bypasses per-pane nesting so the source becomes a
    /// full-height (Left/Right) or full-width (Top/Bottom) column/row at
    /// the topmost split level. `dst_pane_id` is ignored for these
    /// variants; the daemon wraps the destination tab's root.
    OuterLeft,
    OuterRight,
    OuterTop,
    OuterBottom,
}

/// Layout used when merging multiple tabs into a single new tab.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MergeLayout {
    /// Tile panes left-to-right (each pair joined by a horizontal split).
    TileHorizontal,
    /// Tile panes top-to-bottom (each pair joined by a vertical split).
    TileVertical,
}

/// Target layout for [`crate::ClientMessage::RearrangeTab`]. Pane identities are
/// preserved (so sessions stay bound to the same pane id); only the
/// surrounding split tree is rebuilt.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RearrangeLayout {
    /// One row of N columns.
    Horizontal,
    /// One column of N rows.
    Vertical,
    /// Balanced binary split tree (rough square for N >= 3, but every
    /// split shares the same direction so the layout reads as a single
    /// strip with sub-strips).
    Balanced,
    /// True 2D grid. `cols` is the number of columns per row; the daemon
    /// computes rows from `ceil(N/cols)`. When `cols == 0`, the daemon picks
    /// the column count so callers that just want "make this look like a
    /// grid" don't have to do the math: `ceil(sqrt(N))` when `aspect` is
    /// `None`, and the aspect-aware best fit — the column count whose cells
    /// come closest to square — when it is `Some`. `aspect` is the pane
    /// area's width over its height, so a stored automatic grid can be
    /// re-picked when the area changes shape; it is ignored for `cols != 0`.
    Grid {
        cols: u32,
        #[serde(default)]
        aspect: Option<f32>,
    },
    /// Forward-compat fallback: a layout variant the current build doesn't
    /// know. Daemon dispatch falls back to `Balanced`. Serializes as
    /// `{"kind":"unknown"}` if ever round-tripped — daemon never
    /// constructs this directly, so the wire shouldn't see it.
    #[serde(other)]
    Unknown,
}

/// What a tab is rendering: one of six kinds. `Grid` holds a pane/split
/// tree of terminal sessions, `Diff` a read-only file diff, `Viewer` a
/// read-only file view, `Follow` a followed file, `Dashboard` the
/// sessions overview and `Costs` the subscription share report. The non-grid
/// kinds hang off this enum without
/// reshaping the tab list or invalidating pane-level operations, which
/// only apply to `Grid` tabs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TabContent {
    Grid {
        grid: GridNode,
    },
    /// A read-only diff view. Identified by the
    /// (`repo`, `path`, `against`, `worktree_path`) tuple so clicking the
    /// same file in the source-control sidebar twice just focuses the
    /// existing tab instead of opening a duplicate, while two different
    /// worktrees of the same repo get their own tabs.
    Diff {
        repo_id: String,
        path: String,
        /// Selects the "old" side of the diff. Mirrors
        /// [`crate::ClientMessage::GetFileDiff::against`]: `None` = worktree vs
        /// index (the CHANGES bucket), `Some("HEAD")` = index vs HEAD (the
        /// STAGED bucket), `Some(sha)` = that commit's content as the old
        /// side.
        against: Option<String>,
        /// `None` = the registered repo's main tree; `Some(path)` = a
        /// session worktree. Two diff tabs for the same (`repo_id`, `path`,
        /// `against`) but different `worktree_path` values are separate tabs.
        #[serde(default)]
        worktree_path: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        /// Part of the tab's identity: the same file diffed on two hosts is
        /// two tabs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    /// A read-only file view. Identified by `path` alone, so opening the
    /// same path twice focuses the existing tab. The path is the
    /// requesting client's own path: the daemon stores it in that client's
    /// layout and never reads the file itself.
    Viewer {
        path: String,
    },
    /// A tab that follows what `source` names as it grows. Identified by
    /// (`source`, `host`), so opening the same follow twice focuses the
    /// existing tab.
    Follow {
        source: FollowSource,
        /// The host key of a session or gate run on another daemon; `None` is
        /// this daemon. Part of the tab's identity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    /// The Dashboard: an overview of every session, with no fields of its own.
    Dashboard,
    /// The Costs report: the subscription share by day, repository and
    /// session, with no fields of its own.
    Costs,
    /// The Plan board: the Linear issues of the host's repos, with no fields
    /// of its own.
    Plan,
    /// Forward-compat fallback: a tab kind the current build does not know.
    /// Its fields are dropped, so it re-serializes as `{"kind":"unknown"}`.
    #[serde(other)]
    Unknown,
}

/// What a [`TabContent::Follow`] tab follows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FollowSource {
    /// A session's file. `path` is the path as the session's daemon resolves
    /// it, the same path [`crate::ClientMessage::TailFile`] takes.
    File { session_id: String, path: String },
    /// The log of the gate run whose busy claim the tab's host's daemon
    /// published with this pid and slot start, followed through that daemon
    /// with
    /// [`crate::ClientMessage::TailGateLog`].
    GateLog { pid: u32, started: DateTime<Utc> },
    /// Forward-compat fallback: a source the current build does not know.
    /// Its fields are dropped, so it re-serializes as `{"kind":"unknown"}`.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TabEntry {
    pub id: String,
    pub name: String,
    pub content: TabContent,
    pub created_at: DateTime<Utc>,
    /// The layout type this tab was last arranged with by a picker (Rearrange
    /// or the first-connect chooser), kept while the user has not resized its
    /// panes since. `Some` means untouched since that pick: the daemon rebuilds
    /// the same layout type whenever a pane is added or removed. `None` means
    /// never picked, or touched since (a divider drag, a same-tab move).
    pub picked_layout: Option<RearrangeLayout>,
}

impl TabEntry {
    /// Borrow the underlying grid when this tab is a [`TabContent::Grid`].
    /// Returns `None` for non-grid tab kinds; callers that mutate panes
    /// must error with a clear message when this returns `None`.
    #[must_use]
    pub fn grid(&self) -> Option<&GridNode> {
        match &self.content {
            TabContent::Grid { grid } => Some(grid),
            TabContent::Diff { .. }
            | TabContent::Viewer { .. }
            | TabContent::Follow { .. }
            | TabContent::Dashboard
            | TabContent::Costs
            | TabContent::Plan
            | TabContent::Unknown => None,
        }
    }

    /// Mutable counterpart to [`Self::grid`].
    pub fn grid_mut(&mut self) -> Option<&mut GridNode> {
        match &mut self.content {
            TabContent::Grid { grid } => Some(grid),
            TabContent::Diff { .. }
            | TabContent::Viewer { .. }
            | TabContent::Follow { .. }
            | TabContent::Dashboard
            | TabContent::Costs
            | TabContent::Plan
            | TabContent::Unknown => None,
        }
    }
}

// Custom Deserialize so legacy `state.json` files written before the
// TabContent split (top-level `grid` field, no `content`) still load.
// Newer files have `content` and we use it directly.
impl<'de> Deserialize<'de> for TabEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Raw {
            id: String,
            name: String,
            #[serde(default)]
            content: Option<TabContent>,
            #[serde(default)]
            grid: Option<GridNode>,
            created_at: DateTime<Utc>,
            #[serde(default)]
            picked_layout: Option<RearrangeLayout>,
        }
        let raw = Raw::deserialize(deserializer)?;
        let content = match (raw.content, raw.grid) {
            (Some(c), _) => c,
            (None, Some(grid)) => TabContent::Grid { grid },
            (None, None) => {
                return Err(serde::de::Error::custom(
                    "tab entry missing both `content` and legacy `grid`",
                ));
            }
        };
        Ok(TabEntry {
            id: raw.id,
            name: raw.name,
            content,
            created_at: raw.created_at,
            picked_layout: raw.picked_layout,
        })
    }
}

/// One step in a [`PromptInjector`] script. Steps run in declaration order.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InjectorStep {
    /// Wait `ms` milliseconds before the next step.
    Delay { ms: u32 },
    /// Write raw bytes to the PTY master. Base64 to keep the JSON wire safe
    /// for control sequences (e.g. Shift+Tab is `\x1b[Z` → `"G1ta"`).
    Write { data_b64: String },
    /// Write UTF-8 text to the PTY master. When `newline` is true, a single
    /// `\r` (carriage return) is appended — that's what TUIs expect for the
    /// Enter key.
    Text { content: String, newline: bool },
    /// Forward-compat fallback: a step kind the current build doesn't know.
    /// The injector runtime skips Unknown steps with a warn log. Daemon
    /// never constructs this directly.
    #[serde(other)]
    Unknown,
}

/// Scripted PTY input fed to a freshly spawned interactive session after the
/// PTY comes up. Used by the preset launcher to enter the agent's plan mode and
/// submit a prompt without relying on the `-p` CLI arg (which submits
/// immediately and disables plan mode). Standalone outside presets: any
/// `SpawnRequest` can carry one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptInjector {
    pub steps: Vec<InjectorStep>,
    /// Optional substring (case-insensitive) the daemon expects to see in
    /// the rendered TUI after the pre-input portion of `steps` runs. When
    /// set, the daemon re-sends the pre-input keystrokes if the marker
    /// doesn't appear in a short window. Copied from
    /// [`InjectorTemplate::verify_mode_marker`] by `build_injector`. The
    /// pre-input portion is identified at runtime as the contiguous run
    /// of steps after the leading startup `Delay` (if any) and before the
    /// prompt-text `Text` step.
    #[serde(default)]
    pub verify_mode_marker: Option<String>,
    /// How a leading `Delay` step decides the program is ready for input.
    #[serde(default)]
    pub startup: InjectorStartup,
}

/// How a [`PromptInjector`]'s leading `Delay` step waits for the program it
/// types into. The step's `ms` is the cap either way.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InjectorStartup {
    /// An agent's TUI: at least 3 s, then 1.5 s of quiet once 1 KiB has
    /// printed, capped at `ms` or 15 s, whichever is longer.
    #[default]
    AgentTui,
    /// A shell prompt: 300 ms of quiet once the shell has printed more than
    /// a lone terminal query, capped at `ms`.
    ShellPrompt,
    /// A rule from a newer client; waits as [`Self::AgentTui`] does.
    #[serde(other)]
    Unknown,
}

/// Template form of [`PromptInjector`] used inside a [`crate::PresetEntry`]. The
/// daemon composes a per-session `PromptInjector` by prefixing a
/// `Delay { ms: startup_delay_ms }`, then `pre_input`, then a `Text` step
/// holding the rendered prompt, then `post_input`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InjectorTemplate {
    /// Time to wait after the PTY spawns before sending any keystrokes.
    /// Lets the agent's TUI finish painting its first frame.
    pub startup_delay_ms: u32,
    /// Steps sent before the prompt text. Typical use: keystrokes to enter
    /// plan mode.
    pub pre_input: Vec<InjectorStep>,
    /// Steps sent after the prompt text. Typical use: a small delay then
    /// `{ kind: "text", content: "", newline: true }` to submit.
    pub post_input: Vec<InjectorStep>,
    /// Optional substring (case-insensitive) the daemon expects to see in
    /// the rendered TUI after `pre_input` runs. When set, the injector
    /// scans PTY output for the marker; if absent within a short window,
    /// it re-sends `pre_input` and checks again (up to a few attempts)
    /// before falling through. Lets a Plan-Mode preset self-heal when
    /// the Shift+Tab keystrokes are dropped because the agent wasn't yet
    /// listening. `None` (or absent in JSON) disables verification.
    #[serde(default)]
    pub verify_mode_marker: Option<String>,
}
