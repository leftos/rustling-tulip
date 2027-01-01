//! Gates specs of a builder's pool: the line that says a measuring run has
//! reserved it, its free slots, the runs held back from it and its own slots;
//! then the builders a queue row waits for and why a recent run ran here.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use std::time::Duration;

use crate::support;

use chrono::Utc;
use gpui::{Modifiers, TestAppContext, px};
use protocol::{
    ClientMessage, GateBehind, GateBuilderHold, GateBuilderPool, GateBuilderSlots, GateFellBack,
    GateHeldBackRun, GateHistoryRun, GateRunState, GateState,
};
use support::{
    Fixture, Harness, TestDir, gate_history_msg, gate_history_run, gate_state_full, gate_state_msg,
};

/// Whether the element tagged `selector` was ever drawn.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).origin.x >= px(0.0)
}

/// The id `rest` in the remote pool's block.
fn pool(rest: &str) -> String {
    format!("gates-pool-remote-{rest}")
}

/// [`gate_state_full`] with a remote pool `builder@box` of three slots, pid
/// 4400 in the first, a builder `mac-mini` (pool id `aa`) with one free slot,
/// and whatever `change` makes of them.
fn state(dir: &TestDir, change: impl FnOnce(&mut GateState)) -> GateState {
    let mut state = gate_state_full("BOX", &dir.path().join("gate.log"));
    let free = |index: u32| protocol::GateSlot {
        index,
        ..state.pools[0].slots[3].clone()
    };
    let (second, third, other) = (free(1), free(2), free(0));
    let remote = state.remote.as_mut().expect("the fixture's remote pool");
    remote.name = Some("builder@box".to_owned());
    remote.count = 3;
    remote.slots.extend([second, third]);
    state.builders = vec![GateBuilderPool {
        id: "aa".to_owned(),
        name: Some("builder@mac-mini".to_owned()),
        host: None,
        os: None,
        count: 1,
        problem: None,
        routed: true,
        slots: vec![other],
        hold: None,
        held_back: Vec::new(),
        own_slots: None,
    }];
    change(&mut state);
    state
}

/// The Gates panel open over `state`.
fn open<'a>(cx: &'a mut TestAppContext, dir: &TestDir, state: GateState) -> Harness<'a> {
    let mut h = Harness::with(cx, dir, &Fixture::default());
    h.reconnect_with_features(&[protocol::FEATURE_GATE_STATE]);
    h.send(gate_state_msg(Some(state)));
    h.click_on("activity-gates");
    h
}

/// The remote pool of `state`.
fn remote(state: &mut GateState) -> &mut protocol::GateRemotePool {
    state.remote.as_mut().expect("the remote pool")
}

/// yaat's measuring run of pid 41, which reserved its builder 6 minutes ago.
fn hold(measuring: bool, still_going: Option<u32>) -> GateBuilderHold {
    GateBuilderHold {
        pid: 41,
        since: Some(Utc::now() - chrono::Duration::minutes(6)),
        repo: Some("yaat".to_owned()),
        command: Some("cargo bench".to_owned()),
        measuring,
        still_going,
    }
}

/// The run of `pid`, held back `minutes` ago.
fn held(pid: u32, minutes: i64, behind: GateBehind) -> GateHeldBackRun {
    GateHeldBackRun {
        pid,
        behind,
        since: Some(Utc::now() - chrono::Duration::minutes(minutes)),
        cwd: Some(r"X:\dev\tower".to_owned()),
        command_line: Some(format!("cargo test --jobs {pid}")),
    }
}

/// Rests the mouse on the element `selector` until its tooltip shows.
fn hover(h: &mut Harness<'_>, selector: &str) {
    let at = h.bounds(selector).center();
    h.hover(at, Modifiers::default());
    h.advance(Duration::from_secs(1));
}

#[gpui::test]
fn a_reserved_builder_says_whose_run_waits_for_how_many(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let state = state(&dir, |state| {
        remote(state).hold = Some(hold(false, Some(3)));
    });
    let mut h = open(cx, &dir, state);
    assert!(drawn(
        &mut h,
        &pool("hold=Reserved by yaat · waiting for 3 runs")
    ));
    assert!(drawn(&mut h, &pool("hold-time=6m")));
    let line = h.bounds(&pool("hold"));
    assert!(line.top() >= h.bounds(&pool("title")).bottom());
    assert!(line.bottom() <= h.bounds("gates-slot-remote-0").top());
    assert!(!drawn(&mut h, "gates-pool-builder-0-hold"));

    hover(&mut h, &pool("hold"));
    assert!(drawn(&mut h, "tooltip=cargo bench\nPID 41"));
}

