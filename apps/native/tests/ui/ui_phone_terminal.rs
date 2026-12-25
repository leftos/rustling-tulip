//! The phone's terminal slot: one session's live terminal held by the root
//! under the session's pop-out slot id, attached with a scrollback load,
//! claiming the PTY size, drawn at the phone's own font size, and detached
//! when it closes, with no tab, layout or pop-out window.

use crate::support;

use daemon_client::device_tokens::DeviceTokenStore as _;
use gpui::{
    BackGesturePhase, Edges, InputHandler as _, Modifiers, Pixels, Point, ScrollDelta, ScrollEvent,
    TestAppContext, TouchPhase, WindowInsets, WindowOptions, point, px,
};
use protocol::{
    ChatEntry, ChatOption, ChatPrompt, ChatPromptKind, ChatScreen, ClientMessage, ComposerState,
    DaemonMessage, SessionSnapshot,
};
use rustling_tulip_native::chat::PaneView;
use rustling_tulip_native::keyboard::{KeyboardCall, clear_keyboard_calls, keyboard_calls};
use rustling_tulip_native::phone::PhoneRoot;
use rustling_tulip_native::target::{HostKey, Target};
use rustling_tulip_native::{Connection, NetEvent, RootView};
use serde_json::json;
use std::time::Duration;
use support::{Harness, REMOTE, TestDir, repo, saved_remote, seed_ui, session};

/// `a` working with a mirrored chat, `n` working with no agent, both in r1.
fn listed() -> Vec<SessionSnapshot> {
    vec![
        session("a")
            .label("Alpha")
            .in_repo("r1")
            .status("working")
            .build(),
        session("n")
            .label("November")
            .in_repo("r1")
            .status("working")
            .no_agent()
            .build(),
    ]
}

/// A phone with the saved [`REMOTE`] open, listing [`listed`], everything
/// sent so far drained.
fn open_phone<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    seed_ui(
        dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    let mut host = h.host(&saved_remote());
    host.connect();
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1")],
    });
    host.send(DaemonMessage::Sessions { sessions: listed() });
    h.host(&saved_remote()).sent();
    h
}

/// The saved host's key.
fn host() -> HostKey {
    HostKey::of(&saved_remote())
}

/// The slot id the phone's terminal for session `id` lives under: the
/// session's pop-out slot id.
fn slot_id(id: &str) -> String {
    let wire = host()
        .wire()
        .expect("a tailnet host has a wire key")
        .to_owned();
    format!("popout:{wire}:{id}")
}

/// Opens the phone's terminal for session `id`.
fn open_terminal(h: &mut Harness<'_>, id: &str) {
    let host = host();
    h.root_update(|root, window, cx| root.open_phone_terminal(&host, id, window, cx));
}

/// Closes the phone's terminal.
fn close_terminal(h: &mut Harness<'_>) {
    h.root_update(|root, _, cx| root.close_phone_terminal(cx));
}

/// A phone with session `id`'s terminal open, everything sent so far drained.
fn opened<'a>(cx: &'a mut TestAppContext, dir: &TestDir, id: &str) -> Harness<'a> {
    let mut h = open_phone(cx, dir);
    open_terminal(&mut h, id);
    h.host(&saved_remote()).sent();
    h
}

/// How many `LoadScrollback`s for session `id` `sent` holds.
fn scrollback_loads(sent: &[ClientMessage], id: &str) -> usize {
    sent.iter()
        .filter(|msg| {
            matches!(msg, ClientMessage::LoadScrollback { session_id, .. } if session_id == id)
        })
        .count()
}

/// How many `Detach`es for session `id` `sent` holds.
fn detaches(sent: &[ClientMessage], id: &str) -> usize {
    sent.iter()
        .filter(|msg| matches!(msg, ClientMessage::Detach { session_id } if session_id == id))
        .count()
}

/// The wire type names of `sent`.
fn wire_types(sent: &[ClientMessage]) -> Vec<String> {
    sent.iter()
        .map(|msg| {
            serde_json::to_value(msg).expect("a client message serializes")["type"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

/// The font size the phone's terminal draws at.
fn terminal_font_size(h: &mut Harness<'_>) -> Option<f32> {
    h.root(|root, cx| {
        root.phone_terminal_view()
            .map(|view| view.read(cx).font().size)
    })
}

/// The host's connection drops and comes back, saying `Welcome` and listing
/// its sessions again.
fn redial(h: &mut Harness<'_>) {
    redial_listing(h, listed());
}

/// Drops the saved host's connection without letting it come back.
fn drop_host(h: &mut Harness<'_>) {
    let target: Target = saved_remote();
    let mut conn = Connection::for_target(target.clone());
    conn.on_connecting();
    conn.on_socket_open(8787);
    let _ = conn.on_closed("dropped".to_owned());
    h.host(&target).event(NetEvent::State(conn));
}

/// The host's connection drops and comes back, saying `Welcome` and listing
/// `sessions`.
fn redial_listing(h: &mut Harness<'_>, sessions: Vec<SessionSnapshot>) {
    drop_host(h);
    let target: Target = saved_remote();
    let mut host = h.host(&target);
    host.connect();
    host.send(DaemonMessage::Sessions { sessions });
}

#[gpui::test]
fn opening_the_terminal_loads_scrollback_for_the_session(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = open_phone(cx, &dir);

    open_terminal(&mut h, "a");

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(scrollback_loads(&sent, "a"), 1, "one load: {sent:?}");
    assert!(
        !sent
            .iter()
            .any(|msg| matches!(msg, ClientMessage::Attach { .. })),
        "no Attach: {sent:?}"
    );
    assert!(h.root(|root, _| root.phone_terminal_view()).is_some());
}

/// Draws the phone's terminal in a window of its own, as the page that
/// draws it comes later.
fn draw_terminal(h: &mut Harness<'_>) {
    let pane = h
        .root(|root, _| root.phone_terminal_view())
        .expect("the terminal is open");
    h.cx.update(|_, cx| {
        cx.open_window_sync(WindowOptions::default(), |_, _| pane)
            .expect("a window for the terminal");
    });
    h.cx.run_until_parked_with_frame();
}

/// Whether the first `Resize` for session `id` in `sent` claims, if any.
fn first_resize_claim(sent: &[ClientMessage], id: &str) -> Option<bool> {
    sent.iter().find_map(|msg| match msg {
        ClientMessage::Resize {
            session_id, claim, ..
        } if session_id == id => Some(*claim),
        _ => None,
    })
}

/// The rows of the first `Resize` for session `id` in `sent`, if any.
fn first_resize_rows(sent: &[ClientMessage], id: &str) -> Option<u16> {
    sent.iter().find_map(|msg| match msg {
        ClientMessage::Resize {
            session_id, rows, ..
        } if session_id == id => Some(*rows),
        _ => None,
    })
}

#[gpui::test]
fn the_first_resize_claims_the_pty_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = opened(cx, &dir, "a");

    draw_terminal(&mut h);

    let sent = h.host(&saved_remote()).sent();
    let first = first_resize_claim(&sent, "a");
    assert_eq!(first, Some(true), "the first resize claims: {sent:?}");
}

#[gpui::test]
fn a_redial_claims_the_size_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = opened(cx, &dir, "a");
    draw_terminal(&mut h);
    let sent = h.host(&saved_remote()).sent();
    assert_eq!(first_resize_claim(&sent, "a"), Some(true), "{sent:?}");

    redial(&mut h);

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(scrollback_loads(&sent, "a"), 1, "attached again: {sent:?}");
    // The size goes out at the end of the load, with the reply.
    h.host(&saved_remote()).answer_scrollback("a", b"");
    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        first_resize_claim(&sent, "a"),
        Some(true),
        "the re-attach claims the size: {sent:?}"
    );
}

#[gpui::test]
fn a_redial_keeps_the_old_grid_until_the_scrollback_reply(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = opened(cx, &dir, "a");
    h.host(&saved_remote())
        .answer_scrollback("a", b"OLD-SCREEN\r\n");
    assert!(terminal_text(&mut h).contains("OLD-SCREEN"));

    redial(&mut h);
    // Past the reload's first timeout, which would write a retry line.
    h.advance(Duration::from_secs(8));

    let text = terminal_text(&mut h);
    assert!(
        text.contains("OLD-SCREEN"),
        "the old grid is kept: {text:?}"
    );
    assert!(!text.contains("retrying"), "no retry line in it: {text:?}");

    h.host(&saved_remote())
        .answer_scrollback("a", b"REPLAYED\r\n");
    let text = terminal_text(&mut h);
    assert!(text.contains("REPLAYED"), "the replay is drawn: {text:?}");
    assert!(
        !text.contains("OLD-SCREEN"),
        "the old grid is gone: {text:?}"
    );
}

#[gpui::test]
fn a_session_gone_after_a_redial_drops_its_old_grid(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = opened(cx, &dir, "a");
    h.host(&saved_remote())
        .answer_scrollback("a", b"OLD-SCREEN\r\n");

    // The new connection lists `a` as a session it cannot attach.
    let mut sessions = listed();
    sessions[0] = session("a").label("Alpha").in_repo("r1").headless().build();
    redial_listing(&mut h, sessions);

    let text = terminal_text(&mut h);
    assert!(
        !text.contains("OLD-SCREEN"),
        "the old grid is dropped: {text:?}"
    );
}

#[gpui::test]
fn opening_before_the_first_list_still_claims(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    let mut host = h.host(&saved_remote());
    host.connect();
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1")],
    });
    open_terminal(&mut h, "a");
    draw_terminal(&mut h);
    h.host(&saved_remote()).sent();

    h.host(&saved_remote())
        .send(DaemonMessage::Sessions { sessions: listed() });
    h.cx.run_until_parked_with_frame();

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        scrollback_loads(&sent, "a"),
        1,
        "the list attaches it: {sent:?}"
    );
    assert_eq!(
        first_resize_claim(&sent, "a"),
        Some(true),
        "its first resize claims: {sent:?}"
    );
}

#[gpui::test]
fn closing_the_terminal_sends_detach(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = opened(cx, &dir, "a");

    close_terminal(&mut h);

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(detaches(&sent, "a"), 1, "one detach: {sent:?}");
    assert!(h.root(|root, _| root.phone_terminal_view()).is_none());

    close_terminal(&mut h);
    let sent = h.host(&saved_remote()).sent();
    assert!(sent.is_empty(), "closing nothing sends nothing: {sent:?}");
}

#[gpui::test]
fn opening_another_session_closes_the_first(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = opened(cx, &dir, "a");

    open_terminal(&mut h, "n");

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(detaches(&sent, "a"), 1, "a is detached: {sent:?}");
    assert_eq!(scrollback_loads(&sent, "n"), 1, "n is loaded: {sent:?}");
    assert_eq!(scrollback_loads(&sent, "a"), 0, "a is not: {sent:?}");
    assert!(
        h.root(|root, _| root.pane_terminal(&slot_id("a")))
            .is_none(),
        "a's slot is gone"
    );
}

#[gpui::test]
fn a_redial_attaches_it_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = opened(cx, &dir, "a");

    redial(&mut h);

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        scrollback_loads(&sent, "a"),
        1,
        "the new connection loads it again: {sent:?}"
    );
    assert!(h.root(|root, _| root.phone_terminal_view()).is_some());
}

#[gpui::test]
fn a_tab_list_from_the_host_does_not_detach_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = opened(cx, &dir, "a");

    h.host(&saved_remote())
        .send(DaemonMessage::Tabs { tabs: Vec::new() });
    h.cx.run_until_parked_with_frame();

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(detaches(&sent, "a"), 0, "no detach: {sent:?}");
    assert!(h.root(|root, _| root.phone_terminal_view()).is_some());
}

#[gpui::test]
fn no_tab_or_layout_message_is_sent(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = open_phone(cx, &dir);

    open_terminal(&mut h, "a");
    close_terminal(&mut h);

    let sent = h.host(&saved_remote()).sent();
    let types = wire_types(&sent);
    assert!(
        !types
            .iter()
            .any(|kind| kind.contains("tab") || kind.contains("layout")),
        "no tab or layout message: {types:?}"
    );
}

#[gpui::test]
fn the_phone_terminal_shows_its_terminal_for_an_agent_session(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = opened(cx, &dir, "a");
    let slot = slot_id("a");

    assert!(
        h.root(|root, _| root.pane_terminal(&slot)).is_some(),
        "the terminal lives in the session's pop-out slot"
    );
    assert_eq!(h.root(|root, _| root.pane_view(&slot)), PaneView::Terminal);
    assert!(!h.root(|root, _| root.pane_shows_chat(&slot)));
}

