//! Gate log view specs: on a host whose daemon offers a view of a gate log, a
//! gate log tab asks for the view and not for the raw log, and draws the log's
//! numbered lines with its stages, failures and busiest programs beside them.
//! A failed run opens at its first failure and any other at its end, which it
//! follows; lines scrolled to are asked for once; a narrow tab opens the
//! outline over the log from its header. Every line here is made up.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use std::ops::Range;

use chrono::{DateTime, Utc};
use gpui::{
    Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase,
    VisualTestContext, point, px, size,
};
use protocol::error_codes::{LOG_OVERWRITTEN, NOT_FOUND};
use protocol::{
    ClientMessage, DaemonMessage, FEATURE_GATE_LOG_TAIL, FEATURE_GATE_LOG_VIEW, FEATURE_GATE_STATE,
    FollowSource, GateHistoryRun, GateLogFailure, GateLogLine, GateLogLineKind, GateLogProgram,
    GateLogStage, GateLogStageKind, GateRunState, TabContent, TabEntry,
};

use crate::support::{
    Fixture, Harness, TestDir, gate_history_msg, gate_history_run, gate_state, gate_state_full,
    gate_state_msg, session,
};

const VIEWS: [&str; 3] = [
    FEATURE_GATE_STATE,
    FEATURE_GATE_LOG_TAIL,
    FEATURE_GATE_LOG_VIEW,
];

/// The pid and the slot start of the run the tab reads: heavy-0's claim in
/// [`gate_state_full`].
type Run = (u32, DateTime<Utc>);

/// This PC's daemon connected anew with `features`, its gate state pushed.
fn gate_daemon(h: &mut Harness<'_>, dir: &TestDir, features: &[&str]) -> Run {
    let state = gate_state_full("BOX", &dir.path().join("gate.log"));
    let claim = state.pools[0].slots[0].claim.clone();
    let claim = claim.expect("heavy-0 holds a claim");
    h.reconnect_with_features(features);
    h.send(gate_state_msg(Some(state)));
    claim
        .pid
        .zip(claim.started)
        .expect("the claim names its run")
}

/// A daemon with `features` and gate log tab `g1` of its run, shown in a wide
/// window.
fn shown<'a>(cx: &'a mut TestAppContext, dir: &TestDir, features: &[&str]) -> (Harness<'a>, Run) {
    shown_over(cx, dir, features, &Fixture::default())
}

/// [`shown`] over `fixture`'s sessions and tabs.
fn shown_over<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    features: &[&str],
    fixture: &Fixture,
) -> (Harness<'a>, Run) {
    let mut h = Harness::with(cx, dir, fixture);
    h.cx.simulate_resize(size(px(1600.0), px(800.0)));
    let run = gate_daemon(&mut h, dir, features);
    h.load(fixture);
    let (pid, started) = run;
    h.send(DaemonMessage::TabUpdated {
        tab: TabEntry {
            id: "g1".to_owned(),
            name: "cargo nextest run".to_owned(),
            content: TabContent::Follow {
                source: FollowSource::GateLog { pid, started },
                host: None,
            },
            created_at: Utc::now(),
            picked_layout: None,
        },
    });
    h.click_on("tab-g1");
    (h, run)
}

fn line(number: u64) -> GateLogLine {
    GateLogLine {
        at_ms: number * 10,
        kind: GateLogLineKind::Command,
        text: format!("line {number}"),
    }
}

/// The lines numbered `numbers` of `run`'s log of `total`, answering
/// `request_id`, else unasked.
fn lines(
    (pid, started): Run,
    numbers: Range<u64>,
    total: u64,
    request_id: Option<String>,
) -> DaemonMessage {
    DaemonMessage::GateLogLines {
        pid,
        started,
        first: numbers.start,
        lines: numbers.map(line).collect(),
        total,
        reset: false,
        request_id,
    }
}

/// The view's first lines: the newest 1,000 of `total`, the last of them
/// `verdict` when given.
fn first_lines(run: Run, total: u64, verdict: Option<&str>) -> DaemonMessage {
    let mut msg = lines(run, total.saturating_sub(1000)..total, total, None);
    if let DaemonMessage::GateLogLines { lines, reset, .. } = &mut msg {
        *reset = true;
        if let (Some(last), Some(verdict)) = (lines.last_mut(), verdict) {
            last.kind = GateLogLineKind::Verdict;
            verdict.clone_into(&mut last.text);
        }
    }
    msg
}