#[gpui::test]
fn a_measuring_run_no_longer_waits_for_others(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let state = state(&dir, |state| {
        remote(state).hold = Some(hold(true, Some(3)));
    });
    let mut h = open(cx, &dir, state);
    assert!(drawn(&mut h, &pool("hold=Reserved by yaat · measuring")));
    assert!(drawn(&mut h, &pool("hold-time=6m")));
}

#[gpui::test]
fn only_the_reserved_builders_free_slots_read_reserved(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let state = state(&dir, |state| {
        let pool = remote(state);
        pool.hold = Some(hold(false, None));
        pool.slots[2].stale = pool.slots[0].claim.clone();
    });
    let mut h = open(cx, &dir, state);
    assert!(drawn(&mut h, "gates-slot-remote-1-state=reserved"));
    assert!(drawn(
        &mut h,
        "gates-slot-remote-2-state=reserved · stale pid 4400"
    ));
    assert!(drawn(&mut h, "gates-slot-builder-0-0-state=free"));
    assert!(drawn(&mut h, "gates-slot-heavy-3-state=free"));
}

#[gpui::test]
fn held_back_runs_show_unless_they_already_hold_a_slot(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let state = state(&dir, |state| {
        remote(state).held_back = vec![
            held(4400, 9, GateBehind::Drain),
            held(51, 5, GateBehind::Drain),
            held(52, 2, GateBehind::Hold),
        ];
    });
    let mut h = open(cx, &dir, state);
    for (n, pid, age, behind) in [
        (0, 51, "5m", "behind a drain"),
        (1, 52, "2m", "behind the measurement"),
    ] {
        let row = pool(&format!("held-{n}"));
        assert!(drawn(&mut h, &row));
        for part in [
            format!("command=cargo test --jobs {pid}"),
            format!("time={age}"),
            format!("detail=dev/tower · {behind}"),
        ] {
            assert!(drawn(&mut h, &format!("{row}-{part}")), "{row}-{part}");
        }
    }
    assert!(!drawn(&mut h, &pool("held-2")), "pid 4400 is in a slot");
    let caption = h.bounds(&pool("held"));
    assert!(caption.top() >= h.bounds("gates-slot-remote-2").bottom());
    assert!(caption.bottom() <= h.bounds(&pool("held-0")).top());
}

#[gpui::test]
fn held_back_runs_count_nowhere(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let state = state(&dir, |state| {
        let pool = remote(state);
        pool.hold = Some(hold(false, Some(1)));
        pool.held_back = vec![held(51, 5, GateBehind::Hold), held(52, 2, GateBehind::Hold)];
    });
    let mut h = open(cx, &dir, state);
    assert!(drawn(&mut h, &pool("held-1")));
    assert!(drawn(&mut h, &pool("count=1 of 3 busy")));
    assert!(!drawn(&mut h, &pool("waiting")));
    assert!(drawn(&mut h, "footer-gates-text=Gates 3/6"));
    let badge = h.root(|root, _| root.gates_badge());
    assert_eq!(badge.as_deref(), Some("3"));
}

#[gpui::test]
fn a_queue_row_names_the_builders_it_waits_for_on_a_second_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let state = state(&dir, |state| {
        let mut ticket = state.queue[0].clone();
        ticket.pid = 61;
        ticket.arrived = Some(Utc::now() - chrono::Duration::minutes(1));
        ticket.remote = true;
        ticket.also_pools = vec!["aa".to_owned()];
        state.queue.push(ticket);
    });
    let mut h = open(cx, &dir, state);
    assert!(drawn(
        &mut h,
        "gates-queue-1-waits=waits for box or mac-mini"
    ));
    assert!(drawn(&mut h, "gates-queue-1-time=1m"));
    assert!(!drawn(&mut h, "gates-queue-0-waits"));
    let (plain, two_lines) = (h.bounds("gates-queue-0"), h.bounds("gates-queue-1"));
    assert!(plain.size.height < two_lines.size.height);
    let (line, command) = (
        h.bounds("gates-queue-1-waits"),
        h.bounds("gates-queue-1-command=cargo clippy"),
    );
    assert!(line.top() >= command.bottom() && line.bottom() <= two_lines.bottom());
}

