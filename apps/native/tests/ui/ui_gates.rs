//! Gates specs: the rail item that shows only while some host's daemon pushes
//! a gate state, its badge counting the busy and held slots, the panel its
//! click shows, the Sessions panel a stored Gates falls back to with no
//! state, the persisted choice, and a remote host's state, which gets a
//! read-only section of its own under This PC's and no badge or pill. Then
//! the Gates view: its slot, waiting, critical and queue rows, the count
//! stepper and its reply and refusal, the row menu and the log a click
//! opens, and the footer strip.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use std::path::PathBuf;
use std::time::Duration;

use crate::support;

use gpui::{TestAppContext, px};
use protocol::{ClientMessage, DaemonMessage, FollowSource, GateSlotKind};
use rustling_tulip_native::target::{HostKey, Target};
use rustling_tulip_native::{Activity, Connection, NetEvent};
use serde_json::json;
use support::{
    Fixture, Harness, REMOTE, TestDir, gate_history_msg, gate_history_run, gate_history_runs,
    gate_history_summary, gate_state, gate_state_full, gate_state_msg, saved_remote,
    saved_remote_over, saved_ui, seed_ui,
};

fn activity(h: &mut Harness<'_>) -> Activity {
    h.root(|root, _| root.activity())
}

fn shown(h: &mut Harness<'_>) -> Activity {
    h.root(|root, _| root.shown_activity())
}

/// Whether the element tagged `selector` was drawn at some point: gpui
/// keeps an element's bounds after it leaves, so only a selector never
/// drawn reads as absent.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).origin.x >= px(0.0)
}

fn badge(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.gates_badge())
}

/// This PC reconnected to a daemon listing the gate feature, which pushed
/// [`gate_state`] for `BOX`.
fn pushed(h: &mut Harness<'_>) {
    h.reconnect_with_features(&[protocol::FEATURE_GATE_STATE]);
    h.send(gate_state_msg(Some(gate_state("BOX"))));
}

#[gpui::test]
fn the_item_shows_only_while_this_pc_has_a_gate_state(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    assert!(h.in_model("activity-rail"));
    assert!(
        !h.in_model("activity-gates"),
        "no item before any GateState"
    );

    pushed(&mut h);
    assert!(h.in_model("activity-gates"), "a state shows the item");

    h.send(gate_state_msg(None));
    assert!(!h.in_model("activity-gates"), "no state, no item");
    assert_eq!(badge(&mut h), None);
}

#[gpui::test]
fn the_badge_counts_busy_and_held_slots(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    pushed(&mut h);
    assert_eq!(badge(&mut h).as_deref(), Some("3"), "two heavy, one light");
    assert!(h.in_model("gates-badge"));

    let mut idle = gate_state("BOX");
    for pool in &mut idle.pools {
        for slot in &mut pool.slots {
            slot.state = protocol::GateSlotState::Free;
            slot.claim = None;
        }
    }
    h.send(gate_state_msg(Some(idle)));
    assert!(h.in_model("activity-gates"), "the item stays");
    assert_eq!(badge(&mut h), None, "hidden at 0");
    assert!(!h.in_model("gates-badge"));
}

#[gpui::test]
fn a_click_shows_the_panel_under_the_machines_header(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    pushed(&mut h);
    h.click_on("activity-gates");
    assert_eq!(activity(&mut h), Activity::Gates);
    assert_eq!(shown(&mut h), Activity::Gates);
    assert!(h.in_model("gates-panel"));
    assert!(h.in_model("gates-header"));
    assert!(!h.in_model("sidebar-panel"), "the sessions panel gave way");
    assert_eq!(
        h.root(|root, _| root.gates_header()).as_deref(),
        Some("GATES · BOX")
    );
    assert_eq!(
        h.root(|root, _| root.gates_pool_lines()),
        ["HEAVY · 2 of 3 busy", "LIGHT · 1 of 2 busy"]
    );
    let rail = h.bounds("activity-rail");
    assert_eq!(h.bounds("gates-panel").origin.x, rail.right());
}

#[gpui::test]
fn a_stored_gates_with_the_state_gone_shows_sessions_and_keeps_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    pushed(&mut h);
    h.click_on("activity-gates");
    assert!(h.in_model("gates-panel"));

    h.send(gate_state_msg(None));
    assert_eq!(shown(&mut h), Activity::Sessions);
    assert!(h.in_model("sidebar-panel"), "the sessions panel shows");
    assert!(!h.in_model("gates-panel"));
    assert_eq!(activity(&mut h), Activity::Gates, "the stored value stays");
    assert_eq!(saved_ui(&dir)["activity"], json!("gates"));

    h.send(gate_state_msg(Some(gate_state("BOX"))));
    assert!(h.in_model("gates-panel"), "the state back, the panel back");
}

#[gpui::test]
fn activity_gates_persists_across_a_reopen(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::default();
    let mut h = Harness::with(cx, &dir, &fixture);
    pushed(&mut h);
    h.click_on("activity-gates");
    assert_eq!(saved_ui(&dir)["activity"], json!("gates"));
    drop(h);

    let mut h = Harness::with(cx, &dir, &fixture);
    assert_eq!(activity(&mut h), Activity::Gates, "restored");
    assert!(
        h.in_model("sidebar-panel"),
        "Sessions until a state arrives"
    );
    pushed(&mut h);
    assert!(h.in_model("gates-panel"));
    assert_eq!(saved_ui(&dir)["activity"], json!("gates"));
}

/// The element id `rest` in [`REMOTE`]'s section.
fn remote_id(rest: &str) -> String {
    format!("gates@{REMOTE}-{rest}")
}

/// [`REMOTE`] pushed [`gate_state`] for `REMOTE-BOX`.
fn remote_pushed(h: &mut Harness<'_>) {
    h.host(&saved_remote())
        .send(gate_state_msg(Some(gate_state("REMOTE-BOX"))));
}

#[gpui::test]
fn a_remote_hosts_gate_state_shows_the_item_with_no_badge_or_pill(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &Fixture::default(), &[]);
    assert!(!h.in_model("activity-gates"), "no state, no item");
    remote_pushed(&mut h);
    assert!(
        h.in_model("activity-gates"),
        "a remote state shows the item"
    );
    assert_eq!(badge(&mut h), None, "the badge counts This PC's slots");
    assert!(!drawn(&mut h, "gates-badge"));
    assert!(!drawn(&mut h, "footer-gates"), "the pill is This PC's");
    assert_eq!(h.root(|root, _| root.gates_header()), None);

    h.click_on("activity-gates");
    assert_eq!(shown(&mut h), Activity::Gates);
    assert!(drawn(&mut h, &remote_id("host-name=box")));
    assert!(drawn(&mut h, &remote_id("pool-heavy")));
    assert!(!drawn(&mut h, "gates-pool-heavy"), "This PC has no section");
    assert!(!drawn(&mut h, "gates-host"));
}

