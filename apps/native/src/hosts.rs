//! The window's connections, one per host, and the routing that picks which
//! host a message goes to.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque, hash_map};
use std::rc::Rc;

use futures::channel::mpsc::UnboundedSender;
use gpui::{Context, Window};
use protocol::{
    AgentCommandEntry, AgentId, ClientMessage, DaemonMessage, HostRebind, OptionValues,
    PresetTarget, SessionSnapshot, SpawnTarget, SuggestTarget,
};

use crate::RootShape;
use crate::RootView;
use crate::connection::{Connection, State};
use crate::connection_picker::{ConnectionPicker, SavedHost};
use crate::net::{HandshakeInfo, NetCommand};
use crate::perf_pills::PerfHostState;
use crate::phone::lifecycle::{Redial, SavedHostNow, on_visibility};
use crate::remote_access::RemoteStatusView;
use crate::remote_mode::Capabilities;
use crate::settings_view::{KeepAwake, SettingApply, UserHooksEntry, UserHooksPending};
use crate::sidebar::{LOCAL_HOST_KEY, session_view_key};
use crate::tabs::{PaneBinding, SessionRef};
use crate::target::{HostKey, Target};

/// One host's daemon settings as its daemon last reported them: each is
/// empty until that daemon reports it, and goes with its connection.
#[derive(Default)]
pub(crate) struct HostMirrors {
    /// The daemon's keep-awake state.
    pub(crate) keep_awake: Option<KeepAwake>,
    /// How the daemon lists finished subagents.
    pub(crate) subagent_listing: Option<protocol::SubagentListing>,
    /// The daemon's remote access status.
    pub(crate) remote_status: Option<RemoteStatusView>,
    /// The daemon's launch commands, by agent.
    pub(crate) agent_commands: Option<HashMap<AgentId, AgentCommandEntry>>,
    /// Each agent's user-settings hooks, as the daemon last answered.
    pub(crate) agent_user_hooks: HashMap<AgentId, UserHooksEntry>,
    /// Each agent's user-hooks Set still waiting on its answer.
    pub(crate) agent_user_hooks_pending: HashMap<AgentId, UserHooksPending>,
    /// Each agent's Settings page values.
    pub(crate) agent_settings: BTreeMap<AgentId, OptionValues>,
    /// Whether the daemon has reported its agents' Settings values.
    pub(crate) agent_settings_received: bool,
    /// Each agent's Settings values as changed but not yet echoed back.
    pub(crate) agent_settings_pending: BTreeMap<AgentId, OptionValues>,
    /// The Settings value changes sent and still waiting on an answer.
    pub(crate) agent_setting_applies: VecDeque<SettingApply>,
    /// The daemon's worktrees root, and whether it is an override.
    pub(crate) worktrees_root: Option<(String, bool)>,
    /// The daemon's default shell, its shell choices, and the Settings
    /// apply waiting on them.
    pub(crate) shell: crate::shell_choice::HostShell,
}

/// One host's connection: where its commands go, its state machine as its
/// network thread last reported it, its daemon's handshake and its daemon's
/// settings.
pub(crate) struct HostConn {
    tx: UnboundedSender<NetCommand>,
    conn: Connection,
    handshake: Option<HandshakeInfo>,
    /// The id the daemon named itself by in its last `Welcome` on this
    /// connection, if it named one.
    daemon_id: Option<String>,
    /// Which of the window's connections this is: every connection the
    /// window opens gets a new one, so an event its network thread sends
    /// after a newer connection replaced it is told apart.
    generation: u64,
    /// The host key the host offered and the user has not answered for yet,
    /// as its `SHA256` fingerprint: the connection is refused until a
    /// Restart, and trusting it keeps it for the host.
    unverified_fingerprint: Option<String>,
    pub(crate) mirrors: HostMirrors,
}

impl HostConn {
    /// A connection on its way to `target`, its commands going to `tx`.
    pub(crate) fn new(tx: UnboundedSender<NetCommand>, target: Target) -> Self {
        Self {
            tx,
            conn: Connection::for_target(target),
            handshake: None,
            daemon_id: None,
            generation: 0,
            unverified_fingerprint: None,
            mirrors: HostMirrors::default(),
        }
    }

    /// A connection to `target` that is never opened, its commands going to
    /// `tx`: the phone's This PC slot, which shows no overlay.
    pub(crate) fn dormant(tx: UnboundedSender<NetCommand>, target: Target) -> Self {
        Self {
            conn: Connection::dormant(),
            ..Self::new(tx, target)
        }
    }

    /// Which of the window's connections this is.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
}

/// What a host's terminals send through: one per host, handed to every
/// terminal showing one of its sessions, forwarding to the connection the
/// window holds to that host now. While the window holds none (the host
/// switched off, forgotten or dropped as a duplicate) what is sent is
/// dropped, and no terminal keeps a dropped connection's network thread
/// alive. It also says whether the host's connection is open, so a
/// terminal can tell typed input that would be lost from input that goes.
#[derive(Clone)]
pub struct HostSender {
    tx: Rc<RefCell<Option<UnboundedSender<NetCommand>>>>,
    /// Whether the host's connection is open; shared by every clone and
    /// set only on the UI thread, from the connection's reported state.
    accepting: Rc<Cell<bool>>,
}

impl HostSender {
    fn new(tx: Option<UnboundedSender<NetCommand>>, accepting: bool) -> Self {
        Self {
            tx: Rc::new(RefCell::new(tx)),
            accepting: Rc::new(Cell::new(accepting)),
        }
    }

    /// A sender forwarding to `tx`, accepting typed input when `accepting`.
    #[cfg(test)]
    pub(crate) fn for_test(tx: UnboundedSender<NetCommand>, accepting: bool) -> Self {
        Self::new(Some(tx), accepting)
    }

    /// Forwards to `tx` from now on; to nothing for `None`.
    fn point_at(&self, tx: Option<UnboundedSender<NetCommand>>) {
        *self.tx.borrow_mut() = tx;
    }

    /// Whether the host's connection is open, so what the user types
    /// reaches it.
    pub(crate) fn accepting(&self) -> bool {
        self.accepting.get()
    }

    /// The host's connection opened (`true`) or is no longer open.
    pub(crate) fn set_accepting(&self, accepting: bool) {
        self.accepting.set(accepting);
    }

    /// Hands `command` to the host's current connection; with none it is
    /// logged and dropped.
    pub(crate) fn send(&self, command: NetCommand) {
        let Some(tx) = self.tx.borrow().clone() else {
            tracing::debug!(
                "the terminal's host has no connection; dropped {}",
                command_name(&command)
            );
            return;
        };
        // Fails only once the network thread has exited, which it does only
        // after the window let its connection go.
        let _ = tx.unbounded_send(command);
    }
}

/// The window's connections: This PC's slot, always present because it is
/// the desktop's layout home (a dormant one on a phone, which has no This PC
/// connection), and one per remote host by its host key, in the order they
/// joined.
pub(crate) struct Hosts {
    local: HostConn,
    remote: Vec<(String, HostConn)>,
    /// The generation the next connection added gets.
    next_generation: u64,
    /// Each host's terminal sender, made on first ask and kept across its
    /// connections.
    senders: HashMap<HostKey, HostSender>,
}

impl Hosts {
    /// The connections of a window that holds only This PC's, `local`,
    /// which is the first generation.
    pub(crate) fn new(mut local: HostConn) -> Self {
        local.generation = 0;
        Self {
            local,
            remote: Vec::new(),
            next_generation: 1,
            senders: HashMap::new(),
        }
    }

    /// The sender `key`'s terminals send through, forwarding to the
    /// connection the window holds to it, if any.
    pub(crate) fn sender(&mut self, key: &HostKey) -> HostSender {
        if let Some(sender) = self.senders.get(key) {
            return sender.clone();
        }
        let held = self.get(key);
        let sender = HostSender::new(
            held.map(|conn| conn.tx.clone()),
            held.is_some_and(|conn| conn.conn.is_open()),
        );
        self.senders.insert(key.clone(), sender.clone());
        sender
    }