/// An outline with failures at the lines `failures`, a Command from line 20
/// and the results brought back at `back`.
fn outline((pid, started): Run, failures: &[u64], back: u64) -> DaemonMessage {
    let stage = |kind, line| GateLogStage {
        kind,
        label: None,
        line,
        took_ms: 2000,
        open_since_ms: None,
    };
    DaemonMessage::GateLogOutline {
        pid,
        started,
        begun_at: Some(started),
        stages: vec![
            stage(GateLogStageKind::Waited, 0),
            stage(GateLogStageKind::Command, 20),
            stage(GateLogStageKind::BroughtBack, back),
        ],
        failures: failures
            .iter()
            .map(|line| GateLogFailure {
                title: format!("app::ui panes::case_{line}"),
                line: *line,
                lines: 4,
                at_ms: line * 10,
            })
            .collect(),
        more_failures: false,
        programs: vec![GateLogProgram {
            name: "compiler.exe".to_owned(),
            cpu_ms: 91_200,
            count: 116,
        }],
    }
}

const FAILED: Option<&str> = Some("gate: FAILED (status 100)");

/// A shown tab of a failed run of 3,000 lines whose failures are at `failures`,
/// the lines around its opening place not sent yet.
fn failed<'a>(cx: &'a mut TestAppContext, dir: &TestDir, failures: &[u64]) -> (Harness<'a>, Run) {
    let (mut h, run) = shown(cx, dir, &VIEWS);
    h.send(first_lines(run, 3000, FAILED));
    h.send(outline(run, failures, 2990));
    h.cx.run_until_parked_with_frame();
    (h, run)
}

/// A shown tab of a run still going, 3,000 lines long.
fn going<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> (Harness<'a>, Run) {
    let (mut h, run) = shown(cx, dir, &VIEWS);
    h.send(first_lines(run, 3000, None));
    h.send(outline(run, &[], 3000));
    h.cx.run_until_parked_with_frame();
    (h, run)
}

fn following(h: &mut Harness<'_>) -> Option<bool> {
    h.root(|root, _| root.follow_tab_following("g1"))
}

fn note(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.follow_tab_note("g1"))
}

fn in_view(h: &mut Harness<'_>) -> Vec<String> {
    h.cx.run_until_parked_with_frame();
    h.root(|root, _| root.follow_tab_lines("g1"))
        .unwrap_or_default()
}

/// Whether an element tagged `selector` was painted.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).size.width > px(0.0)
}

/// Whether row `number` lies in the list's box.
fn row_shows(h: &mut Harness<'_>, number: u64) -> bool {
    let list = h.bounds("gate-log-rows-g1");
    let row = h.bounds(&format!("gate-log-row-g1-{number}"));
    row.size.width > px(0.0) && row.top() >= list.top() && row.bottom() <= list.bottom()
}

/// Turns the wheel over the log: up for a positive `by`.
fn wheel(h: &mut Harness<'_>, by: f32) {
    let position = h.bounds("gate-log-rows-g1").center();
    h.cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(by))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    h.cx.run_until_parked_with_frame();
}

/// The ranges `sent` asks for, each with its request id.
fn asks(sent: &[ClientMessage]) -> Vec<(Range<u64>, String)> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::ReadGateLogLines {
                first,
                count,
                request_id,
                ..
            } => Some((*first..first + u64::from(*count), request_id.clone())),
            _ => None,
        })
        .collect()
}

/// The request ids of the views `sent` asks for.
fn views(sent: &[ClientMessage]) -> Vec<String> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::ViewGateLog { request_id, .. } => request_id.clone(),
            _ => None,
        })
        .collect()
}

fn count(sent: &[ClientMessage], is: fn(&ClientMessage) -> bool) -> usize {
    sent.iter().filter(|msg| is(msg)).count()
}

fn is_tail(msg: &ClientMessage) -> bool {
    matches!(msg, ClientMessage::TailGateLog { .. })
}

fn is_unview(msg: &ClientMessage) -> bool {
    matches!(msg, ClientMessage::UnviewGateLog { .. })
}