#[gpui::test]
fn each_hosts_section_has_its_heading_this_pc_first_then_saved_order(cx: &mut TestAppContext) {
    const LAB: &str = "lab.tail1234.ts.net";
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [
            { "name": LAB, "port": 8787 },
            { "name": REMOTE, "port": 8787 },
        ] }),
    );
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    h.host(&saved_remote()).connect();
    let lab = Target::tailnet(LAB, Some(8787));
    h.host(&lab).connect();
    pushed(&mut h);
    h.click_on("activity-gates");
    assert!(drawn(&mut h, "gates-pool-heavy"));
    assert!(!drawn(&mut h, "gates-host"), "This PC alone has no heading");
    assert!(drawn(&mut h, "gates-cores=16 cores"));

    remote_pushed(&mut h);
    h.host(&lab)
        .send(gate_state_msg(Some(gate_state("LAB-BOX"))));
    assert_eq!(
        h.root(|root, _| root.gates_hosts()),
        [
            HostKey::Local,
            HostKey::Remote(LAB.to_owned()),
            HostKey::Remote(REMOTE.to_owned()),
        ]
    );
    assert!(drawn(&mut h, "gates-host-name=This PC"));
    assert!(drawn(&mut h, &format!("gates@{LAB}-host-name=lab")));
    assert!(drawn(&mut h, &remote_id("host-name=box")));
    let tops: Vec<_> = [
        "gates-host".to_owned(),
        "gates-pool-heavy".to_owned(),
        format!("gates@{LAB}-host"),
        format!("gates@{LAB}-pool-heavy"),
        remote_id("host"),
        remote_id("pool-heavy"),
    ]
    .iter()
    .map(|selector| {
        assert!(drawn(&mut h, selector), "{selector} is drawn");
        h.bounds(selector).origin.y
    })
    .collect();
    assert!(
        tops.is_sorted_by(|above, below| above < below),
        "each heading over its rows, This PC first: {tops:?}"
    );
    assert!(h.in_model("footer-gates"), "the pill stays");
    assert_eq!(badge(&mut h).as_deref(), Some("3"), "This PC's slots alone");
}

#[gpui::test]
fn a_remote_section_has_no_steppers(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &Fixture::default(), &[]);
    pushed(&mut h);
    remote_pushed(&mut h);
    h.click_on("activity-gates");
    for kind in ["heavy", "light"] {
        assert!(drawn(&mut h, &format!("gates-stepper-{kind}")));
        assert!(drawn(&mut h, &remote_id(&format!("pool-{kind}"))));
        for part in ["stepper", "step-up", "step-down"] {
            assert!(!drawn(&mut h, &remote_id(&format!("{part}-{kind}"))));
        }
    }
}

#[gpui::test]
fn a_dropped_connection_removes_only_that_hosts_section(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &Fixture::default(), &[]);
    pushed(&mut h);
    remote_pushed(&mut h);
    h.click_on("activity-gates");
    assert!(drawn(&mut h, &remote_id("pool-heavy")));

    h.host(&saved_remote())
        .event(NetEvent::State(Connection::for_target(saved_remote())));
    assert_eq!(h.root(|root, _| root.gates_hosts()), [HostKey::Local]);
    assert!(h.in_model("gates-panel"), "This PC's section stays");
    assert_eq!(h.root(|root, _| root.gates_pool_lines()).len(), 2);

    h.host(&saved_remote()).connect();
    assert_eq!(
        h.root(|root, _| root.gates_hosts()),
        [HostKey::Local],
        "no section before the reconnected daemon's push"
    );
    remote_pushed(&mut h);
    assert!(h.in_model(&remote_id("pool-heavy")), "the section is back");

    h.lose_connection();
    assert_eq!(
        h.root(|root, _| root.gates_hosts()),
        [HostKey::Remote(REMOTE.to_owned())],
        "This PC's connection takes only its own section"
    );
}

/// This PC pushed [`gate_state_full`], its busy heavy slot logging to a
/// file in `dir`, and the Gates panel shows; returns the log's path.
fn full(h: &mut Harness<'_>, dir: &TestDir) -> PathBuf {
    let log = dir.path().join("gate.log");
    std::fs::write(&log, "done\n").expect("write the gate's log");
    h.reconnect_with_features(&[protocol::FEATURE_GATE_STATE]);
    h.send(gate_state_msg(Some(gate_state_full("BOX", &log))));
    h.click_on("activity-gates");
    log
}

/// The `SetGateSlotCount` messages the client sent since the last read.
fn steps_sent(h: &mut Harness<'_>) -> Vec<(GateSlotKind, Option<u32>, Option<String>)> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::SetGateSlotCount {
                kind,
                count,
                request_id,
            } => Some((kind, count, request_id)),
            _ => None,
        })
        .collect()
}

fn pending(h: &mut Harness<'_>, kind: GateSlotKind) -> bool {
    h.root(|root, _| root.gates_step_pending(kind))
}

/// The request id of the one `SetGateSlotCount` in `sent`, for `kind` and
/// `count`.
fn one_step(
    sent: &[(GateSlotKind, Option<u32>, Option<String>)],
    kind: GateSlotKind,
    count: u32,
) -> String {
    assert!(
        matches!(sent, [(k, Some(c), Some(_))] if *k == kind && *c == count),
        "one SetGateSlotCount for {kind:?} {count} with an id: {sent:?}"
    );
    sent.first()
        .and_then(|(_, _, id)| id.clone())
        .expect("the step carries a request id")
}

#[gpui::test]
fn a_busy_row_shows_its_slot_command_time_folder_and_last_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    full(&mut h, &dir);
    assert!(drawn(&mut h, "gates-cores=16 cores"));
    assert!(drawn(&mut h, "gates-slot-heavy-0-name=heavy 0"));
    assert!(drawn(
        &mut h,
        "gates-slot-heavy-0-command=cargo nextest run"
    ));
    assert!(drawn(&mut h, "gates-slot-heavy-0-time=5m"));
    assert!(drawn(
        &mut h,
        "gates-slot-heavy-0-detail=repo.wt/rt-7 · Compiling foo"
    ));
    assert!(drawn(&mut h, "gates-pool-heavy-count=2 of 4 busy"));
    assert_eq!(
        h.root(|root, _| root.gates_badge()).as_deref(),
        Some("3"),
        "busy plus held in heavy and light; the remote slot is left out"
    );
}

#[gpui::test]
fn a_busy_rows_second_line_starts_under_its_command(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    full(&mut h, &dir);
    let command = h.bounds("gates-slot-heavy-0-command=cargo nextest run");
    let detail = h.bounds("gates-slot-heavy-0-detail=repo.wt/rt-7 · Compiling foo");
    assert!(command.origin.x >= px(0.0) && detail.origin.x >= px(0.0));
    assert!(
        detail.origin.x >= command.origin.x - px(1.0)
            && detail.origin.x <= command.origin.x + px(1.0),
        "line two at {detail:?}, the command at {command:?}"
    );
}

