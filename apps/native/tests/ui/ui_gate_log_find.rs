//! Specs of find in a gate log tab that reads a view: the header's button and
//! Ctrl+F open the bar, what is typed there is searched for by the run's host,
//! the steps between matches scroll the log both ways, and the keyboard goes
//! back to the tab when the bar closes, in the main window and in a pop-out.
//! Every line here is made up.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use std::ops::Range;

use chrono::{DateTime, Utc};
use gpui::{
    Modifiers, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, point, px,
    size,
};
use protocol::{
    ClientMessage, DaemonMessage, FEATURE_GATE_LOG_TAIL, FEATURE_GATE_LOG_VIEW, FEATURE_GATE_STATE,
    FollowSource, GateLogLine, GateLogLineKind, GateLogStage, GateLogStageKind, TabContent,
    TabEntry,
};

use crate::support::{Fixture, Harness, Opened, TestDir, gate_state_full, gate_state_msg, session};

const VIEWS: [&str; 3] = [
    FEATURE_GATE_STATE,
    FEATURE_GATE_LOG_TAIL,
    FEATURE_GATE_LOG_VIEW,
];

/// The pid and the slot start of the run the tab reads.
type Run = (u32, DateTime<Utc>);

fn tab(id: &str, content: TabContent) -> DaemonMessage {
    DaemonMessage::TabUpdated {
        tab: TabEntry {
            id: id.to_owned(),
            name: "cargo nextest run".to_owned(),
            content,
            created_at: Utc::now(),
            picked_layout: None,
        },
    }
}

/// A daemon with `features` over `fixture`, and gate log tab `g1` of a run
/// started in `dir`, shown in a wide window.
fn shown_over<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    features: &[&str],
    fixture: &Fixture,
) -> (Harness<'a>, Run) {
    let mut h = Harness::with(cx, dir, fixture);
    h.cx.simulate_resize(size(px(1600.0), px(800.0)));
    let mut state = gate_state_full("BOX", &dir.path().join("gate.log"));
    let claim = state.pools[0].slots[0].claim.as_mut();
    let claim = claim.expect("heavy-0 holds a claim");
    claim.cwd = Some(dir.path().to_string_lossy().into_owned());
    let run = claim.pid.zip(claim.started);
    let (pid, started) = run.expect("the claim names its run");
    h.reconnect_with_features(features);
    h.send(gate_state_msg(Some(state)));
    h.load(fixture);
    let source = FollowSource::GateLog { pid, started };
    h.send(tab("g1", TabContent::Follow { source, host: None }));
    h.click_on("tab-g1");
    (h, (pid, started))
}

/// The lines `texts` of `run`'s log from line `first` on, of `total`; a reset
/// when `reset`, else lines nobody asked for.
fn lines(
    (pid, started): Run,
    first: u64,
    texts: Vec<String>,
    total: u64,
    reset: bool,
) -> DaemonMessage {
    let line = |text| GateLogLine {
        at_ms: 0,
        kind: GateLogLineKind::Command,
        text,
    };
    DaemonMessage::GateLogLines {
        pid,
        started,
        first,
        lines: texts.into_iter().map(line).collect(),
        total,
        reset,
        request_id: None,
    }
}

fn beds(numbers: Range<u64>) -> Vec<String> {
    numbers.map(|n| format!("bed {n}")).collect()
}

/// A shown tab whose log is `texts`, followed at its end.
fn reading<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    texts: Vec<String>,
) -> (Harness<'a>, Run) {
    let (mut h, run) = shown_over(cx, dir, &VIEWS, &Fixture::default());
    let total = texts.len() as u64;
    h.send(lines(run, 0, texts, total, true));
    h.cx.run_until_parked_with_frame();
    h.sent();
    (h, run)
}

/// The searches `sent` asks for: each one's query, first line and id.
fn searches(sent: &[ClientMessage]) -> Vec<(String, u64, String)> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::FindInGateLog {
                query,
                from,
                request_id,
                ..
            } => Some((query.clone(), *from, request_id.clone())),
            _ => None,
        })
        .collect()
}