#[gpui::test]
fn the_builders_own_slots_stand_last_in_its_block(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let state = state(&dir, |state| {
        let pool = remote(state);
        pool.held_back = vec![held(51, 5, GateBehind::Hold)];
        pool.own_slots = Some(GateBuilderSlots {
            at: Some(Utc::now() - chrono::Duration::minutes(2)),
            taken: 3,
            count: Some(4),
        });
    });
    let mut h = open(cx, &dir, state);
    assert!(drawn(
        &mut h,
        &pool("own-slots=3 of 4 taken on the builder itself · 2m ago")
    ));
    let line = h.bounds(&pool("own-slots"));
    assert!(line.top() >= h.bounds(&pool("held-0")).bottom());
    assert!(!drawn(&mut h, "gates-pool-builder-0-own-slots"));
}

/// The Gates panel open with `runs` as its recent runs.
fn with_runs<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    runs: Vec<GateHistoryRun>,
) -> Harness<'a> {
    let mut h = open(cx, dir, state(dir, |_| {}));
    let id = h.sent().into_iter().find_map(|msg| match msg {
        ClientMessage::GateHistory { request_id } => request_id,
        _ => None,
    });
    h.send(gate_history_msg(id, runs, Vec::new(), Vec::new()));
    h
}

/// The attempt on `host` that sent a run back for `reason`.
fn sent_back(reason: &str, host: &str) -> GateFellBack {
    GateFellBack {
        reason: reason.to_owned(),
        host: Some(host.to_owned()),
    }
}

#[gpui::test]
fn a_recent_run_says_why_it_stayed_or_who_sent_it_back(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let run = |pid, ago| gate_history_run(pid, "cargo test", "yaat", 0, GateRunState::Ok, ago);
    let kept = GateHistoryRun {
        not_routed: Some("no pattern".to_owned()),
        ..run(71, 1)
    };
    let back = GateHistoryRun {
        fell_back: vec![
            sent_back("full", "builder@box"),
            sent_back("unreachable", "mac-mini"),
        ],
        fallback: Some("unreachable".to_owned()),
        ..run(72, 2)
    };
    let mut h = with_runs(cx, &dir, vec![kept, back, run(73, 3)]);
    for (n, routing) in [
        (0, " · kept here: no pattern"),
        (1, " · sent back by mac-mini: unreachable"),
        (2, ""),
    ] {
        let detail = format!("gates-recent-{n}-detail=yaat · heavy #1{routing}");
        assert!(drawn(&mut h, &detail), "{detail}");
    }
    assert!(drawn(&mut h, "gates-recent-1-fallback=fell back"));

    hover(&mut h, "gates-recent-1");
    let tip = "tooltip=sent back by box: full\nsent back by mac-mini: unreachable";
    assert!(drawn(&mut h, tip));
}

#[gpui::test]
fn a_long_reason_leaves_the_runs_age_in_the_panel(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let reason = "a reason of many words ".repeat(8);
    let run = GateHistoryRun {
        not_routed: Some(reason.clone()),
        ..gate_history_run(71, "cargo test", "yaat", 0, GateRunState::Ok, 1)
    };
    let mut h = with_runs(cx, &dir, vec![run]);
    let detail = format!("gates-recent-0-detail=yaat · heavy #1 · kept here: {reason}");
    let detail = h.bounds(&detail);
    assert!(detail.origin.x >= px(0.0), "{detail:?}");
    let ago = h.bounds("gates-recent-0-ago=1m ago");
    assert!(detail.right() <= ago.left(), "{detail:?} runs into {ago:?}");
    assert!(ago.right() <= h.bounds("gates-panel").right(), "{ago:?}");
}

#[gpui::test]
fn a_state_with_none_of_it_draws_as_before(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let run = gate_history_run(71, "cargo test", "yaat", 0, GateRunState::Ok, 1);
    let mut h = with_runs(cx, &dir, vec![run]);
    for rest in ["hold", "held", "held-0", "own-slots"] {
        assert!(!drawn(&mut h, &pool(rest)), "{rest}");
    }
    assert!(drawn(&mut h, "gates-slot-remote-1-state=free"));
    assert!(!drawn(&mut h, "gates-queue-0-waits"));
    assert_eq!(h.bounds("gates-queue-0").size.height, px(22.0), "one line");
    assert!(drawn(&mut h, "gates-recent-0-detail=yaat · heavy #1"));
}