#[gpui::test]
fn the_phone_terminal_uses_the_phone_font(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = opened(cx, &dir, "a");

    assert_eq!(terminal_font_size(&mut h), Some(11.0));

    h.host(&saved_remote())
        .send(DaemonMessage::Sessions { sessions: listed() });
    h.cx.run_until_parked_with_frame();

    assert_eq!(
        terminal_font_size(&mut h),
        Some(11.0),
        "a sessions list keeps the phone's size"
    );
}

// ── The Terminal page ──────────────────────────────────────────────────────

/// The least height of a touch target.
fn touch_target() -> Pixels {
    px(44.0)
}

/// The key bar's keys' driver ids, in the order it draws them.
const BAR_KEYS: [&str; 9] = [
    "phone-bar-esc",
    "phone-bar-tab",
    "phone-bar-ctrl",
    "phone-bar-up",
    "phone-bar-down",
    "phone-bar-left",
    "phone-bar-right",
    "phone-bar-paste",
    "phone-bar-quick",
];

/// The selector of the saved host's Home row for session `id`.
fn row(id: &str) -> String {
    let wire = host()
        .wire()
        .expect("a tailnet host has a wire key")
        .to_owned();
    format!("phone-home-row-{wire}::{id}")
}

/// Whether the last frame drew what `selector` tags.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).size.width > px(0.0)
}

/// The phone's in-window notices' titles and details, oldest first.
fn phone_notices(h: &mut Harness<'_>) -> Vec<(String, Option<String>)> {
    h.root(|root, _| {
        root.phone_update_notices()
            .into_iter()
            .map(|notice| (notice.title, notice.detail))
            .collect()
    })
}

/// Runs `drive` on the phone's root and lets the window settle.
fn phone_update(
    h: &mut Harness<'_>,
    drive: impl FnOnce(&mut PhoneRoot, &mut gpui::Context<PhoneRoot>),
) {
    h.cx.update(|window, cx| {
        let phone = window
            .root::<PhoneRoot>()
            .flatten()
            .expect("the window's root is the phone's");
        phone.update(cx, drive);
    });
    h.cx.run_until_parked_with_frame();
}

/// A phone showing session `id`'s page, tapped open from Home, everything
/// sent so far drained.
fn page_of<'a>(cx: &'a mut TestAppContext, dir: &TestDir, id: &str) -> Harness<'a> {
    let mut h = open_phone(cx, dir);
    h.click_on(&row(id));
    h.host(&saved_remote()).sent();
    h
}

/// Shell session `n` on its Terminal page, its scrollback answered and
/// everything sent so far drained.
fn on_terminal<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut h = open_phone(cx, dir);
    h.click_on(&row("n"));
    h.host(&saved_remote()).pty("n", b"");
    h.cx.run_until_parked_with_frame();
    h.host(&saved_remote()).sent();
    h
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
fn the_terminal_page_draws_the_terminal_and_the_key_bar(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);

    assert!(drawn(&mut h, "phone-session-terminal"));
    assert!(drawn(&mut h, "phone-key-bar"));
    let terminal = h.bounds("phone-session-terminal");
    let bar = h.bounds("phone-key-bar");
    assert!(
        bar.origin.y + px(1.0) >= terminal.bottom(),
        "the bar sits under the terminal: {bar:?}, terminal {terminal:?}"
    );
    let mut left = px(-1.0);
    for key in BAR_KEYS {
        assert!(drawn(&mut h, key), "{key} is drawn");
        let bounds = h.bounds(key);
        assert!(bounds.size.height >= touch_target(), "{key} is {bounds:?}");
        assert!(bounds.origin.x > left, "{key} follows the key before it");
        left = bounds.origin.x;
    }
    assert!(
        h.root(|root, _| root.phone_terminal_view()).is_some(),
        "the page holds the session's terminal"
    );
}

#[gpui::test]
fn the_bar_paste_key_keeps_its_label_under_the_paste_control(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    let paste = h.bounds("phone-bar-paste");
    assert!(
        drawn(&mut h, "phone-bar-paste-label"),
        "the GPUI key draws its label without the control"
    );

    phone_update(&mut h, |phone, cx| {
        phone.set_control_pastes(true);
        cx.notify();
    });

    assert!(
        drawn(&mut h, "phone-bar-paste-label"),
        "the Paste key keeps its label under the control"
    );
    assert_eq!(
        h.bounds("phone-bar-paste"),
        paste,
        "the Paste key keeps its bounds without its label"
    );
}

#[gpui::test]
fn the_toggle_attaches_and_detaches(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = page_of(cx, &dir, "a");
    assert!(h.root(|root, _| root.phone_terminal_view()).is_none());

    h.click_on("phone-session-toggle");

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        scrollback_loads(&sent, "a"),
        1,
        "the Terminal page attaches: {sent:?}"
    );
    assert!(h.root(|root, _| root.phone_terminal_view()).is_some());

    h.click_on("phone-session-toggle");

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(detaches(&sent, "a"), 1, "the Chat page detaches: {sent:?}");
    assert!(h.root(|root, _| root.phone_terminal_view()).is_none());
}

#[gpui::test]
fn back_from_the_terminal_detaches_and_returns_to_chat(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = page_of(cx, &dir, "a");
    h.click_on("phone-session-toggle");
    h.host(&saved_remote()).sent();

    h.click_on("phone-session-back");

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(detaches(&sent, "a"), 1, "Back detaches: {sent:?}");
    assert!(
        drawn(&mut h, "phone-session-chat"),
        "Back steps to the chat"
    );
    assert!(h.root(|root, _| root.phone_terminal_view()).is_none());
}

#[gpui::test]
fn a_shell_session_opens_on_its_terminal(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = open_phone(cx, &dir);

    h.click_on(&row("n"));

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        scrollback_loads(&sent, "n"),
        1,
        "it loads scrollback: {sent:?}"
    );
    assert!(drawn(&mut h, "phone-session-terminal"));
    assert!(drawn(&mut h, "phone-key-bar"));
}

#[gpui::test]
fn another_session_shown_detaches_the_first(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);

    phone_update(&mut h, |phone, cx| {
        assert!(phone.open_session_on("a", cx), "Home lists a");
    });

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(detaches(&sent, "n"), 1, "n is detached: {sent:?}");
    assert_eq!(
        scrollback_loads(&sent, "a"),
        0,
        "a opens on its chat: {sent:?}"
    );
    assert!(h.root(|root, _| root.phone_terminal_view()).is_none());
}

#[gpui::test]
fn the_key_bar_arrows_send_cursor_keys(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);

    h.click_on("phone-bar-up");
    assert_eq!(h.host(&saved_remote()).sent_input("n"), b"\x1b[A");

    h.host(&saved_remote()).pty("n", b"\x1b[?1h");
    h.cx.run_until_parked_with_frame();
    h.host(&saved_remote()).sent();
    h.click_on("phone-bar-up");
    assert_eq!(
        h.host(&saved_remote()).sent_input("n"),
        b"\x1bOA",
        "application-cursor mode"
    );
}

/// The key bar's keys' driver ids: the whole grid in its order.
const GRID_BAR_KEYS: [&str; 21] = [
    "phone-bar-esc",
    "phone-bar-tab",
    "phone-bar-ctrl",
    "phone-bar-up",
    "phone-bar-down",
    "phone-bar-left",
    "phone-bar-right",
    "phone-bar-paste",
    "phone-bar-quick",
    "phone-bar-shift-tab",
    "phone-bar-enter",
    "phone-bar-ctrl-c",
    "phone-bar-1",
    "phone-bar-2",
    "phone-bar-3",
    "phone-bar-4",
    "phone-bar-5",
    "phone-bar-6",
    "phone-bar-7",
    "phone-bar-8",
    "phone-bar-9",
];

/// Resizes the phone to the window it draws at on a phone, narrow enough for
/// the key bar's keys to run off its right edge.
fn phone_width(h: &mut Harness<'_>) {
    h.cx.simulate_resize(gpui::size(px(390.0), px(844.0)));
}

/// Scrolls the key bar sideways until what `selector` tags lies inside its
/// scroller, as a finger's pan does.
fn scroll_bar_to(h: &mut Harness<'_>, selector: &str) {
    let at = h.center("phone-key-bar-scroll");
    for _ in 0..50 {
        let (outer, inner) = (h.bounds("phone-key-bar-scroll"), h.bounds(selector));
        let dx = if inner.right() > outer.right() {
            outer.right() - inner.right()
        } else if inner.left() < outer.left() {
            outer.left() - inner.left()
        } else {
            return;
        };
        h.cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(dx, px(0.0))),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        h.cx.run_until_parked_with_frame();
    }
    let (outer, inner) = (h.bounds("phone-key-bar-scroll"), h.bounds(selector));
    assert!(
        inner.left() >= outer.left() && inner.right() <= outer.right() + px(1.0),
        "{selector} does not show in the key bar after 50 scrolls: {inner:?} in {outer:?}"
    );
}

/// Every bar key is wholly inside the bar's scroll row or wholly past its
/// end.
fn assert_no_key_is_cut(h: &mut Harness<'_>) {
    let scroll = h.bounds("phone-key-bar-scroll");
    for key in GRID_BAR_KEYS {
        let bounds = h.bounds(key);
        assert!(bounds.size.width > px(0.0), "{key} is drawn");
        let inside =
            bounds.left() >= scroll.left() - px(0.5) && bounds.right() <= scroll.right() + px(0.5);
        let outside = bounds.left() >= scroll.right() - px(0.5);
        assert!(
            inside || outside,
            "{key} is cut at the scroll edge: {bounds:?} in {scroll:?}"
        );
    }
}

#[gpui::test]
fn the_key_bar_at_rest_cuts_no_key(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    h.cx.simulate_resize(gpui::size(px(402.0), px(874.0)));
    draw_keyboard(&mut h, true);

    assert_no_key_is_cut(&mut h);

    scroll_bar_to(&mut h, "phone-bar-9");
    let (scroll, last) = (h.bounds("phone-key-bar-scroll"), h.bounds("phone-bar-9"));
    assert!(
        last.left() >= scroll.left() - px(0.5) && last.right() <= scroll.right() + px(1.0),
        "the last key is wholly inside after scrolling: {last:?} in {scroll:?}"
    );

    // One fling back that overshoots the start: the row rests there again.
    h.cx.simulate_event(gpui::ScrollEvent {
        position: scroll.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(5000.0), px(0.0))),
        ..Default::default()
    });
    h.cx.run_until_parked_with_frame();
    assert_no_key_is_cut(&mut h);
}

#[gpui::test]
fn the_key_bar_is_one_row_of_the_grid_in_order(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    phone_width(&mut h);

    let mut row: Option<Pixels> = None;
    let mut left = px(-1.0);
    for key in GRID_BAR_KEYS {
        let bounds = h.bounds(key);
        assert!(bounds.size.width > px(0.0), "{key} is drawn: {bounds:?}");
        let y = bounds.origin.y;
        assert_eq!(
            *row.get_or_insert(y),
            y,
            "{key} sits on the bar's one row: {bounds:?}"
        );
        assert!(
            bounds.origin.x > left,
            "{key} follows the key before it: {bounds:?}"
        );
        left = bounds.origin.x;
    }
}

#[gpui::test]
fn the_key_bar_scrolls_sideways_to_its_last_key(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    phone_width(&mut h);
    let bar = h.bounds("phone-key-bar-scroll");
    let last = h.bounds("phone-bar-9");
    assert!(
        last.right() > bar.right(),
        "the last key starts off the bar: {last:?} in {bar:?}"
    );

    scroll_bar_to(&mut h, "phone-bar-9");

    let (bar, last) = (h.bounds("phone-key-bar-scroll"), h.bounds("phone-bar-9"));
    assert!(
        last.left() >= bar.left() && last.right() <= bar.right() + px(1.0),
        "the sideways scroll brings the last key inside the bar: {last:?} in {bar:?}"
    );
}

#[gpui::test]
fn the_key_bar_stays_one_row_tall(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    phone_width(&mut h);
    let bar = h.bounds("phone-key-bar");
    let key = h.bounds("phone-bar-esc");
    assert!(
        bar.size.height <= key.size.height + px(8.0),
        "the bar is one key tall: {bar:?}, a key {key:?}"
    );

    draw_keyboard(&mut h, true);

    assert_eq!(
        h.bounds("phone-key-bar").size.height,
        bar.size.height,
        "Hide stays on the bar's row"
    );
}

