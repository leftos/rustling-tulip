//! The pop-out windows' rules: what each window holds, which further pop-outs
//! would fight it for the same content, what to close when its content goes,
//! and what its title reads. Plain data with unit tests; `popout_view.rs`
//! draws it.

use protocol::{AgentDescriptor, SessionSnapshot, TabEntry};
use serde::{Deserialize, Serialize};

use crate::sidebar::display_label;
use crate::tabs::{Pane, SessionRef, TabsModel, collect_panes};
use crate::target::HostKey;
use crate::window_state::WindowState;

/// What one pop-out window holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PopoutKey {
    /// One pane of a tab, named by its tab and its pane.
    Pane { tab_id: String, pane_id: String },
    /// A whole tab.
    Tab { tab_id: String },
    /// A session that has no pane of its own, on the host named by its
    /// host key; `None` is This PC.
    Session {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
}

impl PopoutKey {
    /// The pop-out of session `session_id` on `host`.
    #[must_use]
    pub fn session(host: &HostKey, session_id: &str) -> Self {
        Self::Session {
            session_id: session_id.to_owned(),
            host: match host {
                HostKey::Local => None,
                HostKey::Remote(name) => Some(name.clone()),
            },
        }
    }

    /// The host whose session the pop-out shows: a session key's own,
    /// This PC for a pane or a tab, which belong to the layout home.
    #[must_use]
    pub fn host(&self) -> HostKey {
        match self {
            Self::Session {
                host: Some(name), ..
            } => HostKey::Remote(name.clone()),
            Self::Session { host: None, .. } | Self::Pane { .. } | Self::Tab { .. } => {
                HostKey::Local
            }
        }
    }

    /// The hosts whose sessions the pop-out shows, each once, read from
    /// `tabs`: a pane's session's host, every host a tab's bound panes
    /// name, a session key's own; none for an empty or missing pane.
    #[must_use]
    pub(crate) fn hosts(&self, tabs: &[TabEntry]) -> Vec<HostKey> {
        let mut hosts: Vec<HostKey> = Vec::new();
        for session in sessions_of(self, tabs) {
            if !hosts.contains(&session.host) {
                hosts.push(session.host);
            }
        }
        hosts
    }
}

/// An open pop-out as `native-ui.json` keeps it across restarts: what it
/// shows, and where its window last was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedPopout {
    pub key: PopoutKey,
    /// The window's place when it last moved; `None` until it has.
    #[serde(default)]
    pub window: Option<WindowState>,
}

/// A pop-out window's size in logical pixels.
pub(crate) const POPOUT_SIZE: (u16, u16) = (1100, 720);

/// How small a pop-out window may be dragged.
pub(crate) const POPOUT_MIN_SIZE: (u16, u16) = (700, 400);

/// How far right and down each further pop-out opens from the one before it.
pub(crate) const POPOUT_CASCADE: u16 = 32;

/// What a session pop-out shows, and is titled, once the daemon has dropped
/// its session.
pub(crate) const SESSION_NOT_FOUND: &str = "Session not found";

/// What the id of a session pop-out's terminal starts with: it sits in no
/// grid, beside the panes' terminals.
const SESSION_SLOT_PREFIX: &str = "popout:";

/// Why Pop out is dimmed for a session an open pop-out already shows.
pub(crate) const POP_OUT_ALREADY_TIP: &str = "Already in a pop-out";

/// What [`Popouts::open`] did with the pop-out it was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenOutcome {
    /// The pop-out is new, and is now open.
    Opened,
    /// This pop-out already has a window: focus it.
    Existing(PopoutKey),
    /// An open pop-out already shows content this one would share: focus it.
    Overlaps(PopoutKey),
}

/// The open pop-outs, in the order they were opened.
#[derive(Debug, Clone, Default)]
pub(crate) struct Popouts {
    keys: Vec<PopoutKey>,
}

impl Popouts {
    /// Opens `key`, or reports the open pop-out that already shows what it
    /// would: the same key first, then one whose content overlaps. A pane
    /// key whose pane is not in its tab opens nothing and reports itself as
    /// already open, as a pop-out with nothing to show.
    pub(crate) fn open(&mut self, key: PopoutKey, tabs: &[TabEntry]) -> OpenOutcome {
        if self.is_open(&key) {
            return OpenOutcome::Existing(key);
        }
        if let PopoutKey::Pane { tab_id, pane_id } = &key
            && !pane_exists(tab_id, pane_id, tabs)
        {
            return OpenOutcome::Existing(key);
        }
        if let Some(open) = self.overlapping(&key, tabs) {
            return OpenOutcome::Overlaps(open);
        }
        self.keys.push(key);
        OpenOutcome::Opened
    }

