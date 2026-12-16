//! Pairing a device with this host, and the devices waiting or paired.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Why a pairing window ended, carried by [`crate::DaemonMessage::PairingEnded`].
/// Retired with LAN pairing: it stays decodable, and the daemon never sends
/// it. Serialized as a `snake_case` string with a catch-all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingEndReason {
    /// A device completed pairing with the code.
    Paired,
    /// The code's time-to-live elapsed before anyone paired.
    Expired,
    /// The host cancelled pairing.
    Cancelled,
    /// Too many wrong codes were submitted; the window was invalidated.
    TooManyAttempts,
    #[serde(other)]
    Unknown,
}

/// How a device's pairing request ended, carried by
/// [`crate::DaemonMessage::DevicePairDecided`]. Serialized as a `snake_case` string
/// with a catch-all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePairOutcome {
    /// The owner approved the request.
    Approved,
    /// The owner declined the request.
    Denied,
    /// The request lapsed before the owner decided it.
    Expired,
    /// The same device asked again, which replaced this request.
    Superseded,
    #[serde(other)]
    Unknown,
}

/// One waiting pairing request, as [`crate::DaemonMessage::PendingDevices`] lists it
/// for the owner's local client. It carries no code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingDevice {
    pub request_id: String,
    /// The node's `MagicDNS` name, from the connection's `whois` identity.
    pub name: String,
    /// The Tailscale login, from the connection's `whois` identity.
    pub login: String,
    /// When the device asked.
    pub asked_at: DateTime<Utc>,
    /// Whether the owner has approved it and its code is out.
    pub approved: bool,
}

/// One approved device, as [`crate::DaemonMessage::Devices`] lists it for the
/// owner's local client. It carries no token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_id: String,
    pub name: String,
    pub login: String,
    /// When the device's token was issued.
    pub created_at: DateTime<Utc>,
    /// When the device last presented its token, if it has since.
    pub last_seen: Option<DateTime<Utc>>,
    /// Whether the device is blocked.
    pub revoked: bool,
    /// How many served tailnet connections the device has open as the
    /// reply is sent; absent means 0.
    #[serde(default)]
    pub connected: u32,
}