#[gpui::test]
fn the_key_bar_keeps_hide_pinned_at_its_right_end(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    phone_width(&mut h);
    draw_keyboard(&mut h, true);
    let hide = h.bounds("phone-bar-hide");

    scroll_bar_to(&mut h, "phone-bar-9");

    let scrolled = h.bounds("phone-bar-hide");
    assert_eq!(
        scrolled.origin.x, hide.origin.x,
        "Hide stays put while the keys scroll under it: {scrolled:?} was {hide:?}"
    );
    let last = h.bounds("phone-bar-9");
    assert!(
        last.right() <= scrolled.left() + px(1.0),
        "the scrolled keys end before Hide: {last:?}, Hide {scrolled:?}"
    );
}

/// Asserts the pinned key tagged `pinned` is a touch target wide and stands
/// at least 8 pt off the scroll row's right edge, at `width` points wide.
fn assert_set_off_from_the_scroll_row(h: &mut Harness<'_>, pinned: &str, width: f32) {
    let key = h.bounds(pinned);
    assert!(
        key.size.width >= touch_target(),
        "{pinned} is a touch target wide at {width} pt: {key:?}"
    );
    let scroll = h.bounds("phone-key-bar-scroll");
    assert!(
        key.left() - scroll.right() >= px(8.0),
        "{pinned} stands 8 pt off the scroll row at {width} pt: {key:?}, the row {scroll:?}"
    );
}

#[gpui::test]
fn hide_is_44_wide_and_set_off_from_the_scroll_row(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    for (width, height) in [(390.0, 844.0), (375.0, 812.0)] {
        h.cx.simulate_resize(gpui::size(px(width), px(height)));
        draw_keyboard(&mut h, true);
        assert_set_off_from_the_scroll_row(&mut h, "phone-bar-hide", width);
    }
}

#[gpui::test]
fn keyboard_is_44_wide_and_set_off_from_the_scroll_row(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    program_reports_the_mouse(&mut h);
    for (width, height) in [(390.0, 844.0), (375.0, 812.0)] {
        h.cx.simulate_resize(gpui::size(px(width), px(height)));
        draw_keyboard(&mut h, false);
        assert_set_off_from_the_scroll_row(&mut h, "phone-bar-keyboard", width);
    }
}

/// The point `dx` points past the centre of cell (`col`, 0) of the terminal
/// `pane` holds, as the desktop's own selection specs take theirs.
fn cell_edge(h: &mut Harness<'_>, pane: &str, col: usize, dx: f32) -> Point<Pixels> {
    let at = h
        .root(|root, cx| root.pane_cell_center(pane, col, 0, cx))
        .expect("the terminal pane is laid out");
    point(at.x + px(dx), at.y)
}

/// Whether the phone's terminal slot `pane` holds a selection.
fn selected(h: &mut Harness<'_>, pane: &str) -> bool {
    h.root(|root, cx| {
        root.pane_terminal(pane)
            .is_some_and(|view| view.read(cx).has_selection())
    })
}

#[gpui::test]
fn the_bar_ctrl_c_key_interrupts_with_text_selected(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    // At its final width first: a resize reflows the terminal's columns, and
    // that clears any selection the drag had made.
    phone_width(&mut h);
    h.host(&saved_remote()).pty("n", b"hello world");
    h.cx.run_until_parked_with_frame();
    let slot = slot_id("n");
    let (from, to) = (
        cell_edge(&mut h, &slot, 0, -2.0),
        cell_edge(&mut h, &slot, 4, 2.0),
    );
    let terminal = h.bounds("phone-session-terminal");
    assert!(
        terminal.contains(&from) && terminal.contains(&to),
        "the selection drags inside the terminal: {from:?} to {to:?} in {terminal:?}"
    );
    // A selection made as `ui_terminal`'s copy specs make one; its release
    // copies, so the selection is checked through the pane.
    h.drag(from, to, [Modifiers::none(); 2]);
    assert!(selected(&mut h, &slot), "the drag selects text");
    h.set_clipboard("other");

    scroll_bar_to(&mut h, "phone-bar-ctrl-c");
    h.click_on("phone-bar-ctrl-c");

    assert!(
        !selected(&mut h, &slot),
        "the bar's send clears the selection, as every key typed into the terminal does"
    );
    assert_eq!(
        h.host(&saved_remote()).sent_input("n"),
        [0x03],
        "Ctrl+C interrupts a terminal with a selection instead of copying"
    );
    assert_eq!(
        h.clipboard().as_deref(),
        Some("other"),
        "and the bar's Ctrl+C copies nothing"
    );
}

#[gpui::test]
fn a_terminal_selection_on_the_phone_reaches_the_clipboard(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    // At its final width first: a resize reflows the terminal's columns, and
    // that clears any selection the drag had made.
    phone_width(&mut h);
    h.host(&saved_remote()).pty("n", b"hello world");
    h.cx.run_until_parked_with_frame();
    let slot = slot_id("n");
    let (from, to) = (
        cell_edge(&mut h, &slot, 0, -2.0),
        cell_edge(&mut h, &slot, 4, 2.0),
    );
    h.set_clipboard("other");

    h.drag(from, to, [Modifiers::none(); 2]);

    assert!(selected(&mut h, &slot), "the drag selects text");
    assert_eq!(
        h.clipboard().as_deref(),
        Some("hello"),
        "the release copies the selection"
    );
    assert_eq!(
        h.root(|root, _| root.copied_chip()),
        Some(5),
        "and the copied chip reports it"
    );
}

#[gpui::test]
fn the_bar_enter_and_digit_keys_send_their_bytes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    phone_width(&mut h);

    scroll_bar_to(&mut h, "phone-bar-enter");
    h.click_on("phone-bar-enter");
    assert_eq!(h.host(&saved_remote()).sent_input("n"), b"\r");

    scroll_bar_to(&mut h, "phone-bar-1");
    h.click_on("phone-bar-1");
    assert_eq!(h.host(&saved_remote()).sent_input("n"), b"1");
}

#[gpui::test]
fn armed_ctrl_is_left_armed_by_the_bar_ctrl_c_chord(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    phone_width(&mut h);

    h.click_on("phone-bar-ctrl");
    scroll_bar_to(&mut h, "phone-bar-ctrl-c");
    h.click_on("phone-bar-ctrl-c");
    assert_eq!(
        h.host(&saved_remote()).sent_input("n"),
        [0x03],
        "Ctrl+C is a chord of its own"
    );

    scroll_bar_to(&mut h, "phone-bar-up");
    h.click_on("phone-bar-up");
    assert_eq!(
        h.host(&saved_remote()).sent_input("n"),
        b"\x1b[1;5A",
        "the armed Ctrl still waits for the next plain key"
    );
}

#[gpui::test]
fn ctrl_then_a_typed_c_sends_etx(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);

    h.click_on("phone-bar-ctrl");
    h.commit(&slot_id("n"), "c");
    assert_eq!(h.host(&saved_remote()).sent_input("n"), [0x03]);

    h.commit(&slot_id("n"), "c");
    assert_eq!(
        h.host(&saved_remote()).sent_input("n"),
        b"c",
        "Ctrl is no longer armed"
    );
}

/// Typing into a terminal whose host is reconnecting sends nothing and
/// shows the "Input not sent" notice on the phone.
#[gpui::test]
fn typing_while_the_host_is_reconnecting_shows_input_not_sent_on_the_phone(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);

    drop_host(&mut h);
    h.commit(&slot_id("n"), "x");
    h.cx.run_until_parked_with_frame();

    assert!(
        h.host(&saved_remote()).sent_input("n").is_empty(),
        "nothing typed reaches the host"
    );
    assert_eq!(
        phone_notices(&mut h),
        vec![(
            "Input not sent".to_owned(),
            Some("box is reconnecting.".to_owned())
        )],
        "the phone shows the notice"
    );
    let id = h.root(|root, _| root.phone_update_notices()[0].id);
    assert!(
        drawn(&mut h, &format!("phone-update-notice-{id}")),
        "the notice is drawn over the terminal page"
    );
}

#[gpui::test]
fn ctrl_then_the_soft_keyboards_backspace_sends_ctrl_h_and_disarms(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    let slot = slot_id("n");

    h.click_on("phone-bar-ctrl");
    // The soft keyboard's Backspace: the platform replaces the phantom
    // document's one unit with nothing.
    h.root_update(|root, window, cx| {
        let mut handler = root
            .pane_input_handler(&slot)
            .expect("the phone's terminal has an input handler");
        handler.replace_text_in_range(Some(0..1), "", window, cx);
    });
    h.cx.run_until_parked_with_frame();

    assert_eq!(
        h.host(&saved_remote()).sent_input("n"),
        [0x08],
        "Ctrl+Backspace sends ^H"
    );
    // An armed Ctrl would make the letter ^C.
    h.commit(&slot, "c");
    assert_eq!(
        h.host(&saved_remote()).sent_input("n"),
        b"c",
        "Ctrl is no longer armed: the next letter is plain"
    );
}

#[gpui::test]
fn a_second_ctrl_tap_disarms(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);

    h.click_on("phone-bar-ctrl");
    h.click_on("phone-bar-ctrl");
    h.commit(&slot_id("n"), "c");

    assert_eq!(h.host(&saved_remote()).sent_input("n"), b"c");
}

/// A key as `native-ui.json` stores it.
fn grid_key(id: &str, label: &str, action: &serde_json::Value) -> serde_json::Value {
    json!({ "id": id, "label": label, "action": action })
}

/// A send action of one press of `key` with the modifiers given.
fn press(ctrl: bool, alt: bool, shift: bool, key: &serde_json::Value) -> serde_json::Value {
    json!({
        "kind": "send",
        "steps": [{ "ctrl": ctrl, "alt": alt, "shift": shift, "key": key }],
    })
}

/// A key of one press of the named key `name`.
fn named_key(id: &str, label: &str, name: &str) -> serde_json::Value {
    grid_key(
        id,
        label,
        &press(
            false,
            false,
            false,
            &json!({ "kind": "named", "name": name }),
        ),
    )
}

/// A phone showing session `n`'s Terminal page over `ui` saved beside its
/// host, everything sent so far drained.
fn on_terminal_saved<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    ui: &serde_json::Value,
) -> Harness<'a> {
    let mut file = ui.as_object().cloned().unwrap_or_default();
    file.insert(
        "saved_hosts".to_owned(),
        json!([{ "name": REMOTE, "port": 8787 }]),
    );
    seed_ui(dir, &serde_json::Value::Object(file));
    let mut h = Harness::phone(cx, dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    let mut host = h.host(&saved_remote());
    host.connect();
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1")],
    });
    host.send(DaemonMessage::Sessions { sessions: listed() });
    h.host(&saved_remote()).sent();
    h.click_on(&row("n"));
    h.host(&saved_remote()).pty("n", b"");
    h.cx.run_until_parked_with_frame();
    h.host(&saved_remote()).sent();
    h
}

#[gpui::test]
fn saved_grid_orders_the_bar(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let ui = json!({ "phone_keys": [
        named_key("enter", "Enter", "enter"),
        named_key("esc", "Esc", "esc"),
    ] });
    let mut h = on_terminal_saved(cx, &dir, &ui);
    phone_width(&mut h);

    let mut left = px(-1.0);
    for key in [
        "phone-bar-enter",
        "phone-bar-esc",
        "phone-bar-ctrl",
        "phone-bar-paste",
        "phone-bar-quick",
    ] {
        let bounds = h.bounds(key);
        assert!(bounds.size.width > px(0.0), "{key} is drawn: {bounds:?}");
        assert!(
            bounds.origin.x > left,
            "{key} follows the key before it: {bounds:?}"
        );
        left = bounds.origin.x;
    }
    assert!(
        !drawn(&mut h, "phone-bar-tab"),
        "a key the saved grid does not hold is not drawn"
    );
}

#[gpui::test]
fn saved_grid_without_paste_still_draws_paste(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let ui = json!({ "phone_keys": [named_key("esc", "Esc", "esc")] });
    let mut h = on_terminal_saved(cx, &dir, &ui);
    phone_width(&mut h);

    assert!(
        drawn(&mut h, "phone-bar-paste"),
        "a saved grid with no Paste still draws it"
    );
}

#[gpui::test]
fn saved_grid_unknown_key_sends_nothing_and_keeps_ctrl(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let ui = json!({ "phone_keys": [
        named_key("esc", "Esc", "esc"),
        grid_key("macro", "Macro", &json!({ "kind": "macro" })),
        named_key("up", "↑", "up"),
    ] });
    let mut h = on_terminal_saved(cx, &dir, &ui);
    phone_width(&mut h);

    assert!(
        drawn(&mut h, "phone-bar-macro"),
        "a key of a kind this build does not know is drawn"
    );
    h.click_on("phone-bar-ctrl");
    h.click_on("phone-bar-macro");
    assert!(
        h.host(&saved_remote()).sent_input("n").is_empty(),
        "an inert key sends nothing"
    );
    scroll_bar_to(&mut h, "phone-bar-up");
    h.click_on("phone-bar-up");
    assert_eq!(
        h.host(&saved_remote()).sent_input("n"),
        b"\x1b[1;5A",
        "the armed Ctrl is still armed for the next plain key"
    );
}

