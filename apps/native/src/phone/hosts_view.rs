//! The phone's hosts screen: the first-run form that adds a tailnet host
//! by name and port, and once hosts are saved, one row per host with its
//! connection state and a Pair button for a host this phone is not paired
//! with. No tailnet scan runs on a phone: hosts are typed.

use std::collections::HashSet;
use std::mem::Discriminant;
use std::rc::Rc;

use gpui::{
    App, ClickEvent, Context, Div, Entity, Focusable as _, FontWeight, MouseButton, MouseDownEvent,
    Stateful, Subscription, Window, div, prelude::*, px,
};

use super::PhoneRoot;
use super::home_view::TOUCH_TARGET;
use super::pasteboard::PasteSpot;
use super::push::{NOTIFICATIONS_LABEL, SwitchView, switch_view};
use super::release_feed::ReleaseFeed;
use super::session_view::record_paste_bounds;
use super::settings::{Page, Settings, SubPage};
use crate::buttons::{ButtonKind, ButtonSize, Layer, button, button_look};
use crate::connection::{Connection, State};
use crate::connection_picker::{
    LiveState, RowFacts, RowHost, SavedHost, behind_newest, offers_client_update_from_phone,
    offers_pair, offers_update_to, typed_ssh_target, typed_target,
};
use crate::connection_picker_view::{BEHIND_LABEL, CLIENT_UPDATE_LABEL, UPDATE_HOST_LABEL, tag};
use crate::driver_id::DriverId as _;
use crate::target::{DEFAULT_TAILNET_PORT, HostKey, TailnetHost, Target};
use crate::text_input::{TextChanged, TextInput};
use crate::ui_theme::{UiTheme, theme};
use crate::{NetCommand, RootView};

/// Home's line while a tap waits for its host's session list.
const PENDING_OPEN_ID: &str = "phone-open-pending";
/// Home's line when a tap's session could not be opened.
const OPEN_NOTE_ID: &str = "phone-open-note";
/// The form's title, and the label of the button that shows it again.
const ADD_TITLE: &str = "Add a host";
/// The name field's placeholder.
const NAME_PLACEHOLDER: &str = "host name on your tailnet";
/// The port field's placeholder.
const PORT_PLACEHOLDER: &str = "port";
/// The form's submit button.
const ADD_LABEL: &str = "Add";
/// The form's mode switch: the tailnet name and port, or an SSH host.
const MODE_TAILNET: &str = "Tailnet";
const MODE_SSH: &str = "SSH";
/// The SSH host field's placeholder.
const SSH_PLACEHOLDER: &str = "user@host or user@host:port";
/// The remote command field's placeholder.
const COMMAND_PLACEHOLDER: &str = "remote command (optional)";
/// The phone's key block: its label, the hint under the fingerprint and the
/// button that copies the key.
const KEY_LABEL: &str = "This phone's key";
const KEY_HINT: &str = "Check that it matches the PC's key before you trust it.";
const COPY_LABEL: &str = "Copy";
/// The unknown host key prompt's title, and the buttons that answer it.
const UNKNOWN_KEY_LABEL: &str = "Unknown host key";
const TRUST_LABEL: &str = "Trust";
const CANCEL_LABEL: &str = "Cancel";
/// An offline or stopped host's Retry button.
const RETRY_LABEL: &str = "Retry";
/// A row's Pair button.
const PAIR_LABEL: &str = "Pair";
/// Why the phone's add form refuses an SSH host with no `user@`.
const SSH_NEEDS_USER: &str =
    "Type it as user@host or user@host:port: the phone has no SSH config to look a name up in.";

/// Each saved host's name with the kind of state its connection was last
/// seen in (`None` while the window holds none).
type SeenStates = Vec<(String, Option<Discriminant<State>>)>;

/// Which kind of host the add form takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostMode {
    /// A `MagicDNS` name and port on the tailnet.
    Tailnet,
    /// A `user@host[:port]` string and an optional remote command.
    Ssh,
}

/// The add form's state: the mode it takes and each mode's fields, the last
/// refusal, the phone's key once SSH mode has read it, and whether the form
/// shows beside saved hosts (with none saved it always shows); and the
/// saved tailnet hosts the phone holds no device token for, read from the
/// token store only when a host's connection changes state, never per frame.
pub(crate) struct PhoneHosts {
    mode: HostMode,
    name: Entity<TextInput>,
    port: Entity<TextInput>,
    ssh: Entity<TextInput>,
    command: Entity<TextInput>,
    /// The phone's public key line, or why it cannot be read: read once,
    /// when the form first opens on SSH, since reading it reaches the
    /// Keychain.
    key: Option<Result<String, String>>,
    /// Why the last Add was refused, until a field's text changes.
    error: Option<String>,
    form_open: bool,
    /// Whether any saved host's connection was open at the last root
    /// change, so a host that just connected can be told from one that was
    /// open already.
    was_open: bool,
    not_paired: HashSet<String>,
    seen: SeenStates,
    /// The newest release the release feed listed, and when it is next due.
    pub(super) release: ReleaseFeed,
    /// The wall clock the release feed's wait is timed on, in milliseconds
    /// since the Unix epoch.
    pub(super) wall: Rc<dyn Fn() -> i64>,
    /// The four fields' text changes, which clear the refusal.
    _edits: [Subscription; 4],
}

impl PhoneHosts {
    /// An empty form on the tailnet mode and the desktop picker's default
    /// port, with the not-paired hosts read from `root`'s token store.
    pub(crate) fn new(root: &Entity<RootView>, cx: &mut Context<PhoneRoot>) -> Self {
        let name = cx.new(|cx| TextInput::new(String::new(), NAME_PLACEHOLDER, cx));
        let port =
            cx.new(|cx| TextInput::new(DEFAULT_TAILNET_PORT.to_string(), PORT_PLACEHOLDER, cx));
        let ssh = cx.new(|cx| TextInput::new(String::new(), SSH_PLACEHOLDER, cx));
        let command = cx.new(|cx| TextInput::new(String::new(), COMMAND_PLACEHOLDER, cx));
        let edits = [&name, &port, &ssh, &command].map(|input| {
            cx.subscribe(input, |this, _, _: &TextChanged, cx| {
                this.hosts.error = None;
                cx.notify();
            })
        });
        let mut hosts = Self {
            mode: HostMode::Tailnet,
            name,
            port,
            ssh,
            command,
            key: None,
            error: None,
            form_open: false,
            was_open: false,
            not_paired: HashSet::new(),
            seen: Vec::new(),
            release: ReleaseFeed::default(),
            wall: Rc::new(super::root_view::now_ms),
            _edits: edits,
        };
        hosts.read_tokens(root.read(cx));
        hosts
    }

    /// The saved tailnet hosts this phone holds no device token for, as the
    /// token store gave them when a host's connection last changed state.
    pub(super) fn not_paired(&self) -> &HashSet<String> {
        &self.not_paired
    }

