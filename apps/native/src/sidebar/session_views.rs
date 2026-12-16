//! The saved chat or terminal view of each session and transcript, and the
//! chat mode and width, as `native-ui.json` spells them.

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

use super::lenient::json_type;
use crate::chat::{ChatMode, PaneView};
use crate::target::HostKey;
use crate::transcript_view::TranscriptView;

impl Serialize for ChatMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

/// Reads `chat_mode`, never failing the file: a value that is not
/// `"compact"` or `"comfortable"` loads as Compact, with a warning.
impl<'de> Deserialize<'de> for ChatMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if let Some(mode) = value.as_str().and_then(ChatMode::of_name) {
            return Ok(mode);
        }
        if !value.is_null() {
            tracing::warn!("saved chat mode {value} names no mode; chats draw compact");
        }
        Ok(Self::default())
    }
}

/// The widest a chat pane's column draws until the user sets it, in
/// logical px.
pub const DEFAULT_CHAT_MAX_WIDTH: u32 = 960;

pub(super) fn default_chat_max_width() -> u32 {
    DEFAULT_CHAT_MAX_WIDTH
}

/// Reads `chat_max_width`, never failing the file: a value that is not a
/// whole number of px loads as [`DEFAULT_CHAT_MAX_WIDTH`], with a warning.
pub(super) fn chat_max_width_or_default<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    if let Some(width) = value.as_u64().and_then(|width| u32::try_from(width).ok()) {
        return Ok(width);
    }
    if !value.is_null() {
        tracing::warn!(
            "saved chat width {value} is not a whole number of px; chats cap at {DEFAULT_CHAT_MAX_WIDTH}"
        );
    }
    Ok(DEFAULT_CHAT_MAX_WIDTH)
}

/// What a session's entry under `session_views` holds when its last view
/// was its chat, or its summary.
const CHAT_VIEW: &str = "chat";

const SUMMARY_VIEW: &str = "summary";

/// The name `session_views` writes for `view`; a terminal is not written.
fn view_name(view: PaneView) -> Option<&'static str> {
    match view {
        PaneView::Terminal => None,
        PaneView::Chat => Some(CHAT_VIEW),
        PaneView::Summary => Some(SUMMARY_VIEW),
    }
}

/// The view a saved `session_views` name stands for, when it names one.
fn view_of_name(name: &str) -> Option<PaneView> {
    match name {
        CHAT_VIEW => Some(PaneView::Chat),
        SUMMARY_VIEW => Some(PaneView::Summary),
        _ => None,
    }
}

/// The host key `session_views` files this PC's daemon under; a remote host
/// uses [`crate::target::Target::session_count_key`].
pub const LOCAL_HOST_KEY: &str = "local";

/// The key `session_views` files `host`'s sessions under.
#[must_use]
pub fn session_view_key(host: &HostKey) -> String {
    host.wire().unwrap_or(LOCAL_HOST_KEY).to_owned()
}

/// The view each session was last switched to, saved under `session_views`
/// as `{"<host key>": {"<session id>": "chat" | "summary"}}`, so each host's
/// sessions are kept apart. A terminal is not written: a session not named
/// shows its terminal, and a host with none is not written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionViews {
    pub(super) hosts: BTreeMap<String, BTreeMap<String, PaneView>>,
}

impl SessionViews {
    /// The view session `session_id` of host `host` was last switched to.
    #[must_use]
    pub fn get(&self, host: &str, session_id: &str) -> PaneView {
        self.hosts
            .get(host)
            .and_then(|views| views.get(session_id))
            .copied()
            .unwrap_or_default()
    }

    /// Remembers `view` as session `session_id`'s of host `host`; returns
    /// whether that changed what is remembered.
    pub fn remember(&mut self, host: &str, session_id: &str, view: PaneView) -> bool {
        if view != PaneView::Terminal {
            let previous = self
                .hosts
                .entry(host.to_owned())
                .or_default()
                .insert(session_id.to_owned(), view);
            return previous != Some(view);
        }
        let Some(views) = self.hosts.get_mut(host) else {
            return false;
        };
        let removed = views.remove(session_id).is_some();
        if views.is_empty() {
            self.hosts.remove(host);
        }
        removed
    }

    /// Forgets every session of host `host` that `keep` refuses, leaving
    /// the other hosts alone; returns whether one went.
    pub fn retain(&mut self, host: &str, mut keep: impl FnMut(&str) -> bool) -> bool {
        let Some(views) = self.hosts.get_mut(host) else {
            return false;
        };
        let before = views.len();
        views.retain(|session_id, _| keep(session_id));
        let changed = views.len() != before;
        if views.is_empty() {
            self.hosts.remove(host);
        }
        changed
    }