#[gpui::test]
fn saved_grid_chord_sends_its_bytes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let ui = json!({ "phone_keys": [
        grid_key(
            "ctrl-b",
            "Ctrl+B",
            &press(true, false, false, &json!({ "kind": "char", "value": "b" })),
        ),
    ] });
    let mut h = on_terminal_saved(cx, &dir, &ui);
    phone_width(&mut h);

    h.click_on("phone-bar-ctrl-b");
    assert_eq!(
        h.host(&saved_remote()).sent_input("n"),
        [0x02],
        "Ctrl+B is a chord of its own"
    );
}

#[gpui::test]
fn a_shift_enter_key_sends_backslash_return_to_a_shell(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let ui = json!({ "phone_keys": [
        grid_key(
            "shift-enter",
            "Shift+Enter",
            &press(false, false, true, &json!({ "kind": "named", "name": "enter" })),
        ),
    ] });
    let mut h = on_terminal_saved(cx, &dir, &ui);
    phone_width(&mut h);

    h.click_on("phone-bar-shift-enter");
    assert_eq!(
        h.host(&saved_remote()).sent_input("n"),
        b"\\\r",
        "a shell takes `\\` + CR for Shift+Enter"
    );
}

#[gpui::test]
fn paste_sends_the_clipboard_text_bracketed_when_asked(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    h.host(&saved_remote()).pty("n", b"\x1b[?2004h");
    h.cx.run_until_parked_with_frame();
    h.host(&saved_remote()).sent();
    h.set_clipboard("ls -la");

    h.click_on("phone-bar-paste");

    assert_eq!(
        h.host(&saved_remote()).sent_input("n"),
        b"\x1b[200~ls -la\x1b[201~"
    );
}

#[gpui::test]
fn paste_with_an_empty_clipboard_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    h.set_clipboard("");

    h.click_on("phone-bar-paste");

    let sent = h.host(&saved_remote()).sent();
    assert!(
        !sent
            .iter()
            .any(|msg| matches!(msg, ClientMessage::SendInput { .. })),
        "no input: {sent:?}"
    );
    assert!(drawn(&mut h, "phone-bar-paste"), "the bar is drawn");
}

#[gpui::test]
fn quick_types_into_the_terminal(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);

    h.click_on("phone-bar-quick");
    assert!(drawn(&mut h, "phone-terminal-quick"), "the dock opens");
    h.click_on("phone-terminal-quick-confirm-0");

    assert_eq!(h.host(&saved_remote()).sent_input("n"), b"y\r");
    assert!(!drawn(&mut h, "phone-terminal-quick"), "the dock closes");
}

#[gpui::test]
fn back_with_the_quick_dock_open_closes_the_dock(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    h.click_on("phone-bar-quick");
    assert!(drawn(&mut h, "phone-terminal-quick"), "the dock opens");

    h.click_on("phone-session-back");

    assert!(
        !drawn(&mut h, "phone-terminal-quick"),
        "Back closes the dock"
    );
    assert!(
        drawn(&mut h, "phone-session-terminal"),
        "and the Terminal page stays"
    );

    h.click_on("phone-session-back");

    assert!(
        !drawn(&mut h, "phone-session-terminal"),
        "a second Back leaves the page"
    );
}

#[gpui::test]
fn a_rising_keyboard_keeps_the_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    phone_update(&mut h, |phone, cx| {
        phone.set_insets_override(Some(keyboard_insets(px(0.0))), cx);
    });
    h.host(&saved_remote()).sent();

    phone_update(&mut h, |phone, cx| {
        phone.set_insets_override(Some(keyboard_insets(px(336.0))), cx);
    });

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        first_resize_claim(&sent, "n"),
        None,
        "the keyboard sends no resize: {sent:?}"
    );
}

#[gpui::test]
fn a_falling_keyboard_keeps_the_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    phone_update(&mut h, |phone, cx| {
        phone.set_insets_override(Some(keyboard_insets(px(336.0))), cx);
    });
    h.host(&saved_remote()).sent();

    phone_update(&mut h, |phone, cx| {
        phone.set_insets_override(Some(keyboard_insets(px(0.0))), cx);
    });

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        first_resize_claim(&sent, "n"),
        None,
        "the keyboard sends no resize: {sent:?}"
    );
}

/// Shell session `n`'s Terminal page opened under a `keyboard`-tall
/// on-screen keyboard, everything sent drained, with the rows of the first
/// `Resize` it sent.
fn opened_under<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    keyboard: Pixels,
) -> (Harness<'a>, Option<u16>) {
    let mut h = open_phone(cx, dir);
    phone_update(&mut h, |phone, cx| {
        phone.set_insets_override(Some(keyboard_insets(keyboard)), cx);
    });
    h.click_on(&row("n"));
    h.host(&saved_remote()).pty("n", b"");
    h.cx.run_until_parked_with_frame();
    let sent = h.host(&saved_remote()).sent();
    (h, first_resize_rows(&sent, "n"))
}

/// The rows of the first `Resize` shell session `n` sends when its
/// Terminal page opens under a `keyboard`-tall on-screen keyboard.
fn rows_opened_under(cx: &mut TestAppContext, keyboard: Pixels) -> Option<u16> {
    let dir = TestDir::new();
    opened_under(cx, &dir, keyboard).1
}

/// Numbered lines `line 0` up to `line {count - 1}`, each ended, so the
/// cursor ends on the row under the last.
fn numbered_lines(count: usize) -> Vec<u8> {
    (0..count)
        .flat_map(|index| format!("line {index}\r\n").into_bytes())
        .collect()
}

/// Whether row `row` of the phone's terminal for `n` shows: its first
/// cell's centre lies inside the terminal's visible area.
fn shows_row(h: &mut Harness<'_>, row: usize) -> bool {
    let area = h.bounds("phone-session-terminal");
    let slot = slot_id("n");
    let at = h
        .root(|root, cx| root.pane_cell_center(&slot, 0, row, cx))
        .expect("the terminal has been laid out");
    area.contains(&at)
}

/// A vertical touch pan of `dy` over the phone's terminal, then the lift.
fn pan_terminal(h: &mut Harness<'_>, dy: Pixels) {
    let at = h.bounds("phone-session-terminal").center();
    let pan = |delta: Pixels, touch_phase: TouchPhase| ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), delta)),
        modifiers: Modifiers::none(),
        touch_phase,
        source: gpui::ScrollSource::Touch,
    };
    h.cx.simulate_event(pan(px(0.0), TouchPhase::Started));
    h.cx.simulate_event(pan(dy, TouchPhase::Moved));
    h.cx.simulate_event(pan(px(0.0), TouchPhase::Ended));
    h.cx.run_until_parked_with_frame();
}

/// The text the phone's terminal for `n` shows.
fn terminal_text(h: &mut Harness<'_>) -> String {
    h.root(|root, cx| {
        root.phone_terminal_view()
            .map(|pane| pane.read(cx).visible_text())
    })
    .expect("the terminal is open")
}

/// Whether `sent` holds any `Resize` or `SendInput` for session `id`.
fn sends_size_or_input(sent: &[ClientMessage], id: &str) -> bool {
    sent.iter().any(|msg| match msg {
        ClientMessage::Resize { session_id, .. } | ClientMessage::SendInput { session_id, .. } => {
            session_id == id
        }
        _ => false,
    })
}

#[gpui::test]
fn the_cursor_row_shows_with_the_keyboard_up(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, rows) = opened_under(cx, &dir, px(336.0));
    let rows = usize::from(rows.expect("the page claims a size"));
    assert!(shows_row(&mut h, 0), "a fresh screen's cursor row shows");

    h.host(&saved_remote()).pty("n", &numbered_lines(rows + 5));
    h.cx.run_until_parked_with_frame();

    assert!(shows_row(&mut h, rows - 1), "the cursor's last row shows");
    assert!(!shows_row(&mut h, 0), "row 0 is under the keyboard's cover");
}

#[gpui::test]
fn a_drag_over_the_terminal_pans_without_sending(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, rows) = opened_under(cx, &dir, px(336.0));
    let rows = usize::from(rows.expect("the page claims a size"));
    h.host(&saved_remote()).pty("n", &numbered_lines(rows + 20));
    h.cx.run_until_parked_with_frame();
    h.host(&saved_remote()).sent();
    let text = terminal_text(&mut h);
    assert!(!shows_row(&mut h, 0), "row 0 starts hidden");

    pan_terminal(&mut h, px(302.0));

    assert!(shows_row(&mut h, 0), "the drag pans row 0 into sight");
    assert_eq!(terminal_text(&mut h), text, "the pan scrolls no history");
    let sent = h.host(&saved_remote()).sent();
    assert!(
        !sends_size_or_input(&sent, "n"),
        "a pan sends nothing: {sent:?}"
    );

    draw_keyboard(&mut h, false);
    pan_terminal(&mut h, px(302.0));

    assert_ne!(
        terminal_text(&mut h),
        text,
        "with the keyboard down the drag scrolls the history"
    );
}

#[gpui::test]
fn a_terminal_opened_under_the_keyboard_takes_the_keyboard_down_rows(
    down: &mut TestAppContext,
    up: &mut TestAppContext,
) {
    let down_rows = rows_opened_under(down, px(0.0));
    let up_rows = rows_opened_under(up, px(336.0));

    assert!(down_rows.is_some(), "the page claims a size");
    assert_eq!(up_rows, down_rows, "the keyboard-down rows");
}

#[gpui::test]
fn the_output_above_the_prompt_shows_with_the_keyboard_up(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, rows) = opened_under(cx, &dir, px(336.0));
    let rows = usize::from(rows.expect("the page claims a size"));
    // The cursor a third of the way down, its row's top inside the band
    // the keyboard covers.
    let cursor_row = rows / 3;

    h.host(&saved_remote())
        .pty("n", &numbered_lines(cursor_row));
    h.cx.run_until_parked_with_frame();

    assert!(shows_row(&mut h, cursor_row), "the cursor's row shows");
    assert!(
        shows_row(&mut h, cursor_row - 1),
        "the output above the cursor's row shows"
    );
}

#[gpui::test]
fn opening_quick_on_the_terminal_keeps_the_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    h.host(&saved_remote()).sent();

    h.click_on("phone-bar-quick");

    assert!(drawn(&mut h, "phone-terminal-quick"), "the dock opens");
    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        first_resize_claim(&sent, "n"),
        None,
        "opening Quick sends no resize: {sent:?}"
    );
}

/// The rows of every `Resize` for session `id` in `sent`.
fn resize_rows(sent: &[ClientMessage], id: &str) -> Vec<u16> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::Resize {
                session_id, rows, ..
            } if session_id == id => Some(*rows),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn opening_the_terminal_with_the_prompt_put_away_sends_one_size(
    plain: &mut TestAppContext,
    cx: &mut TestAppContext,
) {
    let plain_dir = TestDir::new();
    let mut plain = question_on_terminal(plain, &plain_dir);
    let plain_rows = first_resize_rows(&plain.host(&saved_remote()).sent(), "a");
    assert!(plain_rows.is_some(), "a plain open claims a size");

    let dir = TestDir::new();
    let mut h = open_phone(cx, &dir);
    h.click_on(&row("a"));
    let sent = h.host(&saved_remote()).sent();
    let request = sent.iter().find_map(|msg| match msg {
        ClientMessage::LoadChat {
            session_id,
            request_id,
        } if session_id == "a" => Some(request_id.clone()),
        _ => None,
    });
    h.host(&saved_remote()).send(DaemonMessage::Chat {
        session_id: "a".to_owned(),
        entries: vec![ChatEntry::User {
            id: "u1".to_owned(),
            text: "message u1".to_owned(),
            pending: false,
        }],
        hidden: 0,
        screen: ChatScreen {
            composer: ComposerState::Dialog,
            prompt: Some(question_prompt("q1")),
        },
        request_id: request.flatten(),
        catching_up: false,
    });
    h.cx.run_until_parked_with_frame();
    drag_sheet(&mut h, px(60.0), 5);
    assert!(drawn(&mut h, "phone-prompt-show"), "Show prompt draws");
    h.host(&saved_remote()).sent();

    h.click_on("phone-session-toggle");

    assert!(drawn(&mut h, "phone-session-terminal"), "the Terminal page");
    assert!(
        !drawn(&mut h, "phone-prompt-show"),
        "Show prompt stays off the Terminal page"
    );
    let laid_out = h.root(|root, cx| root.pane_cell_center(&slot_id("a"), 0, 0, cx));
    assert!(
        laid_out.is_some(),
        "the terminal draws after the first frame"
    );
    let sent = h.host(&saved_remote()).sent();
    let rows = resize_rows(&sent, "a");
    assert!(!rows.is_empty(), "the page claims a size: {sent:?}");
    assert!(
        rows.iter().all(|rows| Some(*rows) == plain_rows),
        "one size, a plain open's {plain_rows:?}: {rows:?}"
    );
}

