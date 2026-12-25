//! The phone root: a `RootView` in the phone shape, with no This PC, drawn
//! by the phone's own root: the first-run form, the saved hosts' rows and
//! the Pair dialog.

use crate::support;

use daemon_client::device_tokens::DeviceTokenStore as _;
use gpui::{Edges, KeyboardKind, Pixels, TestAppContext, WindowInsets, point, px};
use protocol::{
    ClientMessage, DEVICE_NOT_APPROVED, DaemonMessage, DevicePairOutcome, FEATURE_CLIENT_PRESENCE,
    FEATURE_RELAY_PUSH,
};
use rustling_tulip_native::connection_picker::TypedHostError;
use rustling_tulip_native::phone::{PhoneLayout, PhoneRoot};
use rustling_tulip_native::target::{HostKey, SshHost, Target};
use rustling_tulip_native::{Connection, NetCommand, NetEvent, RootView};
use serde_json::json;
use support::{Harness, REMOTE, TestDir, saved_remote, saved_ui, seed_ui, session};

/// A tailnet host the specs add by typing it.
const TYPED: &str = "den.tail1234.ts.net";

/// Whether the last frame drew what `selector` tags.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).size.width > px(0.0)
}

/// Types `text` key by key into the focused field.
fn type_text(h: &mut Harness<'_>, text: &str) {
    let keys: Vec<String> = text.chars().map(|c| c.to_string()).collect();
    h.keys(&keys.join(" "));
}

/// Types `text` into the focused field exactly as written, spaces and
/// symbols included.
fn type_input(h: &mut Harness<'_>, text: &str) {
    h.cx.simulate_input(text);
    h.cx.run_until_parked_with_frame();
}

/// The refusal the phone's add form shows, if any.
fn host_error(h: &mut Harness<'_>) -> Option<String> {
    h.cx.update(|window, cx| {
        window
            .root::<PhoneRoot>()
            .flatten()
            .and_then(|phone| phone.read(cx).host_error().map(str::to_owned))
    })
}

/// A connection to the saved [`REMOTE`] that its daemon refused: it does
/// not know this phone, which holds no token for it.
fn not_approved_without_token() -> Connection {
    let mut conn = Connection::for_target(saved_remote());
    conn.on_connecting();
    conn.on_socket_open(8787);
    conn.on_not_approved(DEVICE_NOT_APPROVED.to_owned(), false);
    conn
}

#[gpui::test]
fn no_saved_host_shows_the_first_run_screen(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);

    for selector in ["phone-host-name", "phone-host-port", "phone-host-add"] {
        assert!(drawn(&mut h, selector), "{selector} is drawn");
    }
    assert!(!drawn(&mut h, "phone-host-error"), "no refusal shows yet");
    assert!(
        h.opened_targets().is_empty(),
        "a phone with no saved host opens nothing"
    );
}

/// The layout the phone draws by follows its window's size: the harness's
/// phone-shaped window keeps one pane, an iPad's landscape window fits two,
/// and an iPhone's portrait window keeps one.
#[gpui::test]
fn the_layout_follows_the_windows_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    let layout = |h: &mut Harness<'_>| {
        h.cx.update(|window, cx| {
            window
                .root::<PhoneRoot>()
                .flatten()
                .map(|phone| phone.read(cx).layout())
        })
    };
    assert_eq!(
        layout(&mut h),
        Some(PhoneLayout::Single),
        "the harness opens a phone-shaped window, one pane wide"
    );
    h.cx.simulate_resize(gpui::size(px(1180.0), px(820.0)));
    h.cx.run_until_parked_with_frame();
    assert_eq!(
        layout(&mut h),
        Some(PhoneLayout::TwoPane),
        "an iPad's landscape window fits two panes"
    );
    h.cx.simulate_resize(gpui::size(px(402.0), px(874.0)));
    h.cx.run_until_parked_with_frame();
    assert_eq!(
        layout(&mut h),
        Some(PhoneLayout::Single),
        "an iPhone's portrait window keeps one pane"
    );
}