/// Answers the newest search sent, which looks for `query` from line `from`
/// on, with the matches `found` of a log of `total` lines.
fn answer(h: &mut Harness<'_>, run: Run, (query, from): (&str, u64), found: &[u64], total: u64) {
    h.cx.run_until_parked_with_frame();
    let asked = searches(&h.sent()).pop().expect("a search is sent");
    assert_eq!((asked.0.as_str(), asked.1), (query, from));
    h.send(DaemonMessage::GateLogMatches {
        pid: run.0,
        started: run.1,
        request_id: asked.2,
        lines: found.to_vec(),
        searched: total,
        more: false,
    });
    h.cx.run_until_parked_with_frame();
}

/// Opens the bar with Ctrl+F and looks for `query`, found on lines `found`.
fn find(h: &mut Harness<'_>, run: Run, query: &str, found: &[u64], total: u64) {
    h.keys("ctrl-f");
    h.cx.simulate_input(query);
    answer(h, run, (query, 0), found, total);
}

fn count(h: &mut Harness<'_>) -> Option<String> {
    h.cx.run_until_parked_with_frame();
    h.root(|root, _| root.gate_log_find_count("g1"))
}

/// Who has the main window's keyboard: the tab, and the bar's field.
fn keyboard(h: &mut Harness<'_>) -> (bool, bool) {
    h.cx.run_until_parked_with_frame();
    let root = h.root.clone();
    h.cx.update(|window, cx| {
        let root = root.read(cx);
        (
            root.gate_log_tab_focused("g1", window),
            root.gate_log_find_focused("g1", window, cx),
        )
    })
}

const TAB: (bool, bool) = (true, false);
const FIELD: (bool, bool) = (false, true);

fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).size.width > px(0.0)
}

/// Whether row `number` lies in the list's box.
fn row_shows(h: &mut Harness<'_>, number: u64) -> bool {
    let list = h.bounds("gate-log-rows-g1");
    let row = h.bounds(&format!("gate-log-row-g1-{number}"));
    row.size.width > px(0.0) && row.top() >= list.top() && row.bottom() <= list.bottom()
}

/// Whether row `number` is the third in view.
fn third(h: &mut Harness<'_>, number: u64) -> bool {
    row_shows(h, number) && row_shows(h, number - 2) && !row_shows(h, number - 3)
}

fn following(h: &mut Harness<'_>) -> Option<bool> {
    h.root(|root, _| root.follow_tab_following("g1"))
}

fn dialog_opens(h: &mut Harness<'_>) -> bool {
    h.keys("ctrl-n");
    h.cx.run_until_parked_with_frame();
    h.root(|root, _| root.spawn_dialog_open())
}

#[gpui::test]
fn the_button_and_ctrl_f_open_the_bar_with_the_keyboard_in_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = reading(cx, &dir, beds(0..5));
    assert_eq!(count(&mut h), None);
    h.click_on("gate-log-find-open-g1");
    assert!(drawn(&mut h, "gate-log-find-g1"));
    assert_eq!(keyboard(&mut h), FIELD);
    assert_eq!(count(&mut h).as_deref(), Some(""), "no query, no count");
    h.click_on("gate-log-find-open-g1");
    assert!(!drawn(&mut h, "gate-log-find-g1"), "the button closes it");
    assert_eq!(keyboard(&mut h), TAB);

    h.keys("ctrl-f");
    assert_eq!(keyboard(&mut h), FIELD);
    h.click_on("gate-log-row-g1-3");
    assert_eq!(keyboard(&mut h), TAB, "a press on the log takes it");
    h.keys("ctrl-f");
    assert_eq!(keyboard(&mut h), FIELD, "and Ctrl+F gives it back");
    assert_eq!(searches(&h.sent()), [], "nothing was typed");
}

