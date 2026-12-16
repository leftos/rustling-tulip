//! Linear issues and their workflow states.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// One Linear issue a [`crate::DaemonMessage::LinearIssues`] carries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinearIssue {
    /// The issue's identifier, such as `RT-134`: its team key and number.
    pub identifier: String,
    /// The issue's title.
    pub title: String,
    /// The issue's Linear URL.
    pub url: String,
    /// The issue's workflow state, when Linear reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<LinearState>,
    /// Linear's priority for the issue: 0 (none) to 4 (low).
    #[serde(default)]
    pub priority: u8,
    /// Linear's name for that priority, such as `Urgent`.
    #[serde(default)]
    pub priority_label: String,
    /// The name of the issue's project, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The names of the releases the issue belongs to.
    #[serde(default)]
    pub releases: Vec<String>,
    /// The display name of the issue's assignee, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    /// When the issue last changed in Linear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
    /// When Linear reports the issue completed; `None` while it is not, or
    /// when the copy predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    /// When the daemon last fetched the issue.
    pub fetched_at: DateTime<Utc>,
    /// The last refresh of the issue failed, so this is the cached copy.
    #[serde(default)]
    pub stale: bool,
}

/// The workflow state of a [`LinearIssue`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinearState {
    /// The state's name, such as `In Progress`.
    pub name: String,
    /// What kind of state it is.
    pub kind: LinearStateKind,
    /// The state's colour, as Linear's `#rrggbb`.
    pub color: String,
}

/// What kind of workflow state a [`LinearState`] is.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinearStateKind {
    /// An issue the team has not triaged yet.
    Triage,
    /// An issue the team has not scheduled.
    Backlog,
    /// An issue planned but not started.
    Unstarted,
    /// An issue being worked on.
    Started,
    /// An issue that is finished.
    Completed,
    /// An issue dropped without being finished.
    Canceled,
    /// A kind this build does not know.
    #[serde(other)]
    Unknown,
}