#[gpui::test]
fn a_pool_headers_heading_count_and_waiting_sit_7_px_apart(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    full(&mut h, &dir);
    let parts = [
        "gates-pool-heavy-title",
        "gates-pool-heavy-count=2 of 4 busy",
        "gates-pool-heavy-dot",
        "gates-pool-heavy-waiting",
    ]
    .map(|selector| h.bounds(selector));
    for pair in parts.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        assert!(left.origin.x >= px(0.0) && right.origin.x >= px(0.0));
        assert!(
            right.left() - left.right() >= px(6.99),
            "{right:?} sits less than 7 px right of {left:?}; parts {parts:?}"
        );
    }
}

#[gpui::test]
fn held_and_free_rows_render_with_a_stale_claims_pid(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    full(&mut h, &dir);
    assert!(drawn(&mut h, "gates-slot-heavy-1-state=held"));
    assert!(drawn(
        &mut h,
        "gates-slot-heavy-2-state=free · stale pid 4040"
    ));
    assert!(drawn(&mut h, "gates-slot-heavy-3-state=free"));
    assert!(drawn(&mut h, "gates-slot-remote-0-name=remote 0"));
}

#[gpui::test]
fn waiting_gates_show_under_their_pool_and_count_in_its_header(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    full(&mut h, &dir);
    assert!(drawn(&mut h, "gates-pool-heavy-waiting=1 waiting"));
    assert!(drawn(&mut h, "gates-wait-heavy-0-name=1st"));
    assert!(drawn(&mut h, "gates-wait-heavy-0-command=cargo clippy"));
    assert!(drawn(&mut h, "gates-wait-heavy-0-folder=dev/other"));
    assert!(drawn(&mut h, "gates-wait-heavy-0-time=2m"));
    assert!(
        !drawn(&mut h, "gates-pool-light-waiting"),
        "no waiting text on a pool nothing waits for"
    );
}

#[gpui::test]
fn the_queue_and_critical_blocks_show_only_with_something_in_them(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    pushed(&mut h);
    h.click_on("activity-gates");
    assert!(drawn(&mut h, "gates-pool-heavy"));
    assert!(!drawn(&mut h, "gates-queue"), "no tickets, no queue block");
    assert!(
        !drawn(&mut h, "gates-critical"),
        "no holder or waiter, no block"
    );

    let log = dir.path().join("gate.log");
    h.send(gate_state_msg(Some(gate_state_full("BOX", &log))));
    assert!(drawn(&mut h, "gates-queue"));
    assert!(drawn(&mut h, "gates-queue-0-command=cargo clippy"));
    assert!(drawn(&mut h, "gates-critical"));
    assert!(drawn(&mut h, "gates-critical-note=1 waiting"));
}

#[gpui::test]
fn a_free_critical_holder_with_nobody_waiting_draws_no_critical_block(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    pushed(&mut h);
    h.click_on("activity-gates");
    let mut state = gate_state("BOX");
    let mut free = state.pools[0].slots[2].clone();
    free.extra = None;
    state.critical = Some(protocol::GateCriticalState {
        holder: Some(free),
        waiting: Vec::new(),
    });
    h.send(gate_state_msg(Some(state)));
    assert!(drawn(&mut h, "gates-pool-heavy"));
    assert!(
        !drawn(&mut h, "gates-critical"),
        "a free slot has no holder"
    );
}

#[gpui::test]
fn plus_sends_the_next_count_and_waits_for_the_reply(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    pushed(&mut h);
    h.click_on("activity-gates");
    h.sent();
    h.click_on("gates-step-up-heavy");
    let id = one_step(&steps_sent(&mut h), GateSlotKind::Heavy, 4);
    assert!(pending(&mut h, GateSlotKind::Heavy));
    h.click_on("gates-step-up-heavy");
    assert_eq!(steps_sent(&mut h), [], "the stepper waits for the reply");

    h.send(DaemonMessage::GateSlotCountSet {
        kind: GateSlotKind::Heavy,
        count: Some(4),
        request_id: Some(id),
    });
    assert!(!pending(&mut h, GateSlotKind::Heavy));
    h.click_on("gates-step-up-heavy");
    assert_eq!(steps_sent(&mut h).len(), 1, "a press sends again");
}

#[gpui::test]
fn a_dropped_connection_ends_a_pending_step(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    pushed(&mut h);
    h.click_on("activity-gates");
    h.sent();
    h.click_on("gates-step-up-heavy");
    one_step(&steps_sent(&mut h), GateSlotKind::Heavy, 4);
    assert!(pending(&mut h, GateSlotKind::Heavy));

    h.lose_connection();
    pushed(&mut h);
    assert!(
        !pending(&mut h, GateSlotKind::Heavy),
        "the write went with the connection"
    );
    h.sent();
    h.click_on("gates-step-up-heavy");
    one_step(&steps_sent(&mut h), GateSlotKind::Heavy, 4);
}

#[gpui::test]
fn an_error_echoing_the_id_shows_under_the_pool_header(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    pushed(&mut h);
    h.click_on("activity-gates");
    h.sent();
    h.click_on("gates-step-down-light");
    let id = one_step(&steps_sent(&mut h), GateSlotKind::Light, 1);
    h.send(DaemonMessage::Error {
        code: Some(protocol::error_codes::GATE_WRITE_FAILED.to_owned()),
        message: "slot-counts.json is locked".to_owned(),
        request_id: Some(id),
    });
    assert!(drawn(
        &mut h,
        "gates-error-light=slot-counts.json is locked"
    ));
    assert!(!pending(&mut h, GateSlotKind::Light));
    assert!(
        h.root(|root, _| root.toasts().is_empty()),
        "shown under the pool, not as a toast"
    );
}

#[gpui::test]
fn the_stepper_sends_nothing_past_64_or_below_1(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let mut state = gate_state("BOX");
    state.pools[0].count = 64;
    state.pools[1].count = 1;
    h.reconnect_with_features(&[protocol::FEATURE_GATE_STATE]);
    h.send(gate_state_msg(Some(state)));
    h.click_on("activity-gates");
    h.sent();
    h.click_on("gates-step-up-heavy");
    h.click_on("gates-step-down-light");
    assert_eq!(steps_sent(&mut h), []);
    assert!(!pending(&mut h, GateSlotKind::Heavy));
}

#[gpui::test]
fn the_row_menu_copies_the_command_folder_and_log_path(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let log = full(&mut h, &dir);
    for (row, text) in [
        (
            "gates-menu-copy-command",
            r"C:\tools\cargo.exe nextest run".to_owned(),
        ),
        ("gates-menu-copy-folder", r"X:\dev\repo.wt\rt-7".to_owned()),
        ("gates-menu-copy-log", log.display().to_string()),
    ] {
        h.right_click_on("gates-slot-heavy-0");
        assert!(h.in_model("gates-menu"), "the busy row's menu opens");
        h.click_on(row);
        assert_eq!(h.clipboard(), Some(text), "{row}");
        assert!(!h.in_model("gates-menu"), "a copy closes the menu");
    }

    h.set_clipboard("before");
    h.right_click_on("gates-slot-light-0");
    h.click_on("gates-menu-copy-log");
    assert_eq!(
        h.clipboard().as_deref(),
        Some("before"),
        "no log path, the row is disabled"
    );

    h.click_on("gates-menu-backdrop");
    assert!(!h.in_model("gates-menu"), "a click outside closes it");
    h.right_click_on("gates-slot-heavy-3");
    assert!(!h.in_model("gates-menu"), "a free row has no menu");
}