    /// Closes `key`; whether it was open.
    pub(crate) fn close(&mut self, key: &PopoutKey) -> bool {
        let Some(index) = self.keys.iter().position(|open| open == key) else {
            return false;
        };
        self.keys.remove(index);
        true
    }

    /// Gives open pop-out `old` the key `new` in its place; whether `old`
    /// was open.
    pub(crate) fn rekey(&mut self, old: &PopoutKey, new: PopoutKey) -> bool {
        let Some(open) = self.keys.iter_mut().find(|open| *open == old) else {
            return false;
        };
        *open = new;
        true
    }

    /// The open pop-outs, in the order they were opened.
    pub(crate) fn keys(&self) -> &[PopoutKey] {
        &self.keys
    }

    /// Whether `key` has a window.
    pub(crate) fn is_open(&self, key: &PopoutKey) -> bool {
        self.keys.contains(key)
    }

    /// `key`'s place among the open pop-outs, which sets its cascade offset.
    pub(crate) fn cascade_index(&self, key: &PopoutKey) -> Option<usize> {
        self.keys.iter().position(|open| open == key)
    }

    /// The open session pop-out of `session`, host and id both.
    pub(crate) fn session_key(&self, session: &SessionRef) -> Option<&PopoutKey> {
        self.keys.iter().find(|key| {
            matches!(key, PopoutKey::Session { session_id, .. } if *session_id == session.id)
                && key.host() == session.host
        })
    }

    /// The pane pop-out showing pane `pane_id`, whichever tab its key names.
    pub(crate) fn popped_key(&self, pane_id: &str) -> Option<&PopoutKey> {
        self.keys
            .iter()
            .find(|key| matches!(key, PopoutKey::Pane { pane_id: id, .. } if id == pane_id))
    }

    /// The pane or session pop-out showing `session`, host and id both, if
    /// any.
    pub(crate) fn showing_session(
        &self,
        session: &SessionRef,
        tabs: &[TabEntry],
    ) -> Option<&PopoutKey> {
        self.keys.iter().find(|key| {
            matches!(key, PopoutKey::Pane { .. } | PopoutKey::Session { .. })
                && sessions_of(key, tabs).contains(session)
        })
    }

    /// The sessions, host and id, open in session pop-outs.
    pub(crate) fn popped_sessions(&self) -> Vec<SessionRef> {
        self.keys
            .iter()
            .filter_map(|key| match key {
                PopoutKey::Session { session_id, .. } => {
                    Some(SessionRef::new(key.host(), session_id.clone()))
                }
                PopoutKey::Pane { .. } | PopoutKey::Tab { .. } => None,
            })
            .collect()
    }

    /// The panes open in pane pop-outs, by pane id.
    pub(crate) fn popped_panes(&self) -> Vec<&str> {
        self.keys
            .iter()
            .filter_map(|key| match key {
                PopoutKey::Pane { pane_id, .. } => Some(pane_id.as_str()),
                PopoutKey::Tab { .. } | PopoutKey::Session { .. } => None,
            })
            .collect()
    }

    /// Re-keys each pane pop-out whose pane has left its key's tab for
    /// another tab, since the daemon keeps a moved pane's id; returns each
    /// move as `(old key, new key)`. A pane gone from every tab keeps its
    /// key, for [`Popouts::prune`] to close. Nothing moves before the first
    /// tab list arrives.
    pub(crate) fn follow_moves(&mut self, tabs: &TabsModel) -> Vec<(PopoutKey, PopoutKey)> {
        if !tabs.is_loaded() {
            return Vec::new();
        }
        let mut moved = Vec::new();
        for key in &mut self.keys {
            let Some(new_tab) = moved_to(key, tabs.tabs()) else {
                continue;
            };
            let old = key.clone();
            if let PopoutKey::Pane { tab_id, .. } = key {
                *tab_id = new_tab;
            }
            moved.push((old, key.clone()));
        }
        moved
    }

    /// Closes and returns the pop-outs whose content has gone, in the order
    /// they were opened. Nothing closes before the first tab list arrives.
    pub(crate) fn prune(&mut self, tabs: &TabsModel) -> Vec<PopoutKey> {
        if !tabs.is_loaded() {
            return Vec::new();
        }
        let gone: Vec<PopoutKey> = self
            .keys
            .iter()
            .filter(|key| content_gone(key, tabs.tabs()))
            .cloned()
            .collect();
        for key in &gone {
            self.close(key);
        }
        gone
    }

