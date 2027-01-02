//! The shot's `View` list: the views, their window sizes and their readiness checks.

use anyhow::{Result, anyhow};
use gpui::{Edges, WindowInsets, px};
use rustling_tulip_native::TranscriptView;
use rustling_tulip_native::chat::{ChatMode, PaneView, RowShape};
use rustling_tulip_native::perf_pills::PillLevel;
use rustling_tulip_native::{Activity, NotifyKind, RootView, ViewerLoad};

use crate::consts::{
    BOX_SESSION, BTW_PROMPT, CHAT_OPEN_STRETCH, DASHBOARD_TAB, DIFF_TAB, MODEL_PICKER_PROMPT,
    PHONE_INSET_BOTTOM, SHOT_NOTES, SHOT_STOPPED_PANE, SUMMARY_OPEN_LINE, VIEWER_TAB,
};
use crate::dispatch::{dispatch_reached, subagents_reached};
use crate::fakes::shot_scan_error_text;
use crate::gate_log::{gate_log_found, gate_log_reached};
use crate::plan::{PLAN_ANSWER_ISSUE, PLAN_START_ISSUE};
use crate::texts::FOOTER_LOG;

/// The window's size in logical pixels, the client's own.
const WINDOW_SIZE: (u16, u16) = (1000, 640);

/// The `dashboard` shot's window: wide enough for every column of the By
/// status view.
const DASHBOARD_WINDOW_SIZE: (u16, u16) = (2000, 900);

/// The window `toast` draws its three cards in.
const TOAST_WINDOW_SIZE: (u16, u16) = (420, 760);

/// The `dashboard-compact` shot's window: the 1080p the view must fit.
const DASHBOARD_COMPACT_WINDOW_SIZE: (u16, u16) = (1920, 1080);

/// The `dashboard-repo-narrow` shot's window: the `main` view's width, tall
/// enough that the lane rows show below the Need you column.
const DASHBOARD_REPO_NARROW_WINDOW_SIZE: (u16, u16) = (1000, 1120);

/// The `costs` shot's window: tall enough for every block of the Costs tab.
const COSTS_WINDOW_SIZE: (u16, u16) = (1400, 1320);

/// The `gate-log` shots' window: wide enough for the outline beside the log.
const GATE_LOG_WINDOW_SIZE: (u16, u16) = (1600, 760);

/// The Plan shots' window.
const PLAN_WINDOW_SIZE: (u16, u16) = (1600, 900);

/// The Plan detail shots' windows: tall enough for every section.
const PLAN_DETAIL_WINDOW_SIZE: (u16, u16) = (1600, 1300);

const PLAN_NARROW_WINDOW_SIZE: (u16, u16) = (900, 1300);

/// The `summary` shot's window: tall enough for the split's top pane to
/// hold the pinned card, all three lines with one open, the strip and the
/// composer.
const SUMMARY_WINDOW_SIZE: (u16, u16) = (1000, 1000);

/// The `chat` shot's window: tall enough for the split's top pane to hold
/// the finished answer with its stretches above the newest rows.
const CHAT_WINDOW_SIZE: (u16, u16) = (1000, 1100);

/// The `spawn-hosts` shot's window: tall enough for the dialog to show its
/// grouped picker above the branch field the keyboard opens on.
const SPAWN_HOSTS_WINDOW_SIZE: (u16, u16) = (1000, 1300);

/// The `gates-hosts` and `gates-reserved` shots' window: tall enough for This
/// PC's whole section and the slot rows of the one under it.
const GATES_TALL_WINDOW_SIZE: (u16, u16) = (1000, 1300);

/// The `phone-home` shot's window: a phone held upright, in points.
const PHONE_WINDOW_SIZE: (u16, u16) = (390, 844);

/// The safe area the `phone-home` shot draws inside: the top and bottom
/// insets the iPhone simulator reported in the gpui iOS spike.
const PHONE_INSET_TOP: f32 = 62.0;

/// The `phone-ipad` shot's window: an iPad in landscape, in points, with no
/// insets.
const IPAD_WINDOW_SIZE: (u16, u16) = (1180, 820);

/// The `phone-ipad-portrait` shot's window: an iPad held upright.
const IPAD_PORTRAIT_WINDOW_SIZE: (u16, u16) = (820, 1180);

/// The safe area the `phone-ipad-portrait` shot draws inside.
const IPAD_INSET_TOP: f32 = 24.0;

const IPAD_INSET_BOTTOM: f32 = 20.0;

/// The `phone-landscape-home` shot's window: an iPhone on its side.
const PHONE_LANDSCAPE_WINDOW_SIZE: (u16, u16) = (874, 402);

/// The safe area the `phone-landscape-home` shot draws inside: the home
/// indicator's band at the bottom and the camera's on each side.
const PHONE_LANDSCAPE_INSET_BOTTOM: f32 = 21.0;

