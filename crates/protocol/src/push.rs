//! Push registrations and the notice a push carries to a device.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Secret;

/// How a device receives pushes, tagged by `kind`. A kind this build does not
/// know decodes as `Unknown`, so a newer client's registration keeps the
/// message decoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PushRegistration {
    /// An APNs registration from the native phone app: its device token, the
    /// APNs environment the token came from, and the `p256dh` and `auth` keys
    /// of the key pair the relay push is encrypted to. `token` and `auth`
    /// never print in `{:?}`.
    Apns {
        token: Secret,
        environment: ApnsEnvironment,
        p256dh: String,
        auth: Secret,
    },
    /// An FCM registration from the native phone app: its device token and
    /// the `p256dh` and `auth` keys of the key pair the relay push is
    /// encrypted to. `token` and `auth` never print in `{:?}`.
    Fcm {
        token: Secret,
        p256dh: String,
        auth: Secret,
    },
    #[serde(other)]
    Unknown,
}

/// Which APNs environment a device token came from. Serialized as a
/// `snake_case` string with a catch-all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApnsEnvironment {
    /// A `TestFlight` or store build's token.
    Production,
    /// An Xcode debug build's token.
    Sandbox,
    #[serde(other)]
    Unknown,
}

/// The plaintext of a relay push, end-to-end encrypted from the daemon to
/// the phone: serde JSON, so both sides share one definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushNotice {
    /// The format version, 1.
    pub v: u32,
    /// What the push tells the phone.
    pub kind: PushNoticeKind,
    /// The alert's title.
    pub title: String,
    /// The session's label.
    pub body: String,
    /// The session the push is about.
    pub session_id: String,
    /// The tailnet name the app paired with; absent when the daemon's
    /// tailnet listener is not serving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The Needs you count.
    pub badge: u32,
    /// For `needs_you` and `cleared`, the `status_since` of the wait the
    /// notice is about, so the app can tell a clear of an older wait from
    /// the current one; absent for `finished`, and when the session had no
    /// `status_since`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited_since: Option<DateTime<Utc>>,
    /// For `needs_you` and `cleared`, the ids of the host's sessions still
    /// in Needs you when the notice was built, so the phone can remove the
    /// Needs you notification of every other wait of the host that ended by
    /// `as_of`; absent for `finished`, from an older daemon,
    /// and when the list is too long for one push.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<Vec<String>>,
    /// When `waiting` was read: a wait that began later is not covered by
    /// it. Absent whenever `waiting` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<DateTime<Utc>>,
}

/// What a relay push tells the phone. Serialized as a `snake_case` string
/// with a catch-all, so a newer daemon's notice keeps decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushNoticeKind {
    /// The session needs the user.
    NeedsYou,
    /// The session's turn finished.
    Finished,
    /// The session's wait ended: the phone removes its Needs you
    /// notification. Sent as a background push, with an empty title and
    /// body, never shown.
    Cleared,
    #[serde(other)]
    Unknown,
}

/// The `PushNotice` format version this build writes.
pub const PUSH_NOTICE_VERSION: u32 = 1;