    /// The open pop-out that already shows what `key` would, as
    /// [`Popouts::open`] would report it, without opening anything.
    pub(crate) fn blocking(&self, key: &PopoutKey, tabs: &[TabEntry]) -> Option<PopoutKey> {
        if self.is_open(key) {
            return Some(key.clone());
        }
        self.overlapping(key, tabs)
    }

    /// The first open pop-out `key` would share content with, if any.
    fn overlapping(&self, key: &PopoutKey, tabs: &[TabEntry]) -> Option<PopoutKey> {
        let wanted = sessions_of(key, tabs);
        self.keys
            .iter()
            .find(|open| {
                same_tab(open, key)
                    || sessions_of(open, tabs)
                        .iter()
                        .any(|session| wanted.contains(session))
            })
            .cloned()
    }
}

/// A pop-out window's title: the session's display label, the tab's name, or
/// the not-found text once the daemon has dropped the session.
#[must_use]
pub(crate) fn title(
    key: &PopoutKey,
    tabs: &[TabEntry],
    sessions: &[SessionSnapshot],
    agents: &[AgentDescriptor],
) -> String {
    match key {
        PopoutKey::Session { session_id, .. } => sessions
            .iter()
            .find(|s| s.id == session_id.as_str())
            .map_or_else(
                || SESSION_NOT_FOUND.to_owned(),
                |s| display_label(s, agents),
            ),
        PopoutKey::Pane { tab_id, pane_id } => bound_session(tab_id, pane_id, tabs)
            .and_then(|bound| sessions.iter().find(|s| s.id == bound.id))
            .map_or_else(|| "Empty pane".to_owned(), |s| display_label(s, agents)),
        PopoutKey::Tab { tab_id } => tabs
            .iter()
            .find(|t| t.id == tab_id.as_str())
            .map_or_else(|| "Tab not found".to_owned(), |t| t.name.clone()),
    }
}

/// The pop-outs saved at the last quit, in their saved order, each pane
/// pop-out whose pane has moved to another tab since re-keyed to that tab,
/// so it reopens there.
#[must_use]
pub(crate) fn follow_saved_moves(saved: Vec<SavedPopout>, tabs: &[TabEntry]) -> Vec<SavedPopout> {
    saved
        .into_iter()
        .map(|mut entry| {
            if let Some(new_tab) = moved_to(&entry.key, tabs)
                && let PopoutKey::Pane { tab_id, .. } = &mut entry.key
            {
                *tab_id = new_tab;
            }
            entry
        })
        .collect()
}

/// The id of the terminal a session pop-out of `session_id` on `host`
/// draws: `popout:<host key>:<id>` for a remote host's session,
/// `popout:<id>` for This PC's.
#[must_use]
pub(crate) fn session_slot_id(host: &HostKey, session_id: &str) -> String {
    match host.wire() {
        Some(key) => format!("{SESSION_SLOT_PREFIX}{key}:{session_id}"),
        None => format!("{SESSION_SLOT_PREFIX}{session_id}"),
    }
}

/// The session, host and id, whose pop-out terminal `slot_id` names;
/// `None` for a pane's. The id follows the last `:`, since an SSH host's
/// key holds colons of its own.
#[must_use]
pub(crate) fn slot_session(slot_id: &str) -> Option<SessionRef> {
    let rest = slot_id.strip_prefix(SESSION_SLOT_PREFIX)?;
    Some(match rest.rsplit_once(':') {
        Some((host, id)) => SessionRef::new(HostKey::Remote(host.to_owned()), id),
        None => SessionRef::new(HostKey::Local, rest),
    })
}

/// The id of the terminal `key`'s window draws: a pane pop-out's pane, a
/// session pop-out's own terminal; none for a tab.
#[must_use]
pub(crate) fn terminal_slot(key: &PopoutKey) -> Option<String> {
    match key {
        PopoutKey::Pane { pane_id, .. } => Some(pane_id.clone()),
        PopoutKey::Session { session_id, .. } => Some(session_slot_id(&key.host(), session_id)),
        PopoutKey::Tab { .. } => None,
    }
}