const PHONE_LANDSCAPE_INSET_SIDE: f32 = 62.0;

/// One of the windows the shot can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    Main,
    MainCompact,
    MainTabs,
    MainNarrow,
    SourceControl,
    Diff,
    DiffWrap,
    Settings,
    SettingsClaude,
    Spawn,
    Jump,
    Viewer,
    ViewerMd,
    Dashboard,
    DashboardCompact,
    DashboardRepo,
    DashboardRepoNarrow,
    Connections,
    ConnectionsSsh,
    ConnectionsScanError,
    Menu,
    Update,
    UpdateNotes,
    UpdateCountdown,
    Chat,
    ChatCompact,
    ChatModelPicker,
    ChatBtw,
    ChatWaiting,
    ChatDraftClear,
    Summary,
    Themes,
    ThemesEdit,
    MultiHost,
    SpawnHosts,
    SettingsHosts,
    SettingsDashboard,
    SettingsLinear,
    SettingsAccounts,
    SettingsAccountsRows,
    Toast,
    SettingsSounds,
    SettingsToastPosition,
    Accounts,
    Gates,
    GatesHosts,
    GatesReserved,
    GateLog,
    GateLogFind,
    Costs,
    Plan,
    PlanEmpty,
    PlanError,
    PlanBacklog,
    PlanDetail,
    PlanDetailNarrow,
    PlanDetailStart,
    PlanDetailAnswer,
    OpenShell,
    SafeStart,
    PanesAccent,
    PanesAccentChosen,
    UpdateHost,
    UpdateHostBreaks,
    Dispatch,
    DispatchLog,
    Subagents,
    HostRebind,
    Perf,
    Exited,
    Abandoned,
    EmptyMain,
    FirstConnect,
    PhoneHome,
    PhoneHomeSorted,
    PhoneHomeHosts,
    PhoneUpdateHost,
    PhoneUpdateHostBreaks,
    PhoneHomeLinear,
    PhoneSheet,
    PhoneSession,
    PhoneSessionSheet,
    PhoneSessionWaiting,
    PhoneComposerEdit,
    PhoneTerminal,
    PhoneLinear,
    PhoneLinearTitle,
    PhoneSettings,
    PhoneSettingsAppearance,
    PhoneSettingsKeys,
    PhoneSettingsKeyEdit,
    PhoneSettingsReplies,
    PhoneSettingsReplyGroup,
    PhoneSpawn,
    PhoneSpawnTarget,
    PhoneSpawnAdvanced,
    PhoneViewer,
    PhoneViewerMd,
    PhoneBrowser,
    PhoneIpad,
    PhoneIpadPortrait,
    PhoneIpadCollapsed,
    PhoneLandscapeHome,
    PhoneLandscapeTerminal,
    PhonePairing,
}

impl View {
    pub(super) const ALL: [Self; 105] = [
        Self::Main,
        Self::MainCompact,
        Self::MainTabs,
        Self::MainNarrow,
        Self::SourceControl,
        Self::Diff,
        Self::DiffWrap,
        Self::Settings,
        Self::SettingsClaude,
        Self::Spawn,
        Self::Jump,
        Self::Viewer,
        Self::ViewerMd,
        Self::Dashboard,
        Self::DashboardCompact,
        Self::DashboardRepo,
        Self::DashboardRepoNarrow,
        Self::Connections,
        Self::ConnectionsSsh,
        Self::ConnectionsScanError,
        Self::Menu,
        Self::Update,
        Self::UpdateNotes,
        Self::UpdateCountdown,
        Self::Chat,
        Self::ChatCompact,
        Self::ChatModelPicker,
        Self::ChatBtw,
        Self::ChatWaiting,
        Self::ChatDraftClear,
        Self::Summary,
        Self::Themes,
        Self::ThemesEdit,
        Self::MultiHost,
        Self::SpawnHosts,
        Self::SettingsHosts,
        Self::SettingsDashboard,
        Self::SettingsLinear,
        Self::SettingsAccounts,
        Self::SettingsAccountsRows,
        Self::SettingsSounds,
        Self::SettingsToastPosition,
        Self::Accounts,
        Self::Gates,
        Self::GatesHosts,
        Self::GatesReserved,
        Self::GateLog,
        Self::GateLogFind,
        Self::Costs,
        Self::Plan,
        Self::PlanEmpty,
        Self::PlanError,
        Self::PlanBacklog,
        Self::PlanDetail,
        Self::PlanDetailNarrow,
        Self::PlanDetailStart,
        Self::PlanDetailAnswer,
        Self::Toast,
        Self::OpenShell,
        Self::SafeStart,
        Self::PanesAccent,
        Self::PanesAccentChosen,
        Self::UpdateHost,
        Self::UpdateHostBreaks,
        Self::Dispatch,
        Self::DispatchLog,
        Self::Subagents,
        Self::HostRebind,
        Self::Perf,
        Self::Exited,
        Self::Abandoned,
        Self::EmptyMain,
        Self::FirstConnect,
        Self::PhoneHome,
        Self::PhoneHomeSorted,
        Self::PhoneHomeHosts,
        Self::PhoneUpdateHost,
        Self::PhoneUpdateHostBreaks,
        Self::PhoneHomeLinear,
        Self::PhoneSheet,
        Self::PhoneSession,
        Self::PhoneSessionSheet,
        Self::PhoneSessionWaiting,
        Self::PhoneComposerEdit,
        Self::PhoneTerminal,
        Self::PhoneLinear,
        Self::PhoneLinearTitle,
        Self::PhoneSettings,
        Self::PhoneSettingsAppearance,
        Self::PhoneSettingsKeys,
        Self::PhoneSettingsKeyEdit,
        Self::PhoneSettingsReplies,
        Self::PhoneSettingsReplyGroup,
        Self::PhoneSpawn,
        Self::PhoneSpawnTarget,
        Self::PhoneSpawnAdvanced,
        Self::PhoneViewer,
        Self::PhoneViewerMd,
        Self::PhoneBrowser,
        Self::PhoneIpad,
        Self::PhoneIpadPortrait,
        Self::PhoneIpadCollapsed,
        Self::PhoneLandscapeHome,
        Self::PhoneLandscapeTerminal,
        Self::PhonePairing,
    ];