#[gpui::test]
fn typing_searches_the_log_and_tints_what_is_found(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let texts = ["a Rose bed", "a hose", "rose by rose"].map(str::to_owned);
    let (mut h, run) = reading(cx, &dir, texts.to_vec());
    h.keys("ctrl-f");
    h.cx.simulate_input("rose");
    h.cx.run_until_parked_with_frame();
    assert_eq!(count(&mut h).as_deref(), Some(""), "blank until the answer");
    answer(&mut h, run, ("rose", 0), &[0, 2], 3);
    assert_eq!(count(&mut h).as_deref(), Some("1 of 2"));
    assert!(drawn(&mut h, "gate-log-find-count-g1"));
    let tints = |h: &mut Harness<'_>| {
        [0, 1, 2].map(|row| h.root(|root, _| root.gate_log_find_tints("g1", row)))
    };
    let texts = |texts: &[&str]| texts.iter().map(|text| (*text).to_owned()).collect();
    assert_eq!(
        tints(&mut h),
        [
            (texts(&["Rose"]), true),
            (Vec::new(), false),
            (texts(&["rose", "rose"]), false)
        ]
    );
    h.keys("escape");
    assert!(tints(&mut h).iter().all(|(at, _)| at.is_empty()), "closed");

    h.keys("ctrl-f");
    answer(&mut h, run, ("rose", 0), &[0, 2], 3);
    h.cx.simulate_input("h");
    answer(&mut h, run, ("h", 0), &[1], 3);
    assert_eq!(
        count(&mut h).as_deref(),
        Some("1 of 1"),
        "the text was selected"
    );
}

#[gpui::test]
fn the_steps_go_round_the_matches_and_scroll_to_them(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = reading(cx, &dir, beds(0..500));
    assert_eq!(following(&mut h), Some(true));
    find(&mut h, run, "bed", &[10, 200, 205, 495], 500);
    assert_eq!(
        count(&mut h).as_deref(),
        Some("4 of 4"),
        "the first from the top row in view on"
    );
    assert!(row_shows(&mut h, 499), "a line in view stays where it is");
    assert_eq!(following(&mut h), Some(false));

    h.keys("enter");
    assert_eq!(count(&mut h).as_deref(), Some("1 of 4"), "it wraps");
    assert!(third(&mut h, 10));
    h.keys("f3");
    assert!(third(&mut h, 200));
    h.click_on("gate-log-find-next-g1");
    assert_eq!(count(&mut h).as_deref(), Some("3 of 4"));
    assert!(third(&mut h, 200), "line 205 is in view already");
    h.click_on("gate-log-find-prev-g1");
    h.keys("shift-f3");
    assert_eq!(count(&mut h).as_deref(), Some("1 of 4"));
    assert!(third(&mut h, 10));
    h.keys("ctrl-f shift-enter");
    assert_eq!(count(&mut h).as_deref(), Some("4 of 4"));
    assert!(row_shows(&mut h, 495));
    h.click_on("gate-log-row-g1-490");
    h.keys("enter");
    assert_eq!(count(&mut h).as_deref(), Some("1 of 4"), "from the tab too");
}

#[gpui::test]
fn two_steps_in_one_frame_end_at_the_second(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = reading(cx, &dir, beds(0..500));
    find(&mut h, run, "bed", &[200, 490], 500);
    assert!(row_shows(&mut h, 490));
    h.cx.update(|window, cx| {
        let f3 = gpui::Keystroke::parse("f3").expect("a key");
        window.dispatch_keystroke(f3.clone(), cx);
        window.dispatch_keystroke(f3, cx);
    });
    assert_eq!(count(&mut h).as_deref(), Some("2 of 2"));
    assert!(row_shows(&mut h, 490));
}

/// Turns the wheel over the log sideways by `by`.
fn wheel(h: &mut Harness<'_>, by: f32) {
    let position = h.bounds("gate-log-rows-g1").center();
    h.cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(by), px(0.0))),
        touch_phase: TouchPhase::Moved,
        ..ScrollEvent::default()
    });
    h.cx.run_until_parked_with_frame();
}

/// Where row `number`'s text starts and is cut, in pixels.
fn text_ends(h: &mut Harness<'_>, number: u64) -> (f32, f32) {
    let text = h.bounds(&format!("gate-log-text-g1-{number}"));
    assert!(text.size.width > px(0.0), "row {number}'s text is drawn");
    (text.left() / px(1.0), text.right() / px(1.0))
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 3.0
}

/// A line of 400 characters whose "rose" is its characters 250 to 254.
fn wide() -> String {
    format!("{}rose{}", "x".repeat(250), "y".repeat(146))
}

