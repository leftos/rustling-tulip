//! Launch presets with their prompts, variables, tab grouping and launch jobs, and the tab
//! layouts a client clones or picks when it first connects.

use serde::{Deserialize, Serialize};

use crate::{AgentSelection, InjectorTemplate, TabEntry};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PresetTarget {
    Repo { repo_id: String },
    Workspace { workspace_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PresetLaunchJobStatus {
    Resolving,
    RunningScripts,
    Spawning,
    Completed,
    Cancelled,
    Failed,
    #[serde(other)]
    Unknown,
}

fn default_preset_launch_job_status() -> PresetLaunchJobStatus {
    PresetLaunchJobStatus::Resolving
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresetLaunchJobSnapshot {
    pub job_id: String,
    pub preset_id: String,
    pub target: PresetTarget,
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub launched: u32,
    #[serde(default)]
    pub created_session_ids: Vec<String>,
    #[serde(default)]
    pub created_tab_ids: Vec<String>,
    #[serde(default = "default_preset_launch_job_status")]
    pub status: PresetLaunchJobStatus,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub current_tab_id: Option<String>,
}

/// Where the launcher draws its list of prompts from for a single run.
/// Declared on the preset to constrain what the launch dialog offers, and
/// echoed back as [`LaunchPresetSource`] with concrete values.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PresetPromptSource {
    /// User picks a `.txt`/`.md` file at launch.
    File,
    /// Scan a repo-relative directory; one prompt per `.md` file found.
    /// Prompts are file references (e.g. `@docs/plans/open-issues/foo.md`)
    /// so the templated message can ask the agent to read them.
    Folder { relative_path: String },
    /// User types prompts directly into a textarea. Same bullet/paragraph
    /// parsing as `File`.
    Inline,
    /// User types a comma-separated list of GitHub issue numbers, with
    /// contiguous inclusive ranges allowed (e.g. `123-127, 131, 134-136`).
    /// The daemon expands the spec into one prompt per issue; each prompt is
    /// a `GitHub issue #<n>` reference (the spawned session fetches the issue
    /// body itself via `gh` / the GitHub MCP).
    GithubIssues,
}

/// Concrete prompt-source picked at launch time. Mirrors
/// [`PresetPromptSource`] but with the chosen paths/text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaunchPresetSource {
    File {
        path: String,
    },
    Folder {
        path: String,
    },
    Inline {
        prompts: Vec<String>,
    },
    /// Raw issue spec as typed by the user (e.g. `123-127, 131, 134-136`).
    /// The daemon parses + expands it at resolve time.
    GithubIssues {
        spec: String,
    },
}

/// Where the variable's value comes from. Pure data shape — the daemon
/// resolves these at launch time.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PresetVariableKind {
    /// Free-form text. Source: launch dialog (when `prompt_at_launch` is
    /// true) or `default` (otherwise).
    Text,
    /// File path picker in the launch dialog; the value is the chosen path.
    FilePath {
        #[serde(default)]
        extensions: Vec<String>,
    },
    /// Folder path picker in the launch dialog.
    FolderPath,
    /// Read the named environment variable from the daemon's process env.
    /// Empty if the env var is missing.
    EnvVar { name: String },
    /// A fixed path string with `${ENV_VAR}` / `%ENV_VAR%` env expansion and
    /// `{repo_root}` substitution applied. Useful for "the log file always
    /// lives at this OS-conventional spot" cases.
    LiteralPath { path: String },
    /// Run a child process (cwd = repo root) and capture its output as the
    /// variable's value. `args` support `{var_name}` substitution from
    /// earlier-resolved variables, plus the same `${ENV}` / `%ENV%` /
    /// `{repo_root}` expansions as `LiteralPath`. When `extract_pattern` is
    /// set, the trimmed stdout is matched against it and the first capture
    /// group is used; otherwise the value is the trimmed stdout.
    ///
    /// Always runs via the daemon's [`crate::ClientMessage::ResolvePresetScripts`]
    /// round-trip, *after* the user reviews the rendered command + args on
    /// the launch dialog's preview stage. The daemon never auto-runs a
    /// script as a side effect of plain variable resolution — that's the
    /// security gate.
    Script {
        cmd: String,
        #[serde(default)]
        args: Vec<String>,
        /// Regex applied to trimmed stdout; first capture group becomes the
        /// value. On compile error or no match → resolution fails. `None`
        /// means "use trimmed stdout verbatim".
        #[serde(default)]
        extract_pattern: Option<String>,
        /// Process timeout. Default `60_000` ms.
        #[serde(default = "default_script_timeout_ms")]
        timeout_ms: u32,
        /// When `Some(name)`, the script is silently skipped (variable
        /// resolves to empty) if the earlier-declared variable `name`
        /// resolved to an empty string. Lets a preset gate an optional
        /// fetch on a user-typed input (e.g. "only fetch prod logs when
        /// the user fills in the minutes window").
        #[serde(default)]
        skip_if_empty: Option<String>,
    },
    /// A checkbox in the launch wizard. When checked, resolves to `value`
    /// (with the same `${ENV}` / `%ENV%` / `{repo_root}` expansion as
    /// `LiteralPath`); when unchecked, resolves to an empty string so any
    /// footer line referencing it is omitted. The variable's `default`
    /// (`"true"` / `"false"`) sets the initial checkbox state. Lets a preset
    /// offer an opt-in attachment (e.g. a log file) instead of always
    /// appending it.
    Toggle { value: String },
    /// Forward-compat fallback: a variable kind the current build doesn't
    /// know. Preset resolution treats this as a hard error since we can't
    /// compute the value. Daemon never constructs this directly.
    #[serde(other)]
    Unknown,
}