/// The sources and hosts of the `OpenFollowTab`s the client sent since the
/// last read.
fn follow_opens(h: &mut Harness<'_>) -> Vec<(FollowSource, Option<String>)> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenFollowTab { source, host, .. } => Some((source, host)),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn a_click_on_a_busy_row_opens_its_log(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let log = dir.path().join("gate.log");
    std::fs::write(&log, "done\n").expect("write the gate's log");
    let state = gate_state_full("BOX", &log);
    let claim = state.pools[0].slots[0]
        .claim
        .clone()
        .expect("heavy-0 holds a claim");
    h.reconnect_with_features(&[protocol::FEATURE_GATE_STATE]);
    h.send(gate_state_msg(Some(state)));
    h.click_on("activity-gates");
    h.sent();
    h.click_on("gates-slot-heavy-0");
    assert_eq!(
        follow_opens(&mut h),
        [(
            FollowSource::GateLog {
                pid: claim.pid.expect("the claim names its pid"),
                started: claim.started.expect("the claim names its start"),
            },
            None
        )],
        "the busy row asks This PC for its gate log tab"
    );
    assert_eq!(h.opened(), [], "nothing opens in the default app");
    h.click_on("gates-slot-light-0");
    assert_eq!(follow_opens(&mut h), [], "no log path, nothing is asked");
    assert_eq!(h.opened(), [], "and nothing opens");
}

/// The sources, hosts and names of the `OpenFollowTab`s the client sent since
/// the last read.
fn named_opens(h: &mut Harness<'_>) -> Vec<(FollowSource, Option<String>, Option<String>)> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenFollowTab {
                source, host, name, ..
            } => Some((source, host, name)),
            _ => None,
        })
        .collect()
}

/// The passed run of gate `pid` that ended `ago` minutes ago, logging to
/// `log`, with the source its row asks for.
fn logged_run(pid: u32, log: &str, ago: i64) -> (protocol::GateHistoryRun, FollowSource) {
    let mut run = gate_history_run(
        pid,
        "cargo test",
        "repo",
        0,
        protocol::GateRunState::Ok,
        ago,
    );
    run.log = Some(log.to_owned());
    let started = run.started.expect("a finished run has a start");
    (run, FollowSource::GateLog { pid, started })
}

#[gpui::test]
fn a_click_on_a_recent_row_opens_its_log(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    opened(&mut h);
    let id = one_history(&mut h);
    let (run, source) = logged_run(5001, "C:/gate/a.log", 1);
    let (mut lent, _) = logged_run(5002, "", 2);
    lent.log = None;
    let runs = vec![run, lent];
    h.send(gate_history_msg(Some(id), runs, Vec::new(), Vec::new()));

    h.click_on("gates-recent-0");
    assert_eq!(
        named_opens(&mut h),
        [(source, None, Some("cargo test".to_owned()))]
    );
    assert_eq!(h.opened(), [], "nothing opens in the default app");
    h.click_on("gates-recent-1");
    assert_eq!(named_opens(&mut h), [], "a run with no log opens nothing");
}

#[gpui::test]
fn a_row_whose_log_was_overwritten_opens_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    full(&mut h, &dir);
    let sent = history_sent(&mut h);
    let id = sent.into_iter().flatten().next().expect("a GateHistory");
    let (mut gone, _) = logged_run(5001, "C:/gate/a.log", 1);
    gone.log_overwritten = true;
    let (kept, source) = logged_run(5002, "C:/gate/a.log", 0);
    // The queue ticket and the waiting gate are both gate 4200.
    let (mut queued, _) = logged_run(4200, "C:/gate/q.log", 1);
    queued.state = protocol::GateRunState::Running;
    queued.running = true;
    queued.started = None;
    queued.log_overwritten = true;
    h.send(gate_history_msg(
        Some(id),
        vec![queued, kept, gone],
        Vec::new(),
        Vec::new(),
    ));

    for row in ["gates-queue-0", "gates-wait-heavy-0", "gates-recent-2"] {
        h.click_on(row);
        assert_eq!(follow_opens(&mut h), [], "{row}");
    }
    assert_eq!(h.opened(), [], "nor does anything open in the default app");
    h.click_on("gates-recent-1");
    assert_eq!(
        follow_opens(&mut h),
        [(source, None)],
        "the run that wrote the log last still opens it"
    );
}

#[gpui::test]
fn two_recent_runs_of_one_pid_open_two_tabs(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    opened(&mut h);
    let id = one_history(&mut h);
    let (new, new_source) = logged_run(5001, "C:/gate/new.log", 1);
    let (old, old_source) = logged_run(5001, "C:/gate/old.log", 30);
    h.send(gate_history_msg(
        Some(id),
        vec![new, old],
        Vec::new(),
        Vec::new(),
    ));

    h.click_on("gates-recent-0");
    assert_eq!(follow_opens(&mut h), [(new_source.clone(), None)]);
    h.send(DaemonMessage::TabUpdated {
        tab: protocol::TabEntry {
            id: "g1".to_owned(),
            name: "cargo test".to_owned(),
            content: protocol::TabContent::Follow {
                source: new_source.clone(),
                host: None,
            },
            created_at: chrono::Utc::now(),
            picked_layout: None,
        },
    });
    h.sent();
    h.click_on("gates-recent-1");
    assert_eq!(
        follow_opens(&mut h),
        [(old_source, None)],
        "the older run is asked for by its own start"
    );
    h.click_on("gates-recent-0");
    assert_eq!(follow_opens(&mut h), [(new_source, None)]);
}

#[gpui::test]
fn a_remote_hosts_recent_row_opens_its_log_on_that_host(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &Fixture::default(), &[]);
    remote_pushed(&mut h);
    opened(&mut h);
    let id = one_remote_history(&mut h);
    let (run, source) = logged_run(5001, "/home/me/gate.log", 1);
    h.host(&saved_remote()).send(gate_history_msg(
        Some(id),
        vec![run],
        Vec::new(),
        Vec::new(),
    ));
    h.sent();

    h.click_on(&remote_id("recent-0"));
    assert_eq!(
        named_opens(&mut h),
        [(
            source,
            Some(REMOTE.to_owned()),
            Some("cargo test".to_owned())
        )]
    );
    assert_eq!(h.opened(), [], "a remote path never opens here");
}