    /// Whether a host just connected while the add form is open: the hosts
    /// screen that shows the form is about to give way to Home.
    pub(super) fn form_left_by_a_connection(&mut self, open: bool) -> bool {
        let connected = open && !self.was_open;
        self.was_open = open;
        connected && self.form_open
    }

    /// The mode the form takes.
    fn mode(&self) -> HostMode {
        self.mode
    }

    /// The phone's public key, once SSH mode has read it.
    fn key(&self) -> Option<&Result<String, String>> {
        self.key.as_ref()
    }

    /// Keeps the key SSH mode read.
    fn set_key(&mut self, key: Result<String, String>) {
        self.key = Some(key);
    }

    /// The form switches to `mode`, keeping each mode's typed text; the
    /// refusal goes with the mode it was typed in.
    fn set_mode(&mut self, mode: HostMode) {
        self.mode = mode;
        self.error = None;
    }

    /// The target the form's fields name, or why the mode refuses them.
    /// The tailnet name and the SSH host are read without the whitespace at
    /// either end (a pasted line keeps its line break as a space); the
    /// remote command is taken as typed.
    fn typed(&self, cx: &App) -> Result<Target, String> {
        match self.mode {
            HostMode::Tailnet => {
                typed_target(self.name.read(cx).text().trim(), self.port.read(cx).text())
                    .map_err(|refusal| refusal.to_string())
            }
            HostMode::Ssh => typed_phone_ssh_target(
                self.ssh.read(cx).text().trim(),
                self.command.read(cx).text(),
            ),
        }
    }

    /// Reads the not-paired hosts afresh from `root`'s token store.
    pub(super) fn read_tokens(&mut self, root: &RootView) {
        self.seen = seen_states(root);
        self.not_paired = root.hosts_not_paired(&root.sidebar.ui_state().saved_hosts);
    }

    /// The root view changed: the token store is read again only when a
    /// saved host's connection is in another state than last seen, or the
    /// saved hosts changed.
    pub(crate) fn root_changed(&mut self, root: &RootView) {
        if seen_states(root) != self.seen {
            self.read_tokens(root);
        }
    }

    /// Why the last Add was refused, while the form says so.
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Back to an empty form on the tailnet mode and no refusal; a key
    /// already read is kept.
    fn reset(&mut self, cx: &mut Context<PhoneRoot>) {
        self.mode = HostMode::Tailnet;
        self.error = None;
        self.name
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.port.update(cx, |input, cx| {
            input.set_text(DEFAULT_TAILNET_PORT.to_string(), cx);
        });
        self.ssh
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.command
            .update(cx, |input, cx| input.set_text(String::new(), cx));
    }

    /// Collapses the form, emptying it: the Hosts page shows its rows, and a
    /// later Add starts from an empty form.
    fn close_form(&mut self, cx: &mut Context<PhoneRoot>) {
        self.reset(cx);
        self.form_open = false;
    }
}

/// What a saved host's row shows.
struct HostRow {
    name: String,
    key: HostKey,
    parts: RowParts,
    pair: bool,
    /// The row offers Update host: no update of the host is pending.
    update: bool,
    /// The row offers Update connected clients.
    clients: bool,
}

/// What a host shows beside and under its head: the state word always, and
/// the parts only the states that call for them. A host's row on the hosts screen and
/// its header on Home both draw these, so the two never disagree.
pub(super) struct RowParts {
    pub(super) state_word: &'static str,
    /// Why the connection stopped, or failed.
    pub(super) reason: Option<String>,
    /// The host key the user has not trusted yet, as its fingerprint, while
    /// one is pending.
    pub(super) prompt: Option<String>,
    /// Whether the row offers a Retry line under its reason, which a
    /// stopped host does.
    pub(super) retry: bool,
    /// Whether the row offers Retry for an offline host: in the head of its
    /// Home header and of its card on the hosts screen, so neither grows as
    /// it redials.
    pub(super) redial: bool,
    /// Whether the host runs an older release than the newest the release
    /// feed lists, which a Behind badge beside its state word says.
    pub(super) behind: bool,
}

impl RowParts {
    /// The parts of a row for `state`, with `pending` the fingerprint the
    /// user has not answered for and `last_error` the reason the host last
    /// failed with, `holds_sessions` whether the host has sessions listed and
    /// `attempt` the reconnects scheduled since it last opened
    /// ([`state_words`]). A pending host key takes the place of the reason
    /// line and Retry: the prompt is the row's one answer.
    fn of(
        state: Option<&State>,
        pending: Option<&str>,
        last_error: Option<&str>,
        holds_sessions: bool,
        attempt: u32,
    ) -> Self {
        let state_word = state_words(state, attempt, holds_sessions);
        let parts = match state {
            Some(State::AuthFailed { reason }) => Some((Some(reason.clone()), true, false)),
            Some(State::Error { reason }) => Some((Some(reason.clone()), false, true)),
            Some(State::Closed { .. }) => Some((None, false, true)),
            // A host redialling after a failure keeps its reason line, so its
            // card holds one height through the attempt.
            Some(State::Connecting) => {
                last_error.map(|reason| (Some(reason.to_owned()), false, false))
            }
            _ => None,
        };
        let Some((reason, retry, redial)) = parts else {
            return Self {
                state_word,
                reason: None,
                prompt: None,
                retry: false,
                redial: false,
                behind: false,
            };
        };
        match pending {
            Some(fingerprint) => Self {
                state_word,
                reason: None,
                prompt: Some(fingerprint.to_owned()),
                retry: false,
                redial: false,
                behind: false,
            },
            None => Self {
                state_word,
                reason,
                prompt: None,
                retry,
                redial,
                behind: false,
            },
        }
    }
}

/// What a host's row on the hosts screen, or its header on Home, shows
/// besides its name: the parts its connection's state and any host key
/// still waiting on the user call for, and whether it is behind `newest`,
/// the newest release the release feed lists (none until it answers).
pub(super) fn row_parts(
    root: &RootView,
    key: &HostKey,
    newest: Option<&semver::Version>,
) -> RowParts {
    let conn = root.conn_of(key);
    let behind = newest
        .is_some_and(|newest| behind_newest(conn.and_then(Connection::build_version), newest));
    RowParts {
        behind,
        ..RowParts::of(
            conn.map(Connection::state),
            root.unverified_fingerprint(key),
            conn.and_then(Connection::last_error),
            root.holds_sessions(key),
            conn.map_or(0, Connection::attempt),
        )
    }
}

/// The Behind badge tagged `selector`: the desktop's tag, drawn beside a
/// host's state word, no taller than its line.
pub(super) fn behind_badge(selector: String, t: &UiTheme, cx: &App) -> Div {
    tag(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        selector,
        BEHIND_LABEL.to_owned(),
        t,
    )
}

/// The name a host's saved record has: its key without the `ssh:` marker an
/// SSH host carries, so both screens tag its parts alike.
pub(super) fn saved_name(host: &HostKey) -> &str {
    match host {
        HostKey::Local => "This PC",
        HostKey::Remote(key) => key.strip_prefix("ssh:").unwrap_or(key),
    }
}