#[gpui::test]
fn quick_open_under_the_keyboard_keeps_the_keyboard_down_rows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = open_phone(cx, &dir);
    // The shortest window that keeps the portrait page: under a 400-point
    // keyboard the Quick dock leaves the terminal's clip box no height.
    h.cx.simulate_resize(gpui::size(px(600.0), px(600.0)));
    draw_keyboard(&mut h, false);
    h.click_on(&row("n"));
    h.host(&saved_remote()).pty("n", b"");
    h.cx.run_until_parked_with_frame();
    let sent = h.host(&saved_remote()).sent();
    assert!(
        first_resize_rows(&sent, "n").is_some(),
        "the page claims the keyboard-down size: {sent:?}"
    );
    h.click_on("phone-bar-quick");
    assert!(drawn(&mut h, "phone-terminal-quick"), "the dock opens");

    phone_update(&mut h, |phone, cx| {
        phone.set_insets_override(Some(keyboard_insets(px(400.0))), cx);
    });

    let clip = h.bounds("phone-session-terminal").size.height;
    assert!(clip <= px(0.5), "the clip box has no height left: {clip:?}");
    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        first_resize_rows(&sent, "n"),
        None,
        "the PTY keeps the keyboard-down rows: {sent:?}"
    );
}

/// A pending single-select question `id` with two options.
fn question_prompt(id: &str) -> ChatPrompt {
    ChatPrompt {
        id: id.to_owned(),
        kind: ChatPromptKind::Question,
        subject: "calc.py".to_owned(),
        body: "Which one?".to_owned(),
        options: [(1, "sub"), (2, "div")]
            .iter()
            .map(|(number, label)| ChatOption {
                number: *number,
                label: (*label).to_owned(),
                description: None,
                selected: false,
            })
            .collect(),
        questions: Vec::new(),
        can_amend: true,
        always_allow_tip: None,
        multi: false,
        cursor: None,
        adjust: None,
        preview: None,
    }
}

#[gpui::test]
fn no_prompt_sheet_draws_over_the_terminal_page(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = question_on_terminal(cx, &dir);

    assert!(!drawn(&mut h, "phone-prompt-sheet"), "no sheet");
    assert!(
        drawn(&mut h, "phone-session-terminal"),
        "the terminal alone"
    );
    assert!(h.root(|root, _| root.phone_terminal_view()).is_some());
}

/// A downward pan over the prompt sheet's handle: `steps` movements of
/// `dy`, then the lift.
fn drag_sheet(h: &mut Harness<'_>, dy: Pixels, steps: usize) {
    let at = h.bounds("phone-prompt-handle").center();
    let pan = |delta: Pixels, touch_phase: TouchPhase| ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), delta)),
        modifiers: Modifiers::none(),
        touch_phase,
        source: gpui::ScrollSource::Touch,
    };
    h.cx.simulate_event(pan(px(0.0), TouchPhase::Started));
    for _ in 0..steps {
        h.cx.simulate_event(pan(dy, TouchPhase::Moved));
    }
    h.cx.simulate_event(pan(px(0.0), TouchPhase::Ended));
    h.cx.run_until_parked_with_frame();
}

/// Session `a` on its Terminal page with a pending question.
fn question_on_terminal<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut h = open_phone(cx, dir);
    h.click_on(&row("a"));
    let sent = h.host(&saved_remote()).sent();
    let request = sent.iter().find_map(|msg| match msg {
        ClientMessage::LoadChat {
            session_id,
            request_id,
        } if session_id == "a" => Some(request_id.clone()),
        _ => None,
    });
    h.host(&saved_remote()).send(DaemonMessage::Chat {
        session_id: "a".to_owned(),
        entries: vec![ChatEntry::User {
            id: "u1".to_owned(),
            text: "message u1".to_owned(),
            pending: false,
        }],
        hidden: 0,
        screen: ChatScreen {
            composer: ComposerState::Ready,
            prompt: None,
        },
        request_id: request.flatten(),
        catching_up: false,
    });
    h.click_on("phone-session-toggle");
    assert!(drawn(&mut h, "phone-session-terminal"));

    h.host(&saved_remote())
        .send(DaemonMessage::ChatScreenChanged {
            session_id: "a".to_owned(),
            screen: ChatScreen {
                composer: ComposerState::Dialog,
                prompt: Some(question_prompt("q1")),
            },
        });
    h.cx.run_until_parked_with_frame();
    h
}

// ── Putting the keyboard away ──────────────────────────────────────────────

/// Draws the phone with the on-screen keyboard up or down.
fn draw_keyboard(h: &mut Harness<'_>, up: bool) {
    let keyboard = if up { px(336.0) } else { px(0.0) };
    phone_update(h, |phone, cx| {
        phone.set_insets_override(Some(keyboard_insets(keyboard)), cx);
    });
}

/// The last call the app made on the on-screen keyboard, if any.
fn last_keyboard_call() -> Option<KeyboardCall> {
    keyboard_calls().last().copied()
}

#[gpui::test]
fn the_key_bar_shows_hide_only_while_the_keyboard_is_up(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    draw_keyboard(&mut h, false);
    assert!(
        !drawn(&mut h, "phone-bar-hide"),
        "no Hide key with the keyboard down"
    );

    draw_keyboard(&mut h, true);

    assert!(
        drawn(&mut h, "phone-bar-hide"),
        "Hide shows at the bar's end with the keyboard up"
    );
    let hide = h.bounds("phone-bar-hide");
    let quick = h.bounds("phone-bar-quick");
    assert!(
        hide.origin.x > quick.origin.x,
        "Hide is the bar's last key: {hide:?} after {quick:?}"
    );
    assert!(
        hide.size.height >= touch_target(),
        "Hide is a touch target: {hide:?}"
    );
}

#[gpui::test]
fn the_hide_key_lowers_the_keyboard(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    draw_keyboard(&mut h, true);
    clear_keyboard_calls();

    h.tap_on("phone-bar-hide");

    assert_eq!(
        last_keyboard_call(),
        Some(KeyboardCall::Lower),
        "the bar's Hide key puts the keyboard away"
    );
}

#[gpui::test]
fn a_tap_on_the_terminal_with_the_keyboard_up_lowers_it_and_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    draw_keyboard(&mut h, true);
    h.host(&saved_remote()).sent();
    clear_keyboard_calls();

    h.tap_on("phone-session-terminal");

    assert_eq!(
        last_keyboard_call(),
        Some(KeyboardCall::Lower),
        "the tap puts the keyboard away"
    );
    let sent = h.host(&saved_remote()).sent();
    assert!(
        !sent
            .iter()
            .any(|msg| matches!(msg, ClientMessage::SendInput { .. })),
        "the tap reaches no program: {sent:?}"
    );
}

#[gpui::test]
fn a_tap_on_the_terminal_with_the_keyboard_down_raises_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    draw_keyboard(&mut h, false);
    clear_keyboard_calls();

    h.tap_on("phone-session-terminal");

    assert_eq!(
        last_keyboard_call(),
        Some(KeyboardCall::Raise),
        "the tap brings the keyboard up"
    );
}

/// A phone showing plain-shell session `s` on its Terminal page, its
/// scrollback answered and everything sent so far drained.
fn on_shell_terminal<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut h = open_phone(cx, dir);
    let mut sessions = listed();
    sessions.push(
        session("s")
            .shell("C:/r1")
            .no_agent()
            .label("Sierra")
            .build(),
    );
    h.host(&saved_remote())
        .send(DaemonMessage::Sessions { sessions });
    h.cx.run_until_parked_with_frame();
    h.click_on(&row("s"));
    h.host(&saved_remote()).pty("s", b"");
    h.cx.run_until_parked_with_frame();
    h.host(&saved_remote()).sent();
    h
}

/// The point a tap in the empty gutter of the phone's terminal for `id`
/// lands on: midway across the 14 px gutter left of the grid, at the
/// middle of what the screen shows.
fn gutter_point(h: &mut Harness<'_>, id: &str) -> Point<Pixels> {
    let slot = slot_id(id);
    let first = h
        .root(|root, cx| root.pane_cell_center(&slot, 0, 0, cx))
        .expect("the terminal has been laid out");
    let next = h
        .root(|root, cx| root.pane_cell_center(&slot, 1, 0, cx))
        .expect("the terminal has been laid out");
    let cell = next.x - first.x;
    point(
        first.x - cell / 2.0 - px(7.0),
        h.bounds("phone-session-terminal").center().y,
    )
}

/// A whole finished command in the shell's integration markers: its
/// prompt, the line typed, the output and the end with `exit`, then the
/// next prompt.
fn finished_command(line: &str, exit: &str) -> String {
    format!("\x1b]133;A\x07$ {line}\r\n\x1b]133;C\x07out\r\n\x1b]133;D{exit}\x07\x1b]133;A\x07$ ")
}

#[gpui::test]
fn a_tap_on_the_gutter_with_the_keyboard_down_raises_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_shell_terminal(cx, &dir);
    draw_keyboard(&mut h, false);
    clear_keyboard_calls();

    let at = gutter_point(&mut h, "s");
    h.touch(TouchPhase::Started, at);
    h.touch(TouchPhase::Ended, at);

    assert_eq!(
        last_keyboard_call(),
        Some(KeyboardCall::Raise),
        "the tap brings the keyboard up"
    );
}

#[gpui::test]
fn a_tap_on_the_gutter_with_the_keyboard_up_lowers_it_and_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_shell_terminal(cx, &dir);
    draw_keyboard(&mut h, true);
    h.host(&saved_remote()).sent();
    clear_keyboard_calls();

    let at = gutter_point(&mut h, "s");
    h.touch(TouchPhase::Started, at);
    h.touch(TouchPhase::Ended, at);

    assert_eq!(
        last_keyboard_call(),
        Some(KeyboardCall::Lower),
        "the tap puts the keyboard away"
    );
    let sent = h.host(&saved_remote()).sent();
    assert!(
        !sent
            .iter()
            .any(|msg| matches!(msg, ClientMessage::SendInput { .. })),
        "the tap reaches no program: {sent:?}"
    );
}

#[gpui::test]
fn a_tap_on_a_gutter_dot_leaves_the_keyboard_alone(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_shell_terminal(cx, &dir);
    h.host(&saved_remote())
        .pty("s", finished_command("make", ";0").as_bytes());
    h.cx.run_until_parked_with_frame();
    draw_keyboard(&mut h, false);
    clear_keyboard_calls();

    // The dot's own press stops ahead of the pane's: its sheet rises and
    // the keyboard stays as it is.
    h.tap_on(&format!("shell-dot-{}-0", slot_id("s")));

    assert_eq!(
        keyboard_calls(),
        [],
        "a dot's tap leaves the keyboard alone"
    );
}

/// Shell session `s` on its Terminal page with one finished `make`
/// whose output is `out`, its dot's sheet raised by a tap.
fn shell_sheet_up<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut h = on_shell_terminal(cx, dir);
    h.host(&saved_remote())
        .pty("s", finished_command("make", ";0").as_bytes());
    h.cx.run_until_parked_with_frame();
    h.tap_on(&format!("shell-dot-{}-0", slot_id("s")));
    h
}

/// The shell sheet's rows, in order.
const SHELL_SHEET_ROWS: [&str; 5] = [
    "phone-shell-copy-command",
    "phone-shell-copy-output",
    "phone-shell-copy-both",
    "phone-shell-rerun",
    "phone-shell-cancel",
];

#[gpui::test]
fn a_tap_on_a_gutter_dot_raises_its_command_sheet(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = shell_sheet_up(cx, &dir);

    assert!(drawn(&mut h, "phone-shell-sheet"), "the dot's sheet is up");
    assert!(drawn(&mut h, "phone-shell-scrim"));
    let tooltip = h.root(|root, cx| root.pane_shell_records(&slot_id("s"), cx))[0]
        .tooltip
        .clone();
    assert_eq!(
        h.root(|root, _| root.phone_shell_sheet_header()),
        Some(tooltip),
        "its header is the dot's tooltip"
    );
    assert!(drawn(&mut h, "phone-shell-header"));
    for row in SHELL_SHEET_ROWS {
        assert!(drawn(&mut h, row), "{row} is in the sheet");
        let bounds = h.bounds(row);
        assert!(bounds.size.height >= touch_target(), "{row} is {bounds:?}");
    }
    assert!(
        !h.root(|root, _| root.shell_menu_open()),
        "the desktop's anchored menu stays shut"
    );
}