#[gpui::test]
fn a_queued_row_opens_its_log_once_the_history_names_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    full(&mut h, &dir);
    let rows = ["gates-queue-0", "gates-wait-heavy-0"];
    let id = h.sent().into_iter().find_map(|msg| match msg {
        ClientMessage::GateHistory { request_id } => request_id,
        _ => None,
    });
    let id = if let Some(id) = id {
        id
    } else {
        h.advance(Duration::from_secs(15));
        one_history(&mut h)
    };
    for row in rows {
        h.click_on(row);
        assert_eq!(follow_opens(&mut h), [], "{row}: no history yet");
    }

    // The queue ticket and the waiting gate are both gate 4200.
    let (mut run, _) = logged_run(4200, "C:/gate/q.log", 1);
    run.state = protocol::GateRunState::Running;
    run.running = true;
    run.started = None;
    run.held_seconds = None;
    run.status = None;
    let started = run.process_start.expect("the run has a process start");
    let source = FollowSource::GateLog { pid: 4200, started };
    h.send(gate_history_msg(
        Some(id),
        vec![run],
        Vec::new(),
        Vec::new(),
    ));
    for row in rows {
        h.click_on(row);
        assert_eq!(
            named_opens(&mut h),
            [(source.clone(), None, Some("cargo test".to_owned()))],
            "{row}"
        );
    }
}

#[gpui::test]
fn a_click_on_a_remote_busy_row_opens_its_log_on_that_host(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &Fixture::default(), &[]);
    let mut state = gate_state_full("REMOTE-BOX", &dir.path().join("gate.log"));
    let claim = state.pools[0].slots[0]
        .claim
        .clone()
        .expect("heavy-0 holds a claim");
    state.pools[1].slots[0]
        .claim
        .as_mut()
        .expect("light-0 holds a claim")
        .started = None;
    state.pools[1].slots[0]
        .claim
        .as_mut()
        .expect("light-0 holds a claim")
        .log = Some("C:/remote/gate.log".to_owned());
    let mut host = h.host(&saved_remote());
    host.connect_with_features(&[
        protocol::FEATURE_GATE_STATE,
        protocol::FEATURE_GATE_LOG_TAIL,
    ]);
    host.send(gate_state_msg(Some(state)));
    h.click_on("activity-gates");
    h.sent();
    h.host(&saved_remote()).sent();

    h.click_on(&remote_id("slot-heavy-0"));
    let source = FollowSource::GateLog {
        pid: claim.pid.expect("the claim names its pid"),
        started: claim.started.expect("the claim names its start"),
    };
    let opens: Vec<_> = h
        .sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenFollowTab {
                source, host, name, ..
            } => Some((source, host, name)),
            _ => None,
        })
        .collect();
    assert_eq!(
        opens,
        [(source.clone(), Some(REMOTE.to_owned()), claim.command)],
        "This PC's daemon, which holds the layout, is asked for the tab"
    );
    assert!(
        !h.host(&saved_remote())
            .sent()
            .iter()
            .any(|msg| matches!(msg, ClientMessage::OpenFollowTab { .. })),
        "the remote host is not"
    );

    h.click_on(&remote_id("slot-light-0"));
    assert_eq!(follow_opens(&mut h), [], "no start to name the run by");
    assert_eq!(h.opened(), [], "a remote path never opens here");

    h.send(DaemonMessage::TabUpdated {
        tab: protocol::TabEntry {
            id: "g1".to_owned(),
            name: "cargo nextest run".to_owned(),
            content: protocol::TabContent::Follow {
                source,
                host: Some(REMOTE.to_owned()),
            },
            created_at: chrono::Utc::now(),
            picked_layout: None,
        },
    });
    let is_tail = |msg: &ClientMessage| matches!(msg, ClientMessage::TailGateLog { .. });
    let asked = h.host(&saved_remote()).sent();
    assert_eq!(
        asked.iter().filter(|msg| is_tail(msg)).count(),
        1,
        "the tab follows through its host: {asked:?}"
    );
    assert!(!h.sent().iter().any(is_tail), "This PC is asked for no log");
}

#[gpui::test]
fn the_footer_strip_counts_slots_and_shows_the_gates_view(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    assert!(!drawn(&mut h, "footer-gates"), "no state, no strip");
    pushed(&mut h);
    assert!(drawn(&mut h, "footer-gates-text=Gates 3/5"));
    assert_eq!(shown(&mut h), Activity::Sessions);
    h.click_on("footer-gates");
    assert_eq!(shown(&mut h), Activity::Gates);
    assert!(h.in_model("gates-panel"));

    h.send(gate_state_msg(None));
    assert!(!h.in_model("footer-gates"));
}

/// The request ids of the `GateHistory` messages the client sent since the
/// last read.
fn history_sent(h: &mut Harness<'_>) -> Vec<Option<String>> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::GateHistory { request_id } => Some(request_id),
            _ => None,
        })
        .collect()
}

/// The id of the one `GateHistory` the client sent since the last read.
fn one_history(h: &mut Harness<'_>) -> String {
    let sent = history_sent(h);
    assert!(
        matches!(sent.as_slice(), [Some(_)]),
        "one GateHistory with an id: {sent:?}"
    );
    sent.into_iter()
        .flatten()
        .next()
        .expect("the request carries an id")
}

/// This PC pushed [`gate_state`] and the Gates view opened; what the client
/// sent before the open is drained.
fn opened(h: &mut Harness<'_>) {
    pushed(h);
    h.sent();
    h.click_on("activity-gates");
}

/// The reply to `id` with [`gate_history_runs`] and
/// [`gate_history_summary`].
fn answer(h: &mut Harness<'_>, id: String) {
    h.send(gate_history_msg(
        Some(id),
        gate_history_runs(),
        Vec::new(),
        gate_history_summary(),
    ));
}

fn recent_count(h: &mut Harness<'_>) -> Option<usize> {
    h.root(|root, _| root.gates_recent_count())
}

#[gpui::test]
fn opening_the_view_asks_for_the_history_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    pushed(&mut h);
    assert_eq!(history_sent(&mut h), [], "not while the view is hidden");
    h.click_on("activity-gates");
    one_history(&mut h);
}

#[gpui::test]
fn the_history_is_asked_again_every_15_s_while_the_view_shows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    opened(&mut h);
    let id = one_history(&mut h);
    answer(&mut h, id);
    h.advance(Duration::from_secs(14));
    assert_eq!(history_sent(&mut h), [], "not before 15 s");
    h.advance(Duration::from_secs(1));
    let id = one_history(&mut h);
    answer(&mut h, id);

    h.click_on("activity-gates");
    assert!(!h.in_model("gates-panel"), "the panel folded");
    h.advance(Duration::from_secs(30));
    assert_eq!(history_sent(&mut h), [], "folded, no request");

    h.click_on("activity-gates");
    let id = one_history(&mut h);
    answer(&mut h, id);
    h.click_on("activity-sessions");
    h.advance(Duration::from_secs(30));
    assert_eq!(history_sent(&mut h), [], "another panel, no request");
}

#[gpui::test]
fn no_second_request_goes_while_one_is_unanswered(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    opened(&mut h);
    one_history(&mut h);
    h.advance(Duration::from_secs(30));
    assert_eq!(history_sent(&mut h), []);
}