    /// `key`'s connection reported a new state: its terminals accept typed
    /// input while it is `open`.
    pub(crate) fn set_accepting(&self, key: &HostKey, open: bool) {
        if let Some(sender) = self.senders.get(key) {
            sender.set_accepting(open);
        }
    }

    /// Whether `generation` is that of the connection the window holds to
    /// `key`; never for a host it holds none to.
    pub(crate) fn is_current(&self, key: &HostKey, generation: u64) -> bool {
        self.get(key)
            .is_some_and(|conn| conn.generation == generation)
    }

    /// This PC's connection.
    pub(crate) fn local(&self) -> &HostConn {
        &self.local
    }

    /// This PC's connection, to update.
    pub(crate) fn local_mut(&mut self) -> &mut HostConn {
        &mut self.local
    }

    /// `key`'s connection; `None` when the window has none to it.
    pub(crate) fn get(&self, key: &HostKey) -> Option<&HostConn> {
        match key {
            HostKey::Local => Some(&self.local),
            HostKey::Remote(name) => self
                .remote
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, conn)| conn),
        }
    }

    /// `key`'s connection, to update; `None` when the window has none to it.
    pub(crate) fn get_mut(&mut self, key: &HostKey) -> Option<&mut HostConn> {
        match key {
            HostKey::Local => Some(&mut self.local),
            HostKey::Remote(name) => self
                .remote
                .iter_mut()
                .find(|(key, _)| key == name)
                .map(|(_, conn)| conn),
        }
    }

    /// Every host the window holds a connection to: This PC first, then
    /// the remote hosts in the order they joined.
    pub(crate) fn keys(&self) -> Vec<HostKey> {
        std::iter::once(HostKey::Local)
            .chain(
                self.remote
                    .iter()
                    .map(|(name, _)| HostKey::Remote(name.clone())),
            )
            .collect()
    }

    /// Adds remote host `name`'s connection after the others as a new
    /// generation and returns it; `None`, adding nothing, when the window
    /// already holds one to it.
    pub(crate) fn insert(&mut self, name: String, mut conn: HostConn) -> Option<u64> {
        if self.remote.iter().any(|(key, _)| *key == name) {
            return None;
        }
        let generation = self.next_generation;
        self.next_generation += 1;
        conn.generation = generation;
        if let Some(sender) = self.senders.get(&HostKey::Remote(name.clone())) {
            sender.point_at(Some(conn.tx.clone()));
            sender.set_accepting(conn.conn.is_open());
        }
        self.remote.push((name, conn));
        Some(generation)
    }

    /// Takes remote host `key`'s connection out of the window; `None` when
    /// the window holds none to it, and always for This PC, whose
    /// connection the window never gives up.
    pub(crate) fn remove(&mut self, key: &HostKey) -> Option<HostConn> {
        let HostKey::Remote(name) = key else {
            return None;
        };
        let index = self.remote.iter().position(|(held, _)| held == name)?;
        if let Some(sender) = self.senders.get(key) {
            sender.point_at(None);
            sender.set_accepting(false);
        }
        Some(self.remote.remove(index).1)
    }
}

impl RootView {
    /// This PC's connection, always to its own daemon.
    pub(crate) fn conn(&self) -> &Connection {
        &self.hosts.local().conn
    }

    /// A remote host's session list: its count is recorded in
    /// `native-ui.json` while the host is saved, so its Connections row
    /// reads "N sessions last time" once the host is switched off.
    pub(crate) fn record_host_session_count(&mut self, host: &HostKey, msg: &DaemonMessage) {
        let (HostKey::Remote(key), DaemonMessage::Sessions { sessions }) = (host, msg) else {
            return;
        };
        let Some(target) = self.conn_of(host).map(|conn| conn.target().clone()) else {
            return;
        };
        let saved = self
            .sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .any(|saved| saved.is_for(&target));
        let count = u32::try_from(sessions.len()).unwrap_or(u32::MAX);
        if saved && self.sidebar.set_host_session_count(key, count) {
            self.save_ui();
        }
    }

    /// Every host the window holds a connection to: This PC first, then
    /// the remote hosts in the order they joined.
    #[must_use]
    pub fn held_hosts(&self) -> Vec<HostKey> {
        self.hosts.keys()
    }

    /// The host that owns the daemon `host`'s connection reached, by
    /// [`Self::rank`], when `host`'s was dropped as its duplicate.
    #[must_use]
    pub fn duplicate_of(&self, host: &HostKey) -> Option<&HostKey> {
        self.duplicate_of.get(host)
    }

    /// Drops the window's connection to remote host `host`: its network
    /// thread quits once its sender is gone, and what went with the
    /// connection is cleaned up as on a close. Its sidebar slice stays.
    /// Returns whether the window held one.
    pub(crate) fn disconnect_host(
        &mut self,
        host: &HostKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let held = self.hosts.remove(host).is_some();
        if held {
            tracing::info!(?host, "disconnected from the host");
            self.on_host_closed(host, window, cx);
            self.reconnect_duplicates_of(host, window, cx);
        }
        held
    }

    /// `host`'s connection closed or the window let it go: its agents,
    /// gate state, daemon settings, daemon id, fetches, the Fetch file… dialog fetching
    /// from it and remote access status go with it, a remote host's spawns and duplicates in flight end with their
    /// spawning toasts, and its Settings agent pages go, the Settings host
    /// selector returning to This PC when it showed `host`. Once the window holds no connection to it, a Pair
    /// armed for it is forgotten and its pairing dialog closes. The hosts
    /// dropped as its duplicates stay dropped: they are freed only once its
    /// connection ends ([`Self::release_duplicates_if_ended`]) or the
    /// window lets it go.
    pub(crate) fn on_host_closed(
        &mut self,
        host: &HostKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.lists_since_welcome.remove(host);
        self.drop_host_toasts(host, cx);
        self.perf.clear(&session_view_key(host));
        self.costs_host_closed(host);
        self.forget_gate_state(host);
        // This PC's next tab list is its next connection's: until then its
        // layout is the old one's.
        if *host == HostKey::Local {
            self.pane_forgets.tabs_in = false;
        }
        self.forget_agents(host);
        self.forget_daemon_settings(host);
        self.forget_daemon_id(host);
        self.end_fetches_on_disconnect(host, window, cx);
        self.close_diff_tabs_of(host, cx);
        self.close_fetch_dialog_of(host, window, cx);
        self.close_host_rebind_of(host, window, cx);
        // This PC's chooser stays under the connecting overlay until its
        // next `Welcome`; a remote host's preset wizard ends with its
        // connection.
        if *host != HostKey::Local {
            self.close_preset_wizard_of(host, window, cx);
        }
        self.set_remote_status(host, None, cx);
        // A remote host's spawns and duplicates in flight end with its
        // connection; This PC's end with its reset.
        if *host != HostKey::Local {
            self.drop_pending_of(host, window, cx);
        }
        if self.hosts.get(host).is_none() {
            self.forget_device_pairing(host, window, cx);
        }
        self.settings_host_closed(host, window, cx);
    }

    /// `host`'s connection reported `state`: once a remote host's has ended
    /// (closed, refused or stopped) its duplicates are freed and dialled
    /// again; while it is still on its way, its own retry included, they
    /// stay dropped. This PC's duplicates stay dropped whatever its state.
    pub(crate) fn release_duplicates_if_ended(
        &mut self,
        host: &HostKey,
        state: &State,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *host != HostKey::Local
            && !matches!(state, State::Init | State::Connecting | State::Open { .. })
        {
            self.reconnect_duplicates_of(host, window, cx);
        }
    }

    /// `owner` no longer holds its daemon: every host dropped as its
    /// duplicate is freed, and each still saved and switched on is dialled
    /// again, taking the daemon if it says `Welcome` first.
    fn reconnect_duplicates_of(
        &mut self,
        owner: &HostKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let freed: Vec<HostKey> = self
            .duplicate_of
            .iter()
            .filter(|(_, held_by)| *held_by == owner)
            .map(|(duplicate, _)| duplicate.clone())
            .collect();
        for duplicate in freed {
            self.duplicate_of.remove(&duplicate);
            if let Some(target) = self.enabled_saved_target(&duplicate) {
                tracing::info!(
                    ?duplicate,
                    ?owner,
                    "the daemon's first connection is gone; dialling its duplicate again"
                );
                self.connect_host(target, window, cx);
            }
        }
    }

