//! The settings groups of `UiState`: spawn defaults, notifications, the
//! Dashboard, general and title settings, with their defaults and loaders and
//! the Plan filter's loader.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

use super::view_prefs::{LeafDensity, RepoSort, SessionsUnderRepos, SubagentRows};
use crate::plan::PlanFilter;
use crate::target::HostKey;
use crate::toast_stack::ToastAnchor;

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
pub(super) fn dashboard_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<DashboardSettings, D::Error> {
    read_choice(deserializer, "dashboard", "the default")
}

/// Reads `plan` so that a value that is not its object loads as the default
/// and never fails the rest of the file. The object is read first, since a
/// list would otherwise read as the fields in order.
pub(super) fn plan_or_default<'de, D: serde::Deserializer<'de>>(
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
    reason = "independent settings a user switches on their own — selection, click, pointer, update and logging switches — not one state"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    /// Whether a mouse selection in a terminal is copied on release.
    pub copy_on_select: bool,
    /// Whether a press on a pane that isn't focused also acts in it; off,
    /// the press only focuses that pane.
    pub click_through_inactive_pane: bool,
    /// Whether moving the pointer onto a pane focuses it.
    pub focus_follows_pointer: bool,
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
            focus_follows_pointer: false,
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
