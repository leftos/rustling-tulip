//! The model's getters and setters for the panel, the source control section,
//! the window, and the saved settings.

use protocol::RepoEntry;

use super::SidebarModel;
use crate::appearance;
use crate::fonts::FontSettings;
use crate::phone::key_grid::GridKey;
use crate::phone::quick_replies::{ReplyGroup, ReplySet};
use crate::plan::PlanFilter;
use crate::sidebar::settings::{
    CountMode, DashboardView, NotifySkip, ToastSound, ToastStyle, trusted_move_key,
};
use crate::sidebar::ui_state::{SavedAppearance, UiState, clamp_width};
use crate::sidebar::view_prefs::{
    Activity, LeafDensity, PhoneOrder, RepoSort, SessionsUnderRepos, SubagentRows,
};
use crate::source_control::{Part, ScKey, ScUiState};
use crate::target::HostKey;
use crate::toast_stack::ToastAnchor;
use crate::window_state::WindowState;

impl SidebarModel {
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

    /// Whether the diff tabs wrap long lines.
    pub fn set_diff_wrap(&mut self, wrap: bool) {
        self.ui.diff_wrap = wrap;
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

    /// Whether moving the pointer onto a pane focuses it.
    pub fn focus_follows_pointer(&self) -> bool {
        self.ui.general.focus_follows_pointer
    }

    /// Sets whether moving the pointer onto a pane focuses it.
    pub fn set_focus_follows_pointer(&mut self, on: bool) {
        self.ui.general.focus_follows_pointer = on;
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
}