#[gpui::test]
fn a_reply_draws_the_recent_runs_and_the_week_rows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    opened(&mut h);
    let id = one_history(&mut h);
    assert!(!h.in_model("gates-recent"), "no block before an answer");
    answer(&mut h, id);
    assert!(h.in_model("gates-recent"));
    assert_eq!(recent_count(&mut h), Some(3), "the 3 h old run is out");
    assert!(drawn(
        &mut h,
        "gates-recent-0-command=cargo nextest run --workspace"
    ));
    assert!(drawn(&mut h, "gates-recent-0-result=✓"));
    assert!(drawn(&mut h, "gates-recent-0-held=1m 48s"));
    assert!(drawn(&mut h, "gates-recent-1-command=dotnet test"));
    assert!(drawn(&mut h, "gates-recent-1-result=✕"));
    assert!(drawn(
        &mut h,
        "gates-recent-1-detail=yaat · heavy #2 · failed · exit 1"
    ));
    assert!(drawn(
        &mut h,
        "gates-recent-2-detail=claude-config · heavy #1"
    ));
    assert!(drawn(&mut h, "gates-recent-2-fallback=fell back"));
    assert!(drawn(&mut h, "gates-recent-2-ago=30m ago"));
    assert!(
        !drawn(&mut h, "gates-recent-0-fallback=fell back"),
        "no tag on a run that did not fall back"
    );
    for n in 0..4 {
        assert!(h.in_model(&format!("gates-week-{n}")), "week row {n}");
        assert!(drawn(&mut h, &format!("gates-week-{n}-command=cmd-{n}")));
    }
    assert!(!h.in_model("gates-week-4"), "four rows at most");
    assert!(drawn(&mut h, "gates-week-0-runs=10 runs"));
    assert!(drawn(&mut h, "gates-week-0-p90=p90 1m 48s"));

    h.advance(Duration::from_secs(15));
    let id = one_history(&mut h);
    h.send(gate_history_msg(
        Some(id),
        gate_history_runs().split_off(3),
        Vec::new(),
        Vec::new(),
    ));
    assert_eq!(recent_count(&mut h), Some(0));
    assert!(h.in_model("gates-recent-empty"));
    assert!(drawn(&mut h, "gates-recent-empty=No runs in the last 2 h"));
    assert!(drawn(&mut h, "gates-week-empty=No passed runs in 7 days"));
}

#[gpui::test]
fn a_click_on_the_week_header_folds_and_unfolds_its_rows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    opened(&mut h);
    let id = one_history(&mut h);
    answer(&mut h, id);
    assert!(h.in_model("gates-week-0"), "open by default");
    h.click_on("gates-week-toggle");
    assert!(!h.root(|root, _| root.gates_week_open()));
    assert!(!h.in_model("gates-week-0"), "folded");
    h.click_on("gates-week-toggle");
    assert!(h.in_model("gates-week-0"), "unfolded");
}

#[gpui::test]
fn a_gone_gate_state_drops_the_history(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    opened(&mut h);
    let id = one_history(&mut h);
    answer(&mut h, id);
    assert_eq!(recent_count(&mut h), Some(3));

    h.send(gate_state_msg(None));
    assert_eq!(
        recent_count(&mut h),
        None,
        "the history went with the state"
    );
    h.send(gate_state_msg(Some(gate_state("BOX"))));
    assert!(h.in_model("gates-panel"), "the view is back");
    assert!(!h.in_model("gates-recent"), "no block until a new reply");
    let id = one_history(&mut h);
    answer(&mut h, id);
    assert!(h.in_model("gates-recent"));
}

#[gpui::test]
fn an_error_echoing_the_history_id_ends_the_request_quietly(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    opened(&mut h);
    let id = one_history(&mut h);
    answer(&mut h, id);
    h.advance(Duration::from_secs(15));
    let id = one_history(&mut h);
    h.send(DaemonMessage::Error {
        code: None,
        message: "the gate journal is unreadable".to_owned(),
        request_id: Some(id),
    });
    assert!(!h.root(|root, _| root.gates_history_pending()));
    assert!(
        h.root(|root, _| root.toasts().is_empty()),
        "no toast for a history refusal"
    );
    for kind in ["heavy", "light"] {
        assert!(
            !drawn(
                &mut h,
                &format!("gates-error-{kind}=the gate journal is unreadable")
            ),
            "no pool error under {kind}"
        );
    }
    assert_eq!(recent_count(&mut h), Some(3), "the earlier history stays");
    h.advance(Duration::from_secs(15));
    one_history(&mut h);
}

/// The ids of the `GateHistory` messages the client sent [`REMOTE`] since
/// the last read.
fn remote_histories(h: &mut Harness<'_>) -> Vec<String> {
    let sent = h.host(&saved_remote()).sent();
    sent.into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::GateHistory { request_id } => request_id,
            _ => None,
        })
        .collect()
}

/// The id of the one `GateHistory` the client sent [`REMOTE`] since the
/// last read.
fn one_remote_history(h: &mut Harness<'_>) -> String {
    let mut ids = remote_histories(h);
    assert_eq!(ids.len(), 1, "one GateHistory with an id: {ids:?}");
    ids.remove(0)
}

/// A daemon `Error` answering request `id`.
fn refusal(id: String, code: Option<&str>) -> DaemonMessage {
    DaemonMessage::Error {
        code: code.map(str::to_owned),
        message: "refused".to_owned(),
        request_id: Some(id),
    }
}

/// The Gates view open over This PC's and [`REMOTE`]'s state, This PC's
/// history answered and `REMOTE`'s refused with `code`.
fn remote_refused(h: &mut Harness<'_>, code: Option<&str>) {
    remote_pushed(h);
    opened(h);
    let id = one_history(h);
    answer(h, id);
    let id = one_remote_history(h);
    h.host(&saved_remote()).send(refusal(id, code));
}

#[gpui::test]
fn a_host_that_refuses_history_as_unsupported_is_not_asked_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &Fixture::default(), &[]);
    remote_refused(&mut h, Some(protocol::error_codes::UNSUPPORTED_MESSAGE));
    for _ in 0..3 {
        h.advance(Duration::from_secs(15));
        let id = one_history(&mut h);
        answer(&mut h, id);
        assert_eq!(remote_histories(&mut h), Vec::<String>::new());
    }
    assert!(drawn(&mut h, &remote_id("pool-heavy")), "its slots show");
    assert!(!drawn(&mut h, &remote_id("recent")), "no Recent runs block");
    assert!(!drawn(&mut h, &remote_id("week")), "no Last 7 days block");
    assert!(h.root(|root, _| root.toasts().is_empty()));
}

#[gpui::test]
fn a_reconnected_host_is_asked_for_its_history_once_more(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &Fixture::default(), &[]);
    remote_refused(&mut h, Some(protocol::error_codes::UNSUPPORTED_MESSAGE));
    h.host(&saved_remote())
        .event(NetEvent::State(Connection::for_target(saved_remote())));
    h.host(&saved_remote()).connect();
    remote_pushed(&mut h);
    one_remote_history(&mut h);
}