    /// Whether the view draws the Plan tab.
    pub(super) fn shows_plan(self) -> bool {
        matches!(
            self,
            Self::Plan | Self::PlanEmpty | Self::PlanError | Self::PlanBacklog
        ) || self.shows_plan_detail()
    }

    /// Whether the view draws an issue's detail on the Plan tab.
    pub(super) fn shows_plan_detail(self) -> bool {
        matches!(
            self,
            Self::PlanDetail
                | Self::PlanDetailNarrow
                | Self::PlanDetailStart
                | Self::PlanDetailAnswer
        )
    }

    /// Whether the view is the phone app's, drawn over `PhoneRoot`.
    pub(super) fn is_phone(self) -> bool {
        matches!(
            self,
            Self::PhoneHome
                | Self::PhoneHomeSorted
                | Self::PhoneHomeHosts
                | Self::PhoneUpdateHost
                | Self::PhoneUpdateHostBreaks
                | Self::PhoneHomeLinear
                | Self::PhoneSheet
                | Self::PhoneSession
                | Self::PhoneSessionSheet
                | Self::PhoneSessionWaiting
                | Self::PhoneComposerEdit
                | Self::PhoneTerminal
                | Self::PhoneLinear
                | Self::PhoneLinearTitle
                | Self::PhoneSettings
                | Self::PhoneSettingsAppearance
                | Self::PhoneSettingsKeys
                | Self::PhoneSettingsKeyEdit
                | Self::PhoneSettingsReplies
                | Self::PhoneSettingsReplyGroup
                | Self::PhoneSpawn
                | Self::PhoneSpawnTarget
                | Self::PhoneSpawnAdvanced
                | Self::PhoneViewer
                | Self::PhoneViewerMd
                | Self::PhoneBrowser
                | Self::PhoneIpad
                | Self::PhoneIpadPortrait
                | Self::PhoneIpadCollapsed
                | Self::PhoneLandscapeHome
                | Self::PhoneLandscapeTerminal
                | Self::PhonePairing
        )
    }

    /// Whether the view draws the phone in two panes: Home's list beside a
    /// selected session.
    pub(super) fn is_two_pane(self) -> bool {
        matches!(
            self,
            Self::PhoneIpad
                | Self::PhoneIpadPortrait
                | Self::PhoneIpadCollapsed
                | Self::PhoneLandscapeHome
        )
    }

    /// Whether the view opens the fixture's working session over its chat.
    pub(super) fn opens_session(self) -> bool {
        matches!(
            self,
            Self::PhoneSession
                | Self::PhoneSessionSheet
                | Self::PhoneSessionWaiting
                | Self::PhoneComposerEdit
                | Self::PhoneLinearTitle
                | Self::PhoneLandscapeTerminal
        ) || self.is_two_pane()
    }

    /// Whether the view draws an iPhone on its side, whose layout is
    /// [`PhoneLayout::TerminalFull`].
    pub(super) fn is_landscape(self) -> bool {
        matches!(
            self,
            Self::PhoneLandscapeHome | Self::PhoneLandscapeTerminal
        )
    }