#[gpui::test]
fn the_shell_sheet_copies_command_and_output_and_closes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = shell_sheet_up(cx, &dir);

    h.tap_on("phone-shell-copy-both");

    assert_eq!(h.clipboard().as_deref(), Some("make\nout"));
    assert!(
        !drawn(&mut h, "phone-shell-sheet"),
        "the copy closed the sheet"
    );
    assert!(drawn(&mut h, "phone-session-terminal"));
}

#[gpui::test]
fn the_shell_sheet_reruns_without_enter_and_leaves_the_keyboard(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = shell_sheet_up(cx, &dir);
    draw_keyboard(&mut h, false);
    h.host(&saved_remote()).sent();
    clear_keyboard_calls();

    h.tap_on("phone-shell-rerun");

    let typed = h.host(&saved_remote()).sent_input("s");
    assert_eq!(typed, b"make".to_vec(), "the command, with no Enter");
    assert!(!typed.contains(&b'\r'));
    assert!(
        !drawn(&mut h, "phone-shell-sheet"),
        "the re-run closed the sheet"
    );
    assert_eq!(keyboard_calls(), [], "the keyboard is left as it was");
}

#[gpui::test]
fn the_shell_sheet_rerun_is_inert_for_a_stopped_session(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = shell_sheet_up(cx, &dir);
    assert!(h.root(RootView::phone_shell_can_rerun));
    h.host(&saved_remote()).send(DaemonMessage::SessionUpdated {
        session: session("s")
            .shell("C:/r1")
            .no_agent()
            .label("Sierra")
            .exited(0)
            .build(),
        request_id: None,
    });
    h.cx.run_until_parked_with_frame();
    h.host(&saved_remote()).sent();
    assert!(
        !h.root(RootView::phone_shell_can_rerun),
        "a stopped session's command cannot be re-run"
    );

    h.tap_on("phone-shell-rerun");

    assert!(
        h.host(&saved_remote()).sent_input("s").is_empty(),
        "nothing was typed"
    );
    assert!(
        drawn(&mut h, "phone-shell-sheet"),
        "the dimmed row does nothing"
    );
}

#[gpui::test]
fn the_shell_sheet_scrim_cancel_back_and_leaving_close_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = shell_sheet_up(cx, &dir);
    let scrim = h.bounds("phone-shell-scrim");
    let above = point(scrim.center().x, scrim.origin.y + px(20.0));
    h.touch(TouchPhase::Started, above);
    h.touch(TouchPhase::Ended, above);
    assert!(!drawn(&mut h, "phone-shell-sheet"), "a scrim tap closes it");
    assert_eq!(h.clipboard(), None, "and acts on no row");

    h.tap_on(&format!("shell-dot-{}-0", slot_id("s")));
    h.tap_on("phone-shell-cancel");
    assert!(!drawn(&mut h, "phone-shell-sheet"), "Cancel closes it");

    h.tap_on(&format!("shell-dot-{}-0", slot_id("s")));
    let page = h.bounds("phone-session");
    let at = point(page.origin.x + px(4.0), page.origin.y + px(200.0));
    h.back_gesture(BackGesturePhase::Started, at);
    h.back_gesture(BackGesturePhase::Committed, at);
    assert!(!drawn(&mut h, "phone-shell-sheet"), "Back closes it");
    assert!(drawn(&mut h, "phone-session-terminal"), "and only it");

    h.tap_on(&format!("shell-dot-{}-0", slot_id("s")));
    assert!(drawn(&mut h, "phone-shell-sheet"));
    close_terminal(&mut h);
    assert_eq!(
        h.root(|root, _| root.phone_shell_sheet_header()),
        None,
        "leaving the Terminal page closes it"
    );
}

/// The iPhone on its side, 874 by 402, with a `keyboard`-tall on-screen
/// keyboard up over the home indicator's band.
fn on_side_with_keyboard(h: &mut Harness<'_>, keyboard: f32) {
    h.cx.simulate_resize(gpui::size(px(874.0), px(402.0)));
    h.cx.run_until_parked_with_frame();
    let insets = WindowInsets {
        safe_area: Edges {
            top: px(0.0),
            right: px(62.0),
            bottom: px(21.0),
            left: px(62.0),
        },
        ime: Edges {
            bottom: px(keyboard),
            ..Edges::default()
        },
        ..WindowInsets::default()
    };
    phone_update(h, |phone, cx| phone.set_insets_override(Some(insets), cx));
}

#[gpui::test]
fn the_shell_sheet_fits_a_phone_on_its_side_with_the_keyboard_up(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_shell_terminal(cx, &dir);
    h.host(&saved_remote())
        .pty("s", finished_command("make", ";0").as_bytes());
    h.cx.run_until_parked_with_frame();
    on_side_with_keyboard(&mut h, 200.0);

    h.tap_on(&format!("shell-dot-{}-0", slot_id("s")));

    assert!(drawn(&mut h, "phone-shell-sheet"), "the dot's sheet is up");
    let page = h.bounds("phone-session");
    let header = h.bounds("phone-shell-header");
    let cancel = h.bounds("phone-shell-cancel");
    assert!(
        header.origin.y >= page.origin.y,
        "the header {header:?} stays inside the page {page:?}"
    );
    assert!(
        cancel.bottom() <= page.bottom(),
        "Cancel {cancel:?} stays inside the page {page:?}"
    );
}

/// The program in session `n` turns on mouse reports in SGR encoding, as a
/// TUI with clickable parts does.
fn program_reports_the_mouse(h: &mut Harness<'_>) {
    h.host(&saved_remote()).pty("n", b"\x1b[?1000h\x1b[?1006h");
    h.cx.run_until_parked_with_frame();
    h.host(&saved_remote()).sent();
}

#[gpui::test]
fn a_tap_on_a_terminal_whose_program_reports_the_mouse_clicks_it_and_leaves_the_keyboard_down(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    program_reports_the_mouse(&mut h);
    draw_keyboard(&mut h, false);
    clear_keyboard_calls();

    h.tap_on("phone-session-terminal");

    assert_eq!(keyboard_calls(), [], "the tap is the program's click");
    let sent = h.host(&saved_remote()).sent();
    assert!(
        sent.iter().any(
            |msg| matches!(msg, ClientMessage::SendInput { session_id, .. } if session_id == "n")
        ),
        "the click reaches the program: {sent:?}"
    );
}

#[gpui::test]
fn the_key_bar_raises_the_keyboard_only_while_a_tap_cannot(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    draw_keyboard(&mut h, false);
    assert!(
        !drawn(&mut h, "phone-bar-keyboard"),
        "no Keyboard key while a tap raises the keyboard"
    );

    program_reports_the_mouse(&mut h);
    assert!(
        drawn(&mut h, "phone-bar-keyboard"),
        "a Keyboard key while the program takes the taps"
    );
    clear_keyboard_calls();
    h.click_on("phone-bar-keyboard");
    assert_eq!(
        last_keyboard_call(),
        Some(KeyboardCall::Raise),
        "the Keyboard key brings the keyboard up"
    );

    draw_keyboard(&mut h, true);
    assert!(
        !drawn(&mut h, "phone-bar-keyboard"),
        "Hide takes its place with the keyboard up"
    );
    assert!(drawn(&mut h, "phone-bar-hide"), "Hide shows");
}

#[gpui::test]
fn the_key_bar_fits_a_375_point_phone_with_the_keyboard_up(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_terminal(cx, &dir);
    h.cx.simulate_resize(gpui::size(px(375.0), px(812.0)));
    draw_keyboard(&mut h, true);

    let width = h.window_width();
    let hide = h.bounds("phone-bar-hide");
    assert!(
        f32::from(hide.right()) <= width - 16.0 + 1.0,
        "the bar ends inside the phone: {hide:?} in {width} px"
    );
    for key in BAR_KEYS.into_iter().chain(["phone-bar-hide"]) {
        let bounds = h.bounds(key);
        assert!(
            bounds.size.height >= touch_target(),
            "{key} is {bounds:?}, under a touch target"
        );
    }
}

// ── Tapped paths ───────────────────────────────────────────────────────────

/// A file path on the host.
const NOTES: &str = "/home/me/src/notes.txt";

/// A phone on session `id`'s page over a host that serves host paths,
/// browsing and folder fetches, everything sent so far drained.
fn on_paths_page<'a>(cx: &'a mut TestAppContext, dir: &TestDir, id: &str) -> Harness<'a> {
    let mut h = paths_phone(cx, dir);
    h.click_on(&row(id));
    h.host(&saved_remote()).sent();
    h
}

/// A phone on Home over a host that serves host paths, browsing and folder
/// fetches, listing its sessions.
fn paths_phone<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    paths_phone_with(
        cx,
        dir,
        &[
            protocol::FEATURE_HOST_PATHS,
            protocol::FEATURE_HOST_BROWSE,
            protocol::FEATURE_FOLDER_FETCH,
        ],
    )
}

/// [`paths_phone`] over a host that lists `features` beyond the usual ones.
fn paths_phone_with<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    features: &[&str],
) -> Harness<'a> {
    seed_ui(
        dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    let copies = dir.path().join("copies");
    h.root_update(move |root, _, _| root.set_remote_files_root(copies));
    let mut host = h.host(&saved_remote());
    host.connect_with_features(features);
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", REPO_ROOT)],
    });
    // `n` works in its repo's root, which its relative paths read against.
    let mut sessions = listed();
    sessions[1] = session("n")
        .label("November")
        .in_repo("r1")
        .status("working")
        .no_agent()
        .cwd(REPO_ROOT)
        .build();
    host.send(DaemonMessage::Sessions { sessions });
    h
}

/// A path that wraps over three lines and more in the phone's chat.
const WRAPPED_PATH: &str = concat!(
    r"X:\dev\city-life.wt\city-142-ui-mocks\.tmp\mocks\screens\first-pass\desktop-and-phone",
    r"\layouts-for-the-owner-to-review\with-every-state-drawn\light-and-dark-themes",
    r"\at-each-text-size\and-each-locale-the-app-ships\in-the-next-release\index.html"
);

/// A phone on session `a`'s chat over [`paths_phone`]'s host, its one answer
/// `a1` reading `text`, everything sent so far drained.
fn chat_on_paths_page<'a>(cx: &'a mut TestAppContext, dir: &TestDir, text: &str) -> Harness<'a> {
    let mut h = paths_phone(cx, dir);
    h.click_on(&row("a"));
    let sent = h.host(&saved_remote()).sent();
    let request_id = sent
        .iter()
        .find_map(|msg| match msg {
            ClientMessage::LoadChat {
                session_id,
                request_id,
            } if session_id == "a" => Some(request_id.clone()),
            _ => None,
        })
        .expect("opening the page loads its chat");
    h.host(&saved_remote()).send(DaemonMessage::Chat {
        session_id: "a".to_owned(),
        entries: vec![ChatEntry::Answer {
            id: "a1".to_owned(),
            text: text.to_owned(),
            live: false,
        }],
        hidden: 0,
        screen: ChatScreen {
            composer: ComposerState::Ready,
            prompt: None,
        },
        request_id,
        catching_up: false,
    });
    h.cx.run_until_parked_with_frame();
    h.host(&saved_remote()).sent();
    h
}

/// The chat entry, part and byte the phone's chat draws at `at`.
fn chat_hit(h: &mut Harness<'_>, at: Point<Pixels>) -> Option<(String, u32, usize)> {
    h.root(|root, _| root.phone_chat_hit(at))
}

/// One point on each drawn line of `selector`'s text, from the top, that
/// draws a byte of chat entry `entry` in `bytes`. A line is told apart by
/// the byte at its left edge.
fn points_on_lines(
    h: &mut Harness<'_>,
    selector: &str,
    entry: &str,
    bytes: &std::ops::Range<usize>,
) -> Vec<Point<Pixels>> {
    let bounds = h.bounds(selector);
    let mut lines: Vec<(usize, Vec<Pixels>)> = Vec::new();
    let mut y = bounds.top();
    while y < bounds.bottom() {
        let mut x = bounds.left();
        while x < bounds.right() {
            if let Some((hit, _, byte)) = chat_hit(h, point(x, y))
                && hit == entry
            {
                match lines.last_mut() {
                    Some((start, ys)) if *start == byte => ys.push(y),
                    _ => lines.push((byte, vec![y])),
                }
                break;
            }
            x += px(2.0);
        }
        y += px(1.0);
    }
    lines
        .iter()
        .filter_map(|(_, ys)| {
            let y = ys[ys.len() / 2];
            let mut inside = Vec::new();
            let mut x = bounds.left();
            while x < bounds.right() {
                let at = point(x, y);
                if chat_hit(h, at)
                    .is_some_and(|(hit, _, byte)| hit == entry && bytes.contains(&byte))
                {
                    inside.push(at);
                }
                x += px(2.0);
            }
            // The middle of the line's run, well inside its glyphs.
            inside.get(inside.len() / 2).copied()
        })
        .collect()
}

