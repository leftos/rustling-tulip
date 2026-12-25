//! Tab and split-pane specs: new tab, split, close, rename,
//! divider drags, detach, resize and smart placement, and the Dashboard
//! tab: the rail button, its watch, undo and menu.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use crate::support;

use rustling_tulip_native::{PopoutKey, RootView, TabBadge};

use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};
use protocol::{
    ClientMessage, DaemonMessage, MergeLayout, RearrangeLayout, SplitDirection, SplitPlace,
    TabEntry,
};
use serde_json::json;
use std::time::Duration;
use support::{Fixture, Harness, TestDir, pane, session, split, tab};

fn two_tabs() -> Fixture {
    let mut fixture = Fixture::single(session("s1").build());
    fixture.tabs.push(tab("t2", &pane("p2", None)));
    fixture
}

/// Presses `selector`, a button of the tab-close dialog. The harness reads
/// every `tab-close-*` selector as a tab's × button, so the click goes by
/// the button's drawn bounds.
fn press_tab_close(h: &mut Harness, selector: &str) {
    let bounds = h.bounds(selector);
    assert!(bounds.origin.x >= px(0.0), "{selector} is not on screen");
    h.click(bounds.center(), Modifiers::none());
}

/// Whether the tab-close dialog's panel is drawn.
fn tab_close_drawn(h: &mut Harness) -> bool {
    h.bounds("tab-close-panel").origin.x >= px(0.0)
}

#[gpui::test]
fn new_tab_button_creates_a_tab_that_becomes_active(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.sent();
    h.click_on("new-tab");
    let sent = h.sent();
    assert!(
        matches!(
            sent.as_slice(),
            [ClientMessage::CreateTab { name: None, .. }]
        ),
        "sent {sent:?}"
    );
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t2", &pane("p2", None)),
    });
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned)),
        Some("t2".to_owned())
    );
}

#[gpui::test]
fn the_tab_bar_grows_with_the_ui_text_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    let base = h.bounds("tab-bar").size.height;
    assert_eq!(base, px(38.0), "no offset: the base height");

    h.root_update(|root, _, cx| root.set_ui_text_size(3, cx));
    assert_eq!(
        h.bounds("tab-bar").size.height,
        base + px(3.0),
        "three pixels taller at +3"
    );
    let bar = h.bounds("tab-bar");
    let pill = h.bounds("new-tab");
    assert!(
        pill.top() >= bar.top() && pill.bottom() <= bar.bottom(),
        "the new-tab button stays inside the bar: {pill:?} in {bar:?}"
    );

    h.root_update(|root, _, cx| root.set_ui_text_size(-2, cx));
    assert_eq!(h.bounds("tab-bar").size.height, base - px(2.0));
}

#[gpui::test]
fn the_shown_tab_has_a_bar_along_its_top(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    let pill = h.bounds("tab-t1");
    let bar = h.bounds("tab-shown-bar-t1");
    assert_eq!(bar.top(), pill.top(), "the bar sits on the pill's top edge");
    assert_eq!(bar.size.height, px(2.0), "two pixels tall");
    assert!(
        bar.size.width >= pill.size.width - px(1.0),
        "the bar spans the pill, less its 1 px right border at most: {bar:?} vs {pill:?}"
    );
    assert!(
        h.bounds("tab-shown-bar-t2").origin.x < px(0.0),
        "the tab that is not shown draws no bar"
    );
}

#[gpui::test]
fn the_shown_tabs_bar_splits_into_its_sessions_colours(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let accented = |id: &str, colour: &str| {
        let mut s = session(id).build();
        s.appearance.accent_color = Some(colour.to_owned());
        s
    };
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s2")),
    );
    let fixture = Fixture {
        sessions: vec![accented("s1", "#fb7185"), accented("s2", "#22c55e")],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    let pill = h.bounds("tab-t1");
    let first = h.bounds("tab-shown-bar-t1-0");
    let second = h.bounds("tab-shown-bar-t1-1");
    assert_eq!(
        first.top(),
        pill.top(),
        "the first slice sits on the pill's top edge"
    );
    assert_eq!(second.top(), pill.top(), "and so does the second");
    assert_eq!(first.size.height, px(2.0), "two pixels tall");
    assert_eq!(second.size.height, px(2.0), "two pixels tall");
    assert!(
        first.left() < second.left(),
        "the slices sit side by side in pane order: {first:?} then {second:?}"
    );
    let gap = second.left() - first.right();
    assert!(
        gap >= px(1.0) && gap <= px(3.0),
        "two slices keep the stripe's 2 px gap: {gap:?}"
    );
    assert!(
        first.left() >= pill.left() && second.right() <= pill.right(),
        "the slices span the pill: {first:?} and {second:?} in {pill:?}"
    );
    assert!(
        h.bounds("tab-shown-bar-t1-2").origin.x < px(0.0),
        "two sessions draw two slices"
    );
    let colours = h.root(|root, _| root.pill_bar_colours("t1"));
    let s1 = h.root(|root, _| root.session_accent("s1"));
    let s2 = h.root(|root, _| root.session_accent("s2"));
    assert_eq!(
        colours,
        vec![
            s1.expect("s1 has its own accent"),
            s2.expect("s2 has its own accent")
        ],
        "the sessions' own accents, in pane order"
    );
    assert!(
        h.root(|root, _| root.pill_bar_colours("t2")).is_empty(),
        "a tab that is not shown draws no bar"
    );
}

#[gpui::test]
fn a_tab_with_no_session_keeps_one_slice_across_its_pill(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &pane("p1", None))],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    let pill = h.bounds("tab-t1");
    let bar = h.bounds("tab-shown-bar-t1");
    let slice = h.bounds("tab-shown-bar-t1-0");
    assert_eq!(slice.size.height, px(2.0), "two pixels tall");
    assert_eq!(slice.top(), pill.top(), "on the pill's top edge");
    assert!(
        slice.left() >= pill.left() && slice.right() <= pill.right(),
        "the one slice spans the pill: {slice:?} vs {pill:?}"
    );
    assert!(
        slice.size.width >= pill.size.width - px(1.0),
        "the bar it draws is the whole pill, less its 1 px border at most: {slice:?} vs {pill:?}"
    );
    assert_eq!(bar.size.height, px(2.0));
    assert!(
        h.bounds("tab-shown-bar-t1-1").origin.x < px(0.0),
        "a tab with no session draws one slice"
    );
    assert_eq!(
        h.root(|root, _| root.pill_bar_colours("t1")).len(),
        1,
        "the app accent alone"
    );
}

#[gpui::test]
fn split_right_sends_a_horizontal_split_and_shift_places_first(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.sent();
    let split_place = |sent: Vec<ClientMessage>| match sent.as_slice() {
        [
            ClientMessage::SplitPane {
                direction: SplitDirection::Horizontal,
                place,
                pane_id,
                ..
            },
        ] if pane_id == "p1" => Some(*place),
        _ => None,
    };

    let at = h.center("split-right-p1");
    h.click(at, Modifiers::none());
    assert_eq!(split_place(h.sent()), Some(SplitPlace::Second));
    h.click(at, Modifiers::shift());
    assert_eq!(split_place(h.sent()), Some(SplitPlace::First));
}

#[gpui::test]
fn tab_close_asks_first_and_esc_cancels_and_middle_click_closes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.answer_scrollback("s1", b"");
    let cell = h.cell_center("p1", 0, 0);
    h.click(cell, Modifiers::none());
    h.sent();
    let closes = |sent: &[ClientMessage], id: &str| {
        sent.iter()
            .filter(|m| matches!(m, ClientMessage::CloseTab { tab_id } if tab_id == id))
            .count()
    };

    h.click_on("tab-close-t1");
    assert!(h.sent().is_empty(), "the first click only asks");
    assert!(tab_close_drawn(&mut h), "the dialog asks keep or stop");
    h.keys("escape");
    assert!(!tab_close_drawn(&mut h), "Esc cancels the dialog");
    assert_eq!(closes(&h.sent(), "t1"), 0, "and closes nothing");
    h.click_on("tab-close-t1");
    press_tab_close(&mut h, "tab-close-keep");
    assert_eq!(closes(&h.sent(), "t1"), 1, "Keep running closes");

    let pill = h.center("tab-t2");
    h.cx.simulate_mouse_down(pill, MouseButton::Middle, Modifiers::none());
    h.cx.simulate_mouse_up(pill, MouseButton::Middle, Modifiers::none());
    assert_eq!(
        closes(&h.sent(), "t2"),
        1,
        "middle-click closes an empty tab"
    );
}

/// The closes and stops among `sent`, in order: `close <tab>` and
/// `stop <session>`.
fn closes_and_stops(sent: &[ClientMessage]) -> Vec<String> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::CloseTab { tab_id } => Some(format!("close {tab_id}")),
            ClientMessage::StopSession { session_id, .. } => Some(format!("stop {session_id}")),
            _ => None,
        })
        .collect()
}

fn tab_close_open(h: &mut Harness) -> bool {
    h.root(|root, _| root.tab_close_open())
}

#[gpui::test]
fn closing_a_tab_with_a_live_session_asks_keep_or_stop(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.click_on("tab-close-t1");
    assert_eq!(
        closes_and_stops(&h.sent()),
        Vec::<String>::new(),
        "it asks first"
    );
    assert!(tab_close_drawn(&mut h), "tab-close-panel is painted");
    let (title, body) = h
        .root(|root, _| root.tab_close_texts())
        .expect("the dialog is open");
    assert_eq!(title, "Close tab?");
    assert!(
        body.starts_with("This tab shows 1 session: "),
        "the body names the session: {body}"
    );
}