/// The SSH target the add form's fields name, or why it is refused. The
/// phone has no `~/.ssh/config` to look a bare name up in, so the string
/// must carry its user.
fn typed_phone_ssh_target(host: &str, remote_command: &str) -> Result<Target, String> {
    if !host.contains('@') {
        return Err(SSH_NEEDS_USER.to_owned());
    }
    typed_ssh_target(host, remote_command).map_err(|refusal| refusal.to_string())
}

/// A connection's state in the words the sidebar's host header uses, with
/// "Online" for an open one, which the header leaves unsaid, and
/// "Reconnecting…" for a host that `holds_sessions` while it is closed or
/// dialling again on the first try since it dropped (`attempt` at most 1).
fn state_words(state: Option<&State>, attempt: u32, holds_sessions: bool) -> &'static str {
    match state {
        Some(State::Open { .. }) => "Online",
        Some(State::Closed { .. } | State::Init | State::Connecting)
            if holds_sessions && attempt <= 1 =>
        {
            "Reconnecting…"
        }
        Some(State::Init | State::Connecting) => "Connecting…",
        Some(State::NotApproved { .. }) => "Not paired",
        Some(State::Closed { .. } | State::AuthFailed { .. } | State::Error { .. }) | None => {
            "Offline"
        }
    }
}

/// Each saved host's name and its connection's kind of state now.
fn seen_states(root: &RootView) -> SeenStates {
    root.sidebar
        .ui_state()
        .saved_hosts
        .iter()
        .map(|host| {
            let state = host
                .target()
                .ok()
                .and_then(|target| root.conn_of(&HostKey::of(&target)))
                .map(|conn| std::mem::discriminant(conn.state()));
            (host.name.clone(), state)
        })
        .collect()
}

/// Whether any saved host's connection is open, when the phone lists the
/// sessions in place of the hosts' rows.
pub(super) fn any_host_open(root: &RootView) -> bool {
    root.sidebar.ui_state().saved_hosts.iter().any(|host| {
        host.target()
            .is_ok_and(|target| host_open(root, &HostKey::of(&target)))
    })
}

/// Whether the window's connection to `host` is open.
pub(super) fn host_open(root: &RootView, host: &HostKey) -> bool {
    root.conn_of(host)
        .is_some_and(|conn| matches!(conn.state(), State::Open { .. }))
}

/// The key of `host` when it is a tailnet host whose connection is open and
/// whose daemon lists relay push: the hosts a Notifications switch is for.
fn relay_push_key(root: &RootView, host: &SavedHost) -> Option<HostKey> {
    let target = host.target().ok()?;
    target.tailnet_host()?;
    let key = HostKey::of(&target);
    root.conn_of(&key)?
        .supports(protocol::FEATURE_RELAY_PUSH)
        .then_some(key)
}

/// Every saved tailnet host open and taking relay pushes, in saved order,
/// with the generation of the connection the window holds to it.
pub(super) fn relay_push_hosts(root: &RootView) -> Vec<(HostKey, u64)> {
    root.sidebar
        .ui_state()
        .saved_hosts
        .iter()
        .filter_map(|host| {
            let key = relay_push_key(root, host)?;
            let generation = root.connection_generation(&key)?;
            Some((key, generation))
        })
        .collect()
}

/// What `host`'s Notifications switch draws, when it draws: only on a
/// platform with push (`supported`), for a host [`relay_push_key`] takes.
fn push_switch_view(root: &RootView, host: &SavedHost, supported: bool) -> Option<SwitchView> {
    if !supported {
        return None;
    }
    let key = relay_push_key(root, host)?;
    Some(switch_view(root.push_hosts().state(&key)))
}

/// `host`'s row: Pair shows exactly when the desktop picker's row offers
/// it, for a held tailnet host that refused this device or that it holds
/// no token for (`not_paired`); `newest` is the release feed's newest.
fn host_row(
    root: &RootView,
    host: &SavedHost,
    not_paired: &HashSet<String>,
    newest: Option<&semver::Version>,
) -> Option<HostRow> {
    let target: Target = host.target().ok()?;
    let key = HostKey::of(&target);
    let conn = root.conn_of(&key);
    let state = conn.map(Connection::state);
    let facts = RowFacts {
        host: if target.tailnet_host().is_some() {
            RowHost::Tailnet
        } else {
            RowHost::Ssh
        },
        port: target.tailnet_host().map(TailnetHost::port),
        remote_command: None,
        enabled: host.enabled,
        held: conn.is_some(),
        live: state.and_then(LiveState::from_state),
        duplicate_of: None,
        has_token: !not_paired.contains(&host.name),
        sessions_last_time: None,
        live_sessions: None,
        build_version: conn.and_then(Connection::build_version).map(str::to_owned),
        remote_update: conn.is_some_and(|conn| conn.supports(protocol::FEATURE_REMOTE_UPDATE)),
        client_update: conn.is_some_and(|conn| conn.supports(protocol::FEATURE_CLIENT_UPDATE)),
    };
    let parts = row_parts(root, &key, newest);
    let (update, clients) = update_offers(root, &key, &facts, parts.behind);
    Some(HostRow {
        name: host.name.clone(),
        key,
        parts,
        pair: offers_pair(&facts),
        update,
        clients,
    })
}

/// Whether `key`'s row, its `facts` and whether it is `behind` the release
/// feed's newest, offers Update host: as the desktop's row does, with the
/// feed's newest in place of this app's release, while no update of the host
/// is pending; and whether it offers Update connected clients: an SSH host
/// whose daemon lists `client_update`, a tailnet host that also lists
/// `client_update_remote`.
fn update_offers(root: &RootView, key: &HostKey, facts: &RowFacts, behind: bool) -> (bool, bool) {
    let lists_remote = root
        .conn_of(key)
        .is_some_and(|conn| conn.supports(protocol::FEATURE_CLIENT_UPDATE_REMOTE));
    (
        offers_update_to(facts, behind) && !root.remote_updates.is_pending(key),
        offers_client_update_from_phone(facts, lists_remote),
    )
}

/// A phone button's padding left and right of its label, in px: narrower
/// than [`ButtonSize::Large`]'s, so a label fits a phone's width whole.
pub(crate) const PHONE_BUTTON_PAD_X: f32 = 10.0;

/// A button on the phone's ground, tagged `selector`, with
/// [`PHONE_BUTTON_PAD_X`] beside its label and at least a touch target
/// wide; a row of equal shares overrides that with `min_w_0`.
pub(super) fn phone_button(
    selector: &str,
    kind: ButtonKind,
    cx: &Context<PhoneRoot>,
) -> Stateful<Div> {
    button(
        selector,
        button_look(
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            kind,
            ButtonSize::Large,
            true,
            Layer::Base,
            &theme(cx),
        ),
    )
    .px(px(PHONE_BUTTON_PAD_X))
    .min_w(px(TOUCH_TARGET))
}

/// The label of the Paste button inside every phone field's box.
pub(crate) const FIELD_PASTE_LABEL: &str = "Paste";