    /// The target of saved host `host` while its switch is on.
    fn enabled_saved_target(&self, host: &HostKey) -> Option<Target> {
        self.sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .filter(|saved| saved.enabled)
            .filter_map(|saved| saved.target().ok())
            .find(|target| HostKey::of(target) == *host)
    }

    /// `host`'s connection closed: the daemon id it last named no longer
    /// holds that daemon for it.
    pub(crate) fn forget_daemon_id(&mut self, host: &HostKey) {
        if let Some(entry) = self.hosts.get_mut(host) {
            entry.daemon_id = None;
        }
    }

    /// Records the daemon id `host` named, in its `Welcome` or on its way to
    /// "not approved", and, when another held host whose connection is open
    /// already named it, drops the duplicate connection with its slice,
    /// records which host it duplicates and moves the duplicate's panes to
    /// the owner. The lower [`Self::rank`] owns, This PC always; `host` is
    /// the duplicate while its own connection is not open. A `host` that
    /// takes the daemon from its holder takes the holder's duplicates too, and
    /// a dropped `host`'s duplicates pass to the holder, so none is dialled
    /// again. Returns whether `host` itself was dropped.
    pub(crate) fn drop_if_duplicate(
        &mut self,
        host: &HostKey,
        daemon_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(entry) = self.hosts.get_mut(host) {
            entry.daemon_id = daemon_id.map(str::to_owned);
        }
        let Some(id) = daemon_id else {
            return false;
        };
        self.daemon_of.insert(host.clone(), id.to_owned());
        let Some(holder) = self.open_holder_of(id, host) else {
            return false;
        };
        let host_open = self.conn_of(host).is_some_and(Connection::is_open);
        let host_owns =
            *host == HostKey::Local || (host_open && self.rank(host) < self.rank(&holder));
        let (duplicate, owner) = if host_owns {
            (holder, host.clone())
        } else {
            (host.clone(), holder)
        };
        // The duplicate's own duplicates pass to the owner before it goes,
        // so dropping it dials none of them again.
        for held_by in self.duplicate_of.values_mut() {
            if *held_by == duplicate {
                held_by.clone_from(&owner);
            }
        }
        // An owner once dropped as the duplicate's own duplicate would now
        // name itself.
        if self.duplicate_of.get(&owner) == Some(&owner) {
            self.duplicate_of.remove(&owner);
        }
        tracing::info!(
            ?owner,
            ?duplicate,
            "two connections reach one daemon; keeping the first by saved order"
        );
        self.disconnect_host(&duplicate, window, cx);
        self.clear_remote_slice(&duplicate, window, cx);
        let dropped_self = duplicate == *host;
        self.duplicate_of.insert(duplicate, owner);
        self.rehost_stranded_panes();
        self.follow_rehosted_session_popouts(cx);
        dropped_self
    }

    /// The held host other than `except` whose connection is open and whose
    /// daemon named itself `id`.
    fn open_holder_of(&self, id: &str, except: &HostKey) -> Option<HostKey> {
        self.hosts.keys().into_iter().find(|other| {
            other != except
                && self.hosts.get(other).is_some_and(|entry| {
                    entry.conn.is_open() && entry.daemon_id.as_deref() == Some(id)
                })
        })
    }

    /// Which of two keys reaching one daemon owns it: the lower rank. This
    /// PC first, then a saved host by its place in the saved list, switched
    /// on or off, then any other key; ties by the key's text.
    pub(crate) fn rank(&self, host: &HostKey) -> (usize, String) {
        let saved: Vec<HostKey> = self
            .sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .filter_map(|saved| saved.target().ok())
            .map(|target| HostKey::of(&target))
            .collect();
        host_rank(&saved, host)
    }

    /// `host`'s connection; `None` when the window has none to it.
    pub(crate) fn conn_of(&self, host: &HostKey) -> Option<&Connection> {
        self.hosts.get(host).map(|entry| &entry.conn)
    }

    /// Whether `host`'s sidebar rows draw dimmed: a remote host's while
    /// its connection is not open, or the window holds none.
    #[must_use]
    pub fn host_dimmed(&self, host: &HostKey) -> bool {
        content_dimmed(host, self.conn_of(host))
    }

    /// Whether the sidebar container keyed `key` draws dimmed, by its host.
    #[must_use]
    pub fn container_dimmed(&self, key: &str) -> bool {
        self.host_dimmed(&self.host_of_container(key))
    }

    /// Whether session `id`'s sidebar row draws dimmed, by its host.
    #[must_use]
    pub fn session_dimmed(&self, id: &str) -> bool {
        self.host_dimmed(&self.host_of_session(id))
    }

    /// The saved hosts whose switch is on, by host key, in saved order.
    fn enabled_saved_hosts(&self) -> Vec<HostKey> {
        self.sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .filter(|host| host.enabled)
            .filter_map(|host| host.target().ok())
            .map(|target| HostKey::of(&target))
            .collect()
    }

    /// Whether `host` is one of the saved hosts, switched on or off.
    fn is_saved_host(&self, host: &HostKey) -> bool {
        self.sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .filter_map(|saved| saved.target().ok())
            .any(|target| HostKey::of(&target) == *host)
    }

    /// The footer's `{n}/{m} hosts online` text; `None` with no enabled
    /// saved host.
    pub(crate) fn hosts_online(&self) -> Option<String> {
        let enabled: Vec<Option<&Connection>> = self
            .enabled_saved_hosts()
            .iter()
            .map(|host| self.conn_of(host))
            .collect();
        crate::footer::hosts_online(self.conn(), &enabled)
    }

    /// What the daemon on `host` can do for this client, by the target the
    /// window's connection to it holds; a remote host the window holds no
    /// connection to still has a remote host's.
    pub(crate) fn capabilities_of(&self, host: &HostKey) -> Capabilities {
        match host {
            HostKey::Local => Capabilities::for_target(self.conn().target()),
            HostKey::Remote(_) => self
                .conn_of(host)
                .map_or_else(Capabilities::remote, |conn| {
                    Capabilities::for_target(conn.target())
                }),
        }
    }

    /// The hosts a spawn can go to now: This PC on the desktop (a phone has
    /// none), then each remote host whose connection is open (so online and
    /// approved) and that is not another host's duplicate.
    pub(crate) fn connected_hosts(&self) -> Vec<HostKey> {
        self.held_hosts()
            .into_iter()
            .filter(|host| {
                if *host == HostKey::Local {
                    return self.shape == RootShape::Desktop;
                }
                !self.is_remote_offline(host) && self.duplicate_of(host).is_none()
            })
            .collect()
    }

    /// The host of the active tab's focused pane; This PC with no tab or
    /// no focused pane.
    pub(crate) fn focused_host(&self) -> HostKey {
        self.tabs.active_tab().map_or(HostKey::Local, |tab| {
            self.tabs
                .focused_pane(&tab.id)
                .map_or(HostKey::Local, |pane| self.tabs.pane_host(&tab.id, &pane))
        })
    }

    /// `host`'s short name, as its connection's target gives it, else as
    /// the sidebar labels the host.
    pub(crate) fn host_name(&self, host: &HostKey) -> String {
        self.conn_of(host)
            .and_then(|conn| conn.target().short_name())
            .map_or_else(|| crate::sidebar::host_label(host), str::to_owned)
    }

    /// What the host of the focused pane's session lets this client do;
    /// This PC's with no pane focused.
    pub(crate) fn focused_capabilities(&self) -> Capabilities {
        let host = self
            .focused_session()
            .map_or(HostKey::Local, |id| self.host_of_session(&id));
        self.capabilities_of(&host)
    }