#[gpui::test]
fn keep_running_closes_the_tab_and_stops_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.click_on("tab-close-t1");
    press_tab_close(&mut h, "tab-close-keep");
    assert_eq!(closes_and_stops(&h.sent()), ["close t1"], "no StopSession");
    assert!(!tab_close_open(&mut h), "the dialog closes");
    let messages: Vec<String> = undo_entries(&mut h)
        .into_iter()
        .map(|(_, message)| message)
        .collect();
    assert_eq!(messages, ["Closed tab \"t1\""]);
}

#[gpui::test]
fn stop_sessions_stops_each_live_session_once_then_closes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("a").build());
    fixture.sessions.push(session("b").build());
    fixture
        .sessions
        .push(session("c").status("stopped").build());
    let grid = split(
        SplitDirection::Horizontal,
        split(
            SplitDirection::Vertical,
            pane("p1", Some("a")),
            pane("p2", Some("b")),
        ),
        split(
            SplitDirection::Vertical,
            pane("p3", Some("a")),
            pane("p4", Some("c")),
        ),
    );
    fixture.tabs[0] = tab("t1", &grid);
    fixture.tabs.push(tab("t2", &pane("p9", None)));
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();
    h.click_on("tab-close-t1");
    let (_, body) = h
        .root(|root, _| root.tab_close_texts())
        .expect("the dialog is open");
    assert_eq!(body, "This tab shows 2 sessions.");
    press_tab_close(&mut h, "tab-close-stop");
    assert_eq!(
        closes_and_stops(&h.sent()),
        ["stop a", "stop b", "close t1"],
        "a and b once each, before the close; none for the stopped c"
    );
    let messages: Vec<String> = undo_entries(&mut h)
        .into_iter()
        .map(|(_, message)| message)
        .collect();
    assert_eq!(messages, ["Closed tab \"t1\" and closed 2 sessions"]);
}

#[gpui::test]
fn undo_of_a_stop_close_brings_the_tab_back_with_its_pane_empty(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").build());
    fixture.tabs.push(tab("t2", &pane("p2", None)));
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();
    h.click_on("tab-close-t1");
    press_tab_close(&mut h, "tab-close-stop");
    assert_eq!(closes_and_stops(&h.sent()), ["stop s1", "close t1"]);

    let (id, message) = undo_entries(&mut h)
        .first()
        .cloned()
        .expect("a stop close keeps its undo, the card that draws the toast");
    assert_eq!(message, "Closed tab \"t1\" and closed 1 session");

    h.send(DaemonMessage::SessionRemoved {
        session_id: "s1".to_owned(),
    });
    h.send(DaemonMessage::TabRemoved {
        tab_id: "t1".to_owned(),
    });
    h.sent();
    h.click_on(&format!("undo-action-{id}"));
    let restored = h
        .sent()
        .into_iter()
        .find_map(|msg| match msg {
            ClientMessage::RestoreTab { tab, index } if tab.id == "t1" && index == 0 => Some(tab),
            _ => None,
        })
        .expect("the tab comes back at its index");
    assert_eq!(
        restored.grid(),
        Some(&pane("p1", None)),
        "the pane of the discarded session comes back empty"
    );

    h.send(DaemonMessage::TabUpdated { tab: restored });
    assert_eq!(
        active_tab(&mut h).as_deref(),
        Some("t1"),
        "the tab shows again"
    );
    assert!(
        h.in_model("empty-pane-shell-p1"),
        "the pane that held the session draws as empty"
    );
}

#[gpui::test]
fn stop_in_the_tab_close_dialog_discards_the_session_keeping_its_worktree(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").worktree("r1").build());
    fixture.tabs.push(tab("t2", &pane("p2", None)));
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();
    h.click_on("tab-close-t1");
    assert!(tab_close_open(&mut h), "the dialog asks keep or stop");
    press_tab_close(&mut h, "tab-close-stop");
    let ends: Vec<serde_json::Value> = h
        .sent()
        .iter()
        .filter_map(|msg| serde_json::to_value(msg).ok())
        .filter(|wire| {
            matches!(
                wire["type"].as_str(),
                Some("stop_session" | "discard_session")
            )
        })
        .collect();
    assert_eq!(
        ends,
        [
            json!({"type": "stop_session", "session_id": "s1", "cleanup": []}),
            json!({"type": "discard_session", "session_id": "s1", "cleanup": [
                {"repo_id": "r1", "remove_worktree": false, "branch": "auto"},
            ]}),
        ],
        "stopped, then discarded with its worktree kept, so it leaves the sidebar"
    );
}

#[gpui::test]
fn one_live_session_is_named_in_the_dialog(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").label("fix login").build());
    fixture.tabs.push(tab("t2", &pane("p2", None)));
    let mut h = Harness::with(cx, &dir, &fixture);
    h.click_on("tab-close-t1");
    let (_, body) = h
        .root(|root, _| root.tab_close_texts())
        .expect("the dialog is open");
    assert_eq!(body, "This tab shows 1 session: fix login.");
    let labels: Vec<String> = h
        .root(|root, _| root.tab_close_controls())
        .into_iter()
        .map(|(_, label)| label)
        .collect();
    assert_eq!(labels, ["Cancel", "Keep running", "Stop session", "✕"]);
}

#[gpui::test]
fn cancel_escape_and_the_cross_leave_the_tab_open(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    for way in ["tab-close-cancel", "escape", "tab-close-dismiss"] {
        h.sent();
        h.click_on("tab-close-t1");
        assert!(tab_close_open(&mut h), "{way}: the dialog opened");
        if way == "escape" {
            h.keys("escape");
        } else {
            press_tab_close(&mut h, way);
        }
        assert!(!tab_close_open(&mut h), "{way} closes the dialog");
        assert!(!tab_close_drawn(&mut h), "{way}: and it is off screen");
        assert_eq!(
            closes_and_stops(&h.sent()),
            Vec::<String>::new(),
            "{way} sends nothing"
        );
        assert!(
            h.root(|root, _| root.tab_ids().iter().any(|id| id == "t1")),
            "{way}: the tab stays"
        );
    }
}

#[gpui::test]
fn the_dialog_focuses_keep_running_and_tab_wraps(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.click_on("tab-close-t1");
    let focus = |h: &mut Harness| h.root(|root, _| root.tab_close_focus());
    assert_eq!(focus(&mut h).as_deref(), Some("tab-close-keep"));
    h.keys("tab");
    assert_eq!(focus(&mut h).as_deref(), Some("tab-close-stop"));
    h.keys("tab");
    assert_eq!(focus(&mut h).as_deref(), Some("tab-close-dismiss"));
    h.keys("tab");
    assert_eq!(
        focus(&mut h).as_deref(),
        Some("tab-close-cancel"),
        "Tab wraps"
    );
    h.keys("shift-tab");
    assert_eq!(
        focus(&mut h).as_deref(),
        Some("tab-close-dismiss"),
        "Shift+Tab wraps back"
    );
    h.keys("shift-tab");
    h.keys("shift-tab");
    assert_eq!(focus(&mut h).as_deref(), Some("tab-close-keep"));
    h.keys("enter");
    assert!(!tab_close_open(&mut h), "Enter presses the focused button");
    assert_eq!(closes_and_stops(&h.sent()), ["close t1"]);
}

/// Two clicks on `tab_id`'s × close it with no dialog: the first sends
/// nothing, the second the close.
fn closes_on_the_second_click(h: &mut Harness, tab_id: &str) {
    h.sent();
    h.click_on(&format!("tab-close-{tab_id}"));
    assert!(!tab_close_open(h), "no dialog");
    assert_eq!(
        closes_and_stops(&h.sent()),
        Vec::<String>::new(),
        "the first click arms"
    );
    h.click_on(&format!("tab-close-{tab_id}"));
    assert_eq!(closes_and_stops(&h.sent()), [format!("close {tab_id}")]);
}

#[gpui::test]
fn a_tab_of_empty_panes_closes_at_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = two_tabs();
    fixture.tabs.push(tab(
        "t3",
        &split(
            SplitDirection::Horizontal,
            pane("p31", None),
            pane("p32", None),
        ),
    ));
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();
    h.click_on("tab-close-t3");
    assert!(!tab_close_open(&mut h), "no dialog");
    assert_eq!(
        closes_and_stops(&h.sent()),
        ["close t3"],
        "one click closes a tab of empty panes"
    );
}

#[gpui::test]
fn a_tab_whose_sessions_are_stopped_keeps_the_two_click_close(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").status("stopped").build());
    fixture.tabs.push(tab("t2", &pane("p2", None)));
    let mut h = Harness::with(cx, &dir, &fixture);
    closes_on_the_second_click(&mut h, "t1");
}

#[gpui::test]
fn the_menu_close_and_a_middle_click_ask_too(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.right_click_on("tab-t1");
    h.click_on("tab-menu-close");
    assert!(tab_close_open(&mut h), "the menu's Close asks");
    assert!(
        h.root(|root, _| root.tab_menu().is_none()),
        "the menu gives way"
    );
    assert_eq!(closes_and_stops(&h.sent()), Vec::<String>::new());
    press_tab_close(&mut h, "tab-close-cancel");

    let pill = h.center("tab-t1");
    h.cx.simulate_mouse_down(pill, MouseButton::Middle, Modifiers::none());
    h.cx.simulate_mouse_up(pill, MouseButton::Middle, Modifiers::none());
    assert!(tab_close_open(&mut h), "a middle click asks");
    assert_eq!(closes_and_stops(&h.sent()), Vec::<String>::new());
    press_tab_close(&mut h, "tab-close-keep");
    assert_eq!(closes_and_stops(&h.sent()), ["close t1"]);
}