/// A field in its outlined box, tagged `selector`, with its Paste button
/// on the right ([`field_paste`]); a press anywhere on the box gives the
/// field the keyboard.
pub(super) fn field_box(
    selector: &'static str,
    input: &Entity<TextInput>,
    t: &UiTheme,
    cx: &Context<PhoneRoot>,
) -> Div {
    field_box_plain(selector, input, t, cx).child(field_paste(selector, input, cx))
}

/// [`field_box`] without its Paste button, for a field whose selector is
/// made as it draws.
pub(super) fn field_box_plain(
    selector: &str,
    input: &Entity<TextInput>,
    t: &UiTheme,
    cx: &Context<PhoneRoot>,
) -> Div {
    let focus = input.read(cx).focus_handle(cx);
    let selector = selector.to_owned();
    div()
        .driver_id(move || selector)
        .flex()
        .items_center()
        .gap(px(8.0))
        .w_full()
        .px(px(8.0))
        .py(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(gpui::rgb(t.border))
        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, window, cx| {
            focus.focus(window, cx);
        })
        .child(div().flex_1().min_w_0().child(input.clone()))
}

/// The Paste button of the field tagged `selector`, tagged
/// `{selector}-paste`: its tap gives the field the keyboard and pastes the
/// clipboard's text at its caret, as the field's own paste does. On iOS 16
/// and later the system's paste control over it takes the tap instead
/// ([`PasteSpot::Field`]), so the GPUI tap only focuses, and draws its own
/// label, so this one only keeps the button's size.
fn field_paste(
    selector: &'static str,
    input: &Entity<TextInput>,
    cx: &Context<PhoneRoot>,
) -> Stateful<Div> {
    let input = input.clone();
    let drawn = phone_button(&format!("{selector}-paste"), ButtonKind::Outlined, cx)
        .flex_none()
        .min_h(px(TOUCH_TARGET))
        .justify_center()
        .child(
            div()
                .when(super::session_view::control_pastes(), |label| {
                    label.invisible()
                })
                .child(FIELD_PASTE_LABEL),
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            input.read(cx).focus_handle(cx).focus(window, cx);
            if !this.control_pastes {
                input.update(cx, |input, cx| input.paste_clipboard(window, cx));
            }
        }));
    record_paste_bounds(drawn, PasteSpot::Field(selector))
}

impl PhoneRoot {
    /// The input of the phone field tagged `selector` while its page draws
    /// it: the hosts form's fields of the form's mode while the form shows
    /// on the hosts screen or Settings' Hosts page, the key editor's label
    /// and its picker's character while each draws, the quick replies
    /// editor's field while it is open; `None` for any other, or for one
    /// whose page a later frame covers.
    pub(super) fn field_input(&self, selector: &str, cx: &App) -> Option<Entity<TextInput>> {
        let hosts = &self.hosts;
        match (selector, hosts.mode()) {
            ("phone-host-name", HostMode::Tailnet) => self.host_field(&hosts.name, cx),
            ("phone-host-port", HostMode::Tailnet) => self.host_field(&hosts.port, cx),
            ("phone-host-ssh", HostMode::Ssh) => self.host_field(&hosts.ssh, cx),
            ("phone-host-command", HostMode::Ssh) => self.host_field(&hosts.command, cx),
            ("phone-key-editor-label", _) => self.key_editor_label(),
            ("phone-key-picker-char", _) => self.key_picker_char(),
            ("phone-edit-field", _) => self
                .reply_editor
                .as_ref()
                .map(|editor| editor.input.clone()),
            (spawn, _) if spawn.starts_with("phone-spawn-") => self.spawn_field_input(spawn),
            _ => None,
        }
    }

    /// `input` while the add form draws its fields ([`Self::host_form_shown`]).
    fn host_field(&self, input: &Entity<TextInput>, cx: &App) -> Option<Entity<TextInput>> {
        self.host_form_shown(cx).then(|| input.clone())
    }

    /// Whether the add form draws this frame: the hosts screen or Settings'
    /// Hosts page is on screen, and the form shows there, with no host saved
    /// being the form itself.
    fn host_form_shown(&self, cx: &App) -> bool {
        let on_page = self
            .settings
            .as_ref()
            .is_some_and(|settings| settings.page == Some(Page::Hosts))
            || self.hosts_screen_shown(cx);
        on_page && self.form_shows(cx)
    }

    /// Whether the hosts' content shows the add form: it was opened, or no
    /// host is saved.
    fn form_shows(&self, cx: &App) -> bool {
        self.hosts.form_open || !self.a_host_is_saved(cx)
    }

    /// Whether the hosts screen draws this frame: no Settings, no session,
    /// viewer or browser, and no host open, so every page falls through to it.
    fn hosts_screen_shown(&self, cx: &App) -> bool {
        self.settings.is_none()
            && self.shown.is_none()
            && self.viewer.is_none()
            && self.browser.is_none()
            && !any_host_open(self.root.read(cx))
    }

    /// The key editor's label while the editor draws, and none while its key
    /// picker covers it.
    fn key_editor_label(&self) -> Option<Entity<TextInput>> {
        let editor = self.key_editor.as_ref()?;
        let sub = self.settings.as_ref().and_then(Settings::top);
        matches!(sub, Some(SubPage::KeyEditor { .. })).then(|| editor.label.clone())
    }

    /// The picker's one-character field while the key picker draws.
    fn key_picker_char(&self) -> Option<Entity<TextInput>> {
        let sub = self.settings.as_ref().and_then(Settings::top);
        if !matches!(sub, Some(SubPage::KeyPicker { .. })) {
            return None;
        }
        self.key_editor
            .as_ref()
            .and_then(|editor| editor.picker.clone())
    }

    /// The text of the phone field tagged `selector`, while its page draws
    /// it ([`Self::field_input`]).
    pub fn field_text(&self, selector: &str, cx: &App) -> Option<String> {
        self.field_input(selector, cx)
            .map(|input| input.read(cx).text().to_owned())
    }

