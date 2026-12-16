//! The choices of what the sidebar and the phone's list show, and in what
//! order: view, activity, filter, sort and density, with the loaders of older
//! files' forms of them.

use protocol::SessionStatus;
use serde::{Deserialize, Serialize};

use super::rows::Leaf;
use super::settings::GeneralSettings;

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
pub(super) fn general_migrated<'de, D: serde::Deserializer<'de>>(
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