#[gpui::test]
fn a_match_past_the_right_edge_is_scrolled_to(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = reading(cx, &dir, vec![wide(), "rose".to_owned()]);
    let (start, right) = text_ends(&mut h, 0);
    wheel(&mut h, -1_000_000.0);
    let (end, _) = text_ends(&mut h, 0);
    let cell = (right - end) / 400.0;
    assert!(cell > 1.0, "a character is {cell} px wide");
    wheel(&mut h, 1_000_000.0);

    find(&mut h, run, "rose", &[0, 1], 2);
    let (left, _) = text_ends(&mut h, 0);
    let want = right - 258.0 * cell;
    assert!(near(left, want), "4 characters to spare: {left}, {want}");
    wheel(&mut h, 100.0);
    h.cx.update(|window, _| window.refresh());
    assert!(near(text_ends(&mut h, 0).0, left + 100.0), "left alone");
    h.keys("enter");
    assert!(near(text_ends(&mut h, 1).0, start), "shown at the start");
}

#[gpui::test]
fn a_match_not_held_is_asked_for_and_then_scrolled_to(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown_over(cx, &dir, &VIEWS, &Fixture::default());
    h.send(lines(run, 2000, beds(2000..3000), 3000, true));
    let (start, _) = text_ends(&mut h, 2999);
    h.sent();
    h.keys("ctrl-f");
    h.cx.simulate_input("rose");
    answer(&mut h, run, ("rose", 0), &[100], 3000);
    assert!(third(&mut h, 100));
    let asked = h.sent().into_iter().find_map(|msg| match msg {
        ClientMessage::ReadGateLogLines {
            first,
            count,
            request_id,
            ..
        } => Some((first..first + u64::from(count), request_id)),
        _ => None,
    });
    let (range, id) = asked.expect("the lines around the match are asked for");
    assert!(range.contains(&100));
    let mut texts = beds(range.clone());
    texts[usize::try_from(100 - range.start).expect("an index")] = wide();
    let mut msg = lines(run, range.start, texts, 3000, false);
    if let DaemonMessage::GateLogLines { request_id, .. } = &mut msg {
        *request_id = Some(id);
    }
    h.send(msg);
    h.cx.run_until_parked_with_frame();
    assert!(text_ends(&mut h, 100).0 < start - 100.0);
}

#[gpui::test]
fn a_growing_log_raises_the_count_and_does_not_move(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = reading(cx, &dir, beds(0..500));
    find(&mut h, run, "bed", &[10], 500);
    assert!(third(&mut h, 10));
    h.send(lines(run, 500, beds(500..520), 520, false));
    answer(&mut h, run, ("bed", 500), &[510, 511], 520);
    assert_eq!(count(&mut h).as_deref(), Some("1 of 3"));
    assert!(third(&mut h, 10));
}

#[gpui::test]
fn a_bar_opened_before_the_log_is_read_searches_once_it_is(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown_over(cx, &dir, &VIEWS, &Fixture::default());
    h.keys("ctrl-f");
    h.cx.simulate_input("bed");
    assert_eq!(count(&mut h).as_deref(), Some(""));
    assert_eq!(searches(&h.sent()), []);
    h.send(lines(run, 0, beds(0..5), 5, true));
    answer(&mut h, run, ("bed", 0), &[4], 5);
    assert_eq!(count(&mut h).as_deref(), Some("1 of 1"));
    assert_eq!(keyboard(&mut h), FIELD, "the field kept the keyboard");
}

/// An outline of `run` with one stage.
fn outline((pid, started): Run) -> DaemonMessage {
    DaemonMessage::GateLogOutline {
        pid,
        started,
        begun_at: Some(started),
        stages: vec![GateLogStage {
            kind: GateLogStageKind::Command,
            label: None,
            line: 1,
            took_ms: 2000,
            open_since_ms: None,
        }],
        failures: Vec::new(),
        more_failures: false,
        programs: Vec::new(),
    }
}

#[gpui::test]
fn esc_closes_the_outline_then_the_bar(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = reading(cx, &dir, beds(0..5));
    h.send(outline(run));
    h.cx.simulate_resize(size(px(900.0), px(800.0)));
    // Once with the keyboard on the tab, once with it in the field.
    for in_field in [false, true] {
        h.keys("ctrl-f");
        h.click_on("gate-log-outline-g1");
        if in_field {
            h.keys("ctrl-f");
        }
        assert!(drawn(&mut h, "gate-log-side-g1"));
        h.keys("escape");
        assert!(!drawn(&mut h, "gate-log-side-g1"), "the outline first");
        assert!(drawn(&mut h, "gate-log-find-g1"));
        h.keys("escape");
        assert!(!drawn(&mut h, "gate-log-find-g1"), "then the bar");
        assert_eq!(keyboard(&mut h), TAB);
    }
    h.keys("ctrl-f");
    assert_eq!(keyboard(&mut h), FIELD, "Ctrl+F works from the tab");
    h.keys("escape");
    assert!(dialog_opens(&mut h), "and so do the app's shortcuts");
}