    /// The hosts screen: under the header with its `Settings` button, the
    /// hosts' content, which Settings' Hosts page draws too, scrolling over
    /// the form's footer, so Add stays above the keyboard.
    pub(super) fn hosts_body(&self, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let marked = self.root.read(cx).push_hosts().any_hint();
        let header = Self::home_header_row(false, marked, &t, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("phone-hosts-body")
                    .driver_id(|| "phone-hosts-body".to_owned())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.hosts_content(&t, cx)),
            )
            .children(self.hosts_footer(cx))
    }

    /// The add form's footer, pinned under the scrolling hosts' content
    /// while the form shows: the last refusal, then the Add button.
    pub(super) fn hosts_footer(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.form_shows(cx) {
            return None;
        }
        let t = theme(cx);
        let error = self.hosts.error.clone().map(|error| {
            div()
                .driver_id(|| "phone-host-error".to_owned())
                .px(px(6.0))
                .py(px(3.0))
                .rounded(px(4.0))
                .bg(gpui::rgb(t.danger_bg))
                .text_color(gpui::rgb(t.danger))
                .child(error)
        });
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .px(px(16.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(gpui::rgb(t.line))
                .children(error)
                .child(Self::add_row(cx)),
        )
    }

    /// The saved hosts' rows and the tail under them: the add form or the
    /// button that shows it, the form alone while no host is saved.
    pub(super) fn hosts_content(&self, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        let root = self.root.read(cx);
        let newest = self.hosts.release.newest();
        let rows: Vec<HostRow> = root
            .sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .filter_map(|host| host_row(root, host, &self.hosts.not_paired, newest))
            .collect();
        let form_shows = rows.is_empty() || self.hosts.form_open;
        let row_elements: Vec<Div> = rows.iter().map(|row| Self::row(row, t, cx)).collect();
        let tail = self.hosts_tail(form_shows, t, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(16.0))
            .children(self.tap_lines(t))
            .children(row_elements)
            .child(tail)
    }

    /// Leaving Settings' Hosts page collapses its add form, so the page
    /// shows its rows when it comes back: with no host saved the form is the
    /// page itself, and it stays.
    pub(super) fn leave_hosts_page(&mut self, cx: &mut Context<Self>) {
        let on_hosts = self
            .settings
            .as_ref()
            .is_some_and(|settings| settings.page == Some(Page::Hosts));
        if on_hosts && self.a_host_is_saved(cx) {
            self.hosts.close_form(cx);
        }
    }

    /// What `key`'s Hosts row offers now: Update host, then Update
    /// connected clients; neither for a host with no row.
    pub(super) fn host_offers(&self, key: &HostKey, cx: &App) -> (bool, bool) {
        let root = self.root.read(cx);
        let newest = self.hosts.release.newest();
        root.sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .filter_map(|host| host_row(root, host, &self.hosts.not_paired, newest))
            .find(|row| row.key == *key)
            .map_or((false, false), |row| (row.update, row.clients))
    }

    /// Whether the Hosts page draws any saved host's row: the same rows
    /// [`Self::hosts_content`] builds.
    fn a_host_is_saved(&self, cx: &App) -> bool {
        let root = self.root.read(cx);
        let not_paired = self.hosts.not_paired();
        let newest = self.hosts.release.newest();
        root.sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .any(|host| host_row(root, host, not_paired, newest).is_some())
    }

    /// Home while a saved host is open: under the header with its sort and
    /// `Settings` buttons, the session list filling the height.
    pub(super) fn list_body(&self, cx: &mut Context<Self>) -> Div {
        let (panel, pinned) = self.home_list(cx);
        let t = theme(cx);
        let marked = self.root.read(cx).push_hosts().any_hint();
        let header = Self::home_header_row(true, marked, &t, cx);
        let tap_lines = self.tap_lines_over(&t);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .children(tap_lines)
            .child(
                // No padding, so the pinned header sits on the list's top.
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(panel)
                    .children(pinned),
            )
    }

    /// The tap's line: what the phone is opening, or why it could not open
    /// the session.
    fn tap_lines(&self, t: &UiTheme) -> Vec<Div> {
        let pending = self.pending_open.as_ref().map(|pending| {
            div()
                .driver_id(|| PENDING_OPEN_ID.to_owned())
                .text_color(gpui::rgb(t.muted))
                .child(format!("Opening a session on {}…", pending.host_name()))
        });
        let note = self.open_note.as_ref().map(|note| {
            div()
                .driver_id(|| OPEN_NOTE_ID.to_owned())
                .text_color(gpui::rgb(t.muted))
                .child(note.clone())
        });
        pending.into_iter().chain(note).collect()
    }

    /// The tap's lines over a pane's content ([`Self::tap_lines`]), for a
    /// pane that draws them itself: Home's list, or the session pane while
    /// the list is collapsed.
    pub(super) fn tap_lines_over(&self, t: &UiTheme) -> Option<Div> {
        let lines = self.tap_lines(t);
        (!lines.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .px(px(16.0))
                .pt(px(12.0))
                .children(lines)
        })
    }

    /// One line per saved host with a Notifications switch: its name and
    /// the switch, for Settings' Notifications page.
    pub(super) fn push_lines(&self, t: &UiTheme, cx: &mut Context<Self>) -> Vec<Div> {
        let supported = self.platform.supported();
        let root = self.root.read(cx);
        let switches: Vec<(String, HostKey, SwitchView)> = root
            .sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .filter_map(|host| {
                let view = push_switch_view(root, host, supported)?;
                let key = relay_push_key(root, host)?;
                Some((host.name.clone(), key, view))
            })
            .collect();
        switches
            .into_iter()
            .map(|(name, key, view)| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .truncate()
                            .text_color(gpui::rgb(t.muted))
                            .child(name.clone()),
                    )
                    .child(Self::push_switch(&name, key, view, t, cx))
            })
            .collect()
    }

    /// `name`'s Notifications switch: on or off as `view` says, dimmed while
    /// a request is out, and its hint under it; at least 44 pt tall.
    fn push_switch(
        name: &str,
        key: HostKey,
        view: SwitchView,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Div {
        let toggle = crate::spawn_view::checkbox_row(
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            &format!("phone-host-push-{name}"),
            view.on,
            false,
            NOTIFICATIONS_LABEL,
            t,
        )
        .min_h(px(44.0))
        .items_center()
        .when(view.busy, |toggle| toggle.opacity(0.45))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.toggle_push(&key, cx);
        }));
        let hint_id = format!("phone-host-push-hint-{name}");
        let hint = view.hint.map(|hint| {
            div()
                .driver_id(|| hint_id)
                .text_color(gpui::rgb(t.muted))
                .child(hint)
        });
        div().flex().flex_col().child(toggle).children(hint)
    }

    /// Under the hosts: the add form while `form_shows`, else the button
    /// that shows it.
    fn hosts_tail(&self, form_shows: bool, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        if form_shows {
            self.add_form(t, cx)
        } else {
            div().child(
                phone_button("phone-host-add-another", ButtonKind::Outlined, cx)
                    .min_h(px(TOUCH_TARGET))
                    .child(ADD_TITLE)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.show_add_form(window, cx);
                    })),
            )
        }
    }

    /// One saved host: its head, the unknown host key prompt, its reason
    /// line and a stopped host's Retry button, as its state calls for them;
    /// an offline host's Retry sits in its head.
    fn row(row: &HostRow, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        let row_id = format!("phone-host-row-{}", row.name);
        let mut card = div()
            .driver_id(|| row_id)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(12.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(gpui::rgb(t.line))
            .bg(gpui::rgb(t.raised))
            .child(Self::row_head(row, t, cx))
            .children(Self::update_actions(row, cx));
        if let Some(fingerprint) = row.parts.prompt.as_deref() {
            card = card.child(Self::host_key_prompt(
                &row.name,
                &row.key,
                fingerprint,
                t,
                cx,
            ));
        }
        if let Some(reason) = row.parts.reason.as_deref() {
            card = card.child(Self::reason_line(&row.name, reason, t));
        }
        if row.parts.retry {
            card = card.child(Self::retry_line(&row.name, &row.key, cx));
        }
        card
    }

    /// The row's update actions under its head: Update host and Update
    /// connected clients, each while it offers it.
    fn update_actions(row: &HostRow, cx: &mut Context<Self>) -> Option<Div> {
        let update = row.update.then(|| {
            let (key, name) = (row.key.clone(), row.name.clone());
            phone_button(
                &format!("phone-host-update-{}", row.name),
                ButtonKind::Outlined,
                cx,
            )
            .min_h(px(TOUCH_TARGET))
            .child(UPDATE_HOST_LABEL)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.update_host(&key, &name, window, cx);
            }))
        });
        let clients = row.clients.then(|| {
            let key = row.key.clone();
            phone_button(
                &format!("phone-host-update-clients-{}", row.name),
                ButtonKind::Outlined,
                cx,
            )
            .min_h(px(TOUCH_TARGET))
            .child(CLIENT_UPDATE_LABEL)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.update_connected_clients(&key, cx);
            }))
        });
        let buttons: Vec<Stateful<Div>> = update.into_iter().chain(clients).collect();
        (!buttons.is_empty()).then(|| div().flex().flex_wrap().gap(px(8.0)).children(buttons))
    }

    /// A row's head: its name and state word, its Pair button when it offers
    /// one, and Retry when the host is offline; it keeps a touch target's
    /// height either way, so the card does not grow or shrink as it redials.
    fn row_head(row: &HostRow, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        let pair_button = row.pair.then(|| {
            let key = row.key.clone();
            phone_button(
                &format!("phone-host-pair-{}", row.name),
                ButtonKind::Primary,
                cx,
            )
            .min_h(px(TOUCH_TARGET))
            .child(PAIR_LABEL)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.pair(&key, window, cx);
            }))
        });
        let redial = row.parts.redial.then(|| {
            Self::retry_button(&row.name, &row.key, cx)
                .flex_none()
                .min_h(px(TOUCH_TARGET))
        });
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_h(px(TOUCH_TARGET))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().child(row.name.clone()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_color(gpui::rgb(t.muted))
                                    .child(row.parts.state_word),
                            )
                            .children(row.parts.behind.then(|| {
                                behind_badge(format!("phone-host-behind-{}", row.name), t, cx)
                            })),
                    ),
            )
            .children(pair_button)
            .children(redial)
    }

    /// The prompt on a host whose connection offered a key this phone has
    /// not trusted: the fingerprint, and Trust and Cancel.
    pub(super) fn host_key_prompt(
        name: &str,
        key: &HostKey,
        fingerprint: &str,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Div {
        let block_id = format!("phone-host-hostkey-{name}");
        let trust_id = format!("phone-host-trust-{name}");
        let cancel_id = format!("phone-host-cancel-{name}");
        let trusted = key.clone();
        let cancelled = key.clone();
        let trust = phone_button(&trust_id, ButtonKind::Primary, cx)
            .min_h(px(TOUCH_TARGET))
            .child(TRUST_LABEL)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.root
                    .update(cx, |root, cx| root.trust_host_key(&trusted, window, cx));
            }));
        let cancel = phone_button(&cancel_id, ButtonKind::Outlined, cx)
            .min_h(px(TOUCH_TARGET))
            .child(CANCEL_LABEL)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.root
                    .update(cx, |root, cx| root.cancel_host_key(&cancelled, cx));
            }));
        div()
            .driver_id(|| block_id)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                    .child(UNKNOWN_KEY_LABEL),
            )
            .child(
                div()
                    .min_w_0()
                    .font_family(crate::fonts::DEFAULT_FAMILY)
                    .child(fingerprint.to_owned()),
            )
            .child(div().text_color(gpui::rgb(t.muted)).child(KEY_HINT))
            .child(div().flex().gap(px(8.0)).child(trust).child(cancel))
    }

    /// A host's reason line: why its connection stopped or failed, wrapped
    /// so the whole of it shows.
    pub(super) fn reason_line(name: &str, reason: &str, t: &UiTheme) -> Div {
        div()
            .driver_id(|| format!("phone-host-reason-{name}"))
            .min_w_0()
            .text_color(gpui::rgb(t.muted))
            .child(reason.to_owned())
    }

    /// A host's Retry button: dials it again.
    pub(super) fn retry_button(name: &str, key: &HostKey, cx: &mut Context<Self>) -> Stateful<Div> {
        let key = key.clone();
        phone_button(
            &format!("phone-host-retry-{name}"),
            ButtonKind::Outlined,
            cx,
        )
        .min_h(px(TOUCH_TARGET))
        .child(RETRY_LABEL)
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.retry(&key, cx);
        }))
    }

    /// A stopped host's Retry on a line of its own, under its reason; an
    /// offline host draws its Retry in its head instead.
    pub(super) fn retry_line(name: &str, key: &HostKey, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .justify_end()
            .child(Self::retry_button(name, key, cx))
    }

    /// The add form: its title, the mode switch, the fields that mode
    /// takes and the phone's key in SSH mode. Its refusal and Add button
    /// are [`Self::hosts_footer`].
    fn add_form(&self, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                    .child(ADD_TITLE),
            )
            .child(self.mode_switch(cx))
            .children(self.mode_fields(t, cx))
            .children(self.key_block(t, cx))
    }

    /// The form's mode switch: Tailnet and SSH side by side, the current
    /// one Primary.
    fn mode_switch(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .gap(px(8.0))
            .child(self.mode_button(
                HostMode::Tailnet,
                MODE_TAILNET,
                "phone-host-mode-tailnet",
                cx,
            ))
            .child(self.mode_button(HostMode::Ssh, MODE_SSH, "phone-host-mode-ssh", cx))
    }

    /// One mode button: `label` in `selector`, Primary while it is the
    /// form's mode, and tall enough to tap.
    fn mode_button(
        &self,
        mode: HostMode,
        label: &'static str,
        selector: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let kind = if self.hosts.mode() == mode {
            ButtonKind::Primary
        } else {
            ButtonKind::Outlined
        };
        phone_button(selector, kind, cx)
            .flex_1()
            .justify_center()
            .min_h(px(44.0))
            .child(label)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.switch_host_mode(mode, cx);
            }))
    }

    /// The fields the form's mode takes.
    fn mode_fields(&self, t: &UiTheme, cx: &mut Context<Self>) -> Vec<Div> {
        match self.hosts.mode() {
            HostMode::Tailnet => vec![
                field_box("phone-host-name", &self.hosts.name, t, cx),
                field_box("phone-host-port", &self.hosts.port, t, cx),
            ],
            HostMode::Ssh => vec![
                field_box("phone-host-ssh", &self.hosts.ssh, t, cx),
                field_box("phone-host-command", &self.hosts.command, t, cx),
            ],
        }
    }

    /// The phone's key in SSH mode, with Copy; nothing in Tailnet mode and
    /// nothing before the key has been read.
    fn key_block(&self, t: &UiTheme, cx: &mut Context<Self>) -> Option<Div> {
        if self.hosts.mode() != HostMode::Ssh {
            return None;
        }
        let key = self.hosts.key()?;
        let block = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(div().text_color(gpui::rgb(t.muted)).child(KEY_LABEL));
        let block = match key {
            Ok(line) => {
                let copy = phone_button("phone-host-copy-key", ButtonKind::Outlined, cx)
                    .min_h(px(TOUCH_TARGET))
                    .child(COPY_LABEL)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.copy_phone_key(cx)));
                block
                    .child(
                        div()
                            .driver_id(|| "phone-host-key".to_owned())
                            .min_w_0()
                            .font_family(crate::fonts::DEFAULT_FAMILY)
                            .child(line.clone()),
                    )
                    .child(div().flex().justify_end().child(copy))
            }
            Err(err) => block.child(
                div()
                    .driver_id(|| "phone-host-key-error".to_owned())
                    .min_w_0()
                    .text_color(gpui::rgb(t.danger))
                    .child(format!("The phone's key could not be read: {err}")),
            ),
        };
        Some(block)
    }

    /// The form's Add button.
    fn add_row(cx: &mut Context<Self>) -> Div {
        div().flex().justify_end().child(
            phone_button("phone-host-add", ButtonKind::Primary, cx)
                .min_h(px(TOUCH_TARGET))
                .child(ADD_LABEL)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.add_typed_host(window, cx);
                })),
        )
    }

    /// The add form switches to `mode`: its refusal goes, and the phone's
    /// key is read the first time SSH opens.
    fn switch_host_mode(&mut self, mode: HostMode, cx: &mut Context<Self>) {
        if self.hosts.mode() == mode {
            return;
        }
        self.hosts.set_mode(mode);
        if mode == HostMode::Ssh && self.hosts.key().is_none() {
            let key = self.root.read(cx).phone_public_key();
            self.hosts.set_key(key);
        }
        cx.notify();
    }

    /// Copy on the key block: the key line goes to the clipboard.
    fn copy_phone_key(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(line)) = self.hosts.key() else {
            return;
        };
        let line = line.clone();
        self.root
            .update(cx, |root, cx| root.copy_to_clipboard(&line, cx));
    }

    /// Retry on `host`'s row: its network thread dials it again.
    fn retry(&mut self, host: &HostKey, cx: &mut Context<Self>) {
        self.root.update(cx, |root, cx| {
            root.command_to(host, NetCommand::Restart);
            cx.notify();
        });
    }

    /// "Add a host" under the rows: the form shows, empty, with the
    /// keyboard in its name field.
    fn show_add_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_pending_open();
        self.hosts.reset(cx);
        self.hosts.form_open = true;
        self.hosts.name.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Add: the typed host is saved and connected, or the form says why it
    /// was refused.
    fn add_typed_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.hosts.typed(cx) {
            Ok(target) => {
                tracing::info!(?target, "phone: adding a host");
                self.hosts.reset(cx);
                self.hosts.form_open = false;
                self.root
                    .update(cx, |root, cx| root.add_saved_host(target, window, cx));
                self.hosts.read_tokens(self.root.read(cx));
            }
            Err(refusal) => self.hosts.error = Some(refusal),
        }
        cx.notify();
    }

    /// Pair on `host`'s row: the dialog opens for it.
    pub(super) fn pair(&self, host: &HostKey, window: &mut Window, cx: &mut Context<Self>) {
        self.root
            .update(cx, |root, cx| root.pair_with_host(host, window, cx));
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "a test states the rule it exercises")]
mod tests {
    use super::*;
    use crate::phone::home::phone_host_state;
    use crate::sidebar_view::HostHeaderState;
    use crate::target::SshHost;

