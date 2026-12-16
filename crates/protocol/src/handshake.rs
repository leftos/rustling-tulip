//! What identifies the two ends of a connection: the daemon's handshake file, where a
//! connection comes from and which kind of client it is.

use serde::{Deserialize, Serialize};

/// The `daemon.json` discovery file written by the daemon on startup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonHandshake {
    pub protocol_version: u32,
    pub port: u16,
    pub auth_token: String,
    pub pid: u32,
    /// The protocol versions the daemon speaks. Empty in a `daemon.json`
    /// written by a daemon before protocol 23, meaning only `protocol_version`.
    #[serde(default)]
    pub supported_versions: Vec<u32>,
    /// The daemon's build version (its `CARGO_PKG_VERSION`). Empty in a
    /// `daemon.json` written by a daemon that predates the field, which a
    /// client counts as older than itself.
    #[serde(default)]
    pub build_version: String,
}

impl DaemonHandshake {
    /// The protocol versions the daemon speaks: `supported_versions` when the
    /// daemon wrote it, else the single `protocol_version`.
    #[must_use]
    pub fn supported(&self) -> Vec<u32> {
        if self.supported_versions.is_empty() {
            vec![self.protocol_version]
        } else {
            self.supported_versions.clone()
        }
    }
}

/// Where the daemon sees a connection come from, as `Welcome.origin` reports
/// it: the loopback listener (this machine, the SSH bridge included) or the
/// tailnet listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionOrigin {
    /// Accepted on the loopback listener.
    Local,
    /// Accepted on the tailnet listener.
    Remote,
    /// Forward-compat fallback: an origin the current build doesn't know.
    /// The daemon never sends this.
    #[serde(other)]
    Unknown,
}

/// What kind of program opened a connection, as `Hello.client_kind` reports
/// it: the desktop client, the phone app, or a kind a later release adds. A
/// command-line tool sends none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    /// The desktop client.
    Native,
    /// The phone app.
    Phone,
    /// Forward-compat fallback: a kind the current build doesn't know.
    #[serde(other)]
    Unknown,
}