#[gpui::test]
fn adding_a_typed_host_saves_and_connects_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);

    h.click_on("phone-host-name");
    type_text(&mut h, TYPED);
    h.click_on("phone-host-port");
    h.keys("end backspace backspace backspace backspace");
    type_text(&mut h, "8787");
    h.click_on("phone-host-add");

    let typed = Target::tailnet(TYPED, Some(8787));
    assert_eq!(h.opened_targets(), vec![typed.clone()], "Add connects it");
    let saved = saved_ui(&dir)["saved_hosts"].clone();
    assert!(
        saved
            .as_array()
            .is_some_and(|hosts| hosts.iter().any(|host| host["name"] == TYPED)),
        "Add saves it: {saved}"
    );
    assert!(drawn(&mut h, &format!("phone-host-row-{TYPED}")));

    h.click_on("phone-host-add-another");
    h.click_on("phone-host-name");
    type_text(&mut h, "lab.tail1234.ts.net");
    h.click_on("phone-host-port");
    h.keys("end backspace backspace backspace backspace");
    type_text(&mut h, "abc");
    h.click_on("phone-host-add");

    assert!(drawn(&mut h, "phone-host-error"));
    assert_eq!(
        host_error(&mut h),
        Some(TypedHostError::Port.to_string()),
        "the form shows the typed host's refusal"
    );
    assert_eq!(
        h.opened_targets(),
        vec![typed],
        "a refused host opens nothing"
    );
}

#[gpui::test]
fn a_paired_open_host_offers_no_pair_and_a_refused_token_offers_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    h.host(&saved_remote()).connect();

    let pair = format!("phone-host-pair-{REMOTE}");
    assert!(drawn(&mut h, "phone-home"), "an open host shows Home");
    assert!(!drawn(&mut h, &pair), "a paired, open host offers no Pair");

    let mut revoked = Connection::for_target(saved_remote());
    revoked.on_connecting();
    revoked.on_socket_open(8787);
    revoked.on_not_approved(DEVICE_NOT_APPROVED.to_owned(), true);
    h.host(&saved_remote()).event(NetEvent::State(revoked));

    assert!(
        drawn(&mut h, &pair),
        "a host that refused the phone's token offers Pair"
    );
}

#[gpui::test]
fn a_saved_host_with_a_token_lists_its_sessions_at_window_width(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    {
        let mut host = h.host(&saved_remote());
        host.connect();
        host.send(DaemonMessage::Sessions {
            sessions: vec![session("s1").build()],
        });
    }
    let wire = HostKey::of(&saved_remote())
        .wire()
        .expect("a tailnet host has a wire key")
        .to_owned();
    let row_id = format!("phone-home-row-{wire}::s1");
    let row = row_id.as_str();

    assert!(drawn(&mut h, "phone-home"), "Home shows");
    let window_width = h.cx.update(|window, _| window.viewport_size().width);
    assert_eq!(
        h.bounds("phone-home").size.width,
        window_width,
        "the list spans the window"
    );
    assert!(drawn(&mut h, row), "the host's session is listed");
    assert!(
        !drawn(&mut h, &format!("phone-home-host-{wire}")),
        "one open host gets no header"
    );
    for chrome in [
        "sidebar-panel",
        "sidebar-session-hint",
        "sidebar-add-shell",
        "sidebar-more",
    ] {
        assert!(!drawn(&mut h, chrome), "no {chrome} on the phone");
    }
    assert!(
        !drawn(&mut h, &format!("phone-host-row-{REMOTE}")),
        "Home replaces the host's row"
    );
    h.click_on("phone-settings-open");
    h.click_on("phone-settings-row-hosts");
    assert!(
        drawn(&mut h, "phone-host-add-another"),
        "Settings' Hosts page draws it"
    );
    h.click_on("phone-settings-back");
    h.click_on("phone-settings-back");
    assert!(drawn(&mut h, "phone-home"), "Back returns Home");

    h.host(&saved_remote()).sent();
    h.click_on(row);
    assert!(drawn(&mut h, "phone-session"), "a tap shows the session");
    let sent = h.host(&saved_remote()).sent();
    assert!(
        matches!(
            sent.as_slice(),
            [
                protocol::ClientMessage::LoadChat { session_id, .. },
                protocol::ClientMessage::WatchDashboard { on: true },
            ] if session_id == "s1"
        ),
        "a tap sends its chat's load and the context label's Dashboard watch: {sent:?}"
    );
    assert!(
        h.host(&saved_remote()).commands().is_empty(),
        "a tap commands nothing"
    );
}