#[gpui::test]
fn a_tab_left_by_a_key_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = reading(cx, &dir, beds(0..5));
    h.send(tab("d1", TabContent::Dashboard));
    h.keys("ctrl-f");
    h.keys("ctrl-tab");
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned))
            .as_deref(),
        Some("d1")
    );
    assert_eq!(keyboard(&mut h), (false, false));
    h.keys("ctrl-tab");
    assert_eq!(keyboard(&mut h), TAB, "a tab gone to takes it");
    h.keys("ctrl-tab");
    assert!(dialog_opens(&mut h));
}

/// Closes tab `g1` with the keyboard in its find field, by its × when `own`,
/// else by another client's layout, with a Dashboard tab beside it when
/// `beside`: whether Ctrl+N opens the spawn dialog then.
fn shortcuts_after_closing(cx: &mut TestAppContext, own: bool, beside: bool) -> bool {
    let dir = TestDir::new();
    let (mut h, _) = reading(cx, &dir, beds(0..5));
    let mut left = Vec::new();
    if beside {
        let dashboard = tab("d1", TabContent::Dashboard);
        h.send(dashboard.clone());
        if let DaemonMessage::TabUpdated { tab } = dashboard {
            left.push(tab);
        }
    }
    h.keys("ctrl-f");
    h.cx.simulate_input("bed");
    assert_eq!(keyboard(&mut h), FIELD);
    h.sent();
    if own {
        h.click_on("tab-close-g1");
        let closes = |msg: &ClientMessage| matches!(msg, ClientMessage::CloseTab { .. });
        assert!(h.sent().iter().any(closes), "the × closes it");
        h.send(DaemonMessage::TabRemoved {
            tab_id: "g1".to_owned(),
        });
    } else {
        h.send(DaemonMessage::Tabs { tabs: left });
    }
    let active = h.root(|root, _| root.active_tab_id().map(str::to_owned));
    assert_eq!(active.as_deref(), beside.then_some("d1"));
    dialog_opens(&mut h)
}

#[gpui::test]
fn closing_a_tab_from_its_field_leaves_the_shortcuts_working(cx: &mut TestAppContext) {
    assert!(shortcuts_after_closing(cx, true, true));
}

#[gpui::test]
fn closing_the_only_tab_from_its_field_leaves_the_shortcuts_working(cx: &mut TestAppContext) {
    assert!(shortcuts_after_closing(cx, true, false));
}

#[gpui::test]
fn a_tab_another_client_closes_leaves_the_shortcuts_working(cx: &mut TestAppContext) {
    assert!(shortcuts_after_closing(cx, false, true));
}

#[gpui::test]
fn the_only_tab_another_client_closes_leaves_the_shortcuts_working(cx: &mut TestAppContext) {
    assert!(shortcuts_after_closing(cx, false, false));
}

#[gpui::test]
fn a_bar_that_goes_with_its_view_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = shown_over(cx, &dir, &VIEWS, &Fixture::default());
    let view = h.sent().into_iter().find_map(|msg| match msg {
        ClientMessage::ViewGateLog { request_id, .. } => request_id,
        _ => None,
    });
    h.keys("ctrl-f");
    assert_eq!(keyboard(&mut h), FIELD);
    h.send(DaemonMessage::Error {
        message: "no such run".to_owned(),
        code: None,
        request_id: Some(view.expect("the view is asked for")),
    });
    assert!(!drawn(&mut h, "gate-log-find-g1"));
    assert!(!drawn(&mut h, "gate-log-find-open-g1"));
    assert_eq!(keyboard(&mut h), TAB);
    assert!(dialog_opens(&mut h));
}