/// The open dialog's body; panics when it is closed.
fn tab_close_body(h: &mut Harness) -> String {
    h.root(|root, _| root.tab_close_texts())
        .expect("the dialog is open")
        .1
}

/// `id` as its host lists it once it has stopped.
fn stopped_update(id: &str) -> DaemonMessage {
    DaemonMessage::SessionUpdated {
        session: session(id).status("stopped").build(),
        request_id: None,
    }
}

#[gpui::test]
fn stop_after_a_session_ends_stops_only_the_live_ones(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").build());
    fixture.sessions.push(session("s2").build());
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s2")),
    );
    fixture.tabs[0] = tab("t1", &grid);
    fixture.tabs.push(tab("t2", &pane("p9", None)));
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();
    h.click_on("tab-close-t1");
    assert_eq!(tab_close_body(&mut h), "This tab shows 2 sessions.");

    h.send(stopped_update("s2"));
    assert!(tab_close_open(&mut h), "s1 still runs");
    assert!(
        tab_close_body(&mut h).starts_with("This tab shows 1 session: "),
        "the body follows the count"
    );
    let stop = h
        .root(|root, _| root.tab_close_controls())
        .into_iter()
        .find(|(selector, _)| selector == "tab-close-stop")
        .map(|(_, label)| label);
    assert_eq!(stop.as_deref(), Some("Stop session"));
    h.sent();
    press_tab_close(&mut h, "tab-close-stop");
    assert_eq!(closes_and_stops(&h.sent()), ["stop s1", "close t1"]);
    let messages: Vec<String> = undo_entries(&mut h)
        .into_iter()
        .map(|(_, message)| message)
        .collect();
    assert_eq!(messages, ["Closed tab \"t1\" and closed 1 session"]);
}

#[gpui::test]
fn the_dialog_closes_when_its_last_live_session_ends(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.click_on("tab-close-t1");
    assert!(tab_close_open(&mut h));
    h.send(stopped_update("s1"));
    assert!(
        !tab_close_open(&mut h),
        "no live session is left to ask about"
    );
    assert!(!tab_close_drawn(&mut h));
    assert_eq!(closes_and_stops(&h.sent()), Vec::<String>::new());
    assert!(
        h.root(|root, _| root.tab_ids().iter().any(|id| id == "t1")),
        "the tab stays"
    );
}

#[gpui::test]
fn stop_skips_a_session_whose_host_went_offline(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = support::mixed_tabs(cx, &dir);
    let remote = rustling_tulip_native::target::Target::tailnet(support::REMOTE, None);
    h.host(&remote).sent();
    h.click_on("tab-close-t1");
    assert_eq!(tab_close_body(&mut h), "This tab shows 2 sessions.");

    h.host(&remote)
        .events_together(vec![rustling_tulip_native::NetEvent::State(
            rustling_tulip_native::Connection::new(),
        )]);
    assert!(
        tab_close_body(&mut h).starts_with("This tab shows 1 session: "),
        "the offline host's session is no longer counted"
    );
    h.sent();
    press_tab_close(&mut h, "tab-close-stop");
    assert_eq!(closes_and_stops(&h.sent()), ["stop a1", "close t1"]);
    assert_eq!(
        closes_and_stops(&h.host(&remote).sent()),
        Vec::<String>::new(),
        "nothing goes to the offline host"
    );
}

#[gpui::test]
fn double_click_renames_a_tab_and_esc_or_blank_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    let pill = h.center("tab-t1");

    h.double_click(pill);
    h.cx.simulate_input("work");
    h.keys("enter");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::RenameTab { tab_id, name }] if tab_id == "t1" && name == "work"),
        "sent {sent:?}"
    );

    let renames = |sent: &[ClientMessage]| {
        sent.iter()
            .filter(|m| matches!(m, ClientMessage::RenameTab { .. }))
            .count()
    };
    h.double_click(pill);
    assert_eq!(
        h.root(|root, _| root.renaming_tab().map(str::to_owned)),
        Some("t1".to_owned())
    );
    h.cx.simulate_input("zzz");
    h.keys("escape");
    assert_eq!(
        h.root(|root, _| root.renaming_tab().map(str::to_owned)),
        None,
        "Esc closes the editor"
    );
    h.keys("enter");
    assert_eq!(
        renames(&h.sent()),
        0,
        "Esc cancels: a later Enter renames nothing"
    );

    h.double_click(pill);
    h.keys("backspace enter");
    assert!(h.sent().is_empty(), "a blank name is not sent");
}

#[gpui::test]
fn dragging_a_split_divider_sends_one_ratio_on_release(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        split(SplitDirection::Vertical, pane("p2", None), pane("p3", None)),
    );
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();

    let from = h.center("divider-t1-[1]");
    h.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for dy in [20.0, 40.0, 60.0] {
        let to = point(from.x, from.y + px(dy));
        h.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    }
    assert!(h.sent().is_empty(), "nothing while dragging");
    h.cx.simulate_mouse_up(
        point(from.x, from.y + px(60.0)),
        MouseButton::Left,
        Modifiers::none(),
    );

    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::SetPaneRatio { tab_id, split_path, ratio }]
            if tab_id == "t1" && split_path == &[1] && *ratio > 0.5),
        "sent {sent:?}"
    );
}

/// A press that never moves is a click on the handle, not a resize: sending a
/// ratio for it would clear the tab's untouched layout for nothing.
#[gpui::test]
fn a_divider_click_or_a_one_pixel_jitter_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        split(SplitDirection::Vertical, pane("p2", None), pane("p3", None)),
    );
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();

    let at = h.center("divider-t1-[1]");
    h.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    h.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    assert!(h.sent().is_empty(), "a click on a divider resizes nothing");

    h.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    let jitter = point(at.x, at.y + px(1.0));
    h.cx.simulate_mouse_move(jitter, MouseButton::Left, Modifiers::none());
    h.cx.simulate_mouse_up(jitter, MouseButton::Left, Modifiers::none());
    assert!(h.sent().is_empty(), "a 1 px jitter is a click, not a drag");
}

/// A tab update that rebuilds the tree renumbers its splits: `split_path` may
/// still lead to a split, but not the one the press grabbed. The drag must end
/// so no ratio lands on the wrong split.
#[gpui::test]
fn a_tab_update_that_rebuilds_the_tree_cancels_the_divider_drag(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        split(SplitDirection::Vertical, pane("p2", None), pane("p3", None)),
    );
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();

    let from = h.center("divider-t1-[1]");
    h.cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    h.send(DaemonMessage::TabUpdated {
        tab: tab(
            "t1",
            &split(
                SplitDirection::Horizontal,
                pane("p1", Some("s1")),
                split(
                    SplitDirection::Horizontal,
                    pane("p2", None),
                    pane("p3", None),
                ),
            ),
        ),
    });
    h.sent();

    let to = point(from.x, from.y + px(60.0));
    h.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    h.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    assert!(
        h.sent().is_empty(),
        "the drag was dropped, so no ratio lands on the rebuilt tree's split"
    );
}

#[gpui::test]
fn same_session_in_two_panes_detaches_only_with_the_last(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s1")),
    );
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();
    let detaches = |sent: &[ClientMessage]| {
        sent.iter()
            .filter(|m| matches!(m, ClientMessage::Detach { session_id } if session_id == "s1"))
            .count()
    };

    h.send(DaemonMessage::TabUpdated {
        tab: tab("t1", &pane("p1", Some("s1"))),
    });
    assert_eq!(detaches(&h.sent()), 0, "p1 still shows s1");
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t1", &pane("p1", None)),
    });
    assert_eq!(detaches(&h.sent()), 1);
}

#[gpui::test]
fn pane_in_an_inactive_tab_resizes_only_once_shown(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", Some("s2"))),
        ],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    let resizes = |sent: &[ClientMessage], id: &str| {
        sent.iter()
            .filter(|m| matches!(m, ClientMessage::Resize { session_id, .. } if session_id == id))
            .count()
    };
    let sent = h.sent();
    assert!(
        resizes(&sent, "s1") >= 1,
        "the active tab's pane sizes its PTY"
    );
    assert_eq!(resizes(&sent, "s2"), 0, "the hidden pane does not");

    h.click_on("tab-t2");
    assert_eq!(resizes(&h.sent(), "s2"), 1, "shown, it sends its size once");
}

#[gpui::test]
fn sidebar_click_on_an_unbound_session_fills_the_empty_pane(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &pane("p1", None))],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();
    h.click_on("leaf-s1");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::ReplacePaneSession { tab_id, pane_id, session_id, host: None, .. }]
            if tab_id == "t1" && pane_id == "p1" && session_id.as_deref() == Some("s1")),
        "sent {sent:?}"
    );
}

/// Tabs `t1`–`t3`; `t1` holds `s1` and the others an empty pane.
fn three_tabs() -> Fixture {
    let mut fixture = two_tabs();
    fixture.tabs.push(tab("t3", &pane("p3", None)));
    fixture
}

/// [`three_tabs`] with `s1` stopped, so no tab shows a live session and
/// Close other tabs keeps its two-click confirm.
fn three_quiet_tabs() -> Fixture {
    let mut fixture = three_tabs();
    fixture.sessions[0] = session("s1").status("stopped").build();
    fixture
}