#[gpui::test]
fn the_phone_list_draws_no_detached_stop_all(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    {
        let mut host = h.host(&saved_remote());
        host.connect();
        host.send(DaemonMessage::Sessions {
            sessions: vec![session("s1").status("working").build()],
        });
    }

    assert!(drawn(&mut h, "detached-banner"), "the banner's text shows");
    assert!(
        !drawn(&mut h, "detached-stop-all"),
        "the phone's list offers no Stop all"
    );
}

#[gpui::test]
fn a_host_with_no_token_offers_pair_and_opens_the_dialog(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.host(&saved_remote())
        .event(NetEvent::State(not_approved_without_token()));

    let pair = format!("phone-host-pair-{REMOTE}");
    assert!(drawn(&mut h, &format!("phone-host-row-{REMOTE}")));
    assert!(drawn(&mut h, &pair), "a host with no token offers Pair");
    assert!(
        !h.root(|root, _| root.device_pairing_open()),
        "the dialog never opens on its own"
    );

    h.click_on(&pair);
    assert!(h.root(|root, _| root.device_pairing_open()));
    h.click_on("device-pairing-ask");
    h.host(&saved_remote())
        .send(DaemonMessage::DevicePairPending {
            request_id: "r1".to_owned(),
            expires_in_secs: 300,
        });
    h.host(&saved_remote())
        .send(DaemonMessage::DevicePairDecided {
            request_id: "r1".to_owned(),
            outcome: DevicePairOutcome::Approved,
        });
    h.keys("1 2 3 4 5 6");
    assert_eq!(
        h.root(RootView::device_pairing_code).as_deref(),
        Some("123456")
    );
    h.click_on("device-pairing-pair");

    let redeemed: Vec<String> = h
        .host(&saved_remote())
        .commands()
        .into_iter()
        .filter_map(|command| match command {
            NetCommand::PairRedeem { code } => Some(code),
            _ => None,
        })
        .collect();
    assert_eq!(redeemed, ["123456"]);
}

#[gpui::test]
fn the_pairing_code_field_raises_the_number_pad(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = phone_with_pairing_open(cx, &dir);
    h.click_on("device-pairing-ask");
    h.host(&saved_remote())
        .send(DaemonMessage::DevicePairPending {
            request_id: "r1".to_owned(),
            expires_in_secs: 300,
        });
    h.click_on("device-pairing-have-code");

    assert!(drawn(&mut h, "device-pairing-code"), "the code field shows");
    let config = h
        .root(RootView::device_pairing_code_configuration)
        .expect("the code field asks for a keyboard while the dialog is open");
    assert_eq!(
        config.keyboard,
        KeyboardKind::Number,
        "a six-digit code raises the number pad"
    );
}

/// A phone whose one saved host has no token, with its Pair dialog open.
fn phone_with_pairing_open<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    seed_ui(
        dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, dir);
    h.host(&saved_remote())
        .event(NetEvent::State(not_approved_without_token()));
    h.click_on(&format!("phone-host-pair-{REMOTE}"));
    assert!(h.root(|root, _| root.device_pairing_open()));
    h
}

#[gpui::test]
fn the_phone_pairing_dialog_names_the_phone(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = phone_with_pairing_open(cx, &dir);

    let line = h
        .root(|root, _| root.device_pairing_line())
        .unwrap_or_default();
    assert!(
        line.contains("this phone"),
        "the line names the phone: {line:?}"
    );
    assert!(
        !line.contains("this PC"),
        "the line never says this PC: {line:?}"
    );
}

#[gpui::test]
fn have_a_code_lines_up_with_the_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = phone_with_pairing_open(cx, &dir);
    h.click_on("device-pairing-ask");
    h.host(&saved_remote())
        .send(DaemonMessage::DevicePairPending {
            request_id: "r1".to_owned(),
            expires_in_secs: 300,
        });

    assert!(drawn(&mut h, "device-pairing-have-code"), "the link shows");
    // The link's box holds its hover wash; its words are what line up.
    assert!(
        drawn(&mut h, "device-pairing-have-code-label"),
        "its words show"
    );
    assert_eq!(
        h.bounds("device-pairing-have-code-label").left(),
        h.bounds("device-pairing-line").left(),
        "Have a code? starts where the line above it starts"
    );
}