    /// The refusal an SSH host with no `user@` gets.
    const NEEDS_USER: &str =
        "Type it as user@host or user@host:port: the phone has no SSH config to look a name up in.";

    #[test]
    fn an_ssh_host_without_user_at_is_refused() {
        let refusal = typed_phone_ssh_target("box", "").expect_err("a bare host name is refused");
        assert_eq!(refusal, NEEDS_USER);
    }

    #[test]
    fn a_typed_ssh_host_keeps_its_command() {
        let target = typed_phone_ssh_target("me@box", "hostname").expect("a typed SSH host");
        assert_eq!(
            target.ssh_host().and_then(SshHost::remote_command),
            Some("hostname"),
            "the remote command reaches the target"
        );
        assert_eq!(target.ssh_host().map(SshHost::name), Some("me@box"));
    }

    #[test]
    fn an_auth_failed_row_says_offline_with_its_reason_and_retry() {
        let state = State::AuthFailed {
            reason: "box refused this phone's key".to_owned(),
        };
        let parts = RowParts::of(Some(&state), None, None, false, 0);
        assert_eq!(parts.state_word, "Offline");
        assert_eq!(
            parts.reason.as_deref(),
            Some("box refused this phone's key")
        );
        assert!(parts.prompt.is_none(), "nothing is pending to trust");
        assert!(parts.retry, "an auth-failed host offers Retry");
        assert!(!parts.redial, "its Retry is a line under its reason");
    }

