//! The state of a host's remote access.

use serde::{Deserialize, Serialize};

/// What remote access is doing, as [`crate::DaemonMessage::RemoteStatus`] reports
/// it. `Off` whenever the `remote.json` switch is off. With the switch on,
/// `CertFailed` can also mean the listener never started (a certificate dir
/// that could not be created); every other arm is the running listener's
/// state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemoteState {
    /// Remote access is switched off; no listener runs.
    Off,
    /// The listener started and has not heard from Tailscale yet, or its
    /// first certificate check is still running.
    Starting,
    /// The `tailscale` CLI was not found.
    NotInstalled,
    /// The CLI could not reach `tailscaled`.
    NotRunning,
    /// `tailscaled` refused this Windows user: it is in use by another user,
    /// or runs in server mode.
    OtherWindowsUser,
    /// Tailscale is logged out or stopped.
    NotConnected,
    /// The CLI timed out, printed output that does not parse, or failed
    /// another way; `reason` is a fixed text naming which of the three, with
    /// no file path, CLI output or address in it. The CLI's own error text is
    /// in the daemon log.
    TailscaleError { reason: String },
    /// HTTPS certificates are disabled in the tailnet's admin console, so the
    /// listener stays down.
    HttpsDisabled,
    /// This host's node is tagged, so it has no owner to admit and the
    /// listener binds nothing.
    HostTagged,
    /// No certificate is in service for another reason, or the listener's
    /// certificate dir could not be created; `reason` says which.
    CertFailed { reason: String },
    /// The configured port stayed in use on every tailnet address, so the
    /// listener did not start.
    PortInUse,
    /// Every tailnet address failed to bind for another reason; `reason` is a
    /// fixed text with no file path, OS error text or tailnet address in it.
    /// The bind error itself is in the daemon log.
    BindFailed { reason: String },
    /// Serving at `https://{name}:{port}`. `cert_expires_at` is the
    /// certificate's `notAfter` in Unix seconds, `None` when it could not be
    /// read. `cli_slow` is set while the Tailscale CLI keeps timing out or
    /// failing transiently and the listener serves on regardless; the next
    /// good answer clears it. Absent (an older daemon) reads as `false`.
    Serving {
        name: String,
        port: u16,
        cert_expires_at: Option<u64>,
        #[serde(default)]
        cli_slow: bool,
    },
    #[serde(other)]
    Unknown,
}