#[gpui::test]
fn tapping_each_line_of_a_wrapped_code_span_path_opens_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let text = format!("Open `{WRAPPED_PATH}` to see the four screens");
    let mut h = chat_on_paths_page(cx, &dir, &text);
    let start = "Open ".len();
    let bytes = start..start + WRAPPED_PATH.len();
    let points = points_on_lines(&mut h, "chat-row-phone-a1", "a1", &bytes);
    assert!(
        points.len() >= 3,
        "the path wraps over three lines: {points:?}"
    );

    for at in points {
        // Apart, so no two taps make a double tap.
        h.advance(std::time::Duration::from_secs(1));
        h.touch(TouchPhase::Started, at);
        h.touch(TouchPhase::Ended, at);
        // Left unanswered: a missing path's note above the chat would move
        // the lines still to tap.
        let sent = h.host(&saved_remote()).sent();
        let asked: Vec<String> = stats(&sent).into_iter().map(|(_, path)| path).collect();
        assert_eq!(asked, [WRAPPED_PATH], "a tap at {at:?} asks about the path");
    }
}

/// The phone on session `n`'s terminal, whose output is `lines`, one per
/// row from the top.
fn terminal_showing<'a>(cx: &'a mut TestAppContext, dir: &TestDir, lines: &[&str]) -> Harness<'a> {
    let h = on_paths_page(cx, dir, "n");
    terminal_output(h, lines)
}

/// [`terminal_showing`] over a host that also lists its session's folders,
/// which a path outside them is asked about before it is fetched.
fn folders_terminal_showing<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    lines: &[&str],
) -> Harness<'a> {
    let mut h = paths_phone_with(cx, dir, &[protocol::FEATURE_SESSION_FOLDERS]);
    h.click_on(&row("n"));
    h.host(&saved_remote()).sent();
    terminal_output(h, lines)
}

/// [`terminal_showing`] over a host that lists none of the path features:
/// no host paths, no session folders, no folder fetches. There `n` works in
/// a worktree of `r1` at [`REPO_ROOT`], its one folder.
fn older_terminal_showing<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    lines: &[&str],
) -> Harness<'a> {
    let mut h = paths_phone_with(cx, dir, &[]);
    let mut sessions = listed();
    sessions[1] = session("n")
        .label("November")
        .members(&[("r1", "main", REPO_ROOT)])
        .status("working")
        .no_agent()
        .cwd(REPO_ROOT)
        .build();
    h.host(&saved_remote())
        .send(DaemonMessage::Sessions { sessions });
    h.click_on(&row("n"));
    h.host(&saved_remote()).sent();
    terminal_output(h, lines)
}

/// The phone `h` on session `n`'s terminal once its output is `lines`.
fn terminal_output<'a>(mut h: Harness<'a>, lines: &[&str]) -> Harness<'a> {
    let output = lines.iter().fold(String::new(), |mut output, line| {
        output.push_str(line);
        output.push_str("\r\n");
        output
    });
    h.host(&saved_remote()).pty("n", output.as_bytes());
    h.cx.run_until_parked_with_frame();
    h.host(&saved_remote()).sent();
    // A frame lays the grid out, so its cells have places.
    h.bounds("phone-session-terminal");
    h
}

/// The window point of the terminal's cell at `col`, `row`.
fn terminal_cell(h: &mut Harness<'_>, col: usize, row: usize) -> Point<Pixels> {
    h.root(|root, cx| {
        root.phone_terminal_view()
            .and_then(|view| view.read(cx).cell_center(col, row))
    })
    .expect("the terminal's grid is laid out")
}

/// A finger down and straight up on the terminal's cell at `col`, `row`.
fn tap_cell(h: &mut Harness<'_>, col: usize, row: usize) {
    let at = terminal_cell(h, col, row);
    h.touch(TouchPhase::Started, at);
    h.touch(TouchPhase::Ended, at);
}

/// The stats among `sent`: id and path.
fn stats(sent: &[ClientMessage]) -> Vec<(String, String)> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::StatHostPath { id, path } => Some((id.clone(), path.clone())),
            _ => None,
        })
        .collect()
}

/// The paths of the file and folder fetches among `sent`.
fn fetches(sent: &[ClientMessage]) -> Vec<String> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::FetchHostFile { path, .. }
            | ClientMessage::FetchHostFolder { path, .. } => Some(path.clone()),
            _ => None,
        })
        .collect()
}

/// The host answers the stat `id` with `kind`.
fn answer_stat(h: &mut Harness<'_>, id: &str, kind: protocol::PathKind) {
    h.host(&saved_remote()).send(DaemonMessage::PathStat {
        id: id.to_owned(),
        kind,
        size: 5,
        modified: Some(1_700_000_000_000),
    });
    h.cx.run_until_parked_with_frame();
}

/// The one stat the phone sent since the last call, about `path`, answered
/// `kind`; then everything sent after it.
fn stat_answered(h: &mut Harness<'_>, path: &str, kind: protocol::PathKind) -> Vec<ClientMessage> {
    let sent = h.host(&saved_remote()).sent();
    let asked = stats(&sent);
    assert_eq!(asked.len(), 1, "one stat: {sent:?}");
    assert_eq!(asked[0].1, path, "the tapped path is asked about");
    answer_stat(h, &asked[0].0, kind);
    h.host(&saved_remote()).sent()
}

/// The fetch flow saved [`NOTES`]'s copy, as it hands it to the phone.
fn notes_saved(h: &mut Harness<'_>, dir: &TestDir) {
    let saved = rustling_tulip_native::PhoneFetched {
        host: REMOTE.to_owned(),
        host_path: NOTES.to_owned(),
        local_path: format!("{REMOTE}/root/home/me/src/notes.txt"),
        size: 5,
        host_label: REMOTE.to_owned(),
    };
    let path = dir.path().join("copies").join(&saved.local_path);
    std::fs::create_dir_all(path.parent().expect("a copy has a folder")).expect("make its folder");
    std::fs::write(&path, "text\n").expect("write the copy");
    h.root_update(|root, _, cx| root.phone_file_saved(saved, cx));
}

/// The phone's not-on-host line, while it shows.
fn path_note(h: &mut Harness<'_>) -> Option<String> {
    let mut note = None;
    phone_update(h, |phone, _| note = phone.path_note().map(str::to_owned));
    note
}

#[gpui::test]
fn a_tap_on_a_file_path_in_the_terminal_opens_it_in_the_viewer(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = terminal_showing(cx, &dir, &[NOTES]);
    clear_keyboard_calls();

    tap_cell(&mut h, 3, 0);

    assert_eq!(keyboard_calls(), [], "a tap on a link leaves the keyboard");
    let after = stat_answered(&mut h, NOTES, protocol::PathKind::File);
    assert_eq!(fetches(&after), [NOTES], "the file is fetched: {after:?}");
    notes_saved(&mut h, &dir);
    assert!(drawn(&mut h, "phone-viewer"), "the viewer opens on it");
}

#[gpui::test]
fn a_tap_on_a_folder_path_in_the_terminal_opens_the_browser_there(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = terminal_showing(cx, &dir, &["/home/me/src"]);

    tap_cell(&mut h, 3, 0);

    let after = stat_answered(&mut h, "/home/me/src", protocol::PathKind::Dir);
    assert_eq!(
        fetches(&after),
        Vec::<String>::new(),
        "nothing is fetched: {after:?}"
    );
    assert!(drawn(&mut h, "phone-browser"), "the browser opens");
    let mut path = None;
    phone_update(&mut h, |phone, _| {
        path = phone.browser_path().map(str::to_owned);
    });
    assert_eq!(
        path.as_deref(),
        Some("/home/me/src"),
        "at the tapped folder"
    );
}

#[gpui::test]
fn a_tap_on_a_path_not_on_the_host_says_so_on_the_session_page(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let gone = "/home/me/src/gone.txt";
    let mut h = terminal_showing(cx, &dir, &[gone, "", NOTES]);

    tap_cell(&mut h, 3, 0);
    let mut sent = h.host(&saved_remote()).sent();
    let mut all = Vec::new();
    while let Some((id, _)) = stats(&sent).first().cloned() {
        answer_stat(&mut h, &id, protocol::PathKind::Missing);
        all.extend(sent);
        sent = h.host(&saved_remote()).sent();
    }
    all.extend(sent);

    assert_eq!(
        fetches(&all),
        Vec::<String>::new(),
        "nothing is fetched: {all:?}"
    );
    let note = format!("Not on {REMOTE}: {gone}");
    assert_eq!(path_note(&mut h).as_deref(), Some(note.as_str()));
    assert!(drawn(&mut h, "phone-path-note"), "the line shows");

    clear_keyboard_calls();
    tap_cell(&mut h, 3, 1);
    assert_eq!(
        last_keyboard_call(),
        Some(KeyboardCall::Raise),
        "a tap off every link raises the keyboard as before"
    );

    tap_cell(&mut h, 3, 2);
    stat_answered(&mut h, NOTES, protocol::PathKind::File);
    notes_saved(&mut h, &dir);
    assert_eq!(path_note(&mut h), None, "a tap that opens clears the line");
}

#[gpui::test]
fn the_not_on_host_line_clears_when_the_session_page_closes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let gone = "/home/me/src/gone.txt";
    let mut h = terminal_showing(cx, &dir, &[gone]);
    tap_cell(&mut h, 3, 0);
    stat_answered(&mut h, gone, protocol::PathKind::Missing);
    assert!(path_note(&mut h).is_some(), "the line shows");

    h.click_on("phone-session-back");

    assert_eq!(path_note(&mut h), None, "closing the page clears the line");
}

#[gpui::test]
fn a_tapped_file_link_in_the_phone_chat_asks_the_host_about_its_path(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_paths_page(cx, &dir, "a");

    h.root_update(|root, window, cx| {
        root.phone_chat_file_link("a", std::path::Path::new(NOTES), window, cx);
    });

    let sent = h.host(&saved_remote()).sent();
    let asked: Vec<String> = stats(&sent).into_iter().map(|(_, path)| path).collect();
    assert_eq!(asked, [NOTES], "the link's path is asked about: {sent:?}");
}

/// Where the specs' repo `r1` lives on the host.
const REPO_ROOT: &str = "/home/me/r1";

/// Answers every stat the phone sends, starting with those in `sent`, as
/// missing, until it sends none; returns everything it sent meanwhile.
fn all_missing(h: &mut Harness<'_>, mut sent: Vec<ClientMessage>) -> Vec<ClientMessage> {
    let mut all = Vec::new();
    while let Some((id, _)) = stats(&sent).first().cloned() {
        answer_stat(h, &id, protocol::PathKind::Missing);
        all.extend(sent);
        sent = h.host(&saved_remote()).sent();
    }
    all.extend(sent);
    all
}

/// Opens session `id`'s page as a notification's tap does.
fn open_session_on(h: &mut Harness<'_>, id: &str) {
    let mut opened = false;
    phone_update(h, |phone, cx| opened = phone.open_session_on(id, cx));
    assert!(opened, "Home lists {id}");
}

#[gpui::test]
fn a_missing_path_still_resolving_names_itself_not_a_later_tap(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let gone = "docs/gone.md";
    let mut h = terminal_showing(cx, &dir, &[gone, "", NOTES]);

    tap_cell(&mut h, 2, 0);
    let first = h.host(&saved_remote()).sent();
    assert!(
        !stats(&first).is_empty(),
        "the first tap is asked about: {first:?}"
    );
    tap_cell(&mut h, 3, 2);
    stat_answered(&mut h, NOTES, protocol::PathKind::File);
    all_missing(&mut h, first);

    let note = path_note(&mut h);
    assert_eq!(note, Some(format!("Not on {REMOTE}: {gone}")));
    assert!(
        !note.is_some_and(|note| note.contains(NOTES)),
        "the line never names the later tap"
    );
}

#[gpui::test]
fn a_not_on_host_line_stays_on_its_own_session_page(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let gone = "/home/me/src/gone.txt";
    let mut h = terminal_showing(cx, &dir, &[gone]);
    tap_cell(&mut h, 3, 0);
    stat_answered(&mut h, gone, protocol::PathKind::Missing);
    assert!(path_note(&mut h).is_some(), "the line shows on n's page");

    open_session_on(&mut h, "a");

    assert_eq!(
        path_note(&mut h),
        None,
        "another session's page has no line"
    );
    assert!(!drawn(&mut h, "phone-path-note"));
}