/// Tab `t1` with a pane for each of `sessions`, side by side.
fn grid_of(sessions: &[&str]) -> Fixture {
    let mut panes = sessions
        .iter()
        .enumerate()
        .map(|(i, s)| pane(&format!("p{}", i + 1), Some(s)));
    let first = panes.next().expect("a session at least");
    let grid = panes.fold(first, |grid, next| {
        split(SplitDirection::Horizontal, grid, next)
    });
    Fixture {
        sessions: sessions.iter().map(|s| session(s).build()).collect(),
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    }
}

fn diff_tab(id: &str) -> TabEntry {
    serde_json::from_value(json!({
        "id": id,
        "name": "a.rs",
        "content": { "kind": "diff", "repo_id": "r1", "path": "a.rs", "against": null },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("diff tab fixture")
}

fn ctrl_click(h: &mut Harness, selector: &str) {
    let at = h.center(selector);
    h.click(at, Modifiers::control());
}

fn selected(h: &mut Harness) -> Vec<String> {
    h.root(|root, _| root.selected_tabs())
}

fn menu_text(h: &mut Harness) -> Vec<String> {
    h.root(|root, _| root.tab_menu_text())
}

/// Sets the tab and badge count to `mode` (`busy` or `idle`) in Settings,
/// then closes Settings.
fn count_mode(h: &mut Harness, mode: &str) {
    h.keys("ctrl-,");
    h.click_on("settings-tab-app-title");
    h.click_on(&format!("settings-count-{mode}"));
    h.click_on("settings-apply");
    h.keys("escape");
}

/// Tab `t1` holds the working `s1` and the idle `s2`, `t2` an empty pane,
/// and `t3` the idle `s3`.
fn counted_tabs() -> Fixture {
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s2")),
    );
    Fixture {
        sessions: vec![
            session("s1").status("working").build(),
            session("s2").build(),
            session("s3").build(),
        ],
        tabs: vec![
            tab("t1", &grid),
            tab("t2", &pane("p3", None)),
            tab("t3", &pane("p4", Some("s3"))),
        ],
        ..Fixture::default()
    }
}

#[gpui::test]
fn a_tab_pill_shows_how_many_sessions_need_you(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        split(
            SplitDirection::Vertical,
            pane("p2", Some("s2")),
            pane("p3", Some("s3")),
        ),
    );
    let fixture = Fixture {
        sessions: vec![
            session("s1").status("awaiting_input").build(),
            session("s2").status("awaiting_input").build(),
            session("s3").status("working").build(),
        ],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);

    assert_eq!(
        h.root(|root, _| root.tab_badge("t1")),
        Some(TabBadge::NeedsYou(2)),
        "the default mode counts the sessions waiting on you"
    );
    assert!(h.bounds("tab-badge-t1").origin.x >= px(0.0), "drawn");
    assert!(
        h.bounds("tab-badge-glyph-t1-working").origin.x < px(0.0),
        "no working glyph in the Needs you pill"
    );

    h.send(DaemonMessage::SessionUpdated {
        session: session("s2").build(),
        request_id: None,
    });
    assert_eq!(
        h.root(|root, _| root.tab_badge("t1")),
        Some(TabBadge::NeedsYou(1)),
        "an answered session leaves the count"
    );
}

#[gpui::test]
fn a_tab_with_no_session_needing_you_shows_no_badge(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &counted_tabs());

    for id in ["t1", "t2", "t3"] {
        assert_eq!(h.root(|root, _| root.tab_badge(id)), None, "{id}");
        assert!(
            h.bounds(&format!("tab-badge-{id}")).origin.x < px(0.0),
            "{id} draws no pill"
        );
    }
}

#[gpui::test]
fn the_idle_mode_shows_idle_over_total(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &counted_tabs());
    count_mode(&mut h, "idle");

    assert_eq!(
        h.root(|root, _| root.tab_badge("t1")),
        Some(TabBadge::Idle { idle: 1, total: 2 })
    );
    assert!(h.bounds("tab-badge-t1").origin.x >= px(0.0), "drawn");
    assert!(
        h.bounds("tab-badge-glyph-t1-working").origin.x < px(0.0),
        "no glyph in the idle pill"
    );
    assert_eq!(
        h.root(|root, _| root.tab_badge("t3")),
        Some(TabBadge::Idle { idle: 1, total: 1 })
    );
    assert_eq!(h.root(|root, _| root.tab_badge("t2")), None, "no session");
    assert!(h.bounds("tab-badge-t2").origin.x < px(0.0), "not drawn");
}

#[gpui::test]
fn the_busy_mode_brings_back_busy_over_total(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &counted_tabs());
    count_mode(&mut h, "busy");

    assert_eq!(
        h.root(|root, _| root.tab_badge("t1")),
        Some(TabBadge::Busy { busy: 1, total: 2 })
    );
    assert!(h.bounds("tab-badge-t1").origin.x >= px(0.0), "drawn");
    let pill = h.bounds("tab-badge-t1");
    let glyph = h.bounds("tab-badge-glyph-t1-working");
    assert!(
        pill.contains(&glyph.center()),
        "the working glyph leads the pill"
    );
    assert_eq!(glyph.size.width, px(9.0), "the pill's 9 px glyph");

    assert_eq!(
        h.root(|root, _| root.tab_badge("t3")),
        Some(TabBadge::Busy { busy: 0, total: 1 })
    );
    assert!(h.bounds("tab-badge-t3").origin.x >= px(0.0), "0/1 is drawn");
    assert!(
        h.bounds("tab-badge-glyph-t3-working").origin.x < px(0.0),
        "no glyph at zero"
    );

    assert_eq!(h.root(|root, _| root.tab_badge("t2")), None, "no session");
    assert!(h.bounds("tab-badge-t2").origin.x < px(0.0), "not drawn");

    h.send(DaemonMessage::TabUpdated {
        tab: diff_tab("t2"),
    });
    assert_eq!(h.root(|root, _| root.tab_badge("t2")), None, "a diff tab");
}

#[gpui::test]
fn ctrl_and_shift_click_select_without_activating(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &three_tabs());
    let active = |h: &mut Harness| h.root(|root, _| root.active_tab_id().map(str::to_owned));
    assert_eq!(active(&mut h).as_deref(), Some("t1"));

    ctrl_click(&mut h, "tab-t2");
    assert_eq!(selected(&mut h), ["t2"]);
    assert_eq!(
        active(&mut h).as_deref(),
        Some("t1"),
        "Ctrl+click only selects"
    );

    let at = h.center("tab-t3");
    h.click(at, Modifiers::shift());
    assert_eq!(
        selected(&mut h),
        ["t2", "t3"],
        "Shift ranges from the anchor"
    );
    assert_eq!(active(&mut h).as_deref(), Some("t1"));

    h.click_on("tab-t3");
    assert!(selected(&mut h).is_empty(), "a plain click clears it");
    assert_eq!(active(&mut h).as_deref(), Some("t3"));
}

#[gpui::test]
fn menu_rename_starts_inline_rename(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.right_click_on("tab-t2");
    h.click_on("tab-menu-rename");
    assert!(!h.in_model("tab-menu"), "the menu closes");
    assert_eq!(
        h.root(|root, _| root.renaming_tab().map(str::to_owned)),
        Some("t2".to_owned())
    );
    h.cx.simulate_input("x");
    h.keys("enter");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::RenameTab { tab_id, name }] if tab_id == "t2" && name == "x"),
        "sent {sent:?}"
    );
}

/// Tab `t1`, named `Tab` as the daemon names a tab nobody named, holding
/// a session of `repo-a` and one of `repo-b`.
fn unnamed_tab_of_two_repos() -> Fixture {
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s2")),
    );
    let mut unnamed = tab("t1", &grid);
    "Tab".clone_into(&mut unnamed.name);
    Fixture {
        sessions: vec![
            session("s1").in_repo("repo-a").build(),
            session("s2").in_repo("repo-b").build(),
        ],
        tabs: vec![unnamed],
        ..Fixture::default()
    }
}

/// Tabs `t1` and `t2`, both named `Tab`, each holding one session of
/// repo `tc3d`: the first on branch `feat-a` under the daemon's label
/// `tc3d: feat-a`, the second named `fix-login` by the user.
fn two_unnamed_tabs_of_one_repo() -> Fixture {
    let mut first = tab("t1", &pane("p1", Some("s1")));
    "Tab".clone_into(&mut first.name);
    let mut second = tab("t2", &pane("p2", Some("s2")));
    "Tab".clone_into(&mut second.name);
    Fixture {
        sessions: vec![
            session("s1")
                .members(&[("tc3d", "feat-a", "C:/wt/a")])
                .label("tc3d: feat-a")
                .build(),
            session("s2")
                .in_repo("tc3d")
                .user_label("fix-login")
                .build(),
        ],
        tabs: vec![first, second],
        ..Fixture::default()
    }
}

#[gpui::test]
fn unnamed_tabs_of_one_repo_are_told_apart_by_their_sessions(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_unnamed_tabs_of_one_repo());
    assert_eq!(
        h.root(|root, _| root.tab_pill_label("t1")).as_deref(),
        Some("tc3d · feat-a"),
        "the first reads its branch, its label being the repo name"
    );
    assert_eq!(
        h.root(|root, _| root.tab_pill_label("t2")).as_deref(),
        Some("tc3d · fix-login"),
        "the second reads its session's user label"
    );
}