/// The pane Pop out pops for `session`, as `(tab id, pane id)`: the pane
/// showing it, host and id both, in the active tab, else the first pane
/// showing it in tab order; `None` when no pane shows it.
#[must_use]
pub(crate) fn pane_to_pop(
    session: &SessionRef,
    tabs: &[TabEntry],
    active_tab_id: Option<&str>,
) -> Option<(String, String)> {
    let shown_in = |tab: &TabEntry| {
        let pane = collect_panes(tab.grid()?)
            .into_iter()
            .find(|pane| pane.shows(session))?;
        Some((tab.id.clone(), pane.id.to_owned()))
    };
    active_tab_id
        .and_then(|active| tabs.iter().find(|tab| tab.id == active))
        .and_then(shown_in)
        .or_else(|| tabs.iter().find_map(shown_in))
}

/// Whether the content `key` shows has gone from `tabs`. A pane pop-out goes
/// only with its pane: a session removed before the tab update that
/// rebinds the pane leaves it open. A session pop-out never goes: it
/// outlives its session's stop, and shows "not found" once the daemon drops
/// it.
fn content_gone(key: &PopoutKey, tabs: &[TabEntry]) -> bool {
    match key {
        PopoutKey::Pane { pane_id, .. } => pane_in_tabs(pane_id, tabs).is_none(),
        PopoutKey::Tab { tab_id } => !tabs.iter().any(|t| t.id == tab_id.as_str()),
        PopoutKey::Session { .. } => false,
    }
}

/// The tab a pane pop-out's pane now lives in, when it has left its key's
/// tab for another one; `None` while it is still there or is in no tab.
fn moved_to(key: &PopoutKey, tabs: &[TabEntry]) -> Option<String> {
    let PopoutKey::Pane { tab_id, pane_id } = key else {
        return None;
    };
    if pane_exists(tab_id, pane_id, tabs) {
        return None;
    }
    tabs.iter()
        .find(|tab| {
            tab.grid()
                .is_some_and(|grid| collect_panes(grid).iter().any(|pane| pane.id == pane_id))
        })
        .map(|tab| tab.id.clone())
}

/// Pane `pane_id` in whichever tab holds it: the first in tab order while a
/// move has it in two tabs for one fold.
pub(crate) fn pane_in_tabs<'a>(pane_id: &str, tabs: &'a [TabEntry]) -> Option<Pane<'a>> {
    tabs.iter()
        .filter_map(TabEntry::grid)
        .flat_map(collect_panes)
        .find(|pane| pane.id == pane_id)
}

/// Whether `tab_id`'s grid still holds `pane_id`, bound or empty.
fn pane_exists(tab_id: &str, pane_id: &str, tabs: &[TabEntry]) -> bool {
    tabs.iter()
        .find(|t| t.id == tab_id)
        .and_then(TabEntry::grid)
        .is_some_and(|grid| collect_panes(grid).iter().any(|pane| pane.id == pane_id))
}

/// The session `pane` shows, with its host; none for an empty pane.
fn pane_session(pane: &Pane<'_>) -> Option<SessionRef> {
    Some(SessionRef::new(pane.host.clone(), pane.session?))
}

/// The session bound to `pane_id` in `tab_id`'s grid, with its host: none
/// when the tab or the pane has gone, or the pane is empty.
fn bound_session(tab_id: &str, pane_id: &str, tabs: &[TabEntry]) -> Option<SessionRef> {
    let pane = collect_panes(tabs.iter().find(|t| t.id == tab_id)?.grid()?)
        .into_iter()
        .find(|pane| pane.id == pane_id)?;
    pane_session(&pane)
}

/// The sessions `key` shows, host and id: its own, a pane's one, a tab's
/// every bound one.
fn sessions_of(key: &PopoutKey, tabs: &[TabEntry]) -> Vec<SessionRef> {
    match key {
        PopoutKey::Pane { tab_id, pane_id } => {
            bound_session(tab_id, pane_id, tabs).into_iter().collect()
        }
        PopoutKey::Tab { tab_id } => tabs
            .iter()
            .find(|t| t.id == tab_id.as_str())
            .and_then(TabEntry::grid)
            .map_or_default(|grid| {
                collect_panes(grid)
                    .iter()
                    .filter_map(pane_session)
                    .collect()
            }),
        PopoutKey::Session { session_id, .. } => {
            vec![SessionRef::new(key.host(), session_id.clone())]
        }
    }
}

