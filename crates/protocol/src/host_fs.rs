//! A host's environment and files as clients browse them: env names and scopes, path stats,
//! folder listings and secret values.

use serde::{Deserialize, Serialize};

/// An environment variable's name and the scopes it is set in, as
/// [`crate::DaemonMessage::EnvNames`] lists it. It never carries the value.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvName {
    pub name: String,
    /// The scopes holding a non-empty value, highest priority first.
    pub scopes: Vec<EnvScope>,
}

/// One folder a session's link paths may lie in, as
/// [`crate::DaemonMessage::SessionFolders`] lists it. A hint: the daemon's check at
/// fetch time is the boundary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionFolder {
    /// The registered repo to name when fetching from this folder.
    pub repo_id: String,
    pub repo_name: String,
    /// The folder, in git's or the registry's spelling.
    pub path: String,
}

/// What a [`crate::ClientMessage::StatPath`] path names, as [`crate::DaemonMessage::PathStat`]
/// reports it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    /// A regular file.
    File,
    /// A folder.
    Dir,
    /// Nothing there, or a path the daemon refused (one resolving outside
    /// the root included), which it never tells apart from a missing one.
    Missing,
    /// Something inside the root that is neither a file nor a folder.
    Other,
    /// A kind this build does not know.
    #[serde(other)]
    Unknown,
}

/// One path a [`crate::ClientMessage::StatPaths`] asks about.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StatTarget {
    /// `path` in a registered repo or one of its worktrees, resolved exactly
    /// as [`crate::ClientMessage::StatPath`] resolves it.
    Repo {
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        path: String,
    },
    /// `path`, an absolute path on the host, resolved exactly as
    /// [`crate::ClientMessage::StatHostPath`] resolves it. Sent only to a daemon
    /// listing [`crate::FEATURE_HOST_PATHS`].
    Host { path: String },
    /// A target this build does not know; answered [`PathKind::Missing`].
    #[serde(other)]
    Unknown,
}

/// What one target of a [`crate::ClientMessage::StatPaths`] names, as
/// [`crate::DaemonMessage::PathStats`] reports it: the fields mean what
/// [`crate::DaemonMessage::PathStat`]'s do.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PathStatEntry {
    pub kind: PathKind,
    /// Its size in bytes for a file, 0 for anything else.
    pub size: u64,
    /// When it last changed, in milliseconds since the Unix epoch (UTC),
    /// when the host can say; absent from a host that cannot, and from a
    /// missing or refused path.
    #[serde(default)]
    pub modified: Option<i64>,
}

/// The OS a host runs, as [`crate::DaemonMessage::HostInfo`] reports it: it sets
/// how the host's paths are spelled.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HostOsKind {
    Windows,
    #[serde(rename = "macos")]
    MacOs,
    Linux,
    /// An OS this build does not know.
    #[serde(other)]
    Unknown,
}

/// One entry of a host folder, as [`crate::DaemonMessage::DirListing`] lists it.
/// `kind`, `size` and `modified` describe what a link points to; a link
/// whose target is missing is listed with `link` set and
/// [`PathKind::Missing`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DirEntry {
    /// The entry's file name.
    pub name: String,
    pub kind: PathKind,
    /// The size in bytes of a file, 0 for anything else.
    pub size: u64,
    /// When it last changed, in milliseconds since the Unix epoch (UTC), when
    /// the host can say.
    pub modified: Option<i64>,
    /// The entry is a link (a symlink or a junction).
    #[serde(default)]
    pub link: bool,
    /// The host hides it: the hidden attribute on Windows, a leading `.`
    /// elsewhere.
    #[serde(default)]
    pub hidden: bool,
}

/// Where an environment variable is set.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EnvScope {
    /// The daemon's own process environment.
    Process,
    /// The user's persistent environment (`HKCU\Environment` on Windows).
    User,
    /// The machine's environment (`HKLM\...\Session Manager\Environment` on
    /// Windows).
    System,
    /// A scope from a newer daemon.
    #[serde(other)]
    Unknown,
}

/// A secret that never prints in `{:?}`.
///
/// Serialized as a bare JSON string, so a code or token field stays a plain
/// string on the wire. `Debug` prints `Secret(<redacted>)`, so a message
/// carrying one can be logged with `{:?}` without leaking it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}