fn default_script_timeout_ms() -> u32 {
    60_000
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresetVariable {
    /// Referenced in templates as `{name}`.
    pub name: String,
    /// Human label used by the launch dialog when prompting.
    pub label: String,
    pub kind: PresetVariableKind,
    /// When true, the launch dialog asks the user for this value. When
    /// false, the daemon resolves it silently (typical for `EnvVar` and
    /// `LiteralPath`).
    #[serde(default)]
    pub prompt_at_launch: bool,
    /// Optional pre-fill / fallback. For `prompt_at_launch = false`
    /// variables, used as the value when the kind doesn't otherwise resolve.
    #[serde(default)]
    pub default: Option<String>,
    /// When true, an empty/missing value is acceptable and the variable
    /// renders as empty (and is skipped in `context_footer_lines`).
    #[serde(default)]
    pub optional: bool,
}

/// One line of the optional context footer appended to each rendered prompt.
/// Emitted as `"<label>: <value>"`; omitted entirely if `variable` resolves
/// to an empty string.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FooterLine {
    pub label: String,
    pub variable: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TabLayout {
    /// One row of N panes, joined by horizontal splits at every level.
    TileHorizontal,
    /// One column of N panes.
    TileVertical,
    /// Balanced binary tree with a horizontal primary direction. Every
    /// split shares the same direction so the result is a horizontal
    /// strip with uneven column widths — not a true 2D grid.
    BalancedHorizontal,
    /// Balanced binary tree, vertical primary direction. Same caveat
    /// as `BalancedHorizontal`.
    BalancedVertical,
    /// True 2D grid. Daemon auto-picks `ceil(sqrt(N))` columns and lays
    /// panes out row-major; the result is a rows-of-columns split tree
    /// that actually looks like a grid in the UI. Recommended for
    /// preset launches with `N >= 3`.
    AutoGrid,
    /// Forward-compat fallback: a layout the current build doesn't know.
    /// Preset rendering falls back to `BalancedHorizontal` (the safest
    /// known shape — fans the panes out without making strong claims
    /// about orientation). Daemon never constructs this directly.
    #[serde(other)]
    Unknown,
}

/// How a preset launch arranges its N spawned sessions in the tab bar.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TabGroupingConfig {
    /// No grouping. Sessions land in the sidebar only.
    None,
    /// Pack sessions into one or more new tabs. When the per-tab cap is hit,
    /// a fresh tab is allocated with `" 2"`, `" 3"`, ... suffixed to the
    /// base name.
    NewTab {
        layout: TabLayout,
        /// Optional cap. `None` = unlimited (one tab for the whole batch).
        /// The daemon refuses 0: a preset file setting it fails to load,
        /// and a launch override of 0 fails the launch.
        #[serde(default)]
        max_panes_per_tab: Option<u32>,
        /// Optional override for the tab's base name. When `None`, daemon
        /// uses the preset's `name`. Same template placeholders as
        /// `session_label_template` (no `{prompt}`).
        #[serde(default)]
        tab_name_template: Option<String>,
    },
}