    #[test]
    fn an_error_row_says_offline_with_its_reason_and_redial() {
        let state = State::Error {
            reason: "no handshake".to_owned(),
        };
        let parts = RowParts::of(Some(&state), None, None, false, 0);
        assert_eq!(parts.state_word, "Offline");
        assert_eq!(parts.reason.as_deref(), Some("no handshake"));
        assert!(parts.prompt.is_none());
        assert!(
            !parts.retry,
            "an offline host draws no Retry under its reason"
        );
        assert!(parts.redial, "an offline host offers Retry in its head");
    }

    #[test]
    fn a_closed_row_says_offline_and_offers_redial() {
        let state = State::Closed {
            reason: "gone".to_owned(),
        };
        let parts = RowParts::of(Some(&state), None, None, false, 0);
        assert_eq!(parts.state_word, "Offline");
        assert!(parts.reason.is_none(), "a closed host shows no reason");
        assert!(parts.prompt.is_none());
        assert!(
            !parts.retry,
            "an offline host draws no Retry under its reason"
        );
        assert!(parts.redial, "an offline host offers Retry in its head");
    }

    #[test]
    fn a_connecting_row_offers_no_retry() {
        for state in [State::Init, State::Connecting] {
            let parts = RowParts::of(Some(&state), None, None, false, 0);
            assert!(
                !parts.retry && !parts.redial,
                "{state:?} offers no Retry: it is dialling already"
            );
        }
    }

    #[test]
    fn a_redialling_host_keeps_the_reason_it_failed_with() {
        let parts = RowParts::of(
            Some(&State::Connecting),
            None,
            Some("no handshake"),
            false,
            0,
        );
        assert_eq!(parts.state_word, "Connecting…");
        assert_eq!(
            parts.reason.as_deref(),
            Some("no handshake"),
            "the reason line stays while the host redials, so its card keeps one height"
        );
        assert!(parts.prompt.is_none());
        assert!(
            !parts.retry && !parts.redial,
            "a dialling host offers no Retry"
        );
    }