#[gpui::test]
fn an_unnamed_tab_shows_its_sessions_repo_names(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &unnamed_tab_of_two_repos());
    assert_eq!(
        h.root(|root, _| root.tab_pill_label("t1")).as_deref(),
        Some("repo-a, repo-b")
    );
}

#[gpui::test]
fn a_renamed_tab_keeps_its_name(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &unnamed_tab_of_two_repos());
    h.sent();
    let pill = h.center("tab-t1");

    h.double_click(pill);
    h.keys("enter");
    let renames = |sent: &[ClientMessage]| {
        sent.iter()
            .filter(|m| matches!(m, ClientMessage::RenameTab { .. }))
            .count()
    };
    assert_eq!(
        renames(&h.sent()),
        0,
        "the box starts from the shown name, so Enter on it renames nothing"
    );

    h.double_click(pill);
    h.cx.simulate_input("work");
    h.keys("enter");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::RenameTab { tab_id, name }] if tab_id == "t1" && name == "work"),
        "sent {sent:?}"
    );
    let mut renamed = unnamed_tab_of_two_repos().tabs.remove(0);
    "work".clone_into(&mut renamed.name);
    h.send(DaemonMessage::TabUpdated { tab: renamed });
    assert_eq!(
        h.root(|root, _| root.tab_pill_label("t1")).as_deref(),
        Some("work")
    );
}

#[gpui::test]
fn a_popped_out_unnamed_tab_titles_its_window_with_the_shown_name(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &unnamed_tab_of_two_repos());
    let key = PopoutKey::Tab {
        tab_id: "t1".to_owned(),
    };
    h.root_update(move |root, window, cx| root.open_popout(key, window, cx));
    let popout = h.popout_window();
    assert_eq!(popout.window_title().as_deref(), Some("repo-a, repo-b"));

    h.send(DaemonMessage::SessionRemoved {
        session_id: "s2".to_owned(),
    });
    popout.run_until_parked_with_frame();
    assert_eq!(
        popout.window_title().as_deref(),
        Some("repo-a"),
        "the title follows the shown name when a session goes"
    );
}

#[gpui::test]
fn renaming_while_the_shown_name_changes_stores_nothing_unchanged(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = unnamed_tab_of_two_repos();
    fixture.sessions[1] = session("s2").in_repo("repo-c").build();
    let mut h = Harness::with(cx, &dir, &fixture);
    assert_eq!(
        h.root(|root, _| root.tab_pill_label("t1")).as_deref(),
        Some("repo-a, repo-c")
    );
    h.sent();

    let pill = h.center("tab-t1");
    h.double_click(pill);
    h.send(DaemonMessage::SessionRemoved {
        session_id: "s2".to_owned(),
    });
    assert_eq!(
        h.root(|root, _| root.tab_pill_label("t1")).as_deref(),
        Some("repo-a"),
        "the shown name changed while the box is open"
    );
    h.keys("enter");
    let sent = h.sent();
    assert!(
        !sent
            .iter()
            .any(|m| matches!(m, ClientMessage::RenameTab { .. })),
        "an untouched box stores nothing: sent {sent:?}"
    );
}

fn rearranged(sent: &[ClientMessage]) -> Vec<RearrangeLayout> {
    sent.iter()
        .filter_map(|m| match m {
            ClientMessage::RearrangeTab { tab_id, layout } if tab_id == "t1" => Some(*layout),
            _ => None,
        })
        .collect()
}

/// The pane area's shape the single automatic `RearrangeTab` in `sent`
/// carried.
fn auto_aspect(sent: &[ClientMessage]) -> f32 {
    match rearranged(sent).as_slice() {
        [RearrangeLayout::Grid { cols: 0, aspect }] => *aspect,
        _ => None,
    }
    .expect("one automatic grid carrying the pane area's shape")
}

#[gpui::test]
fn menu_rearrange_sends_rearrange_tab_with_aspect_cols(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &grid_of(&["s1", "s2"]));
    h.sent();

    h.right_click_on("tab-t1");
    assert!(
        !h.in_model("tab-menu-grid"),
        "two panes have no shape to pick"
    );
    h.click_on("tab-menu-grid-auto");
    let wide = auto_aspect(&h.sent());
    assert!(!h.in_model("tab-menu"), "the menu closes");

    h.cx.simulate_resize(size(px(420.0), px(1400.0)));
    h.cx.run_until_parked_with_frame();
    h.right_click_on("tab-t1");
    h.click_on("tab-menu-grid-auto");
    let tall = auto_aspect(&h.sent());
    assert!(
        (tall - wide).abs() >= 0.01,
        "a tall area carries its own shape: {wide} wide, {tall} tall"
    );

    h.right_click_on("tab-t1");
    h.click_on("tab-menu-side-by-side");
    h.right_click_on("tab-t1");
    h.click_on("tab-menu-stacked");
    assert_eq!(
        rearranged(&h.sent()),
        [RearrangeLayout::Horizontal, RearrangeLayout::Vertical]
    );
}

#[gpui::test]
fn auto_grid_resends_follow_the_aspect_a_tab_was_picked_at(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = grid_of(&["s1", "s2"]);
    let grid = fixture.tabs[0].grid().expect("a grid tab").clone();
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();

    // The menu's Auto row names no count and carries the area's shape.
    h.right_click_on("tab-t1");
    h.click_on("tab-menu-grid-auto");
    let wide = auto_aspect(&h.sent());

    // The daemon echoes the pick with the aspect it was given: the same shape
    // has nothing left to re-send.
    let mut picked = tab("t1", &grid);
    picked.picked_layout = Some(RearrangeLayout::Grid {
        cols: 0,
        aspect: Some(wide),
    });
    h.send(DaemonMessage::TabUpdated { tab: picked });
    assert_eq!(
        h.root_update(|root, _window, _cx| root.auto_grid_resends_at(wide)),
        0,
        "the stored aspect is the one asked for"
    );
    assert!(rearranged(&h.sent()).is_empty(), "so nothing is sent");

    // A pane area of another shape re-picks the automatic tab once, carrying
    // that shape.
    assert_eq!(
        h.root_update(|root, _window, _cx| root.auto_grid_resends_at(0.5)),
        1,
        "a moved aspect re-picks the automatic tab once"
    );
    let tall = auto_aspect(&h.sent());
    assert!(
        (tall - 0.5).abs() < f32::EPSILON,
        "with the shape it was asked for: {wide} was, {tall} is"
    );

    // A fixed count is the user's: a resize never touches it.
    let mut fixed = tab("t1", &grid);
    fixed.picked_layout = Some(RearrangeLayout::Grid {
        cols: 2,
        aspect: None,
    });
    h.send(DaemonMessage::TabUpdated { tab: fixed });
    assert_eq!(
        h.root_update(|root, _window, _cx| root.auto_grid_resends_at(0.5)),
        0,
        "a fixed grid is not automatic"
    );
    assert!(rearranged(&h.sent()).is_empty(), "so it sends nothing");
}

#[gpui::test]
fn schedule_auto_grid_resend_waits_out_the_debounce(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = grid_of(&["s1", "s2"]);
    let grid = fixture.tabs[0].grid().expect("a grid tab").clone();
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();

    // The menu's Auto row makes `t1` automatic; the daemon then says it was
    // picked at a shape the harness's pane area does not have, and `t2` is
    // pinned to a fixed count.
    h.right_click_on("tab-t1");
    h.click_on("tab-menu-grid-auto");
    let mut automatic = tab("t1", &grid);
    automatic.picked_layout = Some(RearrangeLayout::Grid {
        cols: 0,
        aspect: Some(0.5),
    });
    let mut pinned = tab("t2", &grid);
    pinned.picked_layout = Some(RearrangeLayout::Grid {
        cols: 2,
        aspect: None,
    });
    h.send(DaemonMessage::Tabs {
        tabs: vec![automatic, pinned],
    });
    h.sent();

    h.root_update(RootView::schedule_auto_grid_resend);
    h.advance(Duration::from_millis(249));
    assert!(
        rearranged(&h.sent()).is_empty(),
        "the debounce has not passed"
    );

    h.advance(Duration::from_millis(1));
    let sent = h.sent();
    let aspect = auto_aspect(&sent);
    assert!(
        (aspect - 0.5).abs() >= 0.01,
        "the re-pick carries the pane area's measured shape, not the stored 0.5"
    );
    assert!(
        !sent
            .iter()
            .any(|m| matches!(m, ClientMessage::RearrangeTab { tab_id, .. } if tab_id == "t2")),
        "a fixed grid is never re-sent: {sent:?}"
    );
}

#[gpui::test]
fn menu_grid_shape_sends_its_cols(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &grid_of(&["s1", "s2", "s3", "s4"]));
    h.sent();

    h.right_click_on("tab-t1");
    h.click_on("tab-menu-grid");
    assert!(h.in_model("tab-menu"), "the submenu keeps the menu open");
    assert!(
        !h.in_model("tab-menu-rename"),
        "its rows replace the menu's"
    );
    assert!(
        menu_text(&mut h).contains(&"Auto".to_owned()),
        "rows {:?}",
        menu_text(&mut h)
    );
    h.click_on("tab-menu-grid-back");
    assert!(h.in_model("tab-menu-rename"), "Back restores the rows");
    h.click_on("tab-menu-grid");
    h.click_on("tab-menu-grid-3");
    assert_eq!(
        rearranged(&h.sent()),
        [RearrangeLayout::Grid {
            cols: 3,
            aspect: None
        }]
    );
    assert!(!h.in_model("tab-menu"));
}