    /// This PC's daemon settings, which the Settings modal shows and edits.
    pub(crate) fn mirrors(&self) -> &HostMirrors {
        &self.hosts.local().mirrors
    }

    /// This PC's daemon settings, to update.
    pub(crate) fn mirrors_mut(&mut self) -> &mut HostMirrors {
        &mut self.hosts.local_mut().mirrors
    }

    /// `host`'s daemon settings; `None` when the window has no connection
    /// to it.
    pub(crate) fn mirrors_of(&self, host: &HostKey) -> Option<&HostMirrors> {
        self.hosts.get(host).map(|entry| &entry.mirrors)
    }

    /// The daemon settings of the host whose agent pages Settings shows;
    /// This PC's once the window holds no connection to that host.
    pub(crate) fn settings_mirrors(&self) -> &HostMirrors {
        self.mirrors_of(self.settings_host())
            .unwrap_or_else(|| self.mirrors())
    }

    /// `host`'s daemon settings, to update; `None` when the window has no
    /// connection to it.
    pub(crate) fn mirrors_of_mut(&mut self, host: &HostKey) -> Option<&mut HostMirrors> {
        self.hosts.get_mut(host).map(|entry| &mut entry.mirrors)
    }

    /// Forgets `host`'s daemon's keep-awake state, launch commands, its
    /// agents' user-hooks states and the user-hooks Sets still waiting on an
    /// answer, and its default shell, as a disconnect does.
    pub(crate) fn forget_daemon_settings(&mut self, host: &HostKey) {
        if let Some(mirrors) = self.mirrors_of_mut(host) {
            mirrors.keep_awake = None;
            mirrors.subagent_listing = None;
            mirrors.agent_commands = None;
            mirrors.agent_user_hooks.clear();
            mirrors.agent_user_hooks_pending.clear();
            mirrors.shell = crate::shell_choice::HostShell::default();
        }
    }

    /// Opens a connection to `target`'s host beside the ones the window
    /// holds and handles its events from then on. This PC's connection is
    /// the desktop window's first and a phone has none, so a `target` on
    /// This PC, or a host the window already holds, opens nothing.
    pub fn connect_host(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let HostKey::Remote(name) = HostKey::of(&target) else {
            tracing::warn!(
                "connect_host: This PC is the window's first connection; opened nothing"
            );
            return;
        };
        if self.hosts.get(&HostKey::Remote(name.clone())).is_some() {
            tracing::info!("connect_host: the window already holds host {name}");
            return;
        }
        let (tx, events) = (self.open_host)(&target);
        self.duplicate_of.remove(&HostKey::Remote(name.clone()));
        self.forgotten_rehost.remove(&HostKey::Remote(name.clone()));
        if let Some(generation) = self.hosts.insert(name.clone(), HostConn::new(tx, target)) {
            Self::forward_net_events(HostKey::Remote(name), generation, events, window, cx);
        }
    }

    /// Whether `generation` is that of the connection the window holds to
    /// `host`: an event from any other was sent by a connection since
    /// replaced or let go.
    pub(crate) fn is_current_connection(&self, host: &HostKey, generation: u64) -> bool {
        self.hosts.is_current(host, generation)
    }

    /// Opens a connection to each enabled saved host, in saved order, beside
    /// This PC's.
    pub(crate) fn connect_saved_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved: Vec<SavedHost> = self
            .sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .filter(|host| host.enabled)
            .cloned()
            .collect();
        for host in saved {
            match host.target() {
                Ok(target) => self.connect_host(target, window, cx),
                Err(err) => {
                    tracing::warn!(host = %host.name, "the saved host is not valid ({err}); not connected");
                }
            }
        }
    }

    /// Redials the saved hosts a phone's return to the foreground finds
    /// dropped: each enabled saved host in saved order whose held connection
    /// closed or failed restarts now, skipping the reconnect backoff, and
    /// each enabled host the window holds no connection to is connected
    /// anew.
    pub(crate) fn redial_saved_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved: Vec<SavedHost> = self.sidebar.ui_state().saved_hosts.clone();
        let redials = {
            let mut facts = Vec::new();
            for host in &saved {
                match host.target() {
                    Ok(target) => {
                        let key = HostKey::of(&target);
                        facts.push(SavedHostNow {
                            enabled: host.enabled,
                            state: self.conn_of(&key).map(Connection::state),
                            duplicate: self.duplicate_of(&key).is_some(),
                            target,
                        });
                    }
                    Err(err) => {
                        tracing::warn!(
                            host = %host.name,
                            "the saved host is not valid ({err}); not redialled"
                        );
                    }
                }
            }
            on_visibility(true, &facts)
        };
        for redial in redials {
            match redial {
                Redial::Restart(key) => {
                    tracing::info!(host = ?key, "phone back in the foreground: redialling");
                    self.command_to(&key, NetCommand::Restart);
                }
                Redial::Connect(target) => self.connect_host(target, window, cx),
            }
        }
    }

    /// Saves `target`'s host switched on and connects it: the desktop
    /// picker's Add and the phone's add form. The target dialled is the one
    /// rebuilt from the saved record, so a host saved with a trusted host
    /// key is dialled with it. A host the window holds on another port,
    /// remote command or host key is dialled again on the new one.
    pub fn add_saved_host(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = SavedHost::from_target(&target) else {
            return;
        };
        let mut saved = ConnectionPicker::new(self.sidebar.ui_state().saved_hosts.clone());
        saved.remember(host);
        saved.set_enabled(&target, true);
        self.sidebar.set_saved_hosts(saved.saved().to_vec());
        self.save_ui();
        let dialled = match saved
            .saved()
            .iter()
            .find(|record| record.is_for(&target))
            .map(SavedHost::target)
        {
            Some(Ok(rebuilt)) => rebuilt,
            Some(Err(err)) => {
                tracing::warn!(
                    ?target,
                    "the saved host could not be rebuilt ({err}); connecting it as typed"
                );
                target
            }
            None => target,
        };
        let key = HostKey::of(&dialled);
        if self
            .conn_of(&key)
            .is_some_and(|conn| *conn.target() != dialled)
        {
            self.disconnect_host(&key, window, cx);
        }
        self.connect_host(dialled, window, cx);
        cx.notify();
    }

    /// The host key `key`'s held connection offered and the user has not
    /// trusted yet, as its `SHA256` fingerprint.
    #[must_use]
    pub fn unverified_fingerprint(&self, key: &HostKey) -> Option<&str> {
        self.hosts
            .get(key)
            .and_then(|conn| conn.unverified_fingerprint.as_deref())
    }

    /// Records the host key `key`'s held connection offered, for the user
    /// to answer for; `None` clears it.
    pub(crate) fn set_unverified_fingerprint(
        &mut self,
        key: &HostKey,
        fingerprint: Option<String>,
    ) {
        if let Some(conn) = self.hosts.get_mut(key) {
            conn.unverified_fingerprint = fingerprint;
        }
    }

    /// Trusts the host key `key`'s held connection offered: the host is
    /// saved with it and dialled again with it, which refuses any other key.
    /// Nothing happens when no key is pending.
    pub fn trust_host_key(&mut self, key: &HostKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fingerprint) = self.unverified_fingerprint(key).map(str::to_owned) else {
            tracing::debug!(?key, "trust_host_key: no unverified host key is pending");
            return;
        };
        let Some(target) = self.conn_of(key).map(|conn| conn.target().clone()) else {
            tracing::debug!(?key, "trust_host_key: the window holds no connection to it");
            return;
        };
        self.add_saved_host(target.with_host_fingerprint(Some(fingerprint)), window, cx);
    }

    /// The user declined the host key `key`'s held connection offered:
    /// nothing is saved, and the host is left as it was.
    pub fn cancel_host_key(&mut self, key: &HostKey, cx: &mut Context<Self>) {
        self.set_unverified_fingerprint(key, None);
        cx.notify();
    }

    /// The handshake of the daemon the window shows, once it reported one.
    pub(crate) fn handshake(&self) -> Option<&HandshakeInfo> {
        self.hosts.local().handshake.as_ref()
    }

    /// `host`'s network thread reported its connection's state.
    pub(crate) fn set_conn(&mut self, host: &HostKey, conn: Connection) {
        self.hosts.set_accepting(host, conn.is_open());
        if let Some(entry) = self.hosts.get_mut(host) {
            entry.conn = conn;
        }
    }

    /// `host`'s network thread reported its daemon's handshake.
    pub(crate) fn set_handshake(&mut self, host: &HostKey, info: HandshakeInfo) {
        if let Some(entry) = self.hosts.get_mut(host) {
            entry.handshake = Some(info);
        }
    }

    /// Drops `host`'s handshake: its daemon is going or another one answers.
    pub(crate) fn clear_handshake(&mut self, host: &HostKey) {
        if let Some(entry) = self.hosts.get_mut(host) {
            entry.handshake = None;
        }
    }

    /// Sends `command` to `host`'s network thread; with no connection to
    /// `host` it is logged and dropped.
    pub(crate) fn command_to(&self, host: &HostKey, command: NetCommand) {
        let Some(entry) = self.hosts.get(host) else {
            tracing::warn!(
                "no connection for host {host:?}; dropped {}",
                command_name(&command)
            );
            return;
        };
        // Fails only once the network thread has exited, which it does only
        // after this view drops its sender.
        let _ = entry.tx.unbounded_send(command);
    }

    /// Sends `msg` to `host`'s daemon; with no connection to `host` it is
    /// logged and dropped.
    pub(crate) fn send_to(&self, host: &HostKey, msg: ClientMessage) {
        self.command_to(host, NetCommand::Send(Box::new(msg)));
    }

    /// The host that lists session `id`; This PC for a session no host
    /// lists.
    pub(crate) fn host_of_session(&self, id: &str) -> HostKey {
        self.sidebar
            .find_session(id)
            .map_or(HostKey::Local, |(host, _)| host)
    }

    /// The host that registered repo `id`; This PC for a repo no host
    /// lists.
    pub(crate) fn host_of_repo(&self, id: &str) -> HostKey {
        self.sidebar
            .find_repo(id)
            .map_or(HostKey::Local, |(host, _)| host)
    }

    /// The host that registered workspace `id`; This PC for a workspace no
    /// host lists.
    pub(crate) fn host_of_workspace(&self, id: &str) -> HostKey {
        self.sidebar
            .find_workspace(id)
            .map_or(HostKey::Local, |(host, _)| host)
    }

    /// The host that owns container `id`: a sidebar container key resolves
    /// to the host its row was built from, so a DIR or SH container and a
    /// host whose key holds `::` resolve too; a repo or workspace id, bare
    /// or as a `repo:` or `ws:` key, resolves by the host that registered
    /// it. This PC for anything else.
    pub(crate) fn host_of_container(&self, id: &str) -> HostKey {
        if let Some(container) = self
            .sidebar
            .containers()
            .into_iter()
            .find(|container| container.key == id)
        {
            return container.host;
        }
        let id = id
            .strip_prefix("repo:")
            .or_else(|| id.strip_prefix("ws:"))
            .unwrap_or(id);
        match self.sidebar.find_repo(id) {
            Some((host, _)) => host,
            None => self.host_of_workspace(id),
        }
    }
}