#[gpui::test]
fn the_pairing_scrim_covers_the_whole_phone(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = phone_with_pairing_open(cx, &dir);
    let insets = WindowInsets {
        safe_area: Edges {
            top: px(47.0),
            right: px(0.0),
            bottom: px(34.0),
            left: px(0.0),
        },
        ..WindowInsets::default()
    };
    h.cx.update(|window, cx| {
        let phone = window
            .root::<PhoneRoot>()
            .flatten()
            .expect("the window's root is the phone's");
        phone.update(cx, |phone, cx| phone.set_insets_override(Some(insets), cx));
    });
    h.cx.run_until_parked_with_frame();

    let window = h.cx.update(|window, _| window.viewport_size());
    let scrim = h.bounds("device-pairing-scrim");
    assert_eq!(scrim.top(), px(0.0), "the scrim dims the status bar");
    assert_eq!(scrim.size.width, window.width, "the scrim spans the window");
    assert_eq!(
        scrim.size.height, window.height,
        "the scrim dims the bottom strip"
    );
}

/// Whether `msg` is a presence report or one of This PC's tab and layout
/// messages, none of which a phone sends.
fn desktop_only(msg: &ClientMessage) -> bool {
    matches!(
        msg,
        ClientMessage::ReportPresence { .. }
            | ClientMessage::CreateTab { .. }
            | ClientMessage::RearrangeTab { .. }
            | ClientMessage::ListTabs
            | ClientMessage::RehostPanes { .. }
            | ClientMessage::RebindHostSessions { .. }
    )
}

#[gpui::test]
fn the_phone_sends_no_local_open_tab_layout_or_presence_message(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    assert_eq!(
        h.opened_targets(),
        vec![saved_remote()],
        "the saved host, and only it, connects at start"
    );
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    let mut features = support::daemon_features();
    features.push(FEATURE_CLIENT_PRESENCE.to_owned());
    let mut sent = {
        let mut host = h.host(&saved_remote());
        host.connect_keeping_sent_with(features);
        host.send(DaemonMessage::Sessions {
            sessions: vec![session("s1").build()],
        });
        host.sent()
    };

    h.cx.update(|window, _| window.activate_window());
    h.cx.run_until_parked_with_frame();
    sent.extend(h.host(&saved_remote()).sent());

    let opened = h.opened_targets();
    assert!(
        opened.contains(&saved_remote()),
        "the saved host is opened: {opened:?}"
    );
    assert!(
        !opened.contains(&Target::Local),
        "This PC is never opened: {opened:?}"
    );
    let offending: Vec<&ClientMessage> = sent.iter().filter(|msg| desktop_only(msg)).collect();
    assert!(offending.is_empty(), "the phone sent {offending:?}");
}