/// Whether one key names a tab and the other a pane of it, in either order.
fn same_tab(one: &PopoutKey, other: &PopoutKey) -> bool {
    match (one, other) {
        (PopoutKey::Tab { tab_id: a }, PopoutKey::Pane { tab_id: b, .. })
        | (PopoutKey::Pane { tab_id: a, .. }, PopoutKey::Tab { tab_id: b }) => a == b,
        _ => false,
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert their fixtures with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::tabs::tests::{model_with, pane, split, tab};
    use protocol::SplitDirection;
    use serde_json::json;

    fn session(id: &str) -> SessionSnapshot {
        serde_json::from_value(json!({
            "id": id,
            "label": id,
            "kind": "single",
            "members": [],
            "status": "idle",
            "mode": "interactive",
            "started_at": "2026-01-01T00:00:00Z",
            "exit_code": null,
            "metrics": { "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "last_activity_at": null },
            "recent_actions": [],
            "agent": "claude",
        }))
        .expect("session fixture")
    }

    fn session_key(id: &str) -> PopoutKey {
        PopoutKey::Session {
            session_id: id.to_owned(),
            host: None,
        }
    }

    fn tab_key(id: &str) -> PopoutKey {
        PopoutKey::Tab {
            tab_id: id.to_owned(),
        }
    }

    fn pane_key(tab_id: &str, pane_id: &str) -> PopoutKey {
        PopoutKey::Pane {
            tab_id: tab_id.to_owned(),
            pane_id: pane_id.to_owned(),
        }
    }

    #[test]
    fn slot_session_reads_the_id_after_the_last_colon_of_an_ssh_key() {
        let host = HostKey::Remote("ssh:me@devbox:2222".to_owned());
        let slot = session_slot_id(&host, "u1");
        assert_eq!(slot, "popout:ssh:me@devbox:2222:u1");
        assert_eq!(slot_session(&slot), Some(SessionRef::new(host, "u1")));

        let local = session_slot_id(&HostKey::Local, "s1");
        assert_eq!(local, "popout:s1", "This PC's slot id names no host");
        assert_eq!(
            slot_session(&local),
            Some(SessionRef::new(HostKey::Local, "s1"))
        );
        assert_eq!(slot_session("p1"), None, "a pane's slot is no session's");
    }

    #[test]
    fn the_same_session_id_on_two_hosts_gets_two_slots() {
        let remote = HostKey::Remote("box".to_owned());
        assert_ne!(
            session_slot_id(&HostKey::Local, "s1"),
            session_slot_id(&remote, "s1"),
            "one id on two hosts is two terminals"
        );
        let tabs = vec![tab("t1", &pane("p1", Some("s1")))];
        let mut popouts = Popouts::default();
        let theirs = PopoutKey::session(&remote, "s1");

        assert_eq!(
            popouts.open(pane_key("t1", "p1"), &tabs),
            OpenOutcome::Opened
        );
        assert_eq!(
            popouts.open(theirs.clone(), &tabs),
            OpenOutcome::Opened,
            "the remote host's s1 is not the one This PC's pane shows"
        );
        assert_eq!(
            popouts.open(session_key("s1"), &tabs),
            OpenOutcome::Overlaps(pane_key("t1", "p1")),
            "This PC's s1 is"
        );
        assert_eq!(terminal_slot(&theirs), Some(session_slot_id(&remote, "s1")));
    }

    /// A tab holding two panes, `p1` on session `s1` and `p2` on `s2`.
    fn two_panes() -> Vec<TabEntry> {
        vec![tab(
            "t1",
            &split(
                SplitDirection::Horizontal,
                0.5,
                pane("p1", Some("s1")),
                pane("p2", Some("s2")),
            ),
        )]
    }

    #[test]
    fn opening_twice_focuses_the_first() {
        let tabs = vec![tab("t1", &pane("p1", Some("s1")))];
        let mut popouts = Popouts::default();
        let key = session_key("s1");

        assert_eq!(popouts.open(key.clone(), &tabs), OpenOutcome::Opened);
        assert_eq!(
            popouts.open(key.clone(), &tabs),
            OpenOutcome::Existing(key.clone()),
            "the second open focuses the first window"
        );
        assert_eq!(popouts.keys(), [key].as_slice(), "one window, not two");
    }

    #[test]
    fn opening_a_pane_of_a_popped_tab_overlaps() {
        let tabs = vec![tab("t1", &pane("p1", Some("s1")))];
        let mut popouts = Popouts::default();
        popouts.open(tab_key("t1"), &tabs);

        assert_eq!(
            popouts.open(pane_key("t1", "p1"), &tabs),
            OpenOutcome::Overlaps(tab_key("t1"))
        );
        assert_eq!(popouts.keys().len(), 1, "nothing was added");
    }

    #[test]
    fn opening_a_tab_holding_a_popped_pane_overlaps() {
        let tabs = vec![tab("t1", &pane("p1", Some("s1")))];
        let mut popouts = Popouts::default();
        popouts.open(pane_key("t1", "p1"), &tabs);

        assert_eq!(
            popouts.open(tab_key("t1"), &tabs),
            OpenOutcome::Overlaps(pane_key("t1", "p1"))
        );
        assert_eq!(popouts.keys().len(), 1, "nothing was added");
    }

    #[test]
    fn a_session_popped_as_a_pane_overlaps_its_session_popout() {
        let tabs = vec![tab("t1", &pane("p1", Some("s1")))];

        let mut session_first = Popouts::default();
        session_first.open(session_key("s1"), &tabs);
        assert_eq!(
            session_first.open(pane_key("t1", "p1"), &tabs),
            OpenOutcome::Overlaps(session_key("s1"))
        );

        let mut pane_first = Popouts::default();
        pane_first.open(pane_key("t1", "p1"), &tabs);
        assert_eq!(
            pane_first.open(session_key("s1"), &tabs),
            OpenOutcome::Overlaps(pane_key("t1", "p1"))
        );
    }

    #[test]
    fn empty_panes_never_overlap_by_session() {
        let tabs = vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", None)),
        ];
        let mut popouts = Popouts::default();
        popouts.open(session_key("s1"), &tabs);

        assert_eq!(
            popouts.open(pane_key("t2", "p2"), &tabs),
            OpenOutcome::Opened,
            "an empty pane shows no session, so it shares none"
        );
        assert_eq!(popouts.keys().len(), 2);
    }

    #[test]
    fn pane_popout_closes_when_its_pane_goes() {
        let mut popouts = Popouts::default();
        popouts.open(pane_key("t1", "p1"), &two_panes());

        let closed = popouts.prune(&model_with(&[tab("t1", &pane("p2", Some("s2")))]));

        assert_eq!(closed, vec![pane_key("t1", "p1")]);
        assert!(!popouts.is_open(&pane_key("t1", "p1")));
    }

    #[test]
    fn pane_popout_closes_when_its_tab_goes() {
        let mut popouts = Popouts::default();
        popouts.open(pane_key("t1", "p1"), &two_panes());

        let closed = popouts.prune(&model_with(&[tab("t2", &pane("p2", Some("s2")))]));

        assert_eq!(closed, vec![pane_key("t1", "p1")]);
        assert_eq!(popouts.keys(), [].as_slice(), "the registry is empty again");
    }

    #[test]
    fn pane_popout_outlives_its_session_while_the_pane_stays() {
        let mut popouts = Popouts::default();
        popouts.open(pane_key("t1", "p1"), &two_panes());

        // The session's removal can come before the tab update that
        // rebinds its pane to a resumed or restarted session.
        let closed = popouts.prune(&model_with(&two_panes()));

        assert!(closed.is_empty(), "only a pane in no tab closes");
        assert!(popouts.is_open(&pane_key("t1", "p1")));
    }

    #[test]
    fn follow_moves_rekeys_a_pane_moved_to_another_tab() {
        let mut popouts = Popouts::default();
        popouts.open(pane_key("t1", "p1"), &two_panes());
        let moved = model_with(&[
            tab("t1", &pane("p2", Some("s2"))),
            tab("t2", &pane("p1", Some("s1"))),
        ]);

        assert_eq!(
            popouts.follow_moves(&moved),
            vec![(pane_key("t1", "p1"), pane_key("t2", "p1"))]
        );
        assert_eq!(popouts.keys(), [pane_key("t2", "p1")].as_slice());
        assert!(
            popouts.prune(&moved).is_empty(),
            "the re-keyed pop-out still has its content"
        );
        assert!(
            popouts.follow_moves(&moved).is_empty(),
            "a pane already under its tab does not move again"
        );
    }

    #[test]
    fn follow_moves_leaves_a_gone_pane_for_prune() {
        let mut popouts = Popouts::default();
        popouts.open(pane_key("t1", "p1"), &two_panes());
        let gone = model_with(&[tab("t1", &pane("p2", Some("s2")))]);

        assert_eq!(popouts.follow_moves(&gone), Vec::new());
        assert_eq!(
            popouts.keys(),
            [pane_key("t1", "p1")].as_slice(),
            "a pane in no tab keeps its key"
        );
        assert_eq!(popouts.prune(&gone), vec![pane_key("t1", "p1")]);
        assert!(
            Popouts::default()
                .follow_moves(&TabsModel::new(None))
                .is_empty(),
            "nothing moves before the first tab list"
        );
    }

    #[test]
    fn prune_keeps_a_pane_still_in_some_tab() {
        let mut popouts = Popouts::default();
        popouts.open(pane_key("t1", "p1"), &two_panes());
        let moved = model_with(&[
            tab("t1", &pane("p2", Some("s2"))),
            tab("t2", &pane("p1", Some("s1"))),
        ]);

        let closed = popouts.prune(&moved);

        assert!(
            closed.is_empty(),
            "a pane in another tab is still open, re-keyed or not"
        );
        assert!(popouts.is_open(&pane_key("t1", "p1")));
    }

    #[test]
    fn open_refuses_a_pane_not_in_its_tab() {
        let tabs = two_panes();
        let mut popouts = Popouts::default();

        for stale in [pane_key("t2", "p1"), pane_key("t1", "p9")] {
            assert_ne!(
                popouts.open(stale.clone(), &tabs),
                OpenOutcome::Opened,
                "{stale:?} names no pane of its tab"
            );
        }
        assert!(popouts.keys().is_empty(), "nothing opened");
        assert_eq!(
            popouts.open(pane_key("t1", "p1"), &tabs),
            OpenOutcome::Opened
        );
    }

    #[test]
    fn empty_pane_popout_stays_while_the_pane_exists() {
        let tabs = vec![tab("t2", &pane("p2", None))];
        let mut popouts = Popouts::default();
        popouts.open(pane_key("t2", "p2"), &tabs);

        let closed = popouts.prune(&model_with(&tabs));

        assert!(closed.is_empty(), "an empty pane that still exists stays");
        assert!(popouts.is_open(&pane_key("t2", "p2")));
    }

    #[test]
    fn tab_popout_closes_with_its_tab() {
        let tabs = vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", Some("s2"))),
        ];
        let mut popouts = Popouts::default();
        popouts.open(tab_key("t1"), &tabs);

        let closed = popouts.prune(&model_with(&[tab("t2", &pane("p2", Some("s2")))]));

        assert_eq!(closed, vec![tab_key("t1")]);
        assert_eq!(popouts.keys(), [].as_slice());
    }

    #[test]
    fn session_popout_not_found_once_removed() {
        let tabs = vec![tab("t1", &pane("p1", Some("s1")))];
        let mut popouts = Popouts::default();
        popouts.open(session_key("s1"), &tabs);

        let closed = popouts.prune(&model_with(&tabs));

        assert!(closed.is_empty(), "a session pop-out is never pruned");
        assert!(popouts.is_open(&session_key("s1")), "the window stays open");
        assert_eq!(
            title(&session_key("s1"), &tabs, &[], &[]),
            "Session not found"
        );
    }

    #[test]
    fn prune_closes_nothing_before_tabs_load() {
        let tabs = vec![tab("t1", &pane("p1", Some("s1")))];
        let mut popouts = Popouts::default();
        popouts.open(pane_key("t1", "p1"), &tabs);

        let closed = popouts.prune(&TabsModel::new(None));

        assert!(
            closed.is_empty(),
            "an empty list before the first Tabs is no news"
        );
        assert!(popouts.is_open(&pane_key("t1", "p1")));
    }

    #[test]
    fn cascade_index_follows_open_order() {
        let tabs = vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", Some("s2"))),
        ];
        let mut popouts = Popouts::default();
        for key in [pane_key("t1", "p1"), tab_key("t2"), session_key("s9")] {
            assert_eq!(popouts.open(key, &tabs), OpenOutcome::Opened);
        }

        assert_eq!(popouts.cascade_index(&pane_key("t1", "p1")), Some(0));
        assert_eq!(popouts.cascade_index(&tab_key("t2")), Some(1));
        assert_eq!(popouts.cascade_index(&session_key("s9")), Some(2));
        assert_eq!(popouts.cascade_index(&session_key("gone")), None);
    }

    /// This PC's session `id`.
    fn local(id: &str) -> SessionRef {
        SessionRef::new(HostKey::Local, id)
    }

    fn ids(tab_id: &str, pane_id: &str) -> (String, String) {
        (tab_id.to_owned(), pane_id.to_owned())
    }

    /// `s1` shown in `t1`'s `p1` and in `t2`'s `p2`, beside `s2` in `p3`.
    fn shown_twice() -> Vec<TabEntry> {
        vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab(
                "t2",
                &split(
                    SplitDirection::Horizontal,
                    0.5,
                    pane("p3", Some("s2")),
                    pane("p2", Some("s1")),
                ),
            ),
        ]
    }

    #[test]
    fn pane_to_pop_prefers_the_active_tab() {
        assert_eq!(
            pane_to_pop(&local("s1"), &shown_twice(), Some("t2")),
            Some(ids("t2", "p2")),
            "the pane in the tab on screen"
        );
        assert_eq!(
            pane_to_pop(&local("s2"), &shown_twice(), Some("t2")),
            Some(ids("t2", "p3"))
        );
    }

    #[test]
    fn pane_to_pop_falls_back_to_the_first_pane() {
        let mut tabs = shown_twice();
        tabs.push(tab("t3", &pane("p4", None)));
        assert_eq!(
            pane_to_pop(&local("s1"), &tabs, Some("t3")),
            Some(ids("t1", "p1")),
            "the active tab does not show it: the first pane in tab order"
        );
        assert_eq!(
            pane_to_pop(&local("s1"), &tabs, None),
            Some(ids("t1", "p1")),
            "no active tab"
        );
        assert_eq!(
            pane_to_pop(&local("s2"), &tabs, Some("t1")),
            Some(ids("t2", "p3"))
        );
    }

    #[test]
    fn pane_to_pop_is_none_without_a_pane() {
        let tabs = vec![tab("t1", &pane("p1", None))];
        assert_eq!(pane_to_pop(&local("s1"), &tabs, Some("t1")), None);
        assert_eq!(pane_to_pop(&local("s1"), &[], None), None, "no tabs at all");
    }

    fn saved(key: PopoutKey) -> SavedPopout {
        SavedPopout { key, window: None }
    }

    #[test]
    fn saved_popouts_follow_a_pane_moved_to_another_tab() {
        let tabs = vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", Some("s2"))),
        ];
        let placed = WindowState {
            x: 10.0,
            y: 20.0,
            width: 900.0,
            height: 500.0,
            maximized: true,
            display_uuid: Some("secondary".to_owned()),
            frame: true,
        };
        let entries = vec![
            SavedPopout {
                key: pane_key("t9", "p2"),
                window: Some(placed.clone()),
            },
            saved(pane_key("t1", "p1")),
            saved(pane_key("t1", "p9")),
            saved(session_key("s3")),
        ];

        let followed = follow_saved_moves(entries, &tabs);

        assert_eq!(
            followed,
            vec![
                SavedPopout {
                    key: pane_key("t2", "p2"),
                    window: Some(placed),
                },
                saved(pane_key("t1", "p1")),
                saved(pane_key("t1", "p9")),
                saved(session_key("s3")),
            ],
            "only the moved pane is re-keyed, its place with it; the rest keep their keys and order"
        );
    }

    #[test]
    fn popout_key_serializes_with_a_kind_tag() {
        let cases = [
            (
                pane_key("t1", "p1"),
                json!({ "kind": "pane", "tab_id": "t1", "pane_id": "p1" }),
            ),
            (tab_key("t2"), json!({ "kind": "tab", "tab_id": "t2" })),
            (
                session_key("s3"),
                json!({ "kind": "session", "session_id": "s3" }),
            ),
        ];
        for (key, expected) in cases {
            assert_eq!(
                serde_json::to_value(&key).expect("serialize"),
                expected,
                "{key:?}"
            );
            let back: PopoutKey = serde_json::from_value(expected).expect("deserialize");
            assert_eq!(back, key);
        }
    }

    #[test]
    fn titles_name_the_session_and_the_tab() {
        let mut named = tab("t1", &pane("p1", Some("s1")));
        named.name = "Build".to_owned();
        let tabs = vec![named];
        let sessions = vec![session("s1")];

        assert_eq!(
            title(&tab_key("t1"), &tabs, &sessions, &[]),
            "Build",
            "a tab pop-out is titled by its tab"
        );
        assert_eq!(
            title(&pane_key("t1", "p1"), &tabs, &sessions, &[]),
            "s1",
            "a pane pop-out is titled by the session bound to it"
        );
        assert_eq!(
            title(&session_key("s1"), &tabs, &sessions, &[]),
            "s1",
            "a session pop-out is titled by its display label"
        );
    }
}