#[gpui::test]
fn menu_hides_rearrange_under_two_panes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", None),
    );
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.right_click_on("tab-t1");
    let rows = h.root(|root, _| root.tab_menu_rows());
    assert_eq!(
        rows,
        [
            "tab-menu-rename",
            "tab-menu-popout",
            "tab-menu-increase",
            "tab-menu-decrease",
            "tab-menu-reset",
            "tab-menu-close",
        ],
        "one bound pane: no rearrange rows, and one tab: no Close other tabs"
    );
    assert!(!menu_text(&mut h).contains(&"Rearrange panes".to_owned()));
}

#[gpui::test]
fn an_inactive_tabs_menu_offers_no_rearrange_rows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = grid_of(&["s1", "s2"]);
    fixture.tabs.push(tab(
        "t2",
        &split(
            SplitDirection::Horizontal,
            pane("p3", Some("s3")),
            pane("p4", Some("s4")),
        ),
    ));
    fixture.sessions.push(session("s3").build());
    fixture.sessions.push(session("s4").build());
    let mut h = Harness::with(cx, &dir, &fixture);
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned)),
        Some("t1".to_owned()),
        "the first tab is active"
    );

    h.right_click_on("tab-t2");
    let rows = h.root(|root, _| root.tab_menu_rows());
    assert!(
        !rows.contains(&"tab-menu-grid-auto".to_owned()),
        "an inactive tab's menu offers no rearrange rows: {rows:?}"
    );
    assert!(
        !menu_text(&mut h).contains(&"Rearrange panes".to_owned()),
        "and no rearrange label"
    );

    h.keys("escape");
    assert_eq!(
        h.root(|root, _| root.tab_menu().map(str::to_owned)),
        None,
        "Esc closes the menu"
    );
    h.right_click_on("tab-t1");
    let rows = h.root(|root, _| root.tab_menu_rows());
    assert!(
        rows.contains(&"tab-menu-grid-auto".to_owned()),
        "the active tab's menu offers them: {rows:?}"
    );
}

#[gpui::test]
fn a_popped_out_tabs_menu_keeps_its_rearrange_rows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = grid_of(&["s1", "s2"]);
    fixture.tabs.push(tab(
        "t2",
        &split(
            SplitDirection::Horizontal,
            pane("p3", Some("s3")),
            pane("p4", Some("s4")),
        ),
    ));
    fixture.sessions.push(session("s3").build());
    fixture.sessions.push(session("s4").build());
    let mut h = Harness::with(cx, &dir, &fixture);

    h.right_click_on("tab-t2");
    h.click_on("tab-menu-popout");
    assert_eq!(h.window_count(), 2, "the tab has a window of its own");
    assert_eq!(
        h.root(|root, _| root.tab_menu().map(str::to_owned)),
        None,
        "the menu closed"
    );

    h.right_click_on("tab-t2");
    let rows = h.root(|root, _| root.tab_menu_rows());
    assert!(
        rows.contains(&"tab-menu-grid-auto".to_owned()),
        "a popped-out tab's panes are on screen, so its menu keeps the rearrange rows: {rows:?}"
    );
}

#[gpui::test]
fn close_others_arms_then_sends_close_for_each_other(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &three_quiet_tabs());
    h.sent();
    h.right_click_on("tab-t2");
    assert!(menu_text(&mut h).contains(&"Close other tabs".to_owned()));

    h.click_on("tab-menu-close-others");
    assert!(h.sent().is_empty(), "the first press only arms");
    assert!(h.in_model("tab-menu"), "and keeps the menu open");
    assert!(
        menu_text(&mut h).contains(&"Confirm closing 2 other tabs".to_owned()),
        "rows {:?}",
        menu_text(&mut h)
    );

    h.click_on("tab-menu-close-others");
    let closed: Vec<String> = h
        .sent()
        .into_iter()
        .filter_map(|m| match m {
            ClientMessage::CloseTab { tab_id } => Some(tab_id),
            _ => None,
        })
        .collect();
    assert_eq!(closed, ["t1", "t3"]);
    assert!(!h.in_model("tab-menu"));
}

#[gpui::test]
fn close_others_with_live_sessions_asks_keep_or_stop(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &three_tabs());
    h.sent();
    h.right_click_on("tab-t2");
    h.click_on("tab-menu-close-others");
    assert_eq!(
        closes_and_stops(&h.sent()),
        Vec::<String>::new(),
        "it asks first"
    );
    assert!(tab_close_drawn(&mut h), "tab-close-panel is painted");
    assert!(!h.in_model("tab-menu"), "the menu gives way");
    let (title, body) = h
        .root(|root, _| root.tab_close_texts())
        .expect("the dialog is open");
    assert_eq!(title, "Close other tabs?");
    assert!(
        body.starts_with("The other tabs show 1 session: "),
        "t1's s1 is counted: {body}"
    );
}

#[gpui::test]
fn close_others_keep_running_closes_them_and_stops_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &three_tabs());
    h.sent();
    h.right_click_on("tab-t2");
    h.click_on("tab-menu-close-others");
    press_tab_close(&mut h, "tab-close-keep");
    assert_eq!(closes_and_stops(&h.sent()), ["close t1", "close t3"]);
    assert!(!tab_close_open(&mut h));
    assert!(undo_entries(&mut h).is_empty(), "no undo, as before");
}

#[gpui::test]
fn close_others_stop_stops_each_live_session_once_then_closes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("x").build());
    fixture.sessions.push(session("a").build());
    fixture.sessions.push(session("b").build());
    fixture
        .sessions
        .push(session("c").status("stopped").build());
    let two = |first: (&str, &str), second: (&str, &str)| {
        split(
            SplitDirection::Horizontal,
            pane(first.0, Some(first.1)),
            pane(second.0, Some(second.1)),
        )
    };
    fixture.tabs.push(tab("t2", &two(("p2", "a"), ("p3", "b"))));
    fixture.tabs.push(tab("t3", &two(("p4", "a"), ("p5", "c"))));
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();
    h.right_click_on("tab-t1");
    h.click_on("tab-menu-close-others");
    let (_, body) = h
        .root(|root, _| root.tab_close_texts())
        .expect("the dialog is open");
    assert_eq!(body, "The other tabs show 2 sessions.");
    press_tab_close(&mut h, "tab-close-stop");
    assert_eq!(
        closes_and_stops(&h.sent()),
        ["stop a", "stop b", "close t2", "close t3"],
        "a once though two tabs show it; not x, which only t1 shows; not the stopped c"
    );
    assert!(undo_entries(&mut h).is_empty(), "no undo, as before");
}

#[gpui::test]
fn close_others_without_live_sessions_keeps_the_two_click_confirm(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &three_tabs());
    h.sent();
    h.right_click_on("tab-t1");
    h.click_on("tab-menu-close-others");
    assert!(!tab_close_open(&mut h), "t2 and t3 show no session");
    assert!(h.sent().is_empty(), "the first press only arms");
    assert!(menu_text(&mut h).contains(&"Confirm closing 2 other tabs".to_owned()));
    h.click_on("tab-menu-close-others");
    assert_eq!(closes_and_stops(&h.sent()), ["close t2", "close t3"]);
}

#[gpui::test]
fn merge_selected_sends_merge_tabs_in_strip_order_and_activates_new_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &three_tabs());
    h.sent();
    ctrl_click(&mut h, "tab-t3");
    ctrl_click(&mut h, "tab-t1");

    h.right_click_on("tab-t2");
    assert!(
        !h.in_model("tab-menu-merge-vertical"),
        "t2 is not selected, so its menu has no merge"
    );
    h.keys("escape");

    h.right_click_on("tab-t3");
    assert!(menu_text(&mut h).contains(&"Merge 2 selected into new tab".to_owned()));
    h.click_on("tab-menu-merge-vertical");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::MergeTabs { tab_ids, name: None, layout: MergeLayout::TileVertical, .. }]
            if tab_ids == &["t1".to_owned(), "t3".to_owned()]),
        "sent {sent:?}"
    );
    assert!(selected(&mut h).is_empty(), "the selection clears");
    assert!(!h.in_model("tab-menu"));

    for id in ["t1", "t3"] {
        h.send(DaemonMessage::TabRemoved {
            tab_id: id.to_owned(),
        });
    }
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t4", &pane("p4", None)),
    });
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned)),
        Some("t4".to_owned())
    );
}

/// The `request_id` of the tab-layout request among `sent` that asks for a
/// new tab.
fn create_request_id(sent: &[ClientMessage]) -> String {
    sent.iter()
        .find_map(|m| match m {
            ClientMessage::CreateTab {
                request_id: Some(id),
                ..
            }
            | ClientMessage::MergeTabs {
                request_id: Some(id),
                ..
            }
            | ClientMessage::ExtractToNewTab {
                request_id: Some(id),
                ..
            } => Some(id.clone()),
            _ => None,
        })
        .expect("a new-tab request carrying a request_id was sent")
}

/// The daemon refuses request `id`.
fn refuse(h: &mut Harness, id: String) {
    h.send(DaemonMessage::Error {
        message: "refused".to_owned(),
        request_id: Some(id),
        code: None,
    });
}

fn active_tab(h: &mut Harness) -> Option<String> {
    h.root(|root, _| root.active_tab_id().map(str::to_owned))
}