#[gpui::test]
fn returning_to_the_foreground_redials_a_dropped_host(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({
            "saved_hosts": [
                { "name": REMOTE, "port": 8787 },
                { "name": TYPED, "port": 8787 },
            ]
        }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    h.tokens().set(TYPED, "t2").expect("seed a token");

    h.host(&saved_remote()).connect();
    let typed = Target::tailnet(TYPED, Some(8787));
    h.host(&typed).connect();

    let mut conn = Connection::for_target(saved_remote());
    conn.on_connecting();
    conn.on_socket_open(8787);
    let _ = conn.on_closed("suspended".to_owned());
    h.host(&saved_remote()).event(NetEvent::State(conn));

    let _ = h.host(&saved_remote()).commands();
    let _ = h.host(&typed).commands();
    let opened = h.opened_targets();

    h.cx.simulate_visibility_change(gpui::WindowVisibility::Hidden);
    h.cx.run_until_parked_with_frame();
    let commanded = h.host(&saved_remote()).commands();
    assert!(
        !commanded
            .iter()
            .any(|command| matches!(command, NetCommand::Restart)),
        "going to the background redials nothing"
    );
    assert_eq!(
        h.opened_targets(),
        opened,
        "going to the background opens nothing"
    );

    h.cx.simulate_visibility_change(gpui::WindowVisibility::Visible);
    h.cx.run_until_parked_with_frame();
    let restarts = h
        .host(&saved_remote())
        .commands()
        .iter()
        .filter(|command| matches!(command, NetCommand::Restart))
        .count();
    assert_eq!(restarts, 1, "the dropped host is redialled once");
    let commanded = h.host(&typed).commands();
    assert!(
        !commanded
            .iter()
            .any(|command| matches!(command, NetCommand::Restart)),
        "an open host is left alone"
    );
    assert_eq!(h.opened_targets(), opened, "a redial opens nothing new");
}

#[gpui::test]
fn a_phone_keeps_a_menu_open_while_a_host_sends_events(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    {
        let mut host = h.host(&saved_remote());
        host.connect();
        host.send(DaemonMessage::Sessions {
            sessions: vec![session("s1").build()],
        });
    }
    let remote_key = HostKey::of(&saved_remote());
    h.root_update(move |root, window, cx| {
        root.open_session_menu(
            &remote_key,
            "s1",
            None,
            point(px(40.0), px(12.0)),
            window,
            cx,
        );
    });
    assert_eq!(
        h.root(|root, _| root.session_menu().map(str::to_owned)),
        Some("s1".to_owned()),
        "the menu opens"
    );

    h.host(&saved_remote()).send(DaemonMessage::SessionUpdated {
        session: session("s1").build(),
        request_id: None,
    });
    h.cx.run_until_parked_with_frame();

    assert_eq!(
        h.root(|root, _| root.session_menu().map(str::to_owned)),
        Some("s1".to_owned()),
        "a host's event leaves the menu open"
    );
}

/// The SSH host the host-key specs dial.
const SSH: &str = "me@box";

/// The target [`SSH`] is.
fn ssh_target() -> Target {
    Target::parse_ssh(SSH, None).expect("an SSH host string")
}

/// A connection to `target` its daemon refused, as an SSH host refuses an
/// unknown host key.
fn refused(target: &Target) -> Connection {
    let mut conn = Connection::for_target(target.clone());
    conn.on_connecting();
    conn.on_auth_failed("the host's key is not trusted".to_owned());
    conn
}

/// A connection to `target` the daemon dropped, as a host that is switched
/// off leaves it: offline, with no reason line, and offering Retry.
fn offline(target: &Target) -> Connection {
    let mut conn = Connection::for_target(target.clone());
    conn.on_connecting();
    let _ = conn.on_closed("gone".to_owned());
    conn
}

/// The pending host key the window holds for `key`.
fn pending(h: &mut Harness<'_>, key: &HostKey) -> Option<String> {
    h.root(|root, _| root.unverified_fingerprint(key).map(str::to_owned))
}

/// A phone over `dir` with [`SSH`] saved, its connection reporting
/// `SHA256:abc` as the host key the user has not trusted.
fn phone_with_an_unverified_key<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
) -> (Harness<'a>, HostKey) {
    seed_ui(
        dir,
        &json!({ "saved_hosts": [{ "kind": "ssh", "name": SSH }] }),
    );
    let mut h = Harness::phone(cx, dir);
    let target = ssh_target();
    let key = HostKey::of(&target);
    h.host(&target).event(NetEvent::HostKeyUnverified {
        fingerprint: "SHA256:abc".to_owned(),
    });
    h.host(&target).event(NetEvent::State(refused(&target)));
    (h, key)
}

#[gpui::test]
fn an_unverified_host_key_is_held_until_the_connection_leaves_auth_failed(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, key) = phone_with_an_unverified_key(cx, &dir);
    assert_eq!(
        pending(&mut h, &key),
        Some("SHA256:abc".to_owned()),
        "a refused host key stays pending until the user answers"
    );

    let mut connecting = Connection::for_target(ssh_target());
    connecting.on_connecting();
    h.host(&ssh_target()).event(NetEvent::State(connecting));

    assert_eq!(
        pending(&mut h, &key),
        None,
        "a connection that left auth failed holds no pending key"
    );
}

#[gpui::test]
fn trusting_an_unverified_host_key_saves_it_and_redials_with_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, key) = phone_with_an_unverified_key(cx, &dir);

    h.root_update(|root, window, cx| root.trust_host_key(&key, window, cx));

    let dialled = h
        .opened_targets()
        .pop()
        .expect("Trust dials the host again");
    assert_eq!(
        dialled.ssh_host().and_then(SshHost::host_fingerprint),
        Some("SHA256:abc"),
        "the redial carries the trusted key"
    );
    assert_eq!(
        saved_ui(&dir)["saved_hosts"][0]["host_fingerprint"],
        "SHA256:abc",
        "the saved record keeps the trusted key"
    );
    assert_eq!(pending(&mut h, &key), None, "nothing is pending any more");
}

