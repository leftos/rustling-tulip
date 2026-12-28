//! `UiState`, the window layout and settings saved in `native-ui.json`, with
//! the defaults of its fields and the bounds of the panel width.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use super::lenient::{
    clamped_ui_text_size, decodable_grid_keys, decodable_popouts, decodable_reply_groups,
    offered_frame_width, offered_ui_font_weight, valid_saved_hosts,
};
use super::session_views::{
    DEFAULT_CHAT_MAX_WIDTH, SessionViews, TranscriptViews, chat_max_width_or_default,
    default_chat_max_width,
};
use super::settings::{
    DashboardSettings, GeneralSettings, NotificationSettings, SpawnDefaults, TitleSettings,
    dashboard_or_default, plan_or_default,
};
use super::view_prefs::{Activity, PhoneOrder, RepoFilter, SidebarView, general_migrated};
use super::{DEFAULT_WIDTH, MIN_WIDTH};
use crate::appearance::AppColors;
use crate::chat::ChatMode;
use crate::connection_picker::SavedHost;
use crate::fonts::FontSettings;
use crate::phone::key_grid::GridKey;
use crate::phone::quick_replies::ReplyGroup;
use crate::plan::PlanFilter;
use crate::popouts::SavedPopout;
use crate::source_control::ScUiState;
use crate::window_state::{MinimizedForUpdate, WindowState};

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
    /// Whether the diff tabs wrap long lines.
    #[serde(default)]
    pub diff_wrap: bool,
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
    /// The windows a quit for an update found minimized, which the start that
    /// follows it takes and keeps minimized. Left out of the file when there
    /// are none.
    #[serde(default, skip_serializing_if = "none_minimized")]
    pub minimized_for_update: Option<MinimizedForUpdate>,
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
    /// ([`crate::sidebar::LOCAL_HOST_KEY`] for This PC, else
    /// [`crate::target::Target::host_key`]), in the order they were picked.
    /// `None`, as in every file written before it, is This PC alone; an
    /// empty list is none.
    #[serde(default)]
    pub perf_tracked: Option<Vec<String>>,
}

/// Whether `minimized` names no window, so the file leaves it out.
#[expect(
    clippy::ref_option,
    reason = "serde's skip_serializing_if passes a reference to the field"
)]
fn none_minimized(minimized: &Option<MinimizedForUpdate>) -> bool {
    minimized.as_ref().is_none_or(MinimizedForUpdate::is_empty)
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
            diff_wrap: false,
            viewer_markdown_rendered: true,
            window: None,
            popouts: Vec::new(),
            minimized_for_update: None,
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