    /// The insets the phone's root draws inside, as the device reports them.
    pub(super) fn phone_insets(self) -> WindowInsets {
        let (top, right, bottom, left) = match self {
            Self::PhoneIpad | Self::PhoneIpadCollapsed => (0.0, 0.0, 0.0, 0.0),
            Self::PhoneIpadPortrait => (IPAD_INSET_TOP, 0.0, IPAD_INSET_BOTTOM, 0.0),
            Self::PhoneLandscapeHome | Self::PhoneLandscapeTerminal => (
                0.0,
                PHONE_LANDSCAPE_INSET_SIDE,
                PHONE_LANDSCAPE_INSET_BOTTOM,
                PHONE_LANDSCAPE_INSET_SIDE,
            ),
            _ => (PHONE_INSET_TOP, 0.0, PHONE_INSET_BOTTOM, 0.0),
        };
        WindowInsets {
            safe_area: Edges {
                top: px(top),
                right: px(right),
                bottom: px(bottom),
                left: px(left),
            },
            ..WindowInsets::default()
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "a flat exhaustive match over the views"
    )]
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::MainCompact => "main-compact",
            Self::MainTabs => "main-tabs",
            Self::MainNarrow => "main-narrow",
            Self::SourceControl => "source-control",
            Self::Diff => "diff",
            Self::DiffWrap => "diff-wrap",
            Self::Settings => "settings",
            Self::SettingsClaude => "settings-claude",
            Self::Spawn => "spawn",
            Self::Jump => "jump",
            Self::Viewer => "viewer",
            Self::ViewerMd => "viewer-md",
            Self::Dashboard => "dashboard",
            Self::DashboardCompact => "dashboard-compact",
            Self::DashboardRepo => "dashboard-repo",
            Self::DashboardRepoNarrow => "dashboard-repo-narrow",
            Self::Connections => "connections",
            Self::ConnectionsSsh => "connections-ssh",
            Self::ConnectionsScanError => "connections-scan-error",
            Self::Menu => "menu",
            Self::Update => "update",
            Self::UpdateNotes => "update-notes",
            Self::UpdateCountdown => "update-countdown",
            Self::Chat => "chat",
            Self::ChatCompact => "chat-compact",
            Self::ChatModelPicker => "chat-model-picker",
            Self::ChatBtw => "chat-btw",
            Self::ChatWaiting => "chat-waiting",
            Self::ChatDraftClear => "chat-draft-clear",
            Self::Summary => "summary",
            Self::Themes => "themes",
            Self::ThemesEdit => "themes-edit",
            Self::MultiHost => "multi-host",
            Self::SpawnHosts => "spawn-hosts",
            Self::SettingsHosts => "settings-hosts",
            Self::SettingsDashboard => "settings-dashboard",
            Self::SettingsLinear => "settings-linear",
            Self::SettingsAccounts => "settings-accounts",
            Self::SettingsAccountsRows => "settings-accounts-rows",
            Self::SettingsSounds => "settings-sounds",
            Self::SettingsToastPosition => "settings-toast-position",
            Self::Accounts => "accounts",
            Self::Gates => "gates",
            Self::GatesHosts => "gates-hosts",
            Self::GatesReserved => "gates-reserved",
            Self::GateLog => "gate-log",
            Self::GateLogFind => "gate-log-find",
            Self::Costs => "costs",
            Self::Plan => "plan",
            Self::PlanEmpty => "plan-empty",
            Self::PlanError => "plan-error",
            Self::PlanBacklog => "plan-backlog",
            Self::PlanDetail => "plan-detail",
            Self::PlanDetailNarrow => "plan-detail-narrow",
            Self::PlanDetailStart => "plan-detail-start",
            Self::PlanDetailAnswer => "plan-detail-answer",
            Self::OpenShell => "open-shell",
            Self::SafeStart => "safe-start",
            Self::PanesAccent => "panes-accent",
            Self::PanesAccentChosen => "panes-accent-chosen",
            Self::UpdateHost => "update-host",
            Self::UpdateHostBreaks => "update-host-breaks",
            Self::Toast => "toast",
            Self::Dispatch => "dispatch",
            Self::DispatchLog => "dispatch-log",
            Self::Subagents => "subagents",
            Self::HostRebind => "host-rebind",
            Self::Perf => "perf",
            Self::Exited => "exited",
            Self::Abandoned => "abandoned",
            Self::EmptyMain => "empty-main",
            Self::FirstConnect => "first-connect",
            Self::PhoneHome => "phone-home",
            Self::PhoneHomeSorted => "phone-home-sorted",
            Self::PhoneHomeHosts => "phone-home-hosts",
            Self::PhoneUpdateHost => "phone-update-host",
            Self::PhoneUpdateHostBreaks => "phone-update-host-breaks",
            Self::PhoneHomeLinear => "phone-home-linear",
            Self::PhoneSheet => "phone-sheet",
            Self::PhoneSession => "phone-session",
            Self::PhoneSessionSheet => "phone-session-sheet",
            Self::PhoneSessionWaiting => "phone-session-waiting",
            Self::PhoneComposerEdit => "phone-composer-edit",
            Self::PhoneTerminal => "phone-terminal",
            Self::PhoneLinear => "phone-linear",
            Self::PhoneLinearTitle => "phone-linear-title",
            Self::PhoneSettings => "phone-settings",
            Self::PhoneSettingsAppearance => "phone-settings-appearance",
            Self::PhoneSettingsKeys => "phone-settings-keys",
            Self::PhoneSettingsKeyEdit => "phone-settings-key-edit",
            Self::PhoneSettingsReplies => "phone-settings-replies",
            Self::PhoneSettingsReplyGroup => "phone-settings-reply-group",
            Self::PhoneSpawn => "phone-spawn",
            Self::PhoneSpawnTarget => "phone-spawn-target",
            Self::PhoneSpawnAdvanced => "phone-spawn-advanced",
            Self::PhoneViewer => "phone-viewer",
            Self::PhoneViewerMd => "phone-viewer-md",
            Self::PhoneBrowser => "phone-browser",
            Self::PhoneIpad => "phone-ipad",
            Self::PhoneIpadPortrait => "phone-ipad-portrait",
            Self::PhoneIpadCollapsed => "phone-ipad-collapsed",
            Self::PhoneLandscapeHome => "phone-landscape-home",
            Self::PhoneLandscapeTerminal => "phone-landscape-terminal",
            Self::PhonePairing => "phone-pairing",
        }
    }

    /// How many rounds of input reach the view, each given [`DRIVE_WAIT`]
    /// to draw before the next: the add form opens from the picker, its SSH
    /// segment is pressed once drawn, and its Host field takes typing only
    /// once drawn; the update shot checks and opens Settings, then moves the
    /// keyboard to Check now, which scrolls the update rows into view; the
    /// update-notes shot checks, then opens the What's new window over the
    /// update it found; a
    /// summary line opens only once the lines have arrived; the Themes
    /// modal opens over Settings once drawn, and takes its Down once drawn;
    /// the editor opens on the modal once drawn, its input takes the keyboard
    /// once drawn and takes its typing once focused; the chat opens, then its
    /// stretch, Bash card and Tail box, then scrolls up to the box once drawn;
    /// Claude's page opens, then the wheel takes it down to its Hooks
    /// section; the accounts page opens at its top, then wheels down to the
    /// auto-switch block that ends it; the host-rebind shot opens the jump
    /// palette, then runs its `Rebind box's sessions…` row; the Plan detail
    /// opens, then its Start or Answer form.
    pub(super) fn steps(self) -> usize {
        match self {
            Self::ConnectionsSsh => 4,
            Self::Themes | Self::Chat | Self::SettingsDashboard => 3,
            Self::ThemesEdit => 5,
            // The Plan detail opens, then its Start or Answer form.
            Self::PlanDetailStart
            | Self::PlanDetailAnswer
            // The jump palette opens, then takes its query and Enter.
            | Self::HostRebind
            // The find bar opens, then takes its word.
            | Self::GateLogFind
            | Self::PanesAccentChosen
            | Self::Update
            | Self::UpdateNotes
            | Self::Summary
            | Self::SettingsClaude
            | Self::SettingsLinear
            | Self::SettingsAccounts
            // The accounts page opens, then ops' Log in again is pressed.
            | Self::SettingsAccountsRows
            // The Dashboard opens, then the asking row's drawer.
            | Self::Dashboard
            // The chat opens over the terminal's draft, then its Clear arms.
            | Self::ChatDraftClear => 2,
            _ => 1,
        }
    }

    /// The window's size for this view.
    pub(super) fn window_size(self) -> (u16, u16) {
        match self {
            Self::Dashboard => DASHBOARD_WINDOW_SIZE,
            Self::GateLog | Self::GateLogFind => GATE_LOG_WINDOW_SIZE,
            Self::Costs => COSTS_WINDOW_SIZE,
            Self::Plan | Self::PlanEmpty | Self::PlanError | Self::PlanBacklog => PLAN_WINDOW_SIZE,
            Self::PlanDetail | Self::PlanDetailStart | Self::PlanDetailAnswer => {
                PLAN_DETAIL_WINDOW_SIZE
            }
            Self::PlanDetailNarrow => PLAN_NARROW_WINDOW_SIZE,
            Self::Toast => TOAST_WINDOW_SIZE,
            Self::DashboardCompact | Self::DashboardRepo => DASHBOARD_COMPACT_WINDOW_SIZE,
            Self::DashboardRepoNarrow => DASHBOARD_REPO_NARROW_WINDOW_SIZE,
            Self::Summary => SUMMARY_WINDOW_SIZE,
            Self::Chat
            | Self::ChatCompact
            | Self::ChatModelPicker
            | Self::ChatBtw
            | Self::ChatWaiting
            | Self::ChatDraftClear => CHAT_WINDOW_SIZE,
            Self::SpawnHosts => SPAWN_HOSTS_WINDOW_SIZE,
            Self::GatesHosts | Self::GatesReserved => GATES_TALL_WINDOW_SIZE,
            Self::PhoneHome
            | Self::PhoneHomeSorted
            | Self::PhoneHomeHosts
            | Self::PhoneUpdateHost
            | Self::PhoneUpdateHostBreaks
            | Self::PhoneHomeLinear
            | Self::PhoneSheet
            | Self::PhoneSession
            | Self::PhoneSessionSheet
            | Self::PhoneSessionWaiting
            | Self::PhoneComposerEdit
            | Self::PhoneTerminal
            | Self::PhoneLinear
            | Self::PhoneLinearTitle
            | Self::PhoneSettings
            | Self::PhoneSettingsAppearance
            | Self::PhoneSettingsKeys
            | Self::PhoneSettingsKeyEdit
            | Self::PhoneSettingsReplies
            | Self::PhoneSettingsReplyGroup
            | Self::PhoneSpawn
            | Self::PhoneSpawnTarget
            | Self::PhoneSpawnAdvanced
            | Self::PhoneViewer
            | Self::PhoneViewerMd
            | Self::PhoneBrowser
            | Self::PhonePairing => PHONE_WINDOW_SIZE,
            Self::PhoneIpad | Self::PhoneIpadCollapsed => IPAD_WINDOW_SIZE,
            Self::PhoneIpadPortrait => IPAD_PORTRAIT_WINDOW_SIZE,
            Self::PhoneLandscapeHome | Self::PhoneLandscapeTerminal => PHONE_LANDSCAPE_WINDOW_SIZE,
            _ => WINDOW_SIZE,
        }
    }

    pub(super) fn parse(name: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|view| view.name() == name)
            .ok_or_else(|| {
                let names: Vec<&str> = Self::ALL.iter().map(|view| view.name()).collect();
                anyhow!("unknown view {name:?}; the views are {}", names.join(", "))
            })
    }

    /// Whether the phone view opens over the `phone-home-hosts` shot's
    /// hosts: "box", then "lab", both online.
    pub(super) fn pages_hosts(self) -> bool {
        matches!(self, Self::PhoneHomeHosts | Self::PhoneSpawnTarget)
    }

    /// Whether the view opens over the `multi-host` shot's hosts: "box"
    /// online, "lab" offline.
    pub(super) fn on_hosts(self) -> bool {
        matches!(
            self,
            Self::MultiHost
                | Self::HostRebind
                | Self::SpawnHosts
                | Self::SettingsHosts
                | Self::UpdateHost
                | Self::UpdateHostBreaks
                | Self::Perf
                | Self::GatesHosts
        )
    }

    /// Whether `root` shows this view.
    #[expect(
        clippy::too_many_lines,
        reason = "a flat exhaustive match over the views"
    )]
    pub(super) fn reached(self, root: &RootView) -> bool {
        match self {
            // Drawn by `start_toast_shot`, in a window with no root view,
            // and by `start_phone_home_shot`, which checks its own rows.
            Self::Toast
            | Self::PhoneHome
            | Self::PhoneHomeSorted
            | Self::PhoneHomeHosts
            | Self::PhoneUpdateHost
            | Self::PhoneUpdateHostBreaks
            | Self::PhoneHomeLinear
            | Self::PhoneSheet
            | Self::PhoneSession
            | Self::PhoneSessionSheet
            | Self::PhoneSessionWaiting
            | Self::PhoneComposerEdit
            | Self::PhoneTerminal
            | Self::PhoneLinear
            | Self::PhoneLinearTitle
            | Self::PhoneSettings
            | Self::PhoneSettingsAppearance
            | Self::PhoneSettingsKeys
            | Self::PhoneSettingsKeyEdit
            | Self::PhoneSettingsReplies
            | Self::PhoneSettingsReplyGroup
            | Self::PhoneSpawn
            | Self::PhoneSpawnTarget
            | Self::PhoneSpawnAdvanced
            | Self::PhoneViewer
            | Self::PhoneViewerMd
            | Self::PhoneBrowser
            | Self::PhoneIpad
            | Self::PhoneIpadPortrait
            | Self::PhoneIpadCollapsed
            | Self::PhoneLandscapeHome
            | Self::PhoneLandscapeTerminal
            | Self::PhonePairing => true,
            // The popover open over the fake daemon's accounts.
            Self::Accounts => root.accounts_open() && root.accounts_chip_text().is_some(),
            // The Gates panel over the fake daemon's gate state.
            Self::Gates => root.shown_activity() == Activity::Gates,
            // The same with its history answered.
            Self::GatesReserved => {
                Self::Gates.reached(root) && root.gates_recent_count().is_some()
            }
            // The same with a section for "box", both histories answered.
            Self::GatesHosts => {
                let hosts = root.gates_hosts();
                Self::Gates.reached(root)
                    && hosts.len() == 2
                    && hosts
                        .iter()
                        .all(|host| root.gates_recent_count_on(host).is_some())
            }
            // The gate log tab over the fake daemon's log, at its first failure.
            Self::GateLog => gate_log_reached(root),
            // Its find bar over the matches.
            Self::GateLogFind => gate_log_reached(root) && gate_log_found(root),
            // The Costs tab over the fake daemon's report.
            Self::Costs => root.costs_active() && root.costs_report_known(),
            // The Plan tab over the fake daemon's board.
            Self::Plan | Self::PlanEmpty | Self::PlanError => {
                root.plan_active() && root.plan_board_known()
            }
            Self::PlanBacklog => root.plan_active() && root.plan_backlog_known(),
            Self::PlanDetail | Self::PlanDetailNarrow => {
                root.plan_active() && root.plan_detail_known()
            }
            Self::PlanDetailStart => {
                root.plan_active()
                    && root.plan_detail_known()
                    && root.plan_start_open(PLAN_START_ISSUE)
            }
            Self::PlanDetailAnswer => {
                root.plan_active()
                    && root.plan_detail_known()
                    && root.plan_start_open(PLAN_ANSWER_ISSUE)
            }
            Self::OpenShell => root.shell_dialog_open(),
            Self::SafeStart => root.start_prompt_open(),
            // The tulip tab's session pane beside the pane following a
            // working dispatch run and drawing its transcript as chat rows,
            // or as a log, the run listed under its repo.
            Self::Dispatch => dispatch_reached(root, TranscriptView::Chat),
            Self::DispatchLog => dispatch_reached(root, TranscriptView::Log),
            Self::Subagents => subagents_reached(root),
            // The rebind dialog over "box", its own layout and the laptop's
            // to follow.
            Self::HostRebind => {
                root.host_rebind_open()
                    && root
                        .host_rebind_controls()
                        .iter()
                        .any(|(selector, _)| selector == "host-rebind-follow-client-box")
            }
            // This PC's and box's pills, each with its sample, under the open menu.
            Self::Perf => {
                let pills = root.perf_pills();
                root.perf_menu_open()
                    && pills.len() == 2
                    && pills.iter().all(|(_, pill)| pill.level != PillLevel::Muted)
            }
            // The Update host confirm over "box", listing its two sessions.
            Self::UpdateHost => root
                .host_update_dialog()
                .is_some_and(|dialog| dialog.sessions.len() == 2),
            // The same dialog once its release check found both breaks.
            Self::UpdateHostBreaks => root
                .host_update_dialog()
                .is_some_and(|dialog| dialog.sessions.len() == 2 && dialog.warnings.len() == 2),
            Self::Main | Self::MainCompact | Self::MainTabs | Self::MainNarrow => {
                !root.sidebar_containers().is_empty() && !root.tab_ids().is_empty()
            }
            // The four-pane grid with its Theme pane focused.
            Self::PanesAccent => root.focused_pane().as_deref() == Some("p1"),
            // The same grid with the Periwinkle pane focused from the jump
            // palette.
            Self::PanesAccentChosen => root.focused_pane().as_deref() == Some("p3"),
            Self::SourceControl => root.activity() == Activity::SourceControl,
            Self::Diff | Self::DiffWrap => root.active_tab_id() == Some(DIFF_TAB),
            Self::Settings => root.settings_open(),
            Self::SettingsClaude => root.settings_open() && root.settings_tab() == "Claude",
            Self::SettingsAccounts => root.settings_open() && root.settings_tab() == "Accounts",
            Self::SettingsAccountsRows => {
                root.settings_open() && root.settings_tab() == "Accounts"
            }
            Self::SettingsSounds => {
                root.settings_open() && root.open_sound_list() == Some(NotifyKind::NeedsYou)
            }
            Self::SettingsToastPosition => {
                root.settings_open() && root.settings_tab() == "Notifications"
            }
            Self::Spawn => root.spawn_dialog_open(),
            Self::Jump => root.quick_jump_open(),
            Self::Viewer | Self::ViewerMd => {
                root.active_tab_id() == Some(VIEWER_TAB)
                    && root
                        .viewer_tab(VIEWER_TAB)
                        .is_some_and(|tab| tab.load() == ViewerLoad::Loaded)
            }
            Self::Dashboard
            | Self::DashboardCompact
            | Self::DashboardRepo
            | Self::DashboardRepoNarrow => {
                let lanes = matches!(self, Self::DashboardRepo | Self::DashboardRepoNarrow);
                root.active_tab_id() == Some(DASHBOARD_TAB)
                    && (!lanes || root.plan_board_known())
                    && root
                        .dashboard_view_rows()
                        .iter()
                        .flat_map(|(_, rows)| rows)
                        .any(|row| row.context != "—")
            }
            Self::Chat => {
                root.pane_shows_chat("p1")
                    && root
                        .chat_answer_stretchtext("s-petal", "a1")
                        .iter()
                        .any(|(_, key)| key == CHAT_OPEN_STRETCH)
                    && root
                        .chat_answer_text("s-petal", "a1")
                        .is_some_and(|text| text.contains("bottom edge"))
                    && root.chat_tool_lines("s-petal", "t3").len() > 1
                    && root
                        .chat_tail_lines("s-petal", FOOTER_LOG)
                        .is_some_and(|lines| lines.len() > 1)
            }
            // The run of two scripts and then read, search and run calls
            // near the chat's end, drawn as one Compact line at its bottom
            // with the scripts' lines under it.
            Self::ChatCompact => {
                root.pane_shows_chat("p1")
                    && root.chat_mode() == ChatMode::Compact
                    && root.chat_display_rows("s-petal").iter().any(
                        |row| matches!(row, RowShape::Run { ids, .. } if ids.first().is_some_and(|id| id == "x1")),
                    )
            }
            // The chat with the `/model` picker's card up, its current
            // model row ticked.
            Self::ChatModelPicker => {
                root.pane_shows_chat("p1")
                    && root
                        .chat_card("s-petal")
                        .is_some_and(|(prompt, _)| prompt == MODEL_PICKER_PROMPT)
            }
            // The chat with an answered `/btw` side question's card up.
            Self::ChatBtw => {
                root.pane_shows_chat("p1")
                    && root
                        .chat_card("s-petal")
                        .is_some_and(|(prompt, _)| prompt == BTW_PROMPT)
            }
            // The chat of a session waiting on questions the daemon could
            // not read off the screen.
            Self::ChatWaiting => {
                root.pane_shows_chat("p1") && root.chat_waiting_card("s-petal").is_some()
            }
            // The chat over a terminal draft, its Clear armed: the note
            // beside Pull, Send, Confirm clear and Cancel.
            Self::ChatDraftClear => {
                root.pane_shows_chat("p1") && root.draft_clear_armed("s-petal")
            }
            Self::Summary => {
                root.pane_view("p1") == PaneView::Summary
                    && root.summary_line_open("s-petal", SUMMARY_OPEN_LINE)
                    && !root.chat_rows("s-petal").is_empty()
            }
            Self::Connections => {
                root.connection_picker_open() && root.connection_picker_scan_text().is_none()
            }
            Self::ConnectionsSsh => {
                root.connection_picker_ssh_result().as_deref()
                    == Some(&*format!("Connected: {SHOT_SSH_SHORT}"))
            }
            Self::ConnectionsScanError => {
                root.connection_picker_scan_text() == Some(shot_scan_error_text())
            }
            Self::Menu => root.sidebar_more_open() && !root.toasts().is_empty(),
            Self::Update => root.settings_open() && root.update_footer_text().is_some(),
            Self::UpdateNotes => {
                root.whats_new_open() && root.whats_new_text().as_deref() == Some(SHOT_NOTES)
            }
            // The countdown toast This PC's daemon raised.
            Self::UpdateCountdown => root
                .toasts()
                .iter()
                .any(|toast| toast.title.starts_with("Updating in")),
            Self::SettingsDashboard => {
                root.settings_open()
                    && root.settings_tab() == "Dashboard"
                    && root
                        .dashboard_test_result()
                        .is_some_and(|result| result.contains(" ms "))
            }
            Self::SettingsLinear => {
                root.settings_open()
                    && root.settings_tab() == "Linear"
                    && root
                        .linear_test_result()
                        .is_some_and(|result| result.starts_with("Reached"))
            }
            Self::Themes => root.themes_modal_open(),
            Self::ThemesEdit => root
                .themes_editor()
                .is_some_and(rustling_tulip_native::themes::ThemeEditor::is_dirty),
            Self::SpawnHosts => root.spawn_dialog_open() && Self::MultiHost.reached(root),
            // This PC and box choosable, lab listed offline.
            Self::SettingsHosts => {
                let choices = root.settings_host_choices();
                Self::SettingsClaude.reached(root)
                    && choices.len() == 3
                    && choices.iter().filter(|(_, open)| *open).count() == 2
            }
            Self::MultiHost => {
                !root.tab_ids().is_empty()
                    && root
                        .sidebar_containers()
                        .iter()
                        .flat_map(|container| &container.leaves)
                        .any(|leaf| leaf.id == BOX_SESSION)
            }
            // The exited card over the tulip tab's bottom pane.
            Self::Exited => !root.exited_overlay_selectors().is_empty(),
            // The abandoned card over that pane, its session counted once.
            Self::Abandoned => {
                root.sidebar_abandoned_count() == 1
                    && root
                        .pane_notice_selectors()
                        .contains(&format!("abandoned-card-{SHOT_STOPPED_PANE}"))
            }
            // No tab open, the chooser's choices drawn over it.
            Self::EmptyMain => root.no_tab_choices_shown(),
            // The first-connect chooser over that empty main area.
            Self::FirstConnect => root.layout_chooser_open(),
        }
    }
}

const SHOT_SSH_SHORT: &str = "devbox";