#[gpui::test]
fn cancelling_an_unverified_host_key_saves_nothing_and_does_not_redial(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, key) = phone_with_an_unverified_key(cx, &dir);
    let opened = h.opened_targets();

    h.root_update(|root, _, cx| root.cancel_host_key(&key, cx));

    assert_eq!(h.opened_targets(), opened, "Cancel dials nothing");
    assert!(
        saved_ui(&dir)["saved_hosts"][0]
            .get("host_fingerprint")
            .is_none(),
        "Cancel saves no key"
    );
    assert_eq!(pending(&mut h, &key), None, "nothing is pending any more");
}

#[gpui::test]
fn re_adding_a_trusted_ssh_host_dials_with_its_pin(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({
            "saved_hosts": [{
                "kind": "ssh",
                "name": SSH,
                "enabled": false,
                "host_fingerprint": "SHA256:abc",
            }],
        }),
    );
    let mut h = Harness::phone(cx, &dir);
    assert!(
        h.opened_targets().is_empty(),
        "a switched-off host dials nothing at launch"
    );

    h.root_update(|root, window, cx| root.add_saved_host(ssh_target(), window, cx));

    let dialled = h.opened_targets().pop().expect("Add connects it");
    assert_eq!(
        dialled.ssh_host().and_then(SshHost::host_fingerprint),
        Some("SHA256:abc"),
        "the saved key is dialled with, not the typed target's"
    );
}

#[gpui::test]
fn the_add_form_has_an_ssh_mode_that_adds_a_typed_ssh_host(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);

    assert!(
        drawn(&mut h, "phone-host-mode-tailnet"),
        "a phone with no saved host opens the form on Tailnet"
    );
    h.click_on("phone-host-mode-ssh");
    assert!(
        drawn(&mut h, "phone-host-ssh"),
        "SSH mode shows its host field"
    );
    h.click_on("phone-host-ssh");
    type_input(&mut h, SSH);
    h.click_on("phone-host-command");
    type_input(&mut h, "hostname");
    h.click_on("phone-host-add");

    let typed = Target::parse_ssh(SSH, Some("hostname")).expect("an SSH target");
    assert_eq!(h.opened_targets(), vec![typed], "Add connects the SSH host");
    let saved = saved_ui(&dir)["saved_hosts"].clone();
    assert_eq!(
        saved[0]["kind"], "ssh",
        "the record is an SSH host: {saved}"
    );
    assert_eq!(saved[0]["name"], SSH, "the record keeps the typed host");
    assert_eq!(
        saved[0]["remote_command"], "hostname",
        "the record keeps the typed command"
    );
}

#[gpui::test]
fn an_ssh_host_without_user_at_is_refused_in_the_form(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    h.click_on("phone-host-mode-ssh");
    h.click_on("phone-host-ssh");
    type_input(&mut h, "box");
    h.click_on("phone-host-add");

    assert!(drawn(&mut h, "phone-host-error"), "the refusal shows");
    assert_eq!(
        host_error(&mut h),
        Some(
            "Type it as user@host or user@host:port: the phone has no SSH config to look a name up \
             in."
                .to_owned()
        )
    );
    assert!(
        h.opened_targets().is_empty(),
        "a refused host opens nothing"
    );
}

#[gpui::test]
fn editing_the_name_clears_the_add_error(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    h.click_on("phone-host-name");
    type_text(&mut h, "second");
    h.click_on("phone-host-add");
    assert!(drawn(&mut h, "phone-host-error"), "the name is refused");

    h.click_on("phone-host-name");
    h.keys("end");
    assert!(
        drawn(&mut h, "phone-host-error"),
        "the refusal stays until the text changes"
    );
    type_text(&mut h, ".tail1234.ts.net");
    assert!(
        !drawn(&mut h, "phone-host-error"),
        "typing on clears the refusal"
    );

    h.click_on("phone-host-port");
    h.keys("end");
    type_text(&mut h, "x");
    h.click_on("phone-host-add");
    assert_eq!(
        host_error(&mut h),
        Some(TypedHostError::Port.to_string()),
        "the port is refused"
    );
    assert!(drawn(&mut h, "phone-host-error"));

    h.click_on("phone-host-port");
    h.keys("end backspace");
    assert!(
        !drawn(&mut h, "phone-host-error"),
        "editing the port clears its refusal"
    );
}

