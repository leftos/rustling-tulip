//! Gate log tab specs: a follow tab of a gate run's log asks This PC's
//! daemon for the log once, shows its lines as they arrive, stops the follow
//! when it closes, says so when the daemon cannot follow gate logs, and
//! opens the claim's log in the default app from its header. Its header
//! names the slot and how the run stands, keeps its buttons once the run
//! ends, shows a failed run's banner and Follow while scrolled up, and a run
//! the daemon no longer knows says so in words. A run on a remote host is
//! followed through that host, apart from a run of the same pid and start
//! here, and its path is never opened on This PC.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use std::path::PathBuf;
use std::sync::Arc;

use crate::support;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{DateTime, Utc};
use gpui::TestAppContext;
use gpui::{Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px};
use protocol::{
    ClientMessage, DaemonMessage, FEATURE_GATE_LOG_TAIL, FEATURE_GATE_STATE, FollowSource,
    GateRunState, TabContent, TabEntry,
};
use rustling_tulip_native::{Connection, NetEvent};
use support::{
    Fixture, Harness, Opened, REMOTE, TestDir, gate_history_msg, gate_history_run, gate_state_full,
    gate_state_msg, saved_remote, saved_remote_over,
};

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
    h.cx.run_until_parked_with_frame();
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

fn chip(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.follow_tab_chip("g1"))
}

fn banner(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.follow_tab_banner("g1"))
}

/// This PC pushes [`gate_state_full`] with heavy-0's claim gone: the run
/// ended.
fn run_ends(h: &mut Harness<'_>, dir: &TestDir) {
    let mut state = gate_state_full("BOX", &dir.path().join("gate.log"));
    let slot = &mut state.pools[0].slots[0];
    slot.claim = None;
    slot.state = protocol::GateSlotState::Free;
    h.send(gate_state_msg(Some(state)));
}

/// Answers the pending `GateHistory` among `sent` with `run`'s history
/// entry in `state`.
fn answer_history(h: &mut Harness<'_>, run: &Run, state: GateRunState) {
    let sent = h.sent();
    let request_id = sent
        .iter()
        .find_map(|msg| match msg {
            ClientMessage::GateHistory { request_id } => request_id.clone(),
            _ => None,
        })
        .expect("the ended run's tab asks for the history");
    let mut entry = gate_history_run(run.pid, "cargo nextest run", "repo", 0, state, 1);
    entry.started = Some(run.started);
    h.send(gate_history_msg(
        Some(request_id),
        vec![entry],
        Vec::new(),
        Vec::new(),
    ));
}

#[gpui::test]
fn a_running_gate_tab_shows_running_and_its_slot(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _run) = shown_tab(cx, &dir);
    assert!(drawn(&mut h, "follow-tab-state-g1"), "the chip is drawn");
    let text = chip(&mut h).expect("a running run has a chip");
    assert!(text.starts_with("Running \u{b7} "), "{text}");
    assert_eq!(
        h.root(|root, _| root.follow_tab_slot("g1")).as_deref(),
        Some("heavy 0")
    );
    assert_eq!(banner(&mut h), None);
}

#[gpui::test]
fn a_failed_gate_tab_shows_the_failed_chip_and_banner(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown_tab(cx, &dir);
    h.sent();
    run_ends(&mut h, &dir);
    assert_eq!(chip(&mut h).as_deref(), Some("Ended"), "no result yet");
    answer_history(&mut h, &run, GateRunState::Failed);
    assert_eq!(chip(&mut h).as_deref(), Some("Failed \u{b7} 1m 48s"));
    assert_eq!(
        banner(&mut h).as_deref(),
        Some("The gate failed with exit 1.")
    );
    assert!(drawn(&mut h, "follow-tab-banner-g1"), "the banner is drawn");
}

#[gpui::test]
fn a_passed_gate_tab_shows_passed_and_no_banner(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown_tab(cx, &dir);
    h.sent();
    run_ends(&mut h, &dir);
    answer_history(&mut h, &run, GateRunState::Ok);
    assert_eq!(chip(&mut h).as_deref(), Some("Passed \u{b7} 1m 48s"));
    assert_eq!(banner(&mut h), None);
    assert!(!drawn(&mut h, "follow-tab-banner-g1"), "no banner is drawn");
}