impl RootView {
    /// The host that owns the repo or workspace a spawn `target` names;
    /// This PC for a standalone spawn.
    pub(crate) fn host_of_target(&self, target: &SpawnTarget) -> HostKey {
        match target {
            SpawnTarget::Single { repo_id, .. } => self.host_of_repo(repo_id),
            SpawnTarget::Workspace { workspace_id, .. } => self.host_of_workspace(workspace_id),
            SpawnTarget::Standalone { .. } => HostKey::Local,
        }
    }

    /// The host that owns the repo or workspace a preset `target` names.
    pub(crate) fn host_of_preset_target(&self, target: &PresetTarget) -> HostKey {
        match target {
            PresetTarget::Repo { repo_id } => self.host_of_repo(repo_id),
            PresetTarget::Workspace { workspace_id } => self.host_of_workspace(workspace_id),
        }
    }

    /// The host that owns the repo or workspace a branch-name suggestion's
    /// `target` names.
    pub(crate) fn host_of_suggest_target(&self, target: &SuggestTarget) -> HostKey {
        match target {
            SuggestTarget::Repo { repo_id, .. } => self.host_of_repo(repo_id),
            SuggestTarget::Workspace { workspace_id, .. } => self.host_of_workspace(workspace_id),
            SuggestTarget::Unknown => HostKey::Local,
        }
    }

    /// The host a spawn, preset or repo-read request built away from its
    /// call site goes to: the owner of the repo, workspace or spawn target
    /// it names, else This PC.
    pub(crate) fn host_of_request(&self, msg: &ClientMessage) -> HostKey {
        match msg {
            ClientMessage::SpawnSession(request) => self.host_of_target(&request.target),
            ClientMessage::PreviewSpawn { repo_id, .. }
            | ClientMessage::ListBranches { repo_id, .. }
            | ClientMessage::ListWorktrees { repo_id, .. }
            | ClientMessage::FetchRepo { repo_id, .. }
            | ClientMessage::SetRepoWorktreeDefault { repo_id, .. }
            | ClientMessage::ListCommits { repo_id, .. }
            | ClientMessage::GetCommit { repo_id, .. }
            | ClientMessage::GetRemoteUrl { repo_id, .. } => self.host_of_repo(repo_id),
            ClientMessage::PreviewWorkspaceSpawn { workspace_id, .. }
            | ClientMessage::SetWorkspaceWorktreeDefault { workspace_id, .. } => {
                self.host_of_workspace(workspace_id)
            }
            ClientMessage::ListPresets { target, .. }
            | ClientMessage::LaunchPreset { target, .. }
            | ClientMessage::PreviewPreset { target, .. }
            | ClientMessage::ResolvePresetScripts { target, .. } => {
                self.host_of_preset_target(target)
            }
            ClientMessage::SuggestBranchName { target, .. } => self.host_of_suggest_target(target),
            _ => HostKey::Local,
        }
    }
}

/// The forgets and rebinds of remote hosts' panes sent to This PC on its
/// current connection, and the host forgets waiting for it to come back.
#[derive(Default)]
pub(crate) struct PaneForgets {
    /// The sessions a forget of their panes went out for, kept while a pane
    /// still shows one.
    sessions: HashSet<SessionRef>,
    /// The rebinds that went out, each a session and the id of its
    /// successor, with the request that carried it, kept while a pane still
    /// shows that session and until This PC refuses the request.
    rebinds: HashMap<(SessionRef, String), String>,
    /// The rehosts that went out, each a session of the host its panes move
    /// from, with the request that carried it, kept while a pane still shows
    /// that session and until This PC refuses the request.
    rehosts: HashMap<SessionRef, String>,
    /// The sessions whose rehost This PC refused, kept while a pane still
    /// shows one: a refusal naming none but these waits for the next pass,
    /// so a daemon that keeps refusing is not asked in a tight loop.
    resent_after_refusal: HashSet<SessionRef>,
    /// The hosts a forget of every pane went out for, kept while a pane
    /// still names one.
    hosts: HashSet<HostKey>,
    /// The hosts forgotten while This PC was offline, in order, sent after
    /// its next tab list.
    queued: Vec<HostKey>,
    /// Whether This PC's tab list has arrived on its current connection;
    /// cleared when that connection closes and on its next `Welcome`.
    tabs_in: bool,
    /// Whether the current connection's sweep of unsaved hosts has run.
    swept: bool,
}

impl PaneForgets {
    /// This PC's new connection: what went out on the old one may be lost,
    /// so nothing counts as in flight; the queued host forgets stay.
    pub(crate) fn reset_connection(&mut self) {
        self.sessions.clear();
        self.rebinds.clear();
        self.rehosts.clear();
        self.resent_after_refusal.clear();
        self.hosts.clear();
        self.tabs_in = false;
        self.swept = false;
    }