    #[test]
    fn a_connecting_host_that_never_failed_shows_no_reason() {
        for state in [State::Init, State::Connecting] {
            let parts = RowParts::of(Some(&state), None, None, false, 0);
            assert!(parts.reason.is_none(), "{state:?} shows no reason line");
        }
    }

    #[test]
    fn a_connected_host_shows_no_reason() {
        let state = State::Open {
            negotiated: 26,
            features: Vec::new(),
            origin: None,
            build_version: None,
        };
        let parts = RowParts::of(Some(&state), None, Some("no handshake"), false, 0);
        assert_eq!(parts.state_word, "Online");
        assert!(
            parts.reason.is_none(),
            "an online host shows no reason, whatever it failed with before"
        );
        assert!(
            !parts.retry && !parts.redial,
            "an online host offers no Retry"
        );
    }

    #[test]
    fn a_pending_host_key_shows_the_prompt_instead_of_the_reason() {
        let state = State::AuthFailed {
            reason: "box offered a host key this phone has not seen: SHA256:abc".to_owned(),
        };
        let parts = RowParts::of(Some(&state), Some("SHA256:abc"), None, false, 0);
        assert_eq!(parts.state_word, "Offline");
        assert_eq!(parts.prompt.as_deref(), Some("SHA256:abc"));
        assert!(
            parts.reason.is_none(),
            "the prompt replaces the reason line"
        );
        assert!(!parts.retry, "the prompt replaces Retry");
        assert!(!parts.redial, "and the Retry in the head");
    }
    #[test]
    fn hosts_word_for_an_open_host_is_online_either_way() {
        let state = State::Open {
            negotiated: 26,
            features: Vec::new(),
            origin: None,
            build_version: None,
        };
        for holds in [true, false] {
            assert_eq!(state_words(Some(&state), 0, holds), "Online");
        }
    }

    #[test]
    fn hosts_word_for_a_not_approved_host_is_not_paired_either_way() {
        let state = State::NotApproved {
            reason: "not approved".to_owned(),
            had_token: false,
        };
        for holds in [true, false] {
            assert_eq!(state_words(Some(&state), 0, holds), "Not paired");
        }
    }

    #[test]
    fn hosts_word_for_a_closed_host_holding_sessions_is_reconnecting() {
        let state = State::Closed {
            reason: "dropped".to_owned(),
        };
        assert_eq!(state_words(Some(&state), 1, true), "Reconnecting…");
    }

    #[test]
    fn hosts_word_for_a_closed_host_without_sessions_is_offline() {
        let state = State::Closed {
            reason: "dropped".to_owned(),
        };
        assert_eq!(state_words(Some(&state), 1, false), "Offline");
    }

    #[test]
    fn hosts_word_for_an_init_host_holding_sessions_is_reconnecting() {
        assert_eq!(state_words(Some(&State::Init), 0, true), "Reconnecting…");
    }

    #[test]
    fn hosts_word_for_an_init_host_without_sessions_is_connecting() {
        assert_eq!(state_words(Some(&State::Init), 0, false), "Connecting…");
    }

    #[test]
    fn hosts_word_for_a_connecting_host_holding_sessions_is_reconnecting() {
        let parts = RowParts::of(Some(&State::Connecting), None, None, true, 1);
        assert_eq!(parts.state_word, "Reconnecting…");
    }

    #[test]
    fn hosts_word_for_a_connecting_host_without_sessions_is_connecting() {
        assert_eq!(
            state_words(Some(&State::Connecting), 1, false),
            "Connecting…"
        );
    }

    #[test]
    fn hosts_word_for_an_error_host_is_offline_either_way() {
        let state = State::Error {
            reason: "no handshake".to_owned(),
        };
        for holds in [true, false] {
            assert_eq!(state_words(Some(&state), 1, holds), "Offline");
        }
    }

    #[test]
    fn hosts_word_for_an_auth_failed_host_is_offline_either_way() {
        let state = State::AuthFailed {
            reason: "refused".to_owned(),
        };
        for holds in [true, false] {
            assert_eq!(state_words(Some(&state), 0, holds), "Offline");
        }
    }

    /// The header the desktop's sidebar gives a host in `state`, as
    /// `RootView::host_header_state` maps it.
    fn desktop_header(state: Option<&State>) -> HostHeaderState {
        match state {
            Some(State::Open { .. }) => HostHeaderState::Online,
            Some(State::Init | State::Connecting) => HostHeaderState::Connecting,
            Some(State::NotApproved { .. }) => HostHeaderState::NotPaired,
            Some(State::Closed { .. } | State::AuthFailed { .. } | State::Error { .. }) | None => {
                HostHeaderState::Offline
            }
        }
    }

    #[test]
    fn auth_failed_reads_offline_like_the_home_header() {
        let states = [
            State::Init,
            State::Connecting,
            State::Open {
                negotiated: 26,
                features: Vec::new(),
                origin: None,
                build_version: None,
            },
            State::Closed {
                reason: "dropped".to_owned(),
            },
            State::AuthFailed {
                reason: "refused".to_owned(),
            },
            State::NotApproved {
                reason: "not approved".to_owned(),
                had_token: false,
            },
            State::Error {
                reason: "no handshake".to_owned(),
            },
        ];
        let inputs = states.iter().map(Some).chain([None]);
        for state in inputs {
            for holds in [false, true] {
                for attempt in [0, 2] {
                    let home = phone_host_state(state, attempt, holds, desktop_header(state));
                    assert_eq!(
                        state_words(state, attempt, holds),
                        home.label().unwrap_or("Online"),
                        "{state:?}, holding sessions {holds}, attempt {attempt}"
                    );
                }
            }
        }
    }

    #[test]
    fn hosts_word_without_a_connection_is_offline_either_way() {
        for holds in [true, false] {
            assert_eq!(state_words(None, 0, holds), "Offline");
        }
    }

    #[test]
    fn hosts_word_for_the_first_close_after_open_is_reconnecting() {
        let state = State::Closed {
            reason: "dropped".to_owned(),
        };
        assert_eq!(state_words(Some(&state), 1, true), "Reconnecting…");
    }

    #[test]
    fn hosts_word_for_redialling_after_the_first_close_is_reconnecting() {
        assert_eq!(
            state_words(Some(&State::Connecting), 1, true),
            "Reconnecting…"
        );
    }

    #[test]
    fn hosts_word_for_a_foreground_restart_is_reconnecting() {
        assert_eq!(
            state_words(Some(&State::Connecting), 0, true),
            "Reconnecting…"
        );
    }

    #[test]
    fn hosts_word_for_a_failed_retry_is_offline() {
        let state = State::Closed {
            reason: "no route".to_owned(),
        };
        assert_eq!(state_words(Some(&state), 2, true), "Offline");
    }

    #[test]
    fn hosts_word_for_a_later_redial_is_connecting() {
        assert_eq!(
            state_words(Some(&State::Connecting), 2, true),
            "Connecting…"
        );
    }
}