#[gpui::test]
fn a_history_refusal_with_another_code_is_asked_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &Fixture::default(), &[]);
    remote_refused(&mut h, Some("something_else"));
    h.advance(Duration::from_secs(15));
    one_remote_history(&mut h);
}

#[gpui::test]
fn an_armed_remove_row_stays_armed_through_a_history_refusal(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        repos: vec![support::repo("r1", "C:/r1")],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    opened(&mut h);
    let id = one_history(&mut h);
    h.click_on("activity-sessions");
    h.right_click_on("container-repo:r1");
    h.click_on("container-menu-remove");
    let armed = Some("repo:r1".to_owned());
    assert_eq!(h.root(|root, _| root.repo_remove_armed()), armed);

    h.send(refusal(
        id,
        Some(protocol::error_codes::UNSUPPORTED_MESSAGE),
    ));
    assert_eq!(h.root(|root, _| root.repo_remove_armed()), armed);
    assert!(h.root(|root, _| root.toasts().is_empty()));
}

#[gpui::test]
fn another_hosts_gate_history_fills_only_its_own_section(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &Fixture::default(), &[]);
    remote_pushed(&mut h);
    opened(&mut h);
    let id = one_history(&mut h);
    let remote_id_asked = one_remote_history(&mut h);
    let reply = |id: &str| {
        gate_history_msg(
            Some(id.to_owned()),
            gate_history_runs(),
            Vec::new(),
            gate_history_summary(),
        )
    };
    let remote = HostKey::Remote(REMOTE.to_owned());
    h.host(&saved_remote()).send(reply(&id));
    assert_eq!(recent_count(&mut h), None, "This PC did not answer");
    assert!(h.root(|root, _| root.gates_history_pending()));
    assert_eq!(h.root(|root, _| root.gates_recent_count_on(&remote)), None);

    h.host(&saved_remote()).send(reply(&remote_id_asked));
    assert_eq!(
        h.root(|root, _| root.gates_recent_count_on(&remote)),
        Some(3)
    );
    assert!(drawn(&mut h, &remote_id("recent-1-command=dotnet test")));
    assert!(drawn(&mut h, &remote_id("week-0-command=cmd-0")));
    assert_eq!(recent_count(&mut h), None, "never This PC's");
    assert!(!drawn(&mut h, "gates-recent"));

    h.advance(Duration::from_secs(15));
    one_remote_history(&mut h);
    assert_eq!(history_sent(&mut h), [], "This PC's is still unanswered");
}

#[gpui::test]
fn a_reply_to_another_id_is_ignored(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    opened(&mut h);
    let id = one_history(&mut h);
    answer(&mut h, format!("{id}-other"));
    assert_eq!(recent_count(&mut h), None);
    assert!(h.root(|root, _| root.gates_history_pending()));
    answer(&mut h, id);
    assert_eq!(recent_count(&mut h), Some(3));
}

/// A local summary row of `command` in `repo` whose median is `p50`
/// seconds.
fn summary_row(command: &str, repo: &str, p50: f64) -> protocol::GateCommandSummary {
    protocol::GateCommandSummary {
        command: command.to_owned(),
        repo: Some(repo.to_owned()),
        remote: false,
        count: 5,
        p50_seconds: p50,
        p90_seconds: p50 * 2.0,
        max_seconds: p50 * 3.0,
    }
}

/// This PC pushed [`gate_state_full`] with its busy heavy slot keyed
/// `cargo nextest run` in `repo` (held five minutes), and its queue ticket
/// and waiting gate keyed `cargo clippy` in `other` (two minutes old); the
/// Gates view opened and its history request was answered with `summary`.
fn keyed(h: &mut Harness<'_>, dir: &TestDir, summary: Vec<protocol::GateCommandSummary>) {
    let log = dir.path().join("gate.log");
    std::fs::write(&log, "done\n").expect("write the gate's log");
    let mut state = gate_state_full("BOX", &log);
    let claim = state.pools[0].slots[0]
        .claim
        .as_mut()
        .expect("the busy heavy slot's claim");
    claim.command_key = Some("cargo nextest run".to_owned());
    claim.repo = Some("repo".to_owned());
    for gate in &mut state.pools[0].waiting {
        gate.command_key = Some("cargo clippy".to_owned());
        gate.repo = Some("other".to_owned());
    }
    for ticket in &mut state.queue {
        ticket.command_key = Some("cargo clippy".to_owned());
        ticket.repo = Some("other".to_owned());
    }
    h.reconnect_with_features(&[protocol::FEATURE_GATE_STATE]);
    h.send(gate_state_msg(Some(state)));
    h.sent();
    h.click_on("activity-gates");
    let id = one_history(h);
    h.send(gate_history_msg(Some(id), Vec::new(), Vec::new(), summary));
}

#[gpui::test]
fn a_busy_row_shows_its_usual_time_after_its_held_time(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    keyed(
        &mut h,
        &dir,
        vec![summary_row("cargo nextest run", "repo", 600.0)],
    );
    assert!(drawn(&mut h, "gates-slot-heavy-0-usual= / 10m"));
    assert!(drawn(&mut h, "gates-slot-heavy-0-time=5m"));
}

#[gpui::test]
fn a_row_held_past_its_usual_still_shows_the_usual(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    keyed(
        &mut h,
        &dir,
        vec![summary_row("cargo nextest run", "repo", 240.0)],
    );
    assert!(drawn(&mut h, "gates-slot-heavy-0-time=5m"));
    assert!(drawn(&mut h, "gates-slot-heavy-0-usual= / 4m"));
}

#[gpui::test]
fn queue_and_waiting_rows_show_their_usual_time(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    keyed(
        &mut h,
        &dir,
        vec![summary_row("cargo clippy", "other", 180.0)],
    );
    assert!(drawn(&mut h, "gates-queue-0-time=2m"));
    assert!(drawn(&mut h, "gates-queue-0-usual= / 3m"));
    assert!(drawn(&mut h, "gates-wait-heavy-0-time=2m"));
    assert!(drawn(&mut h, "gates-wait-heavy-0-usual= / 3m"));
}

#[gpui::test]
fn a_row_with_no_matching_summary_row_shows_no_usual(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    keyed(&mut h, &dir, gate_history_summary());
    assert!(drawn(&mut h, "gates-slot-heavy-0-time=5m"));
    for selector in [
        "gates-slot-heavy-0-usual",
        "gates-queue-0-usual",
        "gates-wait-heavy-0-usual",
    ] {
        assert!(!drawn(&mut h, selector), "{selector}");
    }
}

#[gpui::test]
fn the_hidden_view_asks_for_the_history_every_60_s(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    pushed(&mut h);
    h.sent();
    h.advance(Duration::from_secs(59));
    assert_eq!(history_sent(&mut h), [], "not before 60 s");
    h.advance(Duration::from_secs(1));
    one_history(&mut h);
    h.advance(Duration::from_secs(60));
    assert_eq!(
        history_sent(&mut h),
        [],
        "none while the last one is unanswered"
    );
}