/// Preset definition. Lives on disk in a repo's `.rustling-tulip/presets.json`
/// (as a JSON array of these); the daemon parses + ships to clients via the
/// [`crate::DaemonMessage::Presets`] response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresetEntry {
    /// Stable id within a repo (author-chosen). Used by `LaunchPreset` to
    /// reference this preset.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Repo this preset was loaded from. Set by the daemon at load time;
    /// users do not write this in the preset file. For workspace listings,
    /// this is the member repo that contributed the preset.
    #[serde(default)]
    pub source_repo_id: String,
    pub prompt_sources: Vec<PresetPromptSource>,
    /// Template applied to each raw prompt. `{prompt}` is substituted with
    /// the raw prompt; other placeholders are also supported (see
    /// daemon-side renderer).
    pub prompt_template: String,
    #[serde(default)]
    pub context_footer_lines: Vec<FooterLine>,
    #[serde(default)]
    pub variables: Vec<PresetVariable>,
    /// Template for branch names. Placeholders: `{date}`, `{datetime}`,
    /// `{index}` (1-based), `{slug}`, `{stem}`, `{repo}`, plus custom vars.
    pub branch_template: String,
    /// Template for session labels in the sidebar. Defaults to a generic
    /// `"<preset name> {index}"` when omitted.
    #[serde(default)]
    pub session_label_template: Option<String>,
    /// When `None`, the daemon falls back to the source repo's
    /// [`crate::RepoEntry::default_use_worktree`] at launch time.
    #[serde(default)]
    pub default_use_worktree: Option<bool>,
    /// The agent the preset's sessions run and its options; `None` runs the
    /// daemon's default agent with its default options.
    #[serde(default)]
    pub agent: Option<AgentSelection>,
    pub tab_grouping: TabGroupingConfig,
    pub injector: InjectorTemplate,
    /// Pause between successive session spawns. Default 3000ms matches
    /// yaat's pacing; the value avoids overlapping git worktree adds.
    #[serde(default = "default_stagger_ms")]
    pub stagger_ms: u32,
}

fn default_stagger_ms() -> u32 {
    3000
}

/// One cloneable layout offered in the first-connect chooser.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClonableLayout {
    pub client_id: String,
    /// Display label (e.g. the other machine's hostname), if it reported one.
    pub name: Option<String>,
}

/// One client's layout on a host, as [`crate::DaemonMessage::HostLayouts`] lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostLayout {
    /// The client that made the layout.
    pub client_id: String,
    /// The client's name for its machine; `None` when the client sent none.
    #[serde(default)]
    pub name: Option<String>,
    pub tabs: Vec<TabEntry>,
}

/// How a client wants to seed its brand-new per-client layout, chosen at first
/// connect. Grows over time, so it carries a catch-all `Unknown` so an older
/// daemon keeps decoding a newer client's choice (falls back to empty).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InitLayoutKind {
    /// Start with no tabs; curate from scratch.
    Empty,
    /// Adopt the pre-per-client global layout (offered once after upgrade).
    CloneLegacy,
    /// Deep-copy another client's current layout (fresh pane ids, same
    /// session ids).
    CloneClient { client_id: String },
    /// One tab holding a pane per currently-running session.
    AllSessions,
    #[serde(other)]
    Unknown,
}