#[gpui::test]
fn a_host_that_offers_a_view_is_asked_for_it_and_no_raw_log(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = shown(cx, &dir, &VIEWS);
    let sent = h.sent();
    assert_eq!(
        (views(&sent).len(), count(&sent, is_tail)),
        (1, 0),
        "{sent:?}"
    );
    assert!(note(&mut h).is_some(), "it waits for the log");

    gate_daemon(&mut h, &dir, &VIEWS[..2]);
    let sent = h.sent();
    assert_eq!(
        (views(&sent).len(), count(&sent, is_tail)),
        (0, 1),
        "{sent:?}"
    );
}

#[gpui::test]
fn a_host_without_views_is_asked_for_the_raw_log(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = shown(cx, &dir, &VIEWS[..2]);
    let sent = h.sent();
    assert_eq!(
        (views(&sent).len(), count(&sent, is_tail)),
        (0, 1),
        "{sent:?}"
    );
    assert!(!drawn(&mut h, "gate-log-rows-g1"));
}

#[gpui::test]
fn a_failed_run_opens_at_its_first_failure(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = failed(cx, &dir, &[1000, 1500]);
    assert!(row_shows(&mut h, 1000), "the failure's row is in view");
    assert!(row_shows(&mut h, 998), "under the rows that lead to it");
    assert!(!row_shows(&mut h, 997));
    assert_eq!(following(&mut h), Some(false));
    assert!(drawn(&mut h, "follow-tab-follow-g1"));
    assert_eq!(in_view(&mut h), [""; 0], "its lines are not held yet");

    let asked = asks(&h.sent());
    let (range, id) = asked
        .into_iter()
        .find(|(range, _)| range.contains(&1000))
        .expect("the lines around the failure are asked for");
    h.send(lines(run, range, 3000, Some(id)));
    assert_eq!(
        in_view(&mut h).first().map(String::as_str),
        Some("line 998")
    );
}

#[gpui::test]
fn a_passed_run_opens_at_its_end(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown(cx, &dir, &VIEWS);
    h.send(first_lines(run, 3000, Some("gate: passed in 30 s")));
    h.send(outline(run, &[], 2990));
    assert!(row_shows(&mut h, 2999));
    assert_eq!(following(&mut h), Some(true));
    assert!(!drawn(&mut h, "follow-tab-follow-g1"));
}

#[gpui::test]
fn lines_scrolled_to_are_asked_for_once_and_drawn(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = going(cx, &dir);
    assert_eq!(asks(&h.sent()), [], "the end is held");
    wheel(&mut h, 1_000_000.0);
    assert!(row_shows(&mut h, 0), "the log's start can be reached");
    let asked = asks(&h.sent());
    assert_eq!(asked.len(), 1, "{asked:?}");
    h.cx.update(|window, _| window.refresh());
    h.cx.run_until_parked_with_frame();
    assert_eq!(asks(&h.sent()), [], "asked for already");

    let (range, id) = asked.into_iter().next().expect("one request");
    assert_eq!(range.start, 0);
    h.send(lines(run, range, 3000, Some(id)));
    assert_eq!(in_view(&mut h).first().map(String::as_str), Some("line 0"));
    assert_eq!(asks(&h.sent()), [], "nothing is missing");
}

#[gpui::test]
fn an_append_moves_only_a_tab_that_follows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = going(cx, &dir);
    h.send(lines(run, 3000..3005, 3005, None));
    assert!(row_shows(&mut h, 3004), "the new last line shows");

    wheel(&mut h, 2000.0);
    assert_eq!(following(&mut h), Some(false));
    let before = in_view(&mut h);
    h.send(lines(run, 3005..3010, 3010, None));
    assert_eq!(in_view(&mut h), before, "the rows stay in place");

    h.click_on("follow-tab-follow-g1");
    assert!(row_shows(&mut h, 3009));
    wheel(&mut h, 2000.0);
    wheel(&mut h, -1_000_000.0);
    assert_eq!(following(&mut h), Some(true), "at the end it follows again");
}

#[gpui::test]
fn a_click_in_the_outline_goes_to_the_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = going(cx, &dir);
    for part in [
        "gate-log-side-g1",
        "gate-log-cpu-g1-0",
        "gate-log-stage-g1-2",
    ] {
        assert!(drawn(&mut h, part), "{part} is drawn");
    }
    assert!(
        !drawn(&mut h, "gate-log-failures-note-g1"),
        "the run has not failed"
    );
    h.click_on("gate-log-stage-g1-1");
    assert!(row_shows(&mut h, 20));
    assert!(drawn(&mut h, "follow-tab-follow-g1"), "it follows no more");
}