    /// This PC refused `request_id`: its rebinds no longer count as in
    /// flight, so the next prune asks again.
    pub(crate) fn rebind_refused(&mut self, request_id: &str) {
        self.rebinds.retain(|_, sent_as| sent_as != request_id);
    }

    /// This PC refused `request_id`: its rehosts no longer count as in
    /// flight, so the next pass asks again. Returns whether to ask again at
    /// once: yes when any of its sessions is refused for the first time,
    /// each then marked; a request whose sessions were all refused before
    /// waits for the next pass.
    pub(crate) fn rehost_refused(&mut self, request_id: &str) -> bool {
        let refused: Vec<SessionRef> = self
            .rehosts
            .iter()
            .filter(|(_, sent_as)| *sent_as == request_id)
            .map(|(session, _)| session.clone())
            .collect();
        if refused.is_empty() {
            return false;
        }
        self.rehosts.retain(|_, sent_as| sent_as != request_id);
        let mut first = false;
        for session in refused {
            first |= self.resent_after_refusal.insert(session);
        }
        first
    }

    /// Whether a rehost of a pane of `host` is on its way to This PC.
    fn rehost_in_flight(&self, host: &HostKey) -> bool {
        self.rehosts.keys().any(|session| session.host == *host)
    }
}

/// Records in `forgotten`, each forgotten host's rehost target, that
/// `host` was forgotten in favour of `target`, or of `target`'s own target
/// when `target` was forgotten too: every host forgotten in favour of
/// `host` now moves there as well, and no host is recorded as moving to
/// itself.
fn record_forgotten_rehost(
    forgotten: &mut HashMap<HostKey, HostKey>,
    host: HostKey,
    target: HostKey,
) {
    // Every entry points at a host not itself forgotten, so one lookup
    // resolves `target`.
    let target = forgotten.get(&target).cloned().unwrap_or(target);
    for to in forgotten.values_mut() {
        if *to == host {
            to.clone_from(&target);
        }
    }
    forgotten.retain(|from, to| from != to);
    if host != target {
        forgotten.insert(host, target);
    }
}

/// `host`'s rank among keys reaching one daemon, `saved` being the saved
/// hosts' keys in saved order: This PC `0`, a saved host its place plus
/// one, any other key `usize::MAX`; then the key's text.
fn host_rank(saved: &[HostKey], host: &HostKey) -> (usize, String) {
    let place = match host {
        HostKey::Local => 0,
        HostKey::Remote(_) => saved
            .iter()
            .position(|key| key == host)
            .map_or(usize::MAX, |index| index + 1),
    };
    (place, host.wire().unwrap_or_default().to_owned())
}

impl RootView {
    /// This PC's tab list arrived: the host forgets queued while it was
    /// offline go out, the panes of hosts with a rehost target move, then,
    /// once per connection, each host a pane names that is no longer saved,
    /// has no rehost target and no rehost in flight has every pane
    /// forgotten.
    pub(crate) fn after_this_pc_tabs(&mut self) {
        self.pane_forgets.tabs_in = true;
        for host in std::mem::take(&mut self.pane_forgets.queued) {
            self.send_host_forget(host);
        }
        self.rehost_stranded_panes();
        if std::mem::replace(&mut self.pane_forgets.swept, true) {
            return;
        }
        let mut stale: Vec<HostKey> = Vec::new();
        for binding in self.tabs.bindings() {
            let host = binding.host;
            if host != HostKey::Local
                && !self.is_saved_host(&host)
                && !self.pane_forgets.hosts.contains(&host)
                && !stale.contains(&host)
                && self.rehost_target(&host).is_none()
                && !self.pane_forgets.rehost_in_flight(&host)
            {
                stale.push(host);
            }
        }
        for host in stale {
            self.send_host_forget(host);
        }
    }

    /// Forget in Connections on remote host `host`, once the window let it
    /// go: with a rehost target its panes move there, and the daemon it
    /// reached and the host it duplicated are forgotten; with none, every
    /// pane of it on This PC is forgotten ([`Self::forget_host_panes`]).
    pub(crate) fn forget_or_rehost_host_panes(&mut self, host: HostKey) {
        let Some(target) = self.rehost_target(&host) else {
            self.forget_host_panes(host);
            return;
        };
        tracing::info!(
            ?host,
            ?target,
            "the forgotten host's panes move to the host that reaches its daemon"
        );
        record_forgotten_rehost(&mut self.forgotten_rehost, host.clone(), target);
        self.rehost_stranded_panes();
        self.duplicate_of.remove(&host);
        self.daemon_of.remove(&host);
    }

    /// Where the panes of `host` move: nowhere for This PC or a host the
    /// window holds. Else the host it was forgotten in favour of (a host
    /// forgotten in favour of one later forgotten in turn follows it to
    /// that one's target, [`record_forgotten_rehost`]), else the held host
    /// whose open connection reaches the daemon `host` last reached, else
    /// the lowest-ranked of This PC and the saved, switched-on hosts known
    /// to reach that daemon.
    pub(crate) fn rehost_target(&self, host: &HostKey) -> Option<HostKey> {
        if *host == HostKey::Local || self.hosts.get(host).is_some() {
            return None;
        }
        if let Some(target) = self.forgotten_rehost.get(host) {
            return Some(target.clone());
        }
        let id = self.daemon_of.get(host)?;
        if let Some(holder) = self.open_holder_of(id, host) {
            return Some(holder);
        }
        std::iter::once(HostKey::Local)
            .chain(self.enabled_saved_hosts())
            .filter(|key| key != host && self.daemon_of.get(key) == Some(id))
            .min_by_key(|key| self.rank(key))
    }

    /// Asks This PC to move each pane of a host the window does not hold
    /// to that host's rehost target, one message per host, once the target
    /// has listed its sessions since its `Welcome`: only panes whose session
    /// the target lists move, and a session whose rehost is in flight is not
    /// asked again. Nothing moves until This PC is open with its tab list
    /// in.
    pub(crate) fn rehost_stranded_panes(&mut self) {
        if !self.pane_forgets.tabs_in || !self.conn().is_open() {
            return;
        }
        let bindings = self.tabs.bindings();
        self.pane_forgets
            .rehosts
            .retain(|session, _| bindings.iter().any(|binding| binding.shows(session)));
        self.pane_forgets
            .resent_after_refusal
            .retain(|session| bindings.iter().any(|binding| binding.shows(session)));
        self.forgotten_rehost
            .retain(|host, _| bindings.iter().any(|binding| binding.host == *host));
        let mut hosts: Vec<HostKey> = Vec::new();
        for binding in &bindings {
            if binding.host != HostKey::Local && !hosts.contains(&binding.host) {
                hosts.push(binding.host.clone());
            }
        }
        for host in hosts {
            if let Some(target) = self.rehost_target(&host) {
                self.send_rehost(&host, &target, &bindings);
            }
        }
    }