/// Another client's tab arrives.
fn foreign_tab_arrives(h: &mut Harness) {
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t9", &pane("p9", None)),
    });
}

#[gpui::test]
fn a_rejected_new_tab_leaves_the_next_arrival_inactive(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.sent();
    let before = active_tab(&mut h);
    h.click_on("new-tab");
    let id = create_request_id(&h.sent());
    refuse(&mut h, id);
    foreign_tab_arrives(&mut h);
    assert_eq!(active_tab(&mut h), before, "the refused create is disarmed");
}

#[gpui::test]
fn a_rejected_merge_leaves_the_next_arrival_inactive(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &three_tabs());
    h.sent();
    ctrl_click(&mut h, "tab-t3");
    ctrl_click(&mut h, "tab-t1");
    h.right_click_on("tab-t3");
    h.click_on("tab-menu-merge-vertical");
    let id = create_request_id(&h.sent());
    let before = active_tab(&mut h);
    refuse(&mut h, id);
    foreign_tab_arrives(&mut h);
    assert_eq!(active_tab(&mut h), before, "the refused merge is disarmed");
}

#[gpui::test]
fn an_accepted_create_still_activates(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.sent();
    h.click_on("new-tab");
    let refused = create_request_id(&h.sent());
    h.click_on("new-tab");
    let accepted = create_request_id(&h.sent());
    assert_ne!(refused, accepted, "each create has its own id");
    refuse(&mut h, refused);
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t2", &pane("p2", None)),
    });
    assert_eq!(
        active_tab(&mut h).as_deref(),
        Some("t2"),
        "the accepted create still shows its tab"
    );
}

#[gpui::test]
fn a_rejected_pane_menu_new_tab_disarms(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab(
            "t1",
            &split(
                SplitDirection::Horizontal,
                pane("p1", Some("s1")),
                pane("p2", None),
            ),
        )],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();
    let before = active_tab(&mut h);
    h.right_click_on("empty-pane-shell-p2");
    h.click_on("empty-pane-menu-move");
    h.click_on("empty-pane-move-new");
    let id = create_request_id(&h.sent());
    refuse(&mut h, id);
    foreign_tab_arrives(&mut h);
    assert_eq!(
        active_tab(&mut h),
        before,
        "the refused extract is disarmed"
    );
}

#[gpui::test]
fn merge_disabled_when_a_diff_tab_is_selected(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").build());
    fixture.tabs.push(diff_tab("d1"));
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();
    ctrl_click(&mut h, "tab-t1");
    ctrl_click(&mut h, "tab-d1");

    h.right_click_on("tab-t1");
    assert!(menu_text(&mut h).contains(&"Diff tabs can't be merged".to_owned()));
    h.click_on("tab-menu-merge-horizontal");
    assert!(
        !h.sent()
            .iter()
            .any(|m| matches!(m, ClientMessage::MergeTabs { .. })),
        "the rows are inert"
    );
    assert!(h.in_model("tab-menu"), "and the menu stays");
    assert_eq!(selected(&mut h), ["t1", "d1"]);
}

#[gpui::test]
fn close_others_disarms_after_another_row(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &three_quiet_tabs());
    h.sent();
    let closes = |sent: &[ClientMessage]| {
        sent.iter()
            .filter(|m| matches!(m, ClientMessage::CloseTab { .. }))
            .count()
    };

    h.right_click_on("tab-t2");
    h.click_on("tab-menu-close-others");
    assert!(menu_text(&mut h).contains(&"Confirm closing 2 other tabs".to_owned()));
    h.click_on("tab-menu-increase");
    assert!(h.in_model("tab-menu"), "Increase keeps the menu open");
    assert!(
        menu_text(&mut h).contains(&"Close other tabs".to_owned()),
        "another row disarms it: rows {:?}",
        menu_text(&mut h)
    );
    h.click_on("tab-menu-close-others");
    assert_eq!(closes(&h.sent()), 0, "so this press only arms again");

    h.keys("escape");
    h.right_click_on("tab-t2");
    assert!(
        menu_text(&mut h).contains(&"Close other tabs".to_owned()),
        "a closed menu forgets the arm"
    );
    h.click_on("tab-menu-close-others");
    assert_eq!(closes(&h.sent()), 0);
}

/// The undo entries on screen, as `(id, message)`, newest first.
fn undo_entries(h: &mut Harness) -> Vec<(u64, String)> {
    h.root(|root, _| {
        root.undo_entries()
            .iter()
            .map(|entry| (entry.id, entry.message.clone()))
            .collect()
    })
}

/// The first snapshot of the newest entry, as
/// `(tab id, index, was active, focus pane)`.
fn newest_snapshot(h: &mut Harness) -> Option<(String, usize, bool, Option<String>)> {
    h.root(|root, _| {
        let snapshot = root.undo_entries().first()?.snapshots.first()?;
        Some((
            snapshot.tab.id.clone(),
            snapshot.index,
            snapshot.restore_active,
            snapshot.focus_pane.clone(),
        ))
    })
}

#[gpui::test]
fn closing_a_tab_offers_undo_that_sends_restore_tab_at_its_index(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.click_on("tab-close-t2");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::CloseTab { tab_id }] if tab_id == "t2"),
        "sent {sent:?}"
    );

    let (id, message) = undo_entries(&mut h)
        .first()
        .cloned()
        .expect("an undo entry");
    assert_eq!(message, "Closed tab \"t2\"");
    assert_eq!(
        newest_snapshot(&mut h),
        Some(("t2".to_owned(), 1, false, None)),
        "its place in the strip, and no pane to focus"
    );
    assert!(
        h.bounds("undo-shelf").origin.x >= px(0.0),
        "the shelf's column is drawn"
    );
    assert!(h.in_model("undo-shelf"), "and it shows the entry");
    assert!(h.in_model(&format!("undo-entry-{id}")));

    h.send(DaemonMessage::TabRemoved {
        tab_id: "t2".to_owned(),
    });
    h.sent();
    h.click_on(&format!("undo-action-{id}"));
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::RestoreTab { tab, index }] if tab.id == "t2" && *index == 1),
        "sent {sent:?}"
    );
    assert!(undo_entries(&mut h).is_empty(), "the entry is spent");
    assert!(!h.in_model("undo-shelf"), "and the shelf goes with it");
}

#[gpui::test]
fn undo_before_the_removal_arrives_sends_restore_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.click_on("tab-t2");
    h.sent();
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned)),
        Some("t2".to_owned()),
        "t2 is the tab shown, so the restore takes it back"
    );

    h.click_on("tab-close-t2");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::CloseTab { tab_id }] if tab_id == "t2"),
        "sent {sent:?}"
    );
    let (id, _) = undo_entries(&mut h)
        .first()
        .cloned()
        .expect("an undo entry");

    // The daemon has not answered the close yet, so its list still holds t2.
    h.click_on(&format!("undo-action-{id}"));
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::RestoreTab { tab, index }] if tab.id == "t2" && *index == 1),
        "a closing tab is restored, not replaced: {sent:?}"
    );

    h.send(DaemonMessage::TabRemoved {
        tab_id: "t2".to_owned(),
    });
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t2", &pane("p2", None)),
    });
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned)),
        Some("t2".to_owned()),
        "the restored tab shows again"
    );
}

#[gpui::test]
fn close_others_offers_no_undo(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &three_quiet_tabs());
    h.sent();
    h.right_click_on("tab-t2");
    h.click_on("tab-menu-close-others");
    h.click_on("tab-menu-close-others");
    let closed = h
        .sent()
        .iter()
        .filter(|msg| matches!(msg, ClientMessage::CloseTab { .. }))
        .count();
    assert_eq!(closed, 2, "the other tabs close");
    assert!(
        undo_entries(&mut h).is_empty(),
        "Close other tabs cannot be taken back"
    );
}

#[gpui::test]
fn undo_entry_expires_after_8_seconds(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.click_on("tab-close-t2");
    assert_eq!(undo_entries(&mut h).len(), 1);

    h.advance(Duration::from_millis(7_999));
    assert_eq!(undo_entries(&mut h).len(), 1, "still there just before");
    h.advance(Duration::from_millis(1));
    assert!(undo_entries(&mut h).is_empty(), "eight seconds is up");
}

#[gpui::test]
fn shelf_keeps_three_newest(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = two_tabs();
    for id in ["t3", "t4", "t5"] {
        fixture.tabs.push(tab(id, &pane(&format!("p{id}"), None)));
    }
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();
    for id in ["t2", "t3", "t4", "t5"] {
        h.click_on(&format!("tab-close-{id}"));
    }

    let messages: Vec<String> = undo_entries(&mut h)
        .into_iter()
        .map(|(_, message)| message)
        .collect();
    assert_eq!(
        messages,
        [
            "Closed tab \"t5\"",
            "Closed tab \"t4\"",
            "Closed tab \"t3\""
        ],
        "the newest three, newest first"
    );
}

#[gpui::test]
fn dismiss_removes_entry_without_sending(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.click_on("tab-close-t2");
    let (id, _) = undo_entries(&mut h)
        .first()
        .cloned()
        .expect("an undo entry");
    h.sent();

    h.click_on(&format!("undo-dismiss-{id}"));
    assert!(h.sent().is_empty(), "the ✕ sends nothing");
    assert!(undo_entries(&mut h).is_empty(), "the entry is gone");
    assert!(!h.in_model(&format!("undo-entry-{id}")), "and off screen");
    assert!(!h.in_model("undo-shelf"));
}