#[gpui::test]
fn a_click_on_a_failure_goes_to_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = failed(cx, &dir, &[1000, 1500]);
    h.click_on("gate-log-failure-g1-1");
    assert!(row_shows(&mut h, 1500));
    assert!(!row_shows(&mut h, 1000));
    assert!(drawn(&mut h, "follow-tab-follow-g1"));
}

#[gpui::test]
fn a_failed_run_that_lists_no_failure_says_so(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = failed(cx, &dir, &[]);
    assert!(drawn(&mut h, "gate-log-failures-note-g1"));
    assert!(!drawn(&mut h, "gate-log-failure-g1-0"));
    assert!(row_shows(&mut h, 2989), "at the command's last line");
    assert_eq!(following(&mut h), Some(false));
}

#[gpui::test]
fn a_narrow_tab_opens_its_outline_over_the_log(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = failed(cx, &dir, &[1000, 1500]);
    assert!(
        !drawn(&mut h, "gate-log-outline-g1"),
        "no button beside the list"
    );
    h.cx.simulate_resize(size(px(900.0), px(800.0)));
    assert!(h.bounds("follow-tab-g1").size.width < px(720.0));
    assert!(!drawn(&mut h, "gate-log-side-g1"));

    h.click_on("gate-log-outline-g1");
    assert!(drawn(&mut h, "gate-log-side-g1"));
    h.click_on("gate-log-failure-g1-1");
    assert!(row_shows(&mut h, 1500), "a click goes there");
    assert!(!drawn(&mut h, "gate-log-side-g1"), "and closes it");

    h.click_on("gate-log-outline-g1");
    h.click_on("gate-log-outline-g1");
    assert!(!drawn(&mut h, "gate-log-side-g1"), "the button closes it");
    h.click_on("gate-log-outline-g1");
    h.click_on("follow-tab-header-g1");
    assert!(
        !drawn(&mut h, "gate-log-side-g1"),
        "a press outside closes it"
    );
    h.click_on("gate-log-outline-g1");
    h.keys("escape");
    assert!(!drawn(&mut h, "gate-log-side-g1"), "Esc closes it");
}

#[gpui::test]
fn a_refused_view_shows_the_note_of_its_code(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = shown(cx, &dir, &VIEWS);
    let mut notes = Vec::new();
    for code in [Some(NOT_FOUND), Some(LOG_OVERWRITTEN), None] {
        let id = views(&h.sent()).pop().expect("the view is asked for");
        h.send(DaemonMessage::Error {
            message: "no such run".to_owned(),
            code: code.map(str::to_owned),
            request_id: Some(id),
        });
        assert!(drawn(&mut h, "follow-tab-refused-g1"), "{code:?}");
        notes.push(note(&mut h).expect("a refused tab shows a note"));
        gate_daemon(&mut h, &dir, &VIEWS);
    }
    assert_ne!(notes[0], notes[1], "each code has words of its own");
    assert_eq!(notes[2], "no such run", "any other shows the daemon's");
}

#[gpui::test]
fn a_reconnect_asks_again_and_keeps_the_lines_meanwhile(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = going(cx, &dir);
    let before = in_view(&mut h);
    assert_ne!(before, [""; 0], "the end is held");
    h.sent();
    gate_daemon(&mut h, &dir, &VIEWS);
    assert_eq!(views(&h.sent()).len(), 1);
    assert_eq!(in_view(&mut h), before);
    h.send(lines(run, 3000..3001, 3001, None));
    assert_eq!(in_view(&mut h), before, "an older view's line is dropped");
    h.send(first_lines(run, 50, None));
    assert!(row_shows(&mut h, 49), "the new view starts over");
}

#[gpui::test]
fn closing_the_last_tab_stops_the_view(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = going(cx, &dir);
    h.sent();
    h.send(DaemonMessage::TabRemoved {
        tab_id: "g1".to_owned(),
    });
    assert_eq!(count(&h.sent(), is_unview), 1);
}

/// Answers the history the ended run's tab asked for with the run, failed but
/// for what `change` makes of it.
fn answer_history(
    h: &mut Harness<'_>,
    (pid, started): Run,
    change: impl FnOnce(&mut GateHistoryRun),
) {
    let sent = h.sent();
    let request_id = sent
        .iter()
        .find_map(|msg| match msg {
            ClientMessage::GateHistory { request_id } => request_id.clone(),
            _ => None,
        })
        .expect("the ended run's tab asks for the history");
    let mut entry = gate_history_run(pid, "cargo nextest run", "repo", 0, GateRunState::Failed, 1);
    entry.started = Some(started);
    change(&mut entry);
    h.send(gate_history_msg(
        Some(request_id),
        vec![entry],
        Vec::new(),
        Vec::new(),
    ));
}