    /// Moves the remembered views of `session_ids` from host `from` to host
    /// `to`, keeping any view `to` already has for a session; returns whether
    /// anything moved or was dropped.
    pub fn move_sessions(&mut self, from: &str, to: &str, session_ids: &[String]) -> bool {
        if from == to {
            return false;
        }
        let Some(views) = self.hosts.get(from) else {
            return false;
        };
        let moving: Vec<(String, PaneView)> = session_ids
            .iter()
            .filter_map(|session_id| {
                views
                    .get(session_id)
                    .map(|view| (session_id.clone(), *view))
            })
            .collect();
        if moving.is_empty() {
            return false;
        }
        if let Some(views) = self.hosts.get_mut(from) {
            for (session_id, _) in &moving {
                views.remove(session_id);
            }
        }
        let target = self.hosts.entry(to.to_owned()).or_default();
        for (session_id, view) in moving {
            target.entry(session_id).or_insert(view);
        }
        if self.hosts.get(from).is_some_and(BTreeMap::is_empty) {
            self.hosts.remove(from);
        }
        true
    }
}

/// One host's remembered views as written: `{"<session id>": "chat"}`.
struct HostViews<'a>(&'a BTreeMap<String, PaneView>);

impl Serialize for HostViews<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            self.0
                .iter()
                .filter_map(|(session_id, view)| Some((session_id, view_name(*view)?))),
        )
    }
}

impl Serialize for SessionViews {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            self.hosts
                .iter()
                .map(|(host, views)| (host, HostViews(views))),
        )
    }
}

/// Reads `session_views`, never failing the file: a value that is not a map
/// remembers nothing, a host whose value is not a map is dropped, and an
/// entry whose view is not `"chat"` or `"summary"` is dropped, each with a
/// warning.
impl<'de> Deserialize<'de> for SessionViews {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entries = match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::Null => return Ok(Self::default()),
            serde_json::Value::Object(entries) => entries,
            other => {
                tracing::warn!(
                    "saved session views are {}, not a map; every session opens on its terminal",
                    json_type(&other)
                );
                return Ok(Self::default());
            }
        };
        let hosts = entries
            .into_iter()
            .filter_map(|(host, views)| {
                let views = decode_host_views(&host, views)?;
                (!views.is_empty()).then_some((host, views))
            })
            .collect();
        Ok(Self { hosts })
    }
}

/// The views saved for host `host`'s sessions; `None`, with a warning, when
/// its value is not a map.
fn decode_host_views(host: &str, views: serde_json::Value) -> Option<BTreeMap<String, PaneView>> {
    let serde_json::Value::Object(entries) = views else {
        tracing::warn!(
            "saved session views of host {host} are {}, not a map; dropped",
            json_type(&views)
        );
        return None;
    };
    Some(
        entries
            .into_iter()
            .filter_map(|(session_id, view)| {
                if let Some(known) = view.as_str().and_then(view_of_name) {
                    return Some((session_id, known));
                }
                tracing::warn!(
                    "saved view {view} of session {session_id} on host {host} is not a chat or a summary; dropped"
                );
                None
            })
            .collect(),
    )
}

/// What a pane's entry under `transcript_views` holds when it draws its
/// transcript as a log.
const LOG_VIEW: &str = "log";

/// How each pane that follows a dispatch run or a subagent was last switched
/// to draw its transcript, saved under `transcript_views` as
/// `{"<pane id>": "log"}`. Pane ids are the daemon's grid pane ids, unique
/// across hosts. Chat, the default, is not written: a pane not named opens in
/// Chat.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptViews {
    pub(super) panes: BTreeMap<String, TranscriptView>,
}

impl TranscriptViews {
    /// How pane `pane_id` was last switched to draw its transcript.
    #[must_use]
    pub fn get(&self, pane_id: &str) -> TranscriptView {
        self.panes.get(pane_id).copied().unwrap_or_default()
    }

    /// Remembers `view` as pane `pane_id`'s; returns whether that changed
    /// what is remembered.
    pub fn remember(&mut self, pane_id: &str, view: TranscriptView) -> bool {
        if view == TranscriptView::default() {
            return self.panes.remove(pane_id).is_some();
        }
        self.panes.insert(pane_id.to_owned(), view) != Some(view)
    }

    /// Forgets every pane `keep` refuses; returns whether one went.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) -> bool {
        let before = self.panes.len();
        self.panes.retain(|pane_id, _| keep(pane_id));
        self.panes.len() != before
    }
}

impl Serialize for TranscriptViews {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            self.panes
                .iter()
                .filter(|(_, view)| **view == TranscriptView::Log)
                .map(|(pane_id, _)| (pane_id, LOG_VIEW)),
        )
    }
}

/// Reads `transcript_views`, never failing the file: a value that is not a
/// map remembers nothing, and an entry whose view is not `"log"` is dropped,
/// each with a warning.
impl<'de> Deserialize<'de> for TranscriptViews {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entries = match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::Null => return Ok(Self::default()),
            serde_json::Value::Object(entries) => entries,
            other => {
                tracing::warn!(
                    "saved transcript views are {}, not a map; every follow pane opens in Chat",
                    json_type(&other)
                );
                return Ok(Self::default());
            }
        };
        let panes = entries
            .into_iter()
            .filter_map(|(pane_id, view)| {
                if view.as_str() == Some(LOG_VIEW) {
                    return Some((pane_id, TranscriptView::Log));
                }
                tracing::warn!(
                    "saved transcript view {view} of pane {pane_id} is not a log; dropped"
                );
                None
            })
            .collect();
        Ok(Self { panes })
    }
}