/// The footer's failure tail after the history answered with `run`.
fn tail_after(h: &mut Harness<'_>, run: protocol::GateHistoryRun) -> Option<String> {
    opened(h);
    let id = one_history(h);
    h.send(gate_history_msg(
        Some(id),
        vec![run],
        Vec::new(),
        Vec::new(),
    ));
    h.root(|root, _| root.gates_failure_tail())
}

#[gpui::test]
fn a_run_failed_lately_tails_the_footer_for_10_minutes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let failed = gate_history_run(
        5101,
        "dotnet test",
        "yaat",
        1,
        protocol::GateRunState::Failed,
        2,
    );
    let tail = tail_after(&mut h, failed).expect("a failure tail");
    assert!(tail.contains("✕ failed") && tail.contains("yaat"), "{tail}");
    assert!(h.in_model("footer-gates-tail"));
    assert!(drawn(&mut h, &format!("footer-gates-tail={tail}")));
    assert!(drawn(&mut h, "footer-gates-text=Gates 3/5"));

    h.advance(Duration::from_mins(9));
    assert_eq!(h.root(|root, _| root.gates_failure_tail()), None);
    assert!(!h.in_model("footer-gates-tail"));
}

#[gpui::test]
fn the_failure_tails_age_moves_and_the_tail_goes_with_no_other_event(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    // Ended 12 s ago by the clock the footer reads.
    let started = h.root(|root, _| root.wall_now()) - chrono::TimeDelta::milliseconds(120_500);
    let mut failed = gate_history_run(
        5103,
        "dotnet test",
        "yaat",
        1,
        protocol::GateRunState::Failed,
        0,
    );
    failed.started = Some(started);
    let before = tail_after(&mut h, failed).expect("a failure tail");
    h.click_on("activity-gates");
    assert!(drawn(&mut h, &format!("footer-gates-tail={before}")));

    h.advance(Duration::from_secs(1));

    let after = h
        .root(|root, _| root.gates_failure_tail())
        .expect("still a tail");
    assert_ne!(after, before);
    assert!(
        drawn(&mut h, &format!("footer-gates-tail={after}")),
        "drawn anew"
    );
    for _ in 0..21 {
        h.advance(Duration::from_secs(30));
    }
    assert!(!h.in_model("footer-gates-tail"));
    assert!(!h.root(|root, _| root.live_timer_armed()));
}

#[gpui::test]
fn a_run_failed_with_status_124_tails_the_footer_as_timed_out(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let mut timed_out = gate_history_run(
        5102,
        "cargo nextest run",
        "rustling-tulip",
        0,
        protocol::GateRunState::Failed,
        2,
    );
    timed_out.status = Some(124);
    let tail = tail_after(&mut h, timed_out).expect("a failure tail");
    assert!(tail.contains("⏱ timed out"), "{tail}");
    assert!(drawn(&mut h, &format!("footer-gates-tail={tail}")));
}

/// The Gates panel showing [`gate_state_full`] with its remote pool named `name`.
fn named_remote(h: &mut Harness<'_>, dir: &TestDir, name: Option<&str>) {
    let mut state = gate_state_full("BOX", &dir.path().join("gate.log"));
    let remote = state.remote.as_mut().expect("the fixture's remote pool");
    remote.name = name.map(str::to_owned);
    h.reconnect_with_features(&[protocol::FEATURE_GATE_STATE]);
    h.send(gate_state_msg(Some(state)));
    h.click_on("activity-gates");
}

#[gpui::test]
fn the_remote_pool_is_titled_by_its_builder(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    named_remote(&mut h, &dir, Some("builder@box"));
    assert!(drawn(&mut h, "gates-pool-remote-title-text=BUILDER · BOX"));
}

#[gpui::test]
fn a_remote_pool_with_no_name_is_titled_remote(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    named_remote(&mut h, &dir, None);
    assert!(drawn(&mut h, "gates-pool-remote-title-text=REMOTE"));
}

#[gpui::test]
fn a_long_builder_name_leaves_the_count_in_the_panel(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    named_remote(&mut h, &dir, Some(&"very-long-builder-name-".repeat(4)));
    let title = h.bounds("gates-pool-remote-title");
    let count = h.bounds("gates-pool-remote-count=1 of 1 busy");
    assert!(
        title.right() <= count.left(),
        "{title:?} runs into {count:?}"
    );
    assert!(
        count.right() <= h.bounds("gates-panel").right(),
        "{count:?}"
    );
}

#[gpui::test]
fn a_rows_usual_time_is_the_runs_own_when_the_gate_expects_one(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let expected = |p50| protocol::GateExpected {
        p50: Some(p50),
        ..protocol::GateExpected::default()
    };
    let mut state = gate_state_full("BOX", &dir.path().join("gate.log"));
    let claim = state.pools[0].slots[0]
        .claim
        .as_mut()
        .expect("a busy claim");
    claim.expected = Some(expected(240.0));
    state.queue[0].expected = Some(expected(180.0));
    h.reconnect_with_features(&[protocol::FEATURE_GATE_STATE]);
    h.send(gate_state_msg(Some(state)));
    h.click_on("activity-gates");
    assert!(drawn(&mut h, "gates-slot-heavy-0-usual= / 4m"));
    assert!(drawn(&mut h, "gates-queue-0-usual= / 3m"));
}

#[gpui::test]
fn a_waiting_row_takes_the_usual_time_of_its_queue_ticket(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    let mut state = gate_state_full("BOX", &dir.path().join("gate.log"));
    let since = chrono::Utc::now() - chrono::Duration::minutes(11);
    let waiting = &mut state.pools[0].waiting[0];
    waiting.since = Some(since);
    waiting.command_key = Some("cargo clippy".to_owned());
    waiting.repo = Some("other".to_owned());
    let ticket = &mut state.queue[0];
    ticket.arrived = Some(since);
    ticket.command_key = Some("cargo clippy".to_owned());
    ticket.repo = Some("other".to_owned());
    ticket.expected = Some(protocol::GateExpected {
        p50: Some(240.0),
        p90: Some(900.0),
        ..protocol::GateExpected::default()
    });
    h.reconnect_with_features(&[protocol::FEATURE_GATE_STATE]);
    h.send(gate_state_msg(Some(state)));
    h.click_on("activity-gates");
    let id = one_history(&mut h);
    let mut summary = gate_history_summary();
    summary[0].command = "cargo clippy".to_owned();
    summary[0].repo = Some("other".to_owned());
    summary[0].p50_seconds = 600.0;
    h.send(gate_history_msg(Some(id), Vec::new(), Vec::new(), summary));
    assert!(drawn(&mut h, "gates-queue-0-usual= / 4m"));
    assert!(drawn(&mut h, "gates-wait-heavy-0-usual= / 4m"));
}