#[gpui::test]
fn a_log_overwritten_later_shows_the_note_and_stops_the_view(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = going(cx, &dir);
    h.sent();
    h.send(gate_state_msg(Some(gate_state("BOX"))));
    answer_history(&mut h, run, |entry| entry.log_overwritten = true);
    assert_eq!(count(&h.sent(), is_unview), 1);
    assert!(drawn(&mut h, "follow-tab-refused-g1"));
    assert!(!drawn(&mut h, "gate-log-rows-g1"));
}

#[gpui::test]
fn a_popped_out_tab_draws_the_view(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = failed(cx, &dir, &[2500]);
    h.right_click_on("tab-g1");
    h.click_on("tab-menu-popout");
    let mut popout = h.popout_window();
    popout.run_until_parked_with_frame();
    for part in ["gate-log-rows-g1", "gate-log-row-g1-2500"] {
        assert!(popout.debug_bounds(part).is_some(), "{part} is drawn");
    }
    assert!(in_view(&mut h).contains(&"line 2500".to_owned()));
}

/// The stages tab `g1` lists: how long each took, and the marked one.
fn stages(h: &mut Harness<'_>) -> (Vec<String>, Option<usize>) {
    h.cx.run_until_parked_with_frame();
    let listed = h.root(|root, _| root.gate_log_stages("g1"));
    let marked = listed.iter().position(|(_, marked)| *marked);
    (listed.into_iter().map(|(took, _)| took).collect(), marked)
}

#[gpui::test]
fn a_stage_left_open_by_a_run_that_is_over_counts_to_the_last_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = going(cx, &dir);
    let mut msg = outline(run, &[], 3000);
    if let DaemonMessage::GateLogOutline {
        begun_at, stages, ..
    } = &mut msg
    {
        *begun_at = Some(Utc::now() - chrono::Duration::hours(25));
        stages.truncate(2);
        stages[1].open_since_ms = Some(5000);
    }
    h.send(msg);
    let (took, _) = stages(&mut h);
    assert!(
        took[1].starts_with("24h "),
        "running: to the clock: {took:?}"
    );

    h.sent();
    h.send(gate_state_msg(Some(gate_state("BOX"))));
    answer_history(&mut h, run, |entry| entry.state = GateRunState::Abandoned);
    // 2 s in its finished stretch, and from 5 s to line 2999 at 29.99 s.
    let (took, _) = stages(&mut h);
    assert_eq!(took[1], "27s", "over: to the last line");
}

#[gpui::test]
fn a_tab_sent_to_a_failure_marks_the_stage_it_is_in(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = failed(cx, &dir, &[21, 1000]);
    assert_eq!(
        stages(&mut h).1,
        Some(1),
        "opened at it, though the row on top is Waited's"
    );
    h.click_on("gate-log-failure-g1-1");
    assert_eq!(stages(&mut h).1, Some(1));
    h.click_on("gate-log-failure-g1-0");
    assert_eq!(stages(&mut h).1, Some(1));
}

/// The right edge and the width of the element tagged `selector`, in pixels.
fn edge_and_width(h: &mut Harness<'_>, selector: &str) -> (f32, f32) {
    let bounds = h.bounds(selector);
    assert!(bounds.size.width > px(0.0), "{selector} is drawn");
    (bounds.right() / px(1.0), bounds.size.width / px(1.0))
}

