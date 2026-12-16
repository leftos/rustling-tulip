//! Loaders that keep one bad value in `native-ui.json` from failing the rest of
//! the file: each clamps, drops or defaults what does not decode.

use serde::{Deserialize, Deserializer};

use crate::connection_picker::SavedHost;
use crate::phone::key_grid::GridKey;
use crate::phone::quick_replies::ReplyGroup;
use crate::phone::{key_grid, quick_replies};
use crate::popouts::{PopoutKey, SavedPopout};

/// Reads `ui_text_size`, never failing the file: a whole number clamps to
/// [`crate::fonts::UI_TEXT_SIZE_OFFSETS`], and anything else loads as no
/// offset with a warning naming it.
pub(super) fn clamped_ui_text_size<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<i8, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let whole = value.as_i64().or_else(|| value.as_u64().map(|_| i64::MAX));
    Ok(whole.map_or_else(
        || {
            tracing::warn!("ui_text_size {value} is not a whole number; drawing at no offset");
            0
        },
        crate::fonts::clamped_ui_text_size,
    ))
}

/// Reads `ui_font_weight`, never failing the file: anything but a weight the
/// setting offers loads as the default with a warning naming it.
pub(super) fn offered_ui_font_weight<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<u16, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let offered = value
        .as_u64()
        .and_then(|weight| u16::try_from(weight).ok())
        .filter(|weight| crate::fonts::UI_WEIGHTS.contains(weight));
    Ok(offered.unwrap_or_else(|| {
        tracing::warn!(
            "ui_font_weight {value} is not 400, 500 or 600; drawing at {}",
            crate::fonts::DEFAULT_UI_WEIGHT
        );
        crate::fonts::DEFAULT_UI_WEIGHT
    }))
}

/// Reads `terminal_frame_width`, never failing the file: a whole number in
/// [`protocol::TERMINAL_FRAME_WIDTHS`] is kept, `null` is unset, and anything
/// else is unset with a warning naming it.
pub(super) fn offered_frame_width<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u16>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(None);
    }
    let offered = value
        .as_u64()
        .and_then(|width| u16::try_from(width).ok())
        .filter(|width| protocol::TERMINAL_FRAME_WIDTHS.contains(width));
    if offered.is_none() {
        tracing::warn!(
            "terminal_frame_width {value} is not {} to {}; drawing the default",
            protocol::TERMINAL_FRAME_WIDTHS.start(),
            protocol::TERMINAL_FRAME_WIDTHS.end()
        );
    }
    // The default reads as unset, as `set_terminal_frame_width` stores it.
    Ok(offered.filter(|width| *width != crate::appearance::DEFAULT_FRAME_WIDTH))
}

/// Reads `saved_hosts`, keeping each tailnet entry whose name passes the
/// DNS-name check and whose port is 1 to 65535, and each SSH entry whose
/// host string passes its check, normalised; every other entry, an unknown
/// kind included, is dropped with a warning naming it.
pub(super) fn valid_saved_hosts<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<SavedHost>, D::Error> {
    let entries = Option::<Vec<serde_json::Value>>::deserialize(deserializer)?;
    Ok(entries
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| {
            let host: SavedHost = serde_json::from_value(entry.clone())
                .inspect_err(|err| {
                    tracing::warn!("saved host {entry} is not a host record ({err}); dropped");
                })
                .ok()?;
            match host.normalised() {
                Ok(normal) => Some(normal),
                Err(err) => {
                    tracing::warn!(
                        "saved host {:?} {}:{} is not valid ({err}); dropped",
                        host.kind,
                        host.name,
                        host.port
                    );
                    None
                }
            }
        })
        .collect())
}

/// Reads `popouts`, never failing the file: a value that is not a list
/// loads as no pop-outs, and each entry is read by [`decode_saved_popout`],
/// each with a warning naming what was wrong.
pub(super) fn decodable_popouts<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<SavedPopout>, D::Error> {
    let entries = match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Null => return Ok(Vec::new()),
        serde_json::Value::Array(entries) => entries,
        other => {
            tracing::warn!(
                "saved pop-outs are {}, not a list; no pop-out reopens",
                json_type(&other)
            );
            return Ok(Vec::new());
        }
    };
    Ok(entries.iter().filter_map(decode_saved_popout).collect())
}

/// One saved pop-out: an entry whose window place does not decode keeps
/// its key with no place, and one whose key does not decode is dropped.
fn decode_saved_popout(entry: &serde_json::Value) -> Option<SavedPopout> {
    if let Ok(saved) = SavedPopout::deserialize(entry) {
        return Some(saved);
    }
    match PopoutKey::deserialize(entry.get("key").unwrap_or(&serde_json::Value::Null)) {
        Ok(key) => {
            tracing::warn!(
                "saved pop-out {entry} has a window place that does not decode; \
                 it reopens at its first-open place"
            );
            Some(SavedPopout { key, window: None })
        }
        Err(err) => {
            tracing::warn!("saved pop-out {entry} is not a pop-out record ({err}); dropped");
            None
        }
    }
}

/// What kind of JSON value `value` is, as a warning names it.
pub(super) fn json_type(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a boolean",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "a list",
        serde_json::Value::Object(_) => "an object",
    }
}

/// Reads a phone Quick reply set, never failing the file: `null` or a value
/// that is not a list loads as absent, each group that does not decode is
/// dropped with a warning, and what reads is normalised.
pub(super) fn decodable_reply_groups<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<ReplyGroup>>, D::Error> {
    let entries = match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Null => return Ok(None),
        serde_json::Value::Array(entries) => entries,
        other => {
            tracing::warn!(
                "the saved phone Quick replies are {}, not a list; the built-in replies show",
                json_type(&other)
            );
            return Ok(None);
        }
    };
    let groups = entries
        .iter()
        .filter_map(|entry| match ReplyGroup::deserialize(entry) {
            Ok(group) => Some(group),
            Err(err) => {
                tracing::warn!("saved Quick reply group {entry} does not decode ({err}); dropped");
                None
            }
        })
        .collect();
    Ok(Some(quick_replies::normalized(groups)))
}

/// Reads the phone's key grid, never failing the file: `null` or a value that
/// is not a list loads as absent, each key that does not decode is dropped
/// with a warning, and the grid reads normalised.
pub(super) fn decodable_grid_keys<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<GridKey>>, D::Error> {
    let entries = match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Null => return Ok(None),
        serde_json::Value::Array(entries) => entries,
        other => {
            tracing::warn!(
                "the saved phone key grid is {}, not a list; the built-in keys show",
                json_type(&other)
            );
            return Ok(None);
        }
    };
    let keys = entries
        .iter()
        .filter_map(|entry| match GridKey::deserialize(entry) {
            Ok(key) => Some(key),
            Err(err) => {
                tracing::warn!("saved phone key {entry} does not decode ({err}); dropped");
                None
            }
        })
        .collect();
    Ok(Some(key_grid::normalized(keys)))
}