    /// Asks This PC to move the panes of `host` in `bindings` whose session
    /// `target` lists to `target`, ids sorted, unless their rehost is in
    /// flight; nothing until `target` has listed since its `Welcome`.
    fn send_rehost(&mut self, host: &HostKey, target: &HostKey, bindings: &[PaneBinding]) {
        let Some(from) = host.wire().map(str::to_owned) else {
            return;
        };
        if !self.listed_since_welcome(target) {
            return;
        }
        let listed = self.sidebar.sessions_of(target);
        let mut ids: Vec<String> = bindings
            .iter()
            .filter(|binding| binding.host == *host)
            .filter_map(|binding| binding.session_id.clone())
            .filter(|id| listed.iter().any(|session| session.id == *id))
            .filter(|id| {
                !self
                    .pane_forgets
                    .rehosts
                    .contains_key(&SessionRef::new(host.clone(), id.clone()))
            })
            .collect();
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            return;
        }
        let request_id = crate::new_request_id();
        for id in &ids {
            self.pane_forgets.rehosts.insert(
                SessionRef::new(host.clone(), id.clone()),
                request_id.clone(),
            );
        }
        tracing::info!(
            ?host,
            ?target,
            ?ids,
            "moving the panes of a host the window let go to the host that reaches its daemon"
        );
        if self.sidebar.move_session_views(host, target, &ids) {
            self.save_ui();
        }
        self.send_to(
            &HostKey::Local,
            ClientMessage::RehostPanes {
                from,
                to: target.wire().map(str::to_owned),
                session_ids: ids,
                request_id: Some(request_id),
            },
        );
    }

    /// Forget in Connections on remote host `host`: every pane of it on
    /// This PC is forgotten, now, or after This PC's next tab list while
    /// This PC is offline.
    pub(crate) fn forget_host_panes(&mut self, host: HostKey) {
        if self.conn().is_open() {
            self.send_host_forget(host);
        } else if !self.pane_forgets.queued.contains(&host) {
            self.pane_forgets.queued.push(host);
        }
    }

    /// Asks This PC to forget every pane of `host`, which then counts as in
    /// flight.
    fn send_host_forget(&mut self, host: HostKey) {
        let Some(wire) = host.wire().map(str::to_owned) else {
            return;
        };
        tracing::info!(?host, "forgetting every pane of the host on This PC");
        self.send_to(
            &HostKey::Local,
            ClientMessage::ForgetHostSessions {
                host: wire,
                session_ids: Vec::new(),
                all: true,
                request_id: None,
            },
        );
        self.pane_forgets.hosts.insert(host);
    }

    /// Asks This PC to show each pane's successor in place of a resumed
    /// session, then to forget each pane whose remote session its host's
    /// fresh list no longer names and has no successor for, one message of
    /// each per host, ids sorted; a session or host whose forget is in
    /// flight, or a rebind in flight, is not asked again.
    /// Nothing is pruned until This PC is open with its tab list in, and
    /// until that list is in on its current connection no forget in flight
    /// is let go against the old layout.
    pub(crate) fn prune_remote_panes(&mut self) {
        if !self.pane_forgets.tabs_in {
            return;
        }
        let bindings = self.tabs.bindings();
        self.pane_forgets
            .sessions
            .retain(|session| bindings.iter().any(|binding| binding.shows(session)));
        self.pane_forgets
            .rebinds
            .retain(|(session, _), _| bindings.iter().any(|binding| binding.shows(session)));
        self.pane_forgets
            .hosts
            .retain(|host| bindings.iter().any(|binding| binding.host == *host));
        if !self.conn().is_open() {
            return;
        }
        for host in self.held_hosts() {
            if !self.prunable(&host) {
                continue;
            }
            self.send_rebinds(&host, &bindings);
            let missing = self.missing_sessions(&host, &bindings);
            let Some(wire) = host
                .wire()
                .map(str::to_owned)
                .filter(|_| !missing.is_empty())
            else {
                continue;
            };
            tracing::info!(
                ?host,
                ?missing,
                "forgetting the panes of sessions the host no longer lists"
            );
            for id in &missing {
                self.pane_forgets
                    .sessions
                    .insert(SessionRef::new(host.clone(), id.clone()));
            }
            self.send_to(
                &HostKey::Local,
                ClientMessage::ForgetHostSessions {
                    host: wire,
                    session_ids: missing,
                    all: false,
                    request_id: None,
                },
            );
        }
    }

    /// Asks This PC to show the successor of each session of `host` a pane
    /// in `bindings` shows, old ids sorted, unless that rebind is in flight.
    fn send_rebinds(&mut self, host: &HostKey, bindings: &[PaneBinding]) {
        let Some(wire) = host.wire().map(str::to_owned) else {
            return;
        };
        let mut shown: Vec<String> = bindings
            .iter()
            .filter(|binding| binding.host == *host)
            .filter_map(|binding| binding.session_id.clone())
            .collect();
        shown.sort();
        shown.dedup();
        let request_id = crate::new_request_id();
        let mut rebinds = Vec::new();
        for old_id in shown {
            let Some(new_id) = self.successor_of(host, &old_id).map(|s| s.id.clone()) else {
                continue;
            };
            let pair = (
                SessionRef::new(host.clone(), old_id.clone()),
                new_id.clone(),
            );
            if let hash_map::Entry::Vacant(slot) = self.pane_forgets.rebinds.entry(pair) {
                slot.insert(request_id.clone());
                rebinds.push(HostRebind { old_id, new_id });
            }
        }
        if rebinds.is_empty() {
            return;
        }
        tracing::info!(
            ?host,
            ?rebinds,
            "showing resumed sessions' successors in their panes"
        );
        self.send_to(
            &HostKey::Local,
            ClientMessage::RebindHostSessions {
                host: wire,
                rebinds,
                request_id: Some(request_id),
            },
        );
    }

    /// The session of `host` that replaced `id`, the newest start and then
    /// the larger id among several.
    pub(crate) fn successor_of(&self, host: &HostKey, id: &str) -> Option<&SessionSnapshot> {
        self.sidebar
            .sessions_of(host)
            .iter()
            .filter(|session| session.resumed_from.iter().any(|old| old == id))
            .max_by(|a, b| (a.started_at, &a.id).cmp(&(b.started_at, &b.id)))
    }

    /// Whether a forget of `session`'s panes, or of every pane of its host,
    /// is on its way to This PC.
    pub(crate) fn forget_in_flight(&self, session: &SessionRef) -> bool {
        self.pane_forgets.sessions.contains(session)
            || self.pane_forgets.hosts.contains(&session.host)
    }

    /// Whether `host`'s panes may be pruned: a remote host held, open, and
    /// listed since its latest `Welcome`, with no forget of all its panes
    /// in flight.
    fn prunable(&self, host: &HostKey) -> bool {
        *host != HostKey::Local
            && self.conn_of(host).is_some_and(Connection::is_open)
            && self.listed_since_welcome(host)
            && !self.pane_forgets.hosts.contains(host)
    }

    /// The ids, sorted, of `host`'s sessions a pane in `bindings` shows
    /// that the host's list does not name and names no successor of, and
    /// whose forget is not in flight.
    fn missing_sessions(&self, host: &HostKey, bindings: &[PaneBinding]) -> Vec<String> {
        let listed = self.sidebar.sessions_of(host);
        let mut missing: Vec<String> = bindings
            .iter()
            .filter(|binding| binding.host == *host)
            .filter_map(|binding| binding.session_id.clone())
            .filter(|id| !listed.iter().any(|session| session.id == *id))
            .filter(|id| self.successor_of(host, id).is_none())
            .filter(|id| {
                !self
                    .pane_forgets
                    .sessions
                    .contains(&SessionRef::new(host.clone(), id.clone()))
            })
            .collect();
        missing.sort();
        missing.dedup();
        missing
    }
}

/// The status bar's CPU and RAM pills: which hosts are tracked, their
/// `WatchPerf` subscriptions and the samples they push.
impl RootView {
    /// One pill per tracked host whose daemon reports CPU and RAM, or
    /// whose connection is not open, by host key: This PC first, then the
    /// rest in the order they were tracked.
    #[must_use]
    pub fn perf_pills(&self) -> Vec<(String, crate::perf_pills::Pill)> {
        let mut keys = self.perf_tracked_keys();
        if let Some(at) = keys.iter().position(|key| key == LOCAL_HOST_KEY) {
            let local = keys.remove(at);
            keys.insert(0, local);
        }
        keys.into_iter()
            .filter_map(|key| {
                let host = if key == LOCAL_HOST_KEY {
                    HostKey::Local
                } else {
                    HostKey::Remote(key.clone())
                };
                let name = match host {
                    HostKey::Local => "This PC".to_owned(),
                    HostKey::Remote(_) => self.host_name(&host),
                };
                crate::perf_pills::pill(&name, &self.perf_state(&host, &key))
                    .map(|pill| (key, pill))
            })
            .collect()
    }

    /// Tracks `host`'s CPU and RAM, or stops tracking them, and saves the
    /// choice; an open connection whose daemon reports them is subscribed
    /// or unsubscribed now.
    pub fn toggle_perf_tracked(&mut self, host: &HostKey, cx: &mut Context<Self>) {
        let key = session_view_key(host);
        let keys = crate::perf_pills::toggled(&self.perf_tracked_keys(), &key);
        let on = keys.contains(&key);
        if self.sidebar.set_perf_tracked(keys) {
            self.save_ui();
        }
        if !on {
            self.perf.clear(&key);
        }
        if self.reports_perf(host) {
            self.send_to(host, ClientMessage::WatchPerf { on });
        }
        cx.notify();
    }

