//! The matches behind a chat composer's file mentions and its catalog of commands and skills.

use serde::{Deserialize, Serialize};

/// One file a [`crate::DaemonMessage::FileMatches`] answer carries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileMatch {
    /// The file's path relative to the session's folder, `/`-separated.
    pub path: String,
    /// How the session's agent reads that file in a prompt, as its plugin's
    /// `file_reference` forms it.
    pub reference: String,
}

/// One command or skill a [`crate::DaemonMessage::Catalog`] answer carries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogEntry {
    /// The name the entry is invoked by, without its `/`.
    pub name: String,
    /// Whether the entry is a command or a skill.
    pub kind: CatalogEntryKind,
    /// The one-line description shown beside the name, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Where the entry was read from.
    pub source: CatalogEntrySource,
    /// Invoking the entry opens an overlay or dialog in the terminal that the
    /// chat cannot answer, so the chat sends the user there.
    #[serde(default)]
    pub opens_terminal: bool,
}

/// What a [`CatalogEntry`] is invoked as.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CatalogEntryKind {
    /// A command the agent runs.
    Command,
    /// A skill the agent loads.
    Skill,
    /// A kind this build does not know.
    #[serde(other)]
    Unknown,
}

/// Where a [`CatalogEntry`] was read from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CatalogEntrySource {
    /// A command the agent ships itself.
    BuiltIn,
    /// Saved under the agent's own home.
    User,
    /// Carried by the session's own folders.
    Project,
    /// A source this build does not know.
    #[serde(other)]
    Unknown,
}