#[gpui::test]
fn a_missing_answer_after_leaving_the_page_shows_no_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let gone = "/home/me/src/gone.txt";
    let mut h = terminal_showing(cx, &dir, &[gone]);
    tap_cell(&mut h, 3, 0);
    let pending = h.host(&saved_remote()).sent();
    h.click_on("phone-session-back");
    open_session_on(&mut h, "a");

    all_missing(&mut h, pending);

    assert_eq!(
        path_note(&mut h),
        None,
        "the next session's page has no line"
    );
    assert!(!drawn(&mut h, "phone-path-note"));
}

/// The titles of the toasts the root holds.
fn toast_titles(h: &mut Harness<'_>) -> Vec<String> {
    h.root(|root, _| {
        root.toasts()
            .iter()
            .map(|toast| toast.title.clone())
            .collect()
    })
}

#[gpui::test]
fn a_tapped_path_outside_the_sessions_repos_says_why_on_the_phone(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = older_terminal_showing(cx, &dir, &["/elsewhere/notes.txt"]);

    tap_cell(&mut h, 3, 0);
    h.cx.run_until_parked_with_frame();

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(fetches(&sent), Vec::<String>::new(), "nothing is fetched");
    assert_eq!(
        path_note(&mut h).as_deref(),
        Some("Not inside a repo or worktree of this session.")
    );
    assert!(drawn(&mut h, "phone-path-note"), "the line shows");
    assert_eq!(toast_titles(&mut h), Vec::<String>::new(), "no toast");
}

#[gpui::test]
fn a_tapped_file_the_host_fails_to_send_says_why_on_the_phone(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = terminal_showing(cx, &dir, &[NOTES]);
    tap_cell(&mut h, 3, 0);
    let mut sent = stat_answered(&mut h, NOTES, protocol::PathKind::File);
    // Fail every reading the phone fetches until it fetches no more.
    loop {
        let ids: Vec<String> = sent
            .iter()
            .filter_map(|msg| match msg {
                ClientMessage::FetchHostFile { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect();
        let Some(id) = ids.first() else { break };
        h.host(&saved_remote()).send(DaemonMessage::FileFetchError {
            id: id.clone(),
            error: "reading the file: access denied".to_owned(),
        });
        h.cx.run_until_parked_with_frame();
        sent = h.host(&saved_remote()).sent();
    }
    assert_eq!(
        path_note(&mut h).as_deref(),
        Some("reading the file: access denied")
    );
    assert!(drawn(&mut h, "phone-path-note"), "the line shows");
    assert_eq!(toast_titles(&mut h), Vec::<String>::new(), "no toast");
}

#[gpui::test]
fn a_tapped_file_already_fetching_says_so_on_the_phone(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = terminal_showing(cx, &dir, &[NOTES]);
    tap_cell(&mut h, 3, 0);
    let first = stat_answered(&mut h, NOTES, protocol::PathKind::File);
    assert_eq!(fetches(&first).len(), 1, "the first tap fetches: {first:?}");
    tap_cell(&mut h, 3, 0);
    stat_answered(&mut h, NOTES, protocol::PathKind::File);
    assert_eq!(
        path_note(&mut h).as_deref(),
        Some("Already fetching notes.txt")
    );
    assert_eq!(toast_titles(&mut h), Vec::<String>::new(), "no toast");
}

#[gpui::test]
fn a_fetched_file_leaves_no_toast_on_the_phone(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = terminal_showing(cx, &dir, &[NOTES]);
    tap_cell(&mut h, 3, 0);
    let sent = stat_answered(&mut h, NOTES, protocol::PathKind::File);
    let id = sent
        .iter()
        .find_map(|msg| match msg {
            ClientMessage::FetchFile { id, .. } | ClientMessage::FetchHostFile { id, .. } => {
                Some(id.clone())
            }
            _ => None,
        })
        .expect("the tapped file is fetched");
    h.host(&saved_remote())
        .send(DaemonMessage::FileFetchStarted {
            id: id.clone(),
            resolved_path: NOTES.to_owned(),
            size: 5,
        });
    h.cx.run_until_parked_with_frame();
    assert_eq!(
        toast_titles(&mut h),
        Vec::<String>::new(),
        "no toast as it starts"
    );
    // "text\n"
    h.host(&saved_remote()).send(DaemonMessage::FileChunk {
        id: id.clone(),
        seq: 0,
        data_b64: "dGV4dAo=".to_owned(),
    });
    h.host(&saved_remote())
        .send(DaemonMessage::FileFetchDone { id });
    h.cx.run_until_parked_with_frame();
    assert_eq!(
        toast_titles(&mut h),
        Vec::<String>::new(),
        "no toast once it is saved"
    );
}

#[gpui::test]
fn a_tap_on_a_host_too_old_for_folders_says_why_on_the_phone(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = older_terminal_showing(cx, &dir, &[REPO_ROOT]);

    tap_cell(&mut h, 3, 0);
    h.cx.run_until_parked_with_frame();

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(fetches(&sent), Vec::<String>::new(), "nothing is fetched");
    let note = format!(
        "{REMOTE} runs an older rustling-tulip that cannot send folders. Update it to fetch folders."
    );
    assert_eq!(path_note(&mut h).as_deref(), Some(note.as_str()));
    assert!(drawn(&mut h, "phone-path-note"), "the line shows");
    assert_eq!(toast_titles(&mut h), Vec::<String>::new(), "no toast");
}

#[gpui::test]
fn a_tap_on_a_non_root_folder_of_a_host_too_old_for_folders_says_why_on_the_phone(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = older_terminal_showing(cx, &dir, &["src/"]);

    tap_cell(&mut h, 1, 0);
    h.cx.run_until_parked_with_frame();

    let sent = h.host(&saved_remote()).sent();
    let (id, path) = sent
        .iter()
        .find_map(|msg| match msg {
            ClientMessage::FetchFile { id, path, .. }
            | ClientMessage::FetchHostFile { id, path } => Some((id.clone(), path.clone())),
            _ => None,
        })
        .expect("the folder is fetched as a file");
    assert!(
        path.contains("src"),
        "the tapped folder is fetched: {sent:?}"
    );
    h.host(&saved_remote()).send(DaemonMessage::FileFetchError {
        id,
        error: "C:/r1/src is a directory".to_owned(),
    });
    h.cx.run_until_parked_with_frame();

    let note = format!(
        "{REMOTE} runs an older rustling-tulip that cannot send folders. Update it to fetch folders."
    );
    assert_eq!(path_note(&mut h).as_deref(), Some(note.as_str()));
    assert!(drawn(&mut h, "phone-path-note"), "the line shows");
    assert_eq!(toast_titles(&mut h), Vec::<String>::new(), "no toast");
}

#[gpui::test]
fn a_tapped_path_whose_stat_is_out_when_the_connection_closes_says_why_on_the_phone(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = terminal_showing(cx, &dir, &[NOTES]);
    tap_cell(&mut h, 3, 0);
    let sent = h.host(&saved_remote()).sent();
    assert!(
        !stats(&sent).is_empty(),
        "the tapped path is asked about: {sent:?}"
    );
    // The host closes its connection before it says what the path names.
    let target: Target = saved_remote();
    let mut conn = Connection::for_target(target.clone());
    conn.on_connecting();
    conn.on_socket_open(8787);
    let _ = conn.on_closed("dropped".to_owned());
    h.host(&target).event(NetEvent::State(conn));
    h.cx.run_until_parked_with_frame();

    let note = format!("The connection to {REMOTE} closed.");
    assert_eq!(path_note(&mut h).as_deref(), Some(note.as_str()));
    assert!(drawn(&mut h, "phone-path-note"), "the line shows");
    assert_eq!(toast_titles(&mut h), Vec::<String>::new(), "no toast");
}

#[gpui::test]
fn a_tapped_path_whose_folder_list_is_out_when_the_connection_closes_says_why_on_the_phone(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = folders_terminal_showing(cx, &dir, &["/elsewhere/notes.txt"]);
    tap_cell(&mut h, 3, 0);
    h.cx.run_until_parked_with_frame();
    let sent = h.host(&saved_remote()).sent();
    assert!(
        sent.iter()
            .any(|msg| matches!(msg, ClientMessage::ListSessionFolders { .. })),
        "the path outside the session's folders asks for their list: {sent:?}"
    );
    // The host closes its connection before it lists the session's folders.
    let target: Target = saved_remote();
    let mut conn = Connection::for_target(target.clone());
    conn.on_connecting();
    conn.on_socket_open(8787);
    let _ = conn.on_closed("dropped".to_owned());
    h.host(&target).event(NetEvent::State(conn));
    h.cx.run_until_parked_with_frame();

    let note = format!("The connection to {REMOTE} closed.");
    assert_eq!(path_note(&mut h).as_deref(), Some(note.as_str()));
    assert!(drawn(&mut h, "phone-path-note"), "the line shows");
    assert_eq!(toast_titles(&mut h), Vec::<String>::new(), "no toast");
}

#[gpui::test]
fn a_tapped_folder_in_the_sessions_repo_opens_the_browser_and_fetches_nothing(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = terminal_showing(cx, &dir, &["src/"]);

    tap_cell(&mut h, 1, 0);
    let sent = h.host(&saved_remote()).sent();
    let asked = stats(&sent);
    assert!(!asked.is_empty(), "the folder is asked about: {sent:?}");
    answer_stat(&mut h, &asked[0].0, protocol::PathKind::Dir);
    let after = h.host(&saved_remote()).sent();

    assert_eq!(
        fetches(&after),
        Vec::<String>::new(),
        "nothing is fetched: {after:?}"
    );
    assert!(
        !after
            .iter()
            .any(|msg| wire_types(std::slice::from_ref(msg))[0].starts_with("fetch")),
        "no fetch of any kind: {after:?}"
    );
    let mut path = None;
    phone_update(&mut h, |phone, _| {
        path = phone.browser_path().map(str::to_owned);
    });
    assert_eq!(
        path,
        Some(format!("{REPO_ROOT}/src")),
        "the browser opens at the folder"
    );
}

#[gpui::test]
fn a_tap_on_a_dot_in_an_exited_agent_sessions_shell_raises_its_sheet(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = open_phone(cx, &dir);
    // "a"'s agent has ended and left its shell in the pane.
    let mut sessions = listed();
    sessions[0] = session("a")
        .label("Alpha")
        .in_repo("r1")
        .status("working")
        .program_name("pwsh")
        .build();
    h.host(&saved_remote())
        .send(DaemonMessage::Sessions { sessions });
    h.cx.run_until_parked_with_frame();
    h.click_on(&row("a"));
    assert!(
        drawn(&mut h, "phone-session-terminal"),
        "an ended agent's session opens on its Terminal page"
    );
    h.host(&saved_remote())
        .pty("a", finished_command("make", ";0").as_bytes());
    h.cx.run_until_parked_with_frame();

    h.tap_on(&format!("shell-dot-{}-0", slot_id("a")));

    assert!(drawn(&mut h, "phone-shell-sheet"), "the dot's sheet is up");
}

/// The host's session list with `a`'s program `program`: a shell's keeps the
/// pane's gutter, the agent's own takes it away.
fn listing_with(program: &str) -> Vec<SessionSnapshot> {
    let mut sessions = listed();
    sessions[0] = session("a")
        .label("Alpha")
        .in_repo("r1")
        .status("working")
        .program_name(program)
        .build();
    sessions
}

#[gpui::test]
fn the_shell_sheet_closes_when_the_agent_runs_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = open_phone(cx, &dir);
    // "a"'s agent has ended and left its shell in the pane.
    h.host(&saved_remote()).send(DaemonMessage::Sessions {
        sessions: listing_with("pwsh"),
    });
    h.cx.run_until_parked_with_frame();
    h.click_on(&row("a"));
    h.host(&saved_remote())
        .pty("a", finished_command("make", ";0").as_bytes());
    h.cx.run_until_parked_with_frame();
    h.tap_on(&format!("shell-dot-{}-0", slot_id("a")));
    assert!(drawn(&mut h, "phone-shell-sheet"), "the dot's sheet is up");

    // The agent runs again: the pane loses its gutter, and its sheet with it.
    h.host(&saved_remote()).send(DaemonMessage::Sessions {
        sessions: listing_with("claude"),
    });
    h.cx.run_until_parked_with_frame();

    assert!(
        !drawn(&mut h, "phone-shell-sheet"),
        "a running agent's pane closes the sheet"
    );
}