#[gpui::test]
fn the_ssh_form_shows_the_phones_public_key_and_copy_puts_it_on_the_clipboard(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    h.click_on("phone-host-mode-ssh");

    assert!(drawn(&mut h, "phone-host-key"), "the phone's key shows");
    h.click_on("phone-host-copy-key");
    let copied = h.clipboard().expect("Copy puts the key on the clipboard");
    assert!(
        copied.starts_with("ssh-ed25519 "),
        "an authorized_keys line: {copied}"
    );
    assert!(
        copied.ends_with(" rustling-tulip-phone"),
        "carrying the phone's key comment: {copied}"
    );
}

/// The insets a phone draws with a `keyboard`-tall on-screen keyboard up.
fn keyboard_insets(keyboard: Pixels) -> WindowInsets {
    WindowInsets {
        safe_area: Edges {
            top: px(62.0),
            bottom: px(34.0),
            ..Edges::default()
        },
        ime: Edges {
            bottom: keyboard,
            ..Edges::default()
        },
        ..WindowInsets::default()
    }
}

#[gpui::test]
fn add_stays_above_the_keyboard_unscrolled(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    // An iPhone's own width, so the SSH key the form shows wraps to at
    // least three lines and the form is taller than the room it has.
    h.cx.simulate_resize(gpui::size(px(402.0), px(874.0)));
    h.cx.run_until_parked_with_frame();
    h.click_on("phone-host-mode-ssh");
    let keyboard = px(336.0);
    let insets = keyboard_insets(keyboard);
    h.cx.update(|window, cx| {
        let phone = window
            .root::<PhoneRoot>()
            .flatten()
            .expect("the window's root is the phone's");
        phone.update(cx, |phone, cx| phone.set_insets_override(Some(insets), cx));
    });
    h.cx.run_until_parked_with_frame();

    let keyboard_top = h.cx.update(|window, _| window.viewport_size().height) - keyboard;
    assert!(
        drawn(&mut h, "phone-hosts-body"),
        "the first run's hosts content scrolls"
    );
    let body = h.bounds("phone-hosts-body");
    assert!(
        body.bottom() <= keyboard_top,
        "the hosts body stops above the keyboard: {body:?}, keyboard top {keyboard_top:?}"
    );

    let add = h.bounds("phone-host-add");
    assert!(
        add.size.height > px(0.0) && add.bottom() <= keyboard_top,
        "Add shows above the keyboard unscrolled: {add:?}, keyboard top {keyboard_top:?}"
    );
    assert!(
        body.bottom() <= add.top(),
        "the fields scroll above Add: {body:?}, {add:?}"
    );

    for last in ["phone-host-command", "phone-host-copy-key"] {
        h.scroll_into_view("phone-hosts-body", last);
        let shown = h.bounds(last);
        assert!(
            shown.size.height > px(0.0) && shown.bottom() <= add.top(),
            "{last} scrolls wholly above Add: {shown:?}, {add:?}"
        );
    }
    assert_eq!(
        h.bounds("phone-host-add"),
        add,
        "Add stays put as the fields scroll"
    );
}

#[gpui::test]
fn an_unknown_host_key_shows_its_fingerprint_with_trust_and_cancel(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, key) = phone_with_an_unverified_key(cx, &dir);
    assert_eq!(
        pending(&mut h, &key),
        Some("SHA256:abc".to_owned()),
        "the host key is pending"
    );

    for selector in [
        format!("phone-host-hostkey-{SSH}"),
        format!("phone-host-trust-{SSH}"),
        format!("phone-host-cancel-{SSH}"),
    ] {
        assert!(drawn(&mut h, &selector), "{selector} shows");
    }
    assert!(
        !drawn(&mut h, &format!("phone-host-reason-{SSH}")),
        "the prompt replaces the reason line"
    );
    assert!(
        !drawn(&mut h, &format!("phone-host-retry-{SSH}")),
        "the prompt replaces Retry"
    );
}