#[gpui::test]
fn the_headers_buttons_stay_inside_a_640_px_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = going(cx, &dir);
    let (pid, started) = run;
    h.send(DaemonMessage::TabUpdated {
        tab: TabEntry {
            id: "g1".to_owned(),
            name: "cargo nextest run --workspace --cargo-profile test-release".repeat(2),
            content: TabContent::Follow {
                source: FollowSource::GateLog { pid, started },
                host: None,
            },
            created_at: Utc::now(),
            picked_layout: None,
        },
    });
    let (_, header) = edge_and_width(&mut h, "follow-tab-header-g1");
    let copy = edge_and_width(&mut h, "follow-tab-copy-path-g1").1;
    let open = edge_and_width(&mut h, "follow-tab-open-g1").1;
    let slot = edge_and_width(&mut h, "gate-log-slot-g1").1;
    h.cx.simulate_resize(size(px(1600.0 - header + 900.0), px(800.0)));
    assert_eq!(
        edge_and_width(&mut h, "gate-log-slot-g1").1,
        slot,
        "the name gives way before the slot"
    );
    h.cx.simulate_resize(size(px(1600.0 - header + 640.0), px(800.0)));
    h.cx.run_until_parked_with_frame();
    wheel(&mut h, 2000.0);
    let (edge, narrow) = edge_and_width(&mut h, "follow-tab-header-g1");
    assert!((narrow - 640.0).abs() < 1.0, "the tab is {narrow} px wide");
    for button in [
        "gate-log-find-open-g1",
        "gate-log-outline-g1",
        "follow-tab-follow-g1",
        "follow-tab-copy-path-g1",
        "follow-tab-open-g1",
    ] {
        let (right, _) = edge_and_width(&mut h, button);
        assert!(right <= edge, "{button} ends at {right}, the tab at {edge}");
    }
    let kept = [
        edge_and_width(&mut h, "follow-tab-copy-path-g1").1,
        edge_and_width(&mut h, "follow-tab-open-g1").1,
    ];
    assert_eq!(kept, [copy, open], "the buttons keep their width");
}

#[gpui::test]
fn a_clicked_stage_is_marked_until_the_log_is_scrolled(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown(cx, &dir, &VIEWS);
    h.send(first_lines(run, 3000, None));
    let mut msg = outline(run, &[], 2999);
    if let DaemonMessage::GateLogOutline { stages, .. } = &mut msg {
        stages[1].line = 3;
    }
    h.send(msg);
    h.click_on("gate-log-stage-g1-1");
    assert_eq!(
        stages(&mut h).1,
        Some(1),
        "though the row on top is Waited's"
    );
    h.click_on("gate-log-stage-g1-2");
    assert_eq!(stages(&mut h).1, Some(2), "though the list ends before it");
    h.click_on("gate-log-stage-g1-1");
    wheel(&mut h, 1_000_000.0);
    assert_eq!(stages(&mut h).1, Some(0), "scrolled: the top row's");

    h.click_on("gate-log-stage-g1-0");
    h.click_on("follow-tab-follow-g1");
    assert_eq!(stages(&mut h).1, Some(1), "following: the top row's");
}

/// Clicks what `selector` tags in pop-out `popout`.
fn click_in(popout: &mut VisualTestContext, selector: &'static str) {
    popout.run_until_parked_with_frame();
    let at = popout.debug_bounds(selector).expect("it is drawn").center();
    popout.simulate_click(at, Modifiers::none());
    popout.run_until_parked_with_frame();
}

#[gpui::test]
fn esc_closes_the_outline_of_its_own_window_only(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").build());
    let (mut h, run) = shown_over(cx, &dir, &VIEWS, &fixture);
    h.send(first_lines(run, 3000, FAILED));
    h.send(outline(run, &[1000], 2990));
    h.right_click_on("tab-g1");
    h.click_on("tab-menu-popout");
    let mut popout = h.popout_window();
    popout.simulate_resize(size(px(640.0), px(500.0)));
    // The frame that measures the narrow tab, before the one that draws it.
    popout.run_until_parked_with_frame();
    click_in(&mut popout, "gate-log-outline-g1");
    assert!(
        popout.debug_bounds("gate-log-side-g1").is_some(),
        "it opens"
    );

    h.click_on("tab-t1");
    let history = h.scrollback_requests("s1");
    assert!(!history.is_empty(), "the terminal attaches");
    h.answer_scrollback("s1", b"");
    let cell = h.cell_center("p1", 0, 0);
    h.click(cell, Modifiers::none());
    h.sent();
    h.keys("escape");
    assert_eq!(h.sent_input("s1"), b"\x1b", "the terminal has the key");
    popout.run_until_parked_with_frame();
    assert!(
        popout.debug_bounds("gate-log-side-g1").is_some(),
        "the pop-out's outline stays open"
    );

    popout.simulate_keystrokes("escape");
    popout.run_until_parked_with_frame();
    assert!(
        popout.debug_bounds("gate-log-side-g1").is_none(),
        "its own Esc closes it"
    );
}