    /// Keeps a tracked host's `Perf` sample; another host's is ignored.
    pub(crate) fn on_perf_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cx: &mut Context<Self>,
    ) {
        let DaemonMessage::Perf { sample } = msg else {
            return;
        };
        let key = session_view_key(host);
        if !self.perf_tracked_keys().contains(&key) {
            return;
        }
        self.perf.set(&key, sample.machine.clone());
        cx.notify();
    }

    /// On `host`'s `Welcome`: its old sample goes, and a tracked host whose
    /// daemon reports CPU and RAM is subscribed, since a subscription ends
    /// with its connection.
    pub(crate) fn watch_perf_if_tracked(&mut self, host: &HostKey) {
        let key = session_view_key(host);
        self.perf.clear(&key);
        if self.perf_tracked_keys().contains(&key) && self.reports_perf(host) {
            self.send_to(host, ClientMessage::WatchPerf { on: true });
        }
    }

    /// The tracked hosts' keys, as saved, else This PC alone.
    fn perf_tracked_keys(&self) -> Vec<String> {
        crate::perf_pills::tracked_keys(self.sidebar.ui_state().perf_tracked.as_deref())
    }

    /// Whether `host`'s connection is open to a daemon that reports CPU and
    /// RAM.
    fn reports_perf(&self, host: &HostKey) -> bool {
        self.conn_of(host)
            .is_some_and(|conn| conn.supports(protocol::FEATURE_PERF_MONITOR))
    }

    /// Where tracked host `host`, keyed `key`, stands for its pill.
    fn perf_state(&self, host: &HostKey, key: &str) -> PerfHostState {
        match self.conn_of(host) {
            Some(conn) if conn.is_open() => {
                if !conn.supports(protocol::FEATURE_PERF_MONITOR) {
                    PerfHostState::Unsupported
                } else if let Some(sample) = self.perf.get(key) {
                    PerfHostState::Live(sample.clone())
                } else {
                    PerfHostState::Waiting
                }
            }
            _ => PerfHostState::Offline,
        }
    }
}

/// The command's name for a log line: a message's wire type, else the
/// command's own.
fn command_name(command: &NetCommand) -> String {
    let text = match command {
        NetCommand::Send(msg) => format!("{msg:?}"),
        other => format!("{other:?}"),
    };
    text.split([' ', '(', '{'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// Whether `host`'s rows draw dimmed, `conn` being the window's connection
/// to it: a remote host's do while that connection is not open, or when the
/// window holds none (switched off, or dropped as a duplicate). This PC's
/// never do.
pub(crate) fn content_dimmed(host: &HostKey, conn: Option<&Connection>) -> bool {
    *host != HostKey::Local && !conn.is_some_and(Connection::is_open)
}

#[cfg(test)]
mod tests {
    use futures::channel::mpsc::unbounded;

    use std::collections::HashMap;

    use super::{HostConn, Hosts, content_dimmed, host_rank, record_forgotten_rehost};
    use crate::connection::Connection;
    use crate::target::{HostKey, Target};

    const BOX: &str = "box.tail1234.ts.net";

    fn conn(target: Target) -> HostConn {
        HostConn::new(unbounded().0, target)
    }

    fn remote(key: &str) -> HostKey {
        HostKey::Remote(key.to_owned())
    }

    #[test]
    fn forgetting_a_rehost_target_passes_its_hosts_on() {
        let mut forgotten = HashMap::new();
        record_forgotten_rehost(&mut forgotten, remote("k"), remote("d"));
        record_forgotten_rehost(&mut forgotten, remote("d"), remote("e"));
        assert_eq!(
            forgotten,
            HashMap::from([(remote("k"), remote("e")), (remote("d"), remote("e"))]),
            "the host forgotten in favour of d now moves to d's target"
        );

        record_forgotten_rehost(&mut forgotten, remote("e"), remote("k"));
        assert_eq!(
            forgotten,
            HashMap::from([(remote("k"), remote("e")), (remote("d"), remote("e"))]),
            "k resolves back to e, and no host is recorded as moving to itself"
        );
        record_forgotten_rehost(&mut forgotten, remote("x"), remote("x"));
        assert!(!forgotten.contains_key(&remote("x")));
    }

    #[test]
    fn forgetting_onto_a_forgotten_host_records_its_target() {
        let mut forgotten = HashMap::new();
        record_forgotten_rehost(&mut forgotten, remote("d"), remote("e"));
        record_forgotten_rehost(&mut forgotten, remote("k"), remote("d"));
        assert_eq!(
            forgotten,
            HashMap::from([(remote("d"), remote("e")), (remote("k"), remote("e"))]),
            "k moves where d's panes went"
        );

        record_forgotten_rehost(&mut forgotten, remote("e"), remote("d"));
        assert_eq!(
            forgotten,
            HashMap::from([(remote("d"), remote("e")), (remote("k"), remote("e"))]),
            "a target forgotten in favour of e itself resolves back to e: no entry to itself"
        );
    }

    #[test]
    fn rank_puts_this_pc_first_then_saved_order_then_key_text() {
        let remote = |key: &str| HostKey::Remote(key.to_owned());
        let saved = [remote("ssh:me@devbox"), remote(BOX)];
        let mut keys = [
            remote("zeta"),
            remote(BOX),
            remote("alpha"),
            HostKey::Local,
            remote("ssh:me@devbox"),
        ];
        keys.sort_by_key(|key| host_rank(&saved, key));
        assert_eq!(
            keys,
            [
                HostKey::Local,
                remote("ssh:me@devbox"),
                remote(BOX),
                remote("alpha"),
                remote("zeta"),
            ],
            "This PC, then saved order, then unsaved keys by their text"
        );
        assert_eq!(host_rank(&saved, &HostKey::Local), (0, String::new()));
        assert_eq!(host_rank(&saved, &remote(BOX)), (2, BOX.to_owned()));
        assert_eq!(host_rank(&[], &remote(BOX)), (usize::MAX, BOX.to_owned()));
    }

    #[test]
    fn a_remote_hosts_content_dims_unless_its_connection_is_open() {
        let remote = HostKey::Remote(BOX.to_owned());
        let mut box_conn = Connection::for_target(Target::tailnet(BOX, None));
        assert!(content_dimmed(&remote, None), "no connection: dimmed");
        assert!(content_dimmed(&remote, Some(&box_conn)), "connecting");
        box_conn.on_connecting();
        box_conn.on_socket_open(8787);
        box_conn.on_welcome(23, Vec::new(), None);
        assert!(!content_dimmed(&remote, Some(&box_conn)), "open");
        let _ = box_conn.on_closed("dropped".to_owned());
        assert!(content_dimmed(&remote, Some(&box_conn)), "dropped");

        let local = Connection::new();
        assert!(
            !content_dimmed(&HostKey::Local, Some(&local)),
            "This PC's rows never dim, even while it connects"
        );
        assert!(!content_dimmed(&HostKey::Local, None));
    }

    #[test]
    fn removing_a_remote_host_drops_it_and_local_cannot_be_removed() {
        let mut hosts = Hosts::new(conn(Target::Local));
        let remote = HostKey::Remote(BOX.to_owned());
        assert!(
            hosts
                .insert(BOX.to_owned(), conn(Target::tailnet(BOX, None)))
                .is_some()
        );

        assert!(
            hosts.remove(&remote).is_some(),
            "the remote host is taken out"
        );
        assert_eq!(hosts.keys(), [HostKey::Local]);
        assert!(hosts.get(&remote).is_none());
        assert!(hosts.remove(&remote).is_none(), "nothing left to take");
        assert!(hosts.remove(&HostKey::Local).is_none(), "This PC stays");
        assert_eq!(hosts.keys(), [HostKey::Local]);
    }
}