/// Whether `selector` is drawn in pop-out `popout`.
fn popped(popout: &mut VisualTestContext, selector: &'static str) -> bool {
    popout.run_until_parked_with_frame();
    popout.debug_bounds(selector).is_some()
}

#[gpui::test]
fn find_works_in_a_pop_out_and_back_in_the_main_window(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = reading(cx, &dir, beds(0..500));
    h.send(outline(run));
    find(&mut h, run, "bed", &[10, 200], 500);
    h.right_click_on("tab-g1");
    h.click_on("tab-menu-popout");
    assert_eq!(keyboard(&mut h), (false, false), "the main window let go");
    let mut popout = h.popout_window();
    popout.simulate_resize(size(px(640.0), px(500.0)));
    assert!(
        popped(&mut popout, "gate-log-find-g1"),
        "the bar goes along"
    );

    popout.simulate_keystrokes("ctrl-f enter");
    assert_eq!(
        count(&mut h).as_deref(),
        Some("2 of 2"),
        "Enter in its field"
    );
    popout.run_until_parked_with_frame();
    let button = popout.debug_bounds("gate-log-outline-g1").expect("drawn");
    popout.simulate_click(button.center(), Modifiers::none());
    assert!(popped(&mut popout, "gate-log-side-g1"));
    popout.simulate_keystrokes("escape");
    assert!(
        !popped(&mut popout, "gate-log-side-g1"),
        "the outline first"
    );
    assert!(popped(&mut popout, "gate-log-find-g1"));
    popout.simulate_keystrokes("ctrl-f escape");
    assert!(!popped(&mut popout, "gate-log-find-g1"), "then the bar");
    h.sent();
    popout.simulate_keystrokes("ctrl-f");
    assert!(
        popped(&mut popout, "gate-log-find-g1"),
        "the tab has the keys"
    );
    answer(&mut h, run, ("bed", 0), &[10, 200], 500);

    assert!(h.close_popout());
    assert_eq!(keyboard(&mut h), TAB, "docked back");
    let before = count(&mut h);
    h.keys("ctrl-f enter");
    assert_ne!(
        count(&mut h),
        before,
        "its field works in this window again"
    );
}

#[gpui::test]
fn a_terminals_ctrl_f_goes_to_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").build());
    let (mut h, run) = shown_over(cx, &dir, &VIEWS, &fixture);
    h.send(lines(run, 0, beds(0..5), 5, true));
    h.keys("ctrl-f");
    h.click_on("tab-t1");
    assert!(!h.scrollback_requests("s1").is_empty(), "it attaches");
    h.answer_scrollback("s1", b"");
    let cell = h.cell_center("p1", 0, 0);
    h.click(cell, Modifiers::none());
    h.sent();
    h.keys("ctrl-f");
    assert_eq!(h.sent_input("s1"), [0x06]);
}

#[gpui::test]
fn a_host_without_views_has_no_find(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = shown_over(cx, &dir, &VIEWS[..2], &Fixture::default());
    assert!(drawn(&mut h, "follow-tab-header-g1"));
    assert!(!drawn(&mut h, "gate-log-find-open-g1"));
    h.keys("ctrl-f");
    assert!(!drawn(&mut h, "gate-log-find-g1"));
    assert!(dialog_opens(&mut h));
}

#[gpui::test]
fn a_link_in_a_tinted_line_still_opens(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let path = dir.path().join("src").join("beds.rs");
    std::fs::create_dir_all(dir.path().join("src")).expect("make the folder");
    std::fs::write(&path, "made up\n").expect("write the file");
    let text = "error: src/beds.rs:12 is not watered".to_owned();
    let (mut h, run) = reading(cx, &dir, vec![text]);
    find(&mut h, run, "beds", &[0], 1);
    let (tints, _) = h.root(|root, _| root.gate_log_find_tints("g1", 0));
    assert_eq!(tints, ["beds"]);
    let row = h.bounds("gate-log-row-g1-0");
    let steps = std::iter::successors(Some(row.left() + px(2.0)), |x| Some(*x + px(20.0)));
    let opened = steps.take_while(|x| *x < row.right()).find_map(|x| {
        h.click(point(x, row.center().y), Modifiers::none());
        h.opened().pop()
    });
    let (line, column) = (12, 1);
    assert_eq!(opened, Some(Opened::VsCode { path, line, column }));
}