#[gpui::test]
fn trust_on_the_row_saves_the_fingerprint_and_redials(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, key) = phone_with_an_unverified_key(cx, &dir);

    h.click_on(&format!("phone-host-trust-{SSH}"));

    let dialled = h
        .opened_targets()
        .pop()
        .expect("Trust dials the host again");
    assert_eq!(
        dialled.ssh_host().and_then(SshHost::host_fingerprint),
        Some("SHA256:abc"),
        "the redial carries the trusted key"
    );
    assert_eq!(
        saved_ui(&dir)["saved_hosts"][0]["host_fingerprint"],
        "SHA256:abc",
        "the saved record keeps the trusted key"
    );
    assert!(
        !drawn(&mut h, &format!("phone-host-hostkey-{SSH}")),
        "the prompt goes once answered"
    );
    assert_eq!(pending(&mut h, &key), None, "nothing is pending any more");
}

#[gpui::test]
fn cancel_on_the_row_saves_nothing_and_hides_the_prompt(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, key) = phone_with_an_unverified_key(cx, &dir);
    let opened = h.opened_targets();

    h.click_on(&format!("phone-host-cancel-{SSH}"));

    assert_eq!(h.opened_targets(), opened, "Cancel dials nothing");
    assert!(
        saved_ui(&dir)["saved_hosts"][0]
            .get("host_fingerprint")
            .is_none(),
        "Cancel saves no key"
    );
    assert!(
        !drawn(&mut h, &format!("phone-host-hostkey-{SSH}")),
        "the prompt goes once answered"
    );
    assert_eq!(pending(&mut h, &key), None, "nothing is pending any more");
}

#[gpui::test]
fn a_stopped_host_shows_its_reason_and_retry_restarts_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "kind": "ssh", "name": SSH }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.host(&ssh_target())
        .event(NetEvent::State(refused(&ssh_target())));

    assert!(
        drawn(&mut h, &format!("phone-host-reason-{SSH}")),
        "a stopped host shows its reason"
    );
    assert!(
        drawn(&mut h, &format!("phone-host-retry-{SSH}")),
        "a stopped host offers Retry"
    );
    let _ = h.host(&ssh_target()).commands();

    h.click_on(&format!("phone-host-retry-{SSH}"));

    let restarts = h
        .host(&ssh_target())
        .commands()
        .iter()
        .filter(|command| matches!(command, NetCommand::Restart))
        .count();
    assert_eq!(restarts, 1, "Retry restarts the host");
}

#[gpui::test]
fn an_offline_host_card_keeps_its_height_through_a_redial(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "kind": "ssh", "name": SSH }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    let target = ssh_target();
    h.host(&target).event(NetEvent::State(offline(&target)));
    let card = format!("phone-host-row-{SSH}");

    assert!(
        drawn(&mut h, &format!("phone-host-retry-{SSH}")),
        "an offline host offers Retry"
    );
    let offline_height = h.bounds(&card).size.height;

    let redialling = {
        let mut conn = Connection::for_target(target.clone());
        conn.on_connecting();
        conn
    };
    h.host(&target).event(NetEvent::State(redialling));

    assert_eq!(
        h.bounds(&card).size.height,
        offline_height,
        "the card keeps its height while it redials"
    );
}

#[gpui::test]
fn an_ssh_only_host_offers_no_notifications_switch(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "kind": "ssh", "name": SSH }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    let mut features = support::daemon_features();
    features.push(FEATURE_RELAY_PUSH.to_owned());
    {
        let mut host = h.host(&ssh_target());
        host.connect_keeping_sent_with(features);
        host.send(DaemonMessage::Sessions {
            sessions: vec![session("s1").build()],
        });
    }

    assert!(drawn(&mut h, "phone-home"), "the open SSH host shows Home");
    assert!(
        !drawn(&mut h, &format!("phone-host-push-{SSH}")),
        "an SSH-only host offers no Notifications switch"
    );
    assert!(
        !h.host(&ssh_target())
            .sent()
            .iter()
            .any(|msg| matches!(msg, ClientMessage::RegisterPush { .. })),
        "an SSH-only host registers no push"
    );
}