#[gpui::test]
fn restored_active_tab_becomes_active(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.click_on("tab-close-t1");
    press_tab_close(&mut h, "tab-close-keep");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::CloseTab { tab_id }] if tab_id == "t1"),
        "Keep running closes the tab holding s1: {sent:?}"
    );

    let (id, message) = undo_entries(&mut h)
        .first()
        .cloned()
        .expect("an undo entry");
    assert_eq!(message, "Closed tab \"t1\"");
    assert_eq!(
        newest_snapshot(&mut h),
        Some(("t1".to_owned(), 0, true, None)),
        "it was the tab shown"
    );

    h.send(DaemonMessage::TabRemoved {
        tab_id: "t1".to_owned(),
    });
    h.sent();
    h.click_on(&format!("undo-action-{id}"));
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::RestoreTab { tab, index }] if tab.id == "t1" && *index == 0),
        "sent {sent:?}"
    );

    h.send(DaemonMessage::TabUpdated {
        tab: tab("t1", &pane("p1", Some("s1"))),
    });
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned)),
        Some("t1".to_owned()),
        "the restored tab shows again"
    );
}

#[gpui::test]
fn shelf_clears_on_welcome(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.click_on("tab-close-t2");
    assert_eq!(undo_entries(&mut h).len(), 1, "the close offers an undo");

    h.send_welcome(1);
    assert!(
        undo_entries(&mut h).is_empty(),
        "a reconnect forgets what the ids stood for"
    );
}

#[gpui::test]
fn shelf_clears_when_connection_drops(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.click_on("tab-close-t2");
    assert_eq!(undo_entries(&mut h).len(), 1, "the close offers an undo");

    h.lose_connection();
    assert!(
        undo_entries(&mut h).is_empty(),
        "a dropped connection forgets what the ids stood for"
    );
    assert!(!h.in_model("undo-shelf"));
}

#[gpui::test]
fn refused_restore_does_not_activate_the_next_new_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    h.sent();
    h.click_on("tab-close-t1");
    press_tab_close(&mut h, "tab-close-keep");
    h.sent();
    h.send(DaemonMessage::TabRemoved {
        tab_id: "t1".to_owned(),
    });
    h.sent();
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned)),
        Some("t2".to_owned()),
        "the tab that held s1 is gone"
    );

    let (id, _) = undo_entries(&mut h)
        .first()
        .cloned()
        .expect("an undo entry");
    h.click_on(&format!("undo-action-{id}"));
    h.sent();

    // The daemon refuses it: its own list still holds that tab id.
    h.send(DaemonMessage::Error {
        message: "tab already exists: t1".to_owned(),
        request_id: None,
        code: None,
    });
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t9", &pane("p9", None)),
    });
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned)),
        Some("t2".to_owned()),
        "a refused restore arms nothing for the next tab to arrive"
    );
}

fn dashboard_tab(id: &str) -> TabEntry {
    serde_json::from_value(json!({
        "id": id,
        "name": "Dashboard",
        "content": { "kind": "dashboard" },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("dashboard tab fixture")
}

/// Session `s1` in pane `p1` of tab `t1`, then a Dashboard tab `d1`.
fn with_dashboard() -> Fixture {
    let mut fixture = Fixture::single(session("s1").build());
    fixture.tabs.push(dashboard_tab("d1"));
    fixture
}

/// The Dashboard messages the client sent since the last look: each
/// `OpenDashboardTab` as `open`, each `WatchDashboard` as `on` or `off`.
fn dashboard_sends(h: &mut Harness) -> Vec<String> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenDashboardTab { .. } => Some("open".to_owned()),
            ClientMessage::WatchDashboard { on } => Some(if on { "on" } else { "off" }.to_owned()),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn rail_dashboard_button_opens_then_focuses_the_tab_and_watches(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.sent();
    h.click_on("activity-dashboard");
    let sent = h.sent();
    let open_id = match sent.as_slice() {
        [ClientMessage::OpenDashboardTab { id }] => id.clone(),
        other => unreachable!("the rail button asks for the tab: {other:?}"),
    };

    h.send(DaemonMessage::DashboardTabOpened {
        id: open_id,
        tab_id: "d1".to_owned(),
    });
    assert_eq!(
        active_tab(&mut h).as_deref(),
        Some("t1"),
        "d1 is not listed yet"
    );
    assert!(
        dashboard_sends(&mut h).is_empty(),
        "nothing shown, nothing watched"
    );
    h.send(DaemonMessage::TabUpdated {
        tab: dashboard_tab("d1"),
    });
    assert_eq!(active_tab(&mut h).as_deref(), Some("d1"));
    assert_eq!(
        dashboard_sends(&mut h),
        ["on"],
        "the shown Dashboard is watched"
    );

    h.click_on("activity-dashboard");
    assert!(
        dashboard_sends(&mut h).is_empty(),
        "a click on the shown Dashboard asks for nothing"
    );
    assert_eq!(active_tab(&mut h).as_deref(), Some("d1"));

    h.click_on("tab-t1");
    assert_eq!(dashboard_sends(&mut h), ["off"]);
    h.click_on("activity-dashboard");
    assert_eq!(
        dashboard_sends(&mut h),
        ["on"],
        "a listed Dashboard is focused without a second open"
    );
    assert_eq!(active_tab(&mut h).as_deref(), Some("d1"));
}

#[gpui::test]
fn switching_away_from_the_dashboard_tab_unwatches(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_dashboard());
    h.sent();
    h.click_on("tab-d1");
    assert_eq!(dashboard_sends(&mut h), ["on"]);
    h.click_on("tab-t1");
    assert_eq!(dashboard_sends(&mut h), ["off"], "a tab switch unwatches");

    h.click_on("tab-d1");
    assert_eq!(dashboard_sends(&mut h), ["on"]);
    h.click_on("tab-close-d1");
    h.send(DaemonMessage::TabRemoved {
        tab_id: "d1".to_owned(),
    });
    assert_eq!(active_tab(&mut h).as_deref(), Some("t1"));
    assert_eq!(
        dashboard_sends(&mut h),
        ["off"],
        "closing the shown Dashboard unwatches"
    );
}

#[gpui::test]
fn welcome_rewatches_an_active_dashboard_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_dashboard());
    h.click_on("tab-d1");
    assert_eq!(dashboard_sends(&mut h), ["on"]);

    h.send_welcome(1);
    assert_eq!(
        dashboard_sends(&mut h),
        ["on"],
        "a new connection holds no watch, so the shown Dashboard asks again"
    );
    h.send(DaemonMessage::Tabs {
        tabs: with_dashboard().tabs,
    });
    assert!(
        dashboard_sends(&mut h).is_empty(),
        "the tab list that follows sends no second watch"
    );
}

#[gpui::test]
fn undo_of_a_closed_dashboard_focuses_the_open_one(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_dashboard());
    h.click_on("tab-d1");
    h.sent();
    h.click_on("tab-close-d1");
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|msg| matches!(msg, ClientMessage::CloseTab { tab_id } if tab_id == "d1")),
        "sent {sent:?}"
    );
    let id = h
        .root(|root, _| root.undo_entries().first().map(|entry| entry.id))
        .expect("an undo entry");
    h.send(DaemonMessage::TabRemoved {
        tab_id: "d1".to_owned(),
    });
    h.send(DaemonMessage::TabUpdated {
        tab: dashboard_tab("d2"),
    });
    h.sent();
    assert_eq!(active_tab(&mut h).as_deref(), Some("t1"));

    h.click_on(&format!("undo-action-{id}"));
    let sent = h.sent();
    assert!(
        !sent.iter().any(|msg| matches!(
            msg,
            ClientMessage::RestoreTab { .. } | ClientMessage::RestoreTabSnapshot { .. }
        )),
        "no second Dashboard: sent {sent:?}"
    );
    assert_eq!(
        active_tab(&mut h).as_deref(),
        Some("d2"),
        "the open one shows"
    );
}

#[gpui::test]
fn dashboard_tab_menu_has_no_rename(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_dashboard());
    h.right_click_on("tab-t1");
    assert!(h.in_model("tab-menu-rename"), "a terminal tab renames");
    h.keys("escape");
    h.right_click_on("tab-d1");
    assert!(h.in_model("tab-menu"));
    assert!(
        !h.in_model("tab-menu-rename"),
        "the Dashboard keeps the name the daemon gave it"
    );
}

#[gpui::test]
fn double_click_on_the_dashboard_pill_does_not_rename(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_dashboard());
    let pill = h.center("tab-d1");
    h.double_click(pill);
    assert_eq!(
        h.root(|root, _| root.renaming_tab().map(str::to_owned)),
        None,
        "the Dashboard keeps the name the daemon gave it"
    );
    assert_eq!(
        active_tab(&mut h).as_deref(),
        Some("d1"),
        "the double click still shows the tab"
    );
}

#[gpui::test]
fn rail_click_after_closing_the_dashboard_opens_a_new_one(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_dashboard());
    h.click_on("tab-d1");
    h.sent();
    h.click_on("tab-close-d1");
    let sent = h.sent();
    assert!(
        sent.iter()
            .any(|msg| matches!(msg, ClientMessage::CloseTab { tab_id } if tab_id == "d1")),
        "sent {sent:?}"
    );

    h.click_on("activity-dashboard");
    let opens = dashboard_sends(&mut h)
        .into_iter()
        .filter(|sent| sent == "open")
        .count();
    assert_eq!(
        opens, 1,
        "the closing Dashboard is gone already, so the rail asks for a new one"
    );
}
