//! Gate log tab specs: a follow tab of a gate run's log asks This PC's
//! daemon for the log once, shows its lines as they arrive, stops the follow
//! when it closes, says so when the daemon cannot follow gate logs, and
//! opens the claim's log in the default app from its header.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use std::path::PathBuf;

use crate::support;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{DateTime, Utc};
use gpui::TestAppContext;
use protocol::{
    ClientMessage, DaemonMessage, FEATURE_GATE_LOG_TAIL, FEATURE_GATE_STATE, FollowSource,
    TabContent, TabEntry,
};
use support::{Fixture, Harness, Opened, TestDir, gate_state_full, gate_state_msg};

/// The gate run the tab follows: heavy-0's claim in [`gate_state_full`].
struct Run {
    pid: u32,
    started: DateTime<Utc>,
    log: PathBuf,
}

/// This PC reconnected with `features` and pushed [`gate_state_full`],
/// whose heavy-0 claim logs to a file under `dir`; everything sent so far
/// drained.
fn gate_daemon(h: &mut Harness<'_>, dir: &TestDir, features: &[&str]) -> Run {
    let log = dir.path().join("gate.log");
    std::fs::write(&log, "done\n").expect("write the gate's log");
    let state = gate_state_full("BOX", &log);
    let claim = state.pools[0].slots[0]
        .claim
        .clone()
        .expect("heavy-0 holds a claim");
    h.reconnect_with_features(features);
    h.send(gate_state_msg(Some(state)));
    h.sent();
    Run {
        pid: claim.pid.expect("the claim names its pid"),
        started: claim.started.expect("the claim names its start"),
        log,
    }
}

/// A gate log tab `g1` of `run`.
fn gate_tab(run: &Run) -> TabEntry {
    TabEntry {
        id: "g1".to_owned(),
        name: "cargo nextest run".to_owned(),
        content: TabContent::Follow {
            source: FollowSource::GateLog {
                pid: run.pid,
                started: run.started,
            },
            host: None,
        },
        created_at: Utc::now(),
        picked_layout: None,
    }
}

/// The request ids of the `TailGateLog`s for `run` among `sent`.
fn tail_requests(sent: &[ClientMessage], run: &Run) -> Vec<String> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::TailGateLog {
                pid,
                started,
                request_id,
            } if *pid == run.pid && *started == run.started => {
                Some(request_id.clone().unwrap_or_default())
            }
            _ => None,
        })
        .collect()
}

fn gate_log_tail(run: &Run, data: &[u8], reset: bool) -> DaemonMessage {
    DaemonMessage::GateLogTail {
        pid: run.pid,
        started: run.started,
        data_b64: B64.encode(data),
        offset: 0,
        reset,
    }
}

fn lines(h: &mut Harness<'_>) -> Option<Vec<String>> {
    h.root(|root, _| root.follow_tab_lines("g1"))
}

fn note(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.follow_tab_note("g1"))
}

/// Whether an element tagged `selector` was painted.
fn drawn(h: &mut Harness<'_>, selector: &'static str) -> bool {
    h.cx.run_until_parked();
    h.cx.debug_bounds(selector).is_some()
}

/// A daemon that follows gate logs, with tab `g1` arrived and shown.
fn shown_tab<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> (Harness<'a>, Run) {
    let mut h = Harness::with(cx, dir, &Fixture::default());
    let run = gate_daemon(&mut h, dir, &[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    h.click_on("tab-g1");
    (h, run)
}

#[gpui::test]
fn a_gate_log_tab_shows_the_logs_lines(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown_tab(cx, &dir);
    assert!(drawn(&mut h, "follow-tab-g1"), "the body is drawn");
    assert!(drawn(&mut h, "follow-tab-header-g1"), "the header is drawn");
    assert_eq!(
        note(&mut h).as_deref(),
        Some("Waiting for the gate's log\u{2026}")
    );
    h.send(gate_log_tail(&run, b"\x1b[32mone\x1b[0m\r\ntwo\n", true));
    h.send(gate_log_tail(&run, b"three\n", false));
    assert_eq!(
        lines(&mut h),
        Some(vec!["one".to_owned(), "two".to_owned(), "three".to_owned()])
    );
    assert_eq!(note(&mut h), None);
    assert!(drawn(&mut h, "follow-tab-lines-g1"), "the lines are drawn");
}

#[gpui::test]
fn a_gate_log_tab_asks_for_its_log_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let run = gate_daemon(&mut h, &dir, &[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    let sent = h.sent();
    let requests = tail_requests(&sent, &run);
    assert_eq!(requests.len(), 1, "one TailGateLog: {sent:?}");
    assert!(
        requests.iter().all(|id| !id.is_empty()),
        "it carries a request id"
    );
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    h.click_on("tab-g1");
    h.send(gate_log_tail(&run, b"one\n", true));
    let sent = h.sent();
    assert!(
        tail_requests(&sent, &run).is_empty(),
        "nothing more is asked: {sent:?}"
    );
}

#[gpui::test]
fn closing_a_gate_log_tab_untails_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown_tab(cx, &dir);
    h.send(gate_log_tail(&run, b"one\n", true));
    h.sent();
    h.send(DaemonMessage::TabRemoved {
        tab_id: "g1".to_owned(),
    });
    let sent = h.sent();
    let untails = sent
        .iter()
        .filter(|msg| {
            matches!(msg, ClientMessage::UntailGateLog { pid, started }
                if *pid == run.pid && *started == run.started)
        })
        .count();
    assert_eq!(untails, 1, "the tab's follow stops: {sent:?}");
}

#[gpui::test]
fn a_daemon_without_gate_log_tail_shows_the_note(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let run = gate_daemon(&mut h, &dir, &[FEATURE_GATE_STATE]);
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    let sent = h.sent();
    assert!(
        tail_requests(&sent, &run).is_empty(),
        "nothing is asked: {sent:?}"
    );
    h.click_on("tab-g1");
    assert!(drawn(&mut h, "follow-tab-g1"));
    assert_eq!(
        note(&mut h).as_deref(),
        Some("This PC's daemon does not follow gate logs")
    );
}

#[gpui::test]
fn open_in_default_app_opens_the_claims_log(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown_tab(cx, &dir);
    h.click_on("follow-tab-open-g1");
    assert_eq!(h.opened(), [Opened::DefaultApp(run.log.clone())]);
    h.click_on("follow-tab-copy-path-g1");
    assert_eq!(h.clipboard(), Some(run.log.display().to_string()));
}

#[gpui::test]
fn a_gate_log_tab_waits_for_gate_state_before_asking(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let log = dir.path().join("gate.log");
    std::fs::write(&log, "done\n").expect("write the gate's log");
    let state = gate_state_full("BOX", &log);
    let claim = state.pools[0].slots[0]
        .claim
        .clone()
        .expect("heavy-0 holds a claim");
    let run = Run {
        pid: claim.pid.expect("the claim names its pid"),
        started: claim.started.expect("the claim names its start"),
        log,
    };
    h.reconnect_with_features(&[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.sent();
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    let sent = h.sent();
    assert!(
        tail_requests(&sent, &run).is_empty(),
        "nothing is asked before a gate state: {sent:?}"
    );
    h.click_on("tab-g1");
    assert_eq!(
        note(&mut h).as_deref(),
        Some("Waiting for the gate's log\u{2026}")
    );
    h.send(gate_state_msg(Some(state)));
    let sent = h.sent();
    assert_eq!(
        tail_requests(&sent, &run).len(),
        1,
        "the first gate state asks once: {sent:?}"
    );
}