#[gpui::test]
fn copy_path_still_works_after_the_run_ends(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown_tab(cx, &dir);
    run_ends(&mut h, &dir);
    h.click_on("follow-tab-copy-path-g1");
    assert_eq!(h.clipboard(), Some(run.log.display().to_string()));
    assert_eq!(
        h.root(|root, _| root.follow_tab_slot("g1")).as_deref(),
        Some("heavy 0"),
        "the slot stays too"
    );
}

#[gpui::test]
fn scrolling_up_shows_follow_and_follow_resumes(cx: &mut TestAppContext) {
    use std::fmt::Write as _;

    let dir = TestDir::new();
    let (mut h, run) = shown_tab(cx, &dir);
    let mut long = String::new();
    for n in 0..200 {
        let _ = writeln!(long, "line-{n}");
    }
    h.send(gate_log_tail(&run, long.as_bytes(), true));
    assert!(drawn(&mut h, "follow-tab-lines-g1"));
    assert!(
        !drawn(&mut h, "follow-tab-follow-g1"),
        "following: no Follow"
    );
    let viewport = h.bounds("follow-tab-lines-g1");
    h.cx.simulate_event(ScrollEvent {
        position: viewport.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(1_000_000.0))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    h.cx.run_until_parked_with_frame();
    assert_eq!(
        h.root(|root, _| root.follow_tab_following("g1")),
        Some(false)
    );
    assert!(drawn(&mut h, "follow-tab-follow-g1"), "scrolled up: Follow");
    h.click_on("follow-tab-follow-g1");
    assert_eq!(
        h.root(|root, _| root.follow_tab_following("g1")),
        Some(true)
    );
}

#[gpui::test]
fn an_unknown_gate_run_shows_the_plain_refusal(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let run = gate_daemon(&mut h, &dir, &[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    let sent = h.sent();
    let request = tail_requests(&sent, &run)
        .pop()
        .expect("the tab asks for its log");
    h.click_on("tab-g1");
    h.send(DaemonMessage::Error {
        message: format!("unknown gate run: pid {} started {}", run.pid, run.started),
        code: Some(protocol::error_codes::NOT_FOUND.to_owned()),
        request_id: Some(request),
    });
    assert_eq!(
        note(&mut h).as_deref(),
        Some("This PC's daemon no longer knows this gate run, so its log cannot be followed.")
    );
}

fn repaints(h: &mut Harness<'_>) -> usize {
    h.root(|root, _| root.gates_repaints())
}

#[gpui::test]
fn a_running_gate_tab_repaints_every_second_with_the_panel_shown(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _run) = shown_tab(cx, &dir);
    // Every claim and wait of the state is over a minute old and no history
    // has come, so the panel alone would repaint every 30 s.
    h.click_on("activity-gates");
    let before = repaints(&mut h);
    h.advance(std::time::Duration::from_secs(1));
    assert_eq!(
        repaints(&mut h),
        before + 1,
        "the running gate's tab repaints every second"
    );
}

#[gpui::test]
fn switching_back_to_a_running_gate_tab_rearms_its_repaint(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown_tab(cx, &dir);
    let other = TabEntry {
        id: "g2".to_owned(),
        name: "cargo fmt".to_owned(),
        content: TabContent::Follow {
            source: FollowSource::GateLog {
                // No claim of the state has this pid: not running.
                pid: run.pid + 1000,
                started: run.started,
            },
            host: None,
        },
        created_at: Utc::now(),
        picked_layout: None,
    };
    h.send(DaemonMessage::TabUpdated { tab: other });
    h.click_on("tab-g2");
    let away = repaints(&mut h);
    h.advance(std::time::Duration::from_secs(2));
    assert_eq!(repaints(&mut h), away, "no repaint while another tab shows");
    h.click_on("tab-g1");
    let back = repaints(&mut h);
    h.advance(std::time::Duration::from_secs(1));
    assert_eq!(
        repaints(&mut h),
        back + 1,
        "back on the running gate's tab, with no GateState push, it repaints each second"
    );
}

/// [`REMOTE`]'s gate log tab `g2` of `run`.
fn remote_tab(run: &Run) -> TabEntry {
    let mut tab = gate_tab(run);
    "g2".clone_into(&mut tab.id);
    if let TabContent::Follow { host, .. } = &mut tab.content {
        *host = Some(REMOTE.to_owned());
    }
    tab
}

/// [`REMOTE`] reconnected with `features` and pushed the gate state This PC
/// did, so both hold a run of the same pid and start; tabs `g1` of This PC's
/// and `g2` of [`REMOTE`]'s arrived. Everything sent so far is unread on
/// [`REMOTE`] only.
fn same_run_on_two_hosts<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    features: &[&str],
) -> (Harness<'a>, Run) {
    let mut h = saved_remote_over(cx, dir, &Fixture::default(), &[]);
    h.reconnect_with_features(&[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    let log = dir.path().join("gate.log");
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
    h.send(gate_state_msg(Some(state.clone())));
    let mut host = h.host(&saved_remote());
    host.connect_with_features(features);
    host.send(gate_state_msg(Some(state)));
    host.sent();
    for tab in [gate_tab(&run), remote_tab(&run)] {
        h.send(DaemonMessage::TabUpdated { tab });
    }
    h.sent();
    (h, run)
}

#[gpui::test]
fn the_same_run_key_on_two_hosts_is_two_tabs_of_their_own(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let features = [FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL];
    let (mut h, run) = same_run_on_two_hosts(cx, &dir, &features);
    let asked = h.host(&saved_remote()).sent();
    assert_eq!(tail_requests(&asked, &run).len(), 1, "{asked:?}");

    h.send(gate_log_tail(&run, b"here\n", true));
    h.host(&saved_remote())
        .send(gate_log_tail(&run, b"there\n", true));
    let lines_of = |h: &mut Harness<'_>, tab: &str| h.root(|root, _| root.follow_tab_lines(tab));
    assert_eq!(lines_of(&mut h, "g1"), Some(vec!["here".to_owned()]));
    assert_eq!(lines_of(&mut h, "g2"), Some(vec!["there".to_owned()]));

    run_ends(&mut h, &dir);
    assert_eq!(chip(&mut h).as_deref(), Some("Ended"));
    let remote_chip = h.root(|root, _| root.follow_tab_chip("g2"));
    assert!(
        remote_chip
            .as_ref()
            .is_some_and(|text| text.starts_with("Running \u{b7} ")),
        "the other host's run goes on: {remote_chip:?}"
    );

    h.send(DaemonMessage::TabRemoved {
        tab_id: "g2".to_owned(),
    });
    let untails = |sent: Vec<ClientMessage>| {
        sent.iter()
            .filter(|msg| matches!(msg, ClientMessage::UntailGateLog { .. }))
            .count()
    };
    assert_eq!(untails(h.host(&saved_remote()).sent()), 1);
    assert_eq!(untails(h.sent()), 0, "This PC's follow goes on");
}

#[gpui::test]
fn a_remote_log_tab_never_offers_the_default_app(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let features = [FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL];
    let (mut h, run) = same_run_on_two_hosts(cx, &dir, &features);
    h.click_on("tab-g2");
    assert!(drawn(&mut h, "follow-tab-header-g2"));
    assert!(drawn(&mut h, "follow-tab-host-g2"), "the host is named");
    assert!(!drawn(&mut h, "follow-tab-open-g2"));
    h.click_on("follow-tab-copy-path-g2");
    assert_eq!(h.clipboard(), Some(run.log.display().to_string()));
    h.click_on("tab-g1");
    assert!(drawn(&mut h, "follow-tab-open-g1"), "This PC's still does");
    assert!(!drawn(&mut h, "follow-tab-host-g1"));
}

#[gpui::test]
fn a_remote_log_tabs_words_name_its_host(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = same_run_on_two_hosts(cx, &dir, &[FEATURE_GATE_STATE]);
    let note_of = |h: &mut Harness<'_>| h.root(|root, _| root.follow_tab_note("g2"));
    assert_eq!(
        note_of(&mut h).as_deref(),
        Some("box's daemon does not follow gate logs")
    );

    let mut host = h.host(&saved_remote());
    host.connect_with_features(&[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    host.send(gate_state_msg(Some(gate_state_full("BOX", &run.log))));
    let asked = host.sent();
    let request_id = tail_requests(&asked, &run)
        .into_iter()
        .next()
        .expect("the reconnected host is asked for the log");
    host.send(DaemonMessage::Error {
        message: "unknown gate run".to_owned(),
        request_id: Some(request_id),
        code: Some(protocol::error_codes::NOT_FOUND.to_owned()),
    });
    assert_eq!(
        note_of(&mut h).as_deref(),
        Some("box's daemon no longer knows this gate run, so its log cannot be followed.")
    );
}

/// A Tailscale that sees no peers: Connections lists only the saved hosts.
struct NoPeers;

impl rustling_tulip_native::connection_picker::PeerSource for NoPeers {
    fn status(&self) -> Result<tailnet::Status, tailnet::TailnetError> {
        Ok(tailnet::Status::default())
    }
}

#[gpui::test]
fn a_hosts_claims_outlive_a_drop_and_go_when_it_is_forgotten(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let features = [FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL];
    let (mut h, _run) = same_run_on_two_hosts(cx, &dir, &features);
    let slot = |h: &mut Harness<'_>, tab: &str| h.root(|root, _| root.follow_tab_slot(tab));
    h.host(&saved_remote())
        .event(NetEvent::State(Connection::for_target(saved_remote())));
    assert_eq!(slot(&mut h, "g2").as_deref(), Some("heavy 0"), "kept");

    h.root_update(|root, _, _| root.set_peer_source(Arc::new(NoPeers)));
    h.click_on("footer-connections");
    h.click_on(&format!("connections-forget-{REMOTE}"));
    assert_eq!(slot(&mut h, "g2"), None, "forgotten with the host");
    assert_eq!(slot(&mut h, "g1").as_deref(), Some("heavy 0"));
}

/// The id of the `GateHistory` the client sent since the last read, asked
/// again 15 s later when none was.
fn history_id(h: &mut Harness<'_>) -> String {
    let ask = |h: &mut Harness<'_>| {
        h.sent().into_iter().find_map(|msg| match msg {
            ClientMessage::GateHistory { request_id } => request_id,
            _ => None,
        })
    };
    if let Some(id) = ask(h) {
        return id;
    }
    h.advance(std::time::Duration::from_secs(15));
    ask(h).expect("the history is asked for")
}

/// Answers the client's next `GateHistory` with `run` alone.
fn history_shows(h: &mut Harness<'_>, run: &protocol::GateHistoryRun) {
    let id = history_id(h);
    h.send(gate_history_msg(
        Some(id),
        vec![run.clone()],
        Vec::new(),
        Vec::new(),
    ));
}

/// The gate log sources of the `OpenFollowTab`s sent since the last read.
fn opens(h: &mut Harness<'_>) -> Vec<FollowSource> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenFollowTab { source, .. } => Some(source),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn a_queued_runs_tab_follows_it_into_running_and_ended(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    gate_daemon(&mut h, &dir, &[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.click_on("activity-gates");
    let ended = {
        let mut run = gate_history_run(4200, "cargo clippy", "other", 0, GateRunState::Ok, 0);
        run.log = Some(dir.path().join("q.log").display().to_string());
        run
    };
    let mut queued = ended.clone();
    queued.state = GateRunState::Running;
    queued.running = true;
    queued.started = None;
    queued.slot = None;
    queued.held_seconds = None;
    queued.status = None;
    let run = Run {
        pid: 4200,
        started: queued.process_start.expect("the run has a process start"),
        log: dir.path().join("q.log"),
    };
    let source = FollowSource::GateLog {
        pid: run.pid,
        started: run.started,
    };
    history_shows(&mut h, &queued);
    h.click_on("gates-queue-0");
    assert_eq!(opens(&mut h), std::slice::from_ref(&source));
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    h.click_on("tab-g1");
    assert_eq!(chip(&mut h).as_deref(), Some("Queued"));
    assert_eq!(h.root(|root, _| root.follow_tab_slot("g1")), None);
    h.click_on("follow-tab-copy-path-g1");
    assert_eq!(h.clipboard(), Some(run.log.display().to_string()));

    // The run takes heavy 0; the history still shows it queued.
    let mut state = gate_state_full("BOX", &run.log);
    state.queue.clear();
    state.pools[0].waiting.clear();
    let claim = state.pools[0].slots[0]
        .claim
        .as_mut()
        .expect("heavy-0 holds a claim");
    claim.pid = Some(run.pid);
    claim.started = ended.started;
    h.send(gate_state_msg(Some(state)));
    let text = chip(&mut h).expect("a running run has a chip");
    assert!(text.starts_with("Running \u{b7} "), "{text}");
    assert_eq!(
        h.root(|root, _| root.follow_tab_slot("g1")).as_deref(),
        Some("heavy 0")
    );
    h.sent();
    h.click_on("gates-slot-heavy-0");
    assert_eq!(
        opens(&mut h),
        std::slice::from_ref(&source),
        "the busy row focuses the queued run's tab"
    );

    run_ends(&mut h, &dir);
    assert_eq!(chip(&mut h).as_deref(), Some("Ended"), "no result yet");
    history_shows(&mut h, &ended);
    assert_eq!(chip(&mut h).as_deref(), Some("Passed \u{b7} 1m 48s"));
    assert_eq!(
        h.root(|root, _| root.follow_tab_slot("g1")).as_deref(),
        Some("heavy 0")
    );
    h.sent();
    h.click_on("gates-recent-0");
    assert_eq!(opens(&mut h), [source], "and so does its recent row");
}

#[gpui::test]
fn a_finished_runs_tab_reads_its_header_from_the_history(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    gate_daemon(&mut h, &dir, &[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.click_on("activity-gates");
    let mut entry = gate_history_run(6001, "cargo test", "repo", 1, GateRunState::Failed, 5);
    let run = Run {
        pid: 6001,
        started: entry.started.expect("a finished run has a start"),
        log: dir.path().join("old.log"),
    };
    entry.log = Some(run.log.display().to_string());
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    h.click_on("tab-g1");
    assert_eq!(chip(&mut h), None, "nothing knows the run yet");
    history_shows(&mut h, &entry);
    assert_eq!(chip(&mut h).as_deref(), Some("Failed \u{b7} 1m 48s"));
    assert_eq!(
        banner(&mut h).as_deref(),
        Some("The gate failed with exit 1.")
    );
    assert_eq!(
        h.root(|root, _| root.follow_tab_slot("g1")).as_deref(),
        Some("heavy 1")
    );
    h.click_on("follow-tab-copy-path-g1");
    assert_eq!(h.clipboard(), Some(run.log.display().to_string()));
}

/// Gate 4200's run in the history, going since its process started seven
/// minutes ago and waiting for a slot, logging to `log`.
fn queued_entry(log: &std::path::Path) -> protocol::GateHistoryRun {
    let mut run = gate_history_run(4200, "cargo clippy", "other", 0, GateRunState::Running, 0);
    run.process_start = Some(Utc::now() - chrono::Duration::minutes(7));
    run.log = Some(log.display().to_string());
    run.running = true;
    run.started = None;
    run.slot = None;
    run.held_seconds = None;
    run
}

/// [`gate_state_full`] with nothing waiting, no remote claim and heavy 0
/// free.
fn quiet_state(log: &std::path::Path) -> protocol::GateState {
    let mut state = gate_state_full("BOX", log);
    state.queue.clear();
    state.pools[0].waiting.clear();
    if let Some(remote) = &mut state.remote {
        remote.slots[0].claim = None;
        remote.slots[0].state = protocol::GateSlotState::Free;
    }
    state.pools[0].slots[0].claim = None;
    state.pools[0].slots[0].state = protocol::GateSlotState::Free;
    state
}

/// `slot` busy with gate 4200's claim, taken at `started` and logging to
/// `log`.
fn take(slot: &mut protocol::GateSlot, started: DateTime<Utc>, log: &std::path::Path) {
    slot.state = protocol::GateSlotState::Busy;
    slot.claim = Some(protocol::GateClaim {
        pid: Some(4200),
        started: Some(started),
        cwd: None,
        command: Some("cargo clippy".to_owned()),
        log: Some(log.display().to_string()),
        timeout_seconds: None,
        command_key: None,
        repo: None,
        reason: None,
        expected: None,
    });
}

fn slot(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.follow_tab_slot("g1"))
}

/// The request ids of the `GateHistory`s This PC's daemon was sent since the
/// last read.
fn history_asks(h: &mut Harness<'_>) -> Vec<String> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::GateHistory { request_id } => request_id,
            _ => None,
        })
        .collect()
}

/// The one `GateHistory` This PC's daemon was sent since the last read is
/// answered with `runs`.
fn answer_ask(h: &mut Harness<'_>, runs: Vec<protocol::GateHistoryRun>) {
    let asks = history_asks(h);
    assert_eq!(asks.len(), 1, "one GateHistory: {asks:?}");
    h.send(gate_history_msg(
        asks.into_iter().next(),
        runs,
        Vec::new(),
        Vec::new(),
    ));
}

/// The next `GateHistory` is answered with no run at all.
fn history_empties(h: &mut Harness<'_>) {
    let id = history_id(h);
    h.send(gate_history_msg(
        Some(id),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ));
}

/// How many `UntailGateLog`s `sent` holds.
fn untails(sent: &[ClientMessage]) -> usize {
    sent.iter()
        .filter(|msg| matches!(msg, ClientMessage::UntailGateLog { .. }))
        .count()
}

const OVERWRITTEN: &str = "A later run has overwritten this log.";

#[gpui::test]
fn a_tab_opened_on_a_builder_follows_its_run_back_here(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    gate_daemon(&mut h, &dir, &[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.click_on("activity-gates");
    let log = dir.path().join("q.log");
    let taken = Utc::now() - chrono::Duration::minutes(5);
    let run = Run {
        pid: 4200,
        started: taken,
        log: log.clone(),
    };

    let mut away = quiet_state(&log);
    let remote = away.remote.as_mut().expect("the fixture has a remote pool");
    take(&mut remote.slots[0], taken, &log);
    h.send(gate_state_msg(Some(away)));
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    h.click_on("tab-g1");
    assert_eq!(slot(&mut h).as_deref(), Some("remote 0"));
    h.send(gate_log_tail(&run, b"away\n", true));

    // The builder sends it back: it waits for a slot here.
    let mut back = queued_entry(&log);
    back.remote_take = Some(protocol::GateRemoteTake {
        started: Some(taken),
        waited_seconds: None,
        fell_back_at: Some(taken + chrono::Duration::minutes(1)),
    });
    h.send(gate_state_msg(Some(quiet_state(&log))));
    history_shows(&mut h, &back);
    assert_eq!(chip(&mut h).as_deref(), Some("Queued"));
    assert_eq!(slot(&mut h), None, "the builder's slot is no longer its");

    // It takes heavy 0.
    let retaken = taken + chrono::Duration::minutes(2);
    let mut here = quiet_state(&log);
    take(&mut here.pools[0].slots[0], retaken, &log);
    h.send(gate_state_msg(Some(here)));
    back.started = Some(retaken);
    back.slot = Some(0);
    history_shows(&mut h, &back);
    let text = chip(&mut h).expect("a running run has a chip");
    assert!(text.starts_with("Running \u{b7} "), "{text}");
    assert_eq!(slot(&mut h).as_deref(), Some("heavy 0"));
    let sent = h.sent();
    assert_eq!(untails(&sent), 0, "{sent:?}");
    assert!(tail_requests(&sent, &run).is_empty(), "{sent:?}");
    h.send(gate_log_tail(&run, b"here\n", false));
    assert_eq!(
        lines(&mut h),
        Some(vec!["away".to_owned(), "here".to_owned()])
    );

    h.click_on("gates-slot-heavy-0");
    assert_eq!(
        opens(&mut h),
        [FollowSource::GateLog {
            pid: run.pid,
            started: run.started,
        }],
        "its busy row focuses the tab"
    );
}

/// This PC's panel showing and gate log tab `g1` of a failed run no claim
/// was seen of, which the history listed once and then dropped.
fn left_history<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> (Harness<'a>, Run) {
    let mut h = Harness::with(cx, dir, &Fixture::default());
    gate_daemon(&mut h, dir, &[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.click_on("activity-gates");
    let mut entry = gate_history_run(6001, "cargo test", "repo", 1, GateRunState::Failed, 5);
    let run = Run {
        pid: 6001,
        started: entry.started.expect("a finished run has a start"),
        log: dir.path().join("old.log"),
    };
    entry.log = Some(run.log.display().to_string());
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    h.click_on("tab-g1");
    history_shows(&mut h, &entry);
    history_empties(&mut h);
    (h, run)
}

fn assert_kept(h: &mut Harness<'_>, when: &str) {
    assert_eq!(
        chip(h).as_deref(),
        Some("Failed \u{b7} 1m 48s"),
        "the result {when}"
    );
    assert_eq!(slot(h).as_deref(), Some("heavy 1"), "the slot {when}");
}

#[gpui::test]
fn a_finished_run_that_leaves_the_history_keeps_its_header(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = left_history(cx, &dir);
    history_empties(&mut h);
    assert_kept(&mut h, "after two replies without it");
    assert_eq!(
        banner(&mut h).as_deref(),
        Some("The gate failed with exit 1.")
    );
    h.click_on("follow-tab-copy-path-g1");
    assert_eq!(h.clipboard(), Some(run.log.display().to_string()));
}

#[gpui::test]
fn closing_a_tab_drops_the_row_kept_for_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = left_history(cx, &dir);
    assert_kept(&mut h, "before the close");
    h.send(DaemonMessage::TabRemoved {
        tab_id: "g1".to_owned(),
    });
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    assert_eq!(chip(&mut h), None, "the new tab knows nothing of the run");
    assert_eq!(slot(&mut h), None);
}

#[gpui::test]
fn a_reconnect_keeps_the_row_of_a_run_that_left_the_history(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = left_history(cx, &dir);
    h.reconnect_with_features(&[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.send(gate_state_msg(Some(quiet_state(&run.log))));
    assert_kept(&mut h, "before the new connection's first reply");
    history_empties(&mut h);
    assert_kept(&mut h, "after it");
}

#[gpui::test]
fn a_reconnect_keeps_a_queued_run_queued_and_asks_at_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    gate_daemon(&mut h, &dir, &[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    let entry = queued_entry(&dir.path().join("q.log"));
    let run = Run {
        pid: entry.pid,
        started: entry.process_start.expect("the run has a process start"),
        log: dir.path().join("q.log"),
    };
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    h.click_on("tab-g1");
    answer_ask(&mut h, vec![entry]);
    h.reconnect_with_features(&[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.sent();
    h.send(gate_state_msg(Some(quiet_state(&run.log))));
    assert_eq!(
        chip(&mut h).as_deref(),
        Some("Queued"),
        "no reply dropped it"
    );
    assert_eq!(history_asks(&mut h).len(), 1, "the new connection is asked");
}

#[gpui::test]
fn a_run_going_when_it_left_the_history_ended_and_asks_no_more(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    gate_daemon(&mut h, &dir, &[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    let entry = queued_entry(&dir.path().join("q.log"));
    let run = Run {
        pid: entry.pid,
        started: entry.process_start.expect("the run has a process start"),
        log: dir.path().join("q.log"),
    };
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    h.click_on("tab-g1");
    answer_ask(&mut h, vec![entry]);
    assert_eq!(chip(&mut h).as_deref(), Some("Queued"));
    h.advance(std::time::Duration::from_secs(15));
    answer_ask(&mut h, Vec::new());
    assert_eq!(chip(&mut h).as_deref(), Some("Ended"));
    for _ in 0..4 {
        h.advance(std::time::Duration::from_secs(15));
        assert_eq!(history_asks(&mut h), [""; 0], "nothing more to learn");
    }
}

#[gpui::test]
fn a_restarted_client_asks_for_its_tabs_run_at_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let entry = gate_history_run(6001, "cargo test", "repo", 1, GateRunState::Failed, 5);
    let run = Run {
        pid: 6001,
        started: entry.started.expect("a finished run has a start"),
        log: dir.path().join("old.log"),
    };
    // The tab is in the layout before the host's first gate state.
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    h.reconnect_with_features(&[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.sent();
    h.send(gate_state_msg(Some(quiet_state(&run.log))));
    answer_ask(&mut h, vec![entry]);
    assert_eq!(chip(&mut h).as_deref(), Some("Failed \u{b7} 1m 48s"));
}

#[gpui::test]
fn an_unknown_runs_tab_asks_once_then_at_the_slow_cadence(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let run = gate_daemon(&mut h, &dir, &[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    let unknown = Run {
        pid: run.pid + 1000,
        ..run
    };
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&unknown),
    });
    answer_ask(&mut h, Vec::new());
    h.advance(std::time::Duration::from_secs(15));
    assert_eq!(history_asks(&mut h), [""; 0], "not every 15 s");
    h.advance(std::time::Duration::from_secs(59));
    assert_eq!(history_asks(&mut h), [""; 0], "nor before a minute");
    h.advance(std::time::Duration::from_secs(1));
    assert_eq!(history_asks(&mut h).len(), 1, "once a minute");
}

/// `run`'s history entry in `state`, its log overwritten by a later run.
fn overwritten_entry(run: &Run, state: GateRunState) -> protocol::GateHistoryRun {
    let mut entry = gate_history_run(run.pid, "cargo nextest run", "repo", 0, state, 1);
    entry.started = Some(run.started);
    entry.log = Some(run.log.display().to_string());
    entry.log_overwritten = true;
    entry
}

#[gpui::test]
fn an_overwritten_log_shows_the_note_and_stops_its_follow(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown_tab(cx, &dir);
    h.send(gate_log_tail(&run, b"mine\n", true));
    h.sent();
    run_ends(&mut h, &dir);
    // The panel is hidden: the reply alone brings the note.
    answer_ask(&mut h, vec![overwritten_entry(&run, GateRunState::Failed)]);
    assert_eq!(untails(&h.sent()), 1, "the follow stops");
    assert_eq!(note(&mut h).as_deref(), Some(OVERWRITTEN));
    assert_eq!(lines(&mut h), None);
    assert!(
        drawn(&mut h, "follow-tab-refused-g1"),
        "in the danger colour"
    );
    assert_eq!(chip(&mut h).as_deref(), Some("Failed \u{b7} 1m 48s"));
    assert_eq!(slot(&mut h).as_deref(), Some("heavy 0"));
    assert_eq!(
        banner(&mut h).as_deref(),
        Some("The gate failed with exit 1.")
    );

    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    h.reconnect_with_features(&[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.send(gate_state_msg(Some(quiet_state(&run.log))));
    let sent = h.sent();
    assert!(
        tail_requests(&sent, &run).is_empty(),
        "nor does it start again: {sent:?}"
    );
    assert_eq!(untails(&sent), 0, "{sent:?}");
    assert_eq!(note(&mut h).as_deref(), Some(OVERWRITTEN));
}

#[gpui::test]
fn an_overwritten_log_on_one_host_leaves_the_others_alone(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let features = [FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL];
    let (mut h, run) = same_run_on_two_hosts(cx, &dir, &features);
    h.send(gate_log_tail(&run, b"here\n", true));
    h.host(&saved_remote())
        .send(gate_log_tail(&run, b"there\n", true));
    h.host(&saved_remote()).sent();
    run_ends(&mut h, &dir);
    answer_ask(&mut h, vec![overwritten_entry(&run, GateRunState::Ok)]);
    assert_eq!(note(&mut h).as_deref(), Some(OVERWRITTEN));
    assert_eq!(untails(&h.sent()), 1);
    assert_eq!(
        h.root(|root, _| root.follow_tab_lines("g2")),
        Some(vec!["there".to_owned()]),
        "the same path on another host is another file"
    );
    assert_eq!(untails(&h.host(&saved_remote()).sent()), 0);
}

#[gpui::test]
fn a_follow_refused_as_overwritten_shows_the_note(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let run = gate_daemon(&mut h, &dir, &[FEATURE_GATE_STATE, FEATURE_GATE_LOG_TAIL]);
    h.send(DaemonMessage::TabUpdated {
        tab: gate_tab(&run),
    });
    let sent = h.sent();
    let request = tail_requests(&sent, &run)
        .pop()
        .expect("the tab asks for its log");
    h.click_on("tab-g1");
    h.send(DaemonMessage::Error {
        message: "the log was overwritten".to_owned(),
        code: Some(protocol::error_codes::LOG_OVERWRITTEN.to_owned()),
        request_id: Some(request),
    });
    assert_eq!(note(&mut h).as_deref(), Some(OVERWRITTEN));
    assert!(
        drawn(&mut h, "follow-tab-refused-g1"),
        "in the danger colour"
    );
    let text = chip(&mut h).expect("the chip stays");
    assert!(text.starts_with("Running \u{b7} "), "{text}");
}
