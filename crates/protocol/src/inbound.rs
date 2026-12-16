//! Decoding a message whose `type` this build may not know, in both directions.

use serde::Deserialize;

use crate::{ClientMessage, DaemonMessage};

/// Parse-time wrapper around [`ClientMessage`] that captures unknown message
/// types as `Unknown { type_tag, raw }` instead of failing. The daemon reads
/// from the wire via [`Self::from_json_str`] and matches on the result:
/// `Known(msg)` to dispatch normally, `Unknown { .. }` to log, answering with
/// an `Error` only a frame that carries a top-level string `request_id`.
///
/// This is the wire-level implementation of forward-compatible deserialization:
/// a v(N+1) client speaking to a v(N) daemon may send message types the
/// daemon doesn't know yet. Today those would crash decoding; with the
/// wrapper, the daemon logs the unknown type and continues servicing the
/// connection.
#[derive(Debug, Clone)]
#[expect(
    clippy::large_enum_variant,
    reason = "a parse-time wrapper that lives only until dispatch; boxing the known message \
              would change every consumer to save bytes on a value never stored"
)]
pub enum InboundClientMessage {
    Known(ClientMessage),
    Unknown {
        type_tag: String,
        raw: serde_json::Value,
    },
}

impl InboundClientMessage {
    /// Parse a JSON frame received from a client. Returns `Err` only for
    /// frames that aren't valid JSON at all; unknown message types resolve
    /// to `Ok(Unknown { .. })`.
    pub fn from_json_str(s: &str) -> Result<Self, serde_json::Error> {
        let value: serde_json::Value = serde_json::from_str(s)?;
        if let Ok(known) = serde_json::from_value::<ClientMessage>(value.clone()) {
            return Ok(Self::Known(known));
        }
        let type_tag = value
            .get("type")
            .and_then(serde_json::Value::as_str)
            .map_or_else(|| "<missing-type>".to_string(), String::from);
        Ok(Self::Unknown {
            type_tag,
            raw: value,
        })
    }

    /// The frame's top-level `request_id` when it is a string, for answering
    /// a frame the daemon could not decode. `None` for a decoded message.
    #[must_use]
    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::Known(_) => None,
            Self::Unknown { raw, .. } => raw.get("request_id").and_then(serde_json::Value::as_str),
        }
    }

    /// Whether an undecodable frame's `type` names a [`ClientMessage`]
    /// variant, so its fields, not its type, were refused. `false` for a
    /// decoded message.
    #[must_use]
    pub fn names_known_type(&self) -> bool {
        match self {
            Self::Known(_) => false,
            Self::Unknown { raw, .. } => raw
                .get("type")
                .and_then(serde_json::Value::as_str)
                .is_some_and(client_message_type_is_known),
        }
    }
}

/// Whether `type_tag` is the wire tag of a [`ClientMessage`] variant. Feeds
/// serde a map holding only the tag: an unknown tag fails with
/// `unknown_variant`, which [`TagProbeError`] records; a known one fails on a
/// missing field or decodes.
fn client_message_type_is_known(type_tag: &str) -> bool {
    use serde::de::value::MapDeserializer;
    let fields = std::iter::once(("type", type_tag));
    let probe: MapDeserializer<'_, _, TagProbeError> = MapDeserializer::new(fields);
    match ClientMessage::deserialize(probe) {
        Ok(_) => true,
        Err(err) => !err.unknown_variant,
    }
}

/// The error a [`client_message_type_is_known`] probe decodes with: it notes
/// whether serde refused the tag itself.
#[derive(Debug)]
struct TagProbeError {
    unknown_variant: bool,
}

impl std::fmt::Display for TagProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.unknown_variant {
            f.write_str("unknown message type")
        } else {
            f.write_str("known message type")
        }
    }
}

impl std::error::Error for TagProbeError {}

impl serde::de::Error for TagProbeError {
    fn custom<T: std::fmt::Display>(_msg: T) -> Self {
        Self {
            unknown_variant: false,
        }
    }

    fn unknown_variant(_variant: &str, _expected: &'static [&'static str]) -> Self {
        Self {
            unknown_variant: true,
        }
    }
}

/// Parse-time wrapper around [`DaemonMessage`]; symmetric to
/// [`InboundClientMessage`]. Used by clients (the native client, tests) that
/// consume daemon output, so a message type they do not know is logged and
/// dropped instead of failing the connection.
#[derive(Debug, Clone)]
pub enum InboundDaemonMessage {
    /// Boxed because `DaemonMessage` is a wide tagged enum (~264 bytes,
    /// dominated by `SessionUpdated`); keeping it in-line would force
    /// the wrapper to be that size for every Unknown frame too.
    Known(Box<DaemonMessage>),
    Unknown {
        type_tag: String,
        raw: serde_json::Value,
    },
}

impl InboundDaemonMessage {
    pub fn from_json_str(s: &str) -> Result<Self, serde_json::Error> {
        let value: serde_json::Value = serde_json::from_str(s)?;
        if let Ok(known) = serde_json::from_value::<DaemonMessage>(value.clone()) {
            return Ok(Self::Known(Box::new(known)));
        }
        let type_tag = value
            .get("type")
            .and_then(serde_json::Value::as_str)
            .map_or_else(|| "<missing-type>".to_string(), String::from);
        Ok(Self::Unknown {
            type_tag,
            raw: value,
        })
    }
}
