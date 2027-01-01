//! Tests of the build gate's state and history, and dispatched runs.

use chrono::{DateTime, Utc};

use super::super::*;

fn gate_time(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .expect("an RFC 3339 time")
        .with_timezone(&Utc)
}

fn gate_claim(pid: u32) -> GateClaim {
    GateClaim {
        pid: Some(pid),
        started: Some(gate_time("2026-11-05T09:58:00Z")),
        cwd: Some(r"X:\dev\repo".to_owned()),
        command: Some("cargo nextest run".to_owned()),
        log: Some(r"X:\dev\repo\.tmp\test.log".to_owned()),
        timeout_seconds: Some(600.0),
        command_key: Some("cargo nextest run".to_owned()),
        repo: Some("repo".to_owned()),
        reason: Some("release build".to_owned()),
        expected: Some(GateExpected {
            p50: Some(42.0),
            p90: Some(90.5),
            n: Some(12),
            key: Some("cargo nextest run".to_owned()),
        }),
    }
}

fn gate_slot(index: u32, state: GateSlotState) -> GateSlot {
    GateSlot {
        index,
        name: format!("gate-slot-{index}"),
        state,
        claim: None,
        stale: None,
        processes: 0,
        last_line: None,
        critical: false,
        extra: Some(false),
    }
}

fn gate_waiting(pid: u32) -> GateWaiting {
    GateWaiting {
        pid,
        since: Some(gate_time("2026-11-05T09:59:30Z")),
        cwd: Some(r"X:\dev\other".to_owned()),
        command_line: "gate.exe run -- cargo build".to_owned(),
        command_key: Some("cargo build".to_owned()),
        repo: Some("other".to_owned()),
    }
}

/// A measuring run's hold on a builder, waiting for 2 runs or `measuring`.
fn gate_hold(measuring: bool) -> GateBuilderHold {
    GateBuilderHold {
        pid: 4800,
        since: Some(gate_time("2026-11-05T09:57:00Z")),
        repo: Some("repo".to_owned()),
        command: Some("cargo bench".to_owned()),
        measuring,
        still_going: (!measuring).then_some(2),
    }
}

/// A run held back behind a measuring run's hold, and one behind a drain.
fn gate_held_back() -> Vec<GateHeldBackRun> {
    [(4801, GateBehind::Hold), (4802, GateBehind::Drain)]
        .map(|(pid, behind)| GateHeldBackRun {
            pid,
            behind,
            since: Some(gate_time("2026-11-05T09:58:30Z")),
            cwd: Some(r"X:\dev\other".to_owned()),
            command_line: Some("cargo build".to_owned()),
        })
        .to_vec()
}

fn gate_own_slots() -> GateBuilderSlots {
    GateBuilderSlots {
        at: Some(gate_time("2026-11-05T09:59:00Z")),
        taken: 3,
        count: Some(4),
    }
}

/// A remote ticket with every field filled.
fn gate_ticket() -> GateQueueTicket {
    GateQueueTicket {
        kind: "heavy".to_owned(),
        holds: false,
        remote: true,
        pool: Some("1a2b3c4d".to_owned()),
        also_pools: vec!["host".to_owned(), "5e6f7a8b".to_owned()],
        pinned: true,
        pid: 4300,
        arrived: Some(gate_time("2026-11-05T09:59:30Z")),
        age_seconds: 30.0,
        cwd: Some(r"X:\dev\other".to_owned()),
        command_line: Some("gate.exe run -- cargo build".to_owned()),
        reason: Some("release build".to_owned()),
        expected: Some(GateExpected {
            p50: Some(42.0),
            p90: Some(90.5),
            n: Some(12),
            key: Some("cargo build".to_owned()),
        }),
        command_key: Some("cargo build".to_owned()),
        repo: Some("other".to_owned()),
    }
}

/// A state with every part filled: both pools, a busy slot with a claim,
/// a held slot, a free slot with a stale claim, an extra slot, a queue
/// ticket, a waiting gate, a critical holder, a remote pool and a builder
/// pool (each with a hold, held-back runs and its own slots) and a covered
/// run.
fn gate_full_state() -> GateState {
    let busy = GateSlot {
        claim: Some(gate_claim(4100)),
        processes: 3,
        last_line: Some("Compiling protocol".to_owned()),
        ..gate_slot(0, GateSlotState::Busy)
    };
    let held = GateSlot {
        critical: true,
        ..gate_slot(1, GateSlotState::Held)
    };
    let free_with_stale = GateSlot {
        stale: Some(gate_claim(4000)),
        ..gate_slot(2, GateSlotState::Free)
    };
    let extra = GateSlot {
        claim: Some(gate_claim(4200)),
        extra: Some(true),
        ..gate_slot(3, GateSlotState::Busy)
    };
    GateState {
        now: Some(gate_time("2026-11-05T10:00:00Z")),
        machine: "BOX".to_owned(),
        processors: 16,
        critical: Some(GateCriticalState {
            holder: Some(GateSlot {
                claim: Some(gate_claim(4500)),
                extra: None,
                ..gate_slot(0, GateSlotState::Busy)
            }),
            waiting: vec![gate_waiting(4600)],
        }),
        queue: vec![gate_ticket()],
        pools: vec![
            GatePool {
                kind: GateSlotKind::Heavy,
                count: 3,
                default: 4,
                set: Some(3),
                problem: None,
                slots: vec![busy, held, free_with_stale, extra],
                waiting: vec![gate_waiting(4300)],
            },
            GatePool {
                kind: GateSlotKind::Light,
                count: 1,
                default: 8,
                set: None,
                problem: Some("slot-counts.json: light is not a number".to_owned()),
                slots: vec![gate_slot(0, GateSlotState::Free)],
                waiting: Vec::new(),
            },
        ],
        remote: Some(GateRemotePool {
            name: Some("builder@box".to_owned()),
            count: 1,
            problem: None,
            slots: vec![gate_slot(0, GateSlotState::Free)],
            hold: Some(gate_hold(false)),
            held_back: gate_held_back(),
            own_slots: Some(gate_own_slots()),
        }),
        builders: vec![GateBuilderPool {
            id: "1a2b3c4d".to_owned(),
            name: Some("builder@mac-mini".to_owned()),
            host: Some("builder@mac-mini".to_owned()),
            os: Some("macos".to_owned()),
            count: 2,
            problem: None,
            routed: true,
            slots: vec![gate_slot(0, GateSlotState::Free)],
            hold: Some(gate_hold(true)),
            held_back: gate_held_back(),
            own_slots: Some(gate_own_slots()),
        }],
        covered: vec![GateCoveredRun {
            pid: 4700,
            start: Some(gate_time("2026-11-05T09:59:50Z")),
            parent_pid: 4100,
            command: "cargo fmt --all --check".to_owned(),
            cwd: r"X:\dev\repo".to_owned(),
            since: Some(gate_time("2026-11-05T09:59:51Z")),
        }],
    }
}

#[test]
fn gate_state_round_trips() {
    let msg = DaemonMessage::GateState {
        state: Some(Box::new(gate_full_state())),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.starts_with(r#"{"type":"gate_state""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
    assert!(
        matches!(&back, DaemonMessage::GateState { state: Some(s) } if **s == gate_full_state()),
        "{back:?}"
    );
}

#[test]
fn gate_state_none_round_trips() {
    let msg = DaemonMessage::GateState { state: None };
    let json = serde_json::to_string(&msg).expect("serializes");
    for json in [json.as_str(), r#"{"type":"gate_state"}"#] {
        let back: DaemonMessage = serde_json::from_str(json).expect("decodes");
        assert!(
            matches!(&back, DaemonMessage::GateState { state: None }),
            "{json}: {back:?}"
        );
    }
}

fn dispatch_run_full() -> DispatchRunSnapshot {
    DispatchRunSnapshot {
        run_id: "9f2c1e".to_owned(),
        title: "Add the dispatch-run types".to_owned(),
        backend: "native".to_owned(),
        tier: Some(2),
        worktree: "X:/dev/repo".to_owned(),
        main_checkout: Some("X:/dev/repo-main".to_owned()),
        run_dir: "X:/dev/repo/.tmp/dispatch/9f2c1e".to_owned(),
        started_at: gate_time("2026-11-11T09:00:00Z"),
        status: DispatchRunStatus::Working,
        metrics: SessionMetrics {
            input_tokens: 1200,
            output_tokens: 340,
            cost_usd: 0.42,
            last_activity_at: Some(gate_time("2026-11-11T09:10:00Z")),
        },
        recent_actions: vec!["read crates/protocol/src/lib.rs".to_owned()],
        agent_session_id: Some("conv-a".to_owned()),
        session_id: Some("sess-b".to_owned()),
        resumed_from: Some("conv-c".to_owned()),
        auto_resume: true,
        subagents: Vec::new(),
    }
}

#[test]
fn dispatch_run_messages_round_trip() {
    let runs = DaemonMessage::DispatchRuns {
        runs: vec![dispatch_run_full()],
    };
    let json = serde_json::to_string(&runs).expect("serializes");
    assert!(json.starts_with(r#"{"type":"dispatch_runs""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
    assert!(
        matches!(&back, DaemonMessage::DispatchRuns { runs } if runs == &vec![dispatch_run_full()]),
        "{back:?}"
    );

    let updated = DaemonMessage::DispatchRunUpdated {
        run: dispatch_run_full(),
    };
    let json = serde_json::to_string(&updated).expect("serializes");
    assert!(
        json.starts_with(r#"{"type":"dispatch_run_updated""#),
        "{json}"
    );
    let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
    assert!(
        matches!(&back, DaemonMessage::DispatchRunUpdated { run } if run == &dispatch_run_full()),
        "{back:?}"
    );

    let removed = DaemonMessage::DispatchRunRemoved {
        run_id: "9f2c1e".to_owned(),
    };
    let json = serde_json::to_string(&removed).expect("serializes");
    assert!(
        json.starts_with(r#"{"type":"dispatch_run_removed""#),
        "{json}"
    );
    let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
    assert!(
        matches!(&back, DaemonMessage::DispatchRunRemoved { run_id } if run_id == "9f2c1e"),
        "{back:?}"
    );
}

#[test]
fn dispatch_run_status_unknown_decodes_as_unknown() {
    let status: DispatchRunStatus = serde_json::from_str(r#""paused""#).expect("decodes");
    assert_eq!(status, DispatchRunStatus::Unknown);
}

#[test]
fn dispatch_run_snapshot_decodes_without_defaulted_fields() {
    let json = r#"{"run_id":"9f2c1e","title":"T","backend":"native",
            "worktree":"X:/dev/repo","run_dir":"X:/dev/repo/.tmp/dispatch/9f2c1e",
            "started_at":"2026-11-11T09:00:00Z","status":"working"}"#;
    let run: DispatchRunSnapshot = serde_json::from_str(json).expect("decodes");
    assert_eq!(run.tier, None);
    assert_eq!(run.main_checkout, None);
    assert_eq!(run.metrics, SessionMetrics::default());
    assert_eq!(run.recent_actions, Vec::<String>::new());
    assert_eq!(run.agent_session_id, None);
    assert_eq!(run.session_id, None);
    assert_eq!(run.resumed_from, None);
    assert!(!run.auto_resume);
    assert_eq!(run.subagents, Vec::<SubagentSnapshot>::new());
    assert_eq!(run.status, DispatchRunStatus::Working);
    assert_eq!(run.started_at, gate_time("2026-11-11T09:00:00Z"));
}

#[test]
fn dispatch_run_snapshot_carries_its_subagents() {
    let run = DispatchRunSnapshot {
        run_id: "9f2c1e".to_owned(),
        title: "T".to_owned(),
        backend: "native".to_owned(),
        tier: None,
        worktree: "X:/dev/repo".to_owned(),
        main_checkout: None,
        run_dir: "X:/dev/repo/.tmp/dispatch/9f2c1e".to_owned(),
        started_at: gate_time("2026-11-11T09:00:00Z"),
        status: DispatchRunStatus::Working,
        metrics: SessionMetrics::default(),
        recent_actions: Vec::new(),
        agent_session_id: None,
        session_id: None,
        resumed_from: None,
        auto_resume: false,
        subagents: vec![SubagentSnapshot {
            agent_id: "a1".to_owned(),
            depth: 1,
            state: AgentState::Running,
            ..SubagentSnapshot::default()
        }],
    };
    let json = serde_json::to_string(&run).expect("serializes");
    let back: DispatchRunSnapshot = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, run);

    let bare = DispatchRunSnapshot {
        subagents: Vec::new(),
        ..run
    };
    let json = serde_json::to_string(&bare).expect("serializes");
    assert!(
        !json.contains("subagents"),
        "an empty list is omitted: {json}"
    );
}

#[test]
fn stop_dispatch_run_round_trips() {
    let stop = ClientMessage::StopDispatchRun {
        run_id: "9f2c1e".to_owned(),
        request_id: Some("req-7".to_owned()),
    };
    let json = serde_json::to_string(&stop).expect("serializes");
    assert!(json.starts_with(r#"{"type":"stop_dispatch_run""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("decodes");
    assert!(
        matches!(
            &back,
            ClientMessage::StopDispatchRun { run_id, request_id: Some(id) }
                if run_id == "9f2c1e" && id == "req-7"
        ),
        "{back:?}"
    );

    let bare: ClientMessage =
        serde_json::from_str(r#"{"type":"stop_dispatch_run","run_id":"9f2c1e"}"#)
            .expect("decodes without a request id");
    assert!(
        matches!(
            &bare,
            ClientMessage::StopDispatchRun { run_id, request_id: None } if run_id == "9f2c1e"
        ),
        "{bare:?}"
    );
}

#[test]
fn gate_unknown_enum_values_decode_in_place() {
    let json = r#"{"type":"gate_state","state":{"machine":"BOX","processors":8,
            "pools":[{"kind":"medium","count":2,"slots":[{"index":0,"state":"parked","name":"gate-slot-0"}]}]}}"#;
    let back: DaemonMessage = serde_json::from_str(json).expect("decodes");
    let DaemonMessage::GateState { state: Some(state) } = back else {
        panic!("expected a gate state: {back:?}");
    };
    assert_eq!(state.machine, "BOX");
    assert_eq!(state.processors, 8);
    let pool = state.pools.first().expect("a pool");
    assert_eq!(pool.kind, GateSlotKind::Unknown);
    assert_eq!(pool.count, 2);
    let slot = pool.slots.first().expect("a slot");
    assert_eq!(slot.state, GateSlotState::Unknown);
    assert_eq!(slot.name, "gate-slot-0");

    let run: GateHistoryRun =
        serde_json::from_str(r#"{"kind":"heavy","pid":7,"state":"paused"}"#).expect("decodes");
    assert_eq!(run.state, GateRunState::Unknown);
    assert_eq!(run.pid, 7);

    let held: GateHeldBackRun =
        serde_json::from_str(r#"{"pid":8,"behind":"lunch"}"#).expect("decodes");
    assert_eq!(held.behind, GateBehind::Unknown);
    assert_eq!(held.pid, 8);
}

#[test]
fn gate_missing_optional_fields_default() {
    let slot: GateSlot = serde_json::from_str(r#"{"index":2,"state":"free"}"#).expect("decodes");
    assert_eq!(
        slot,
        GateSlot {
            index: 2,
            name: String::new(),
            state: GateSlotState::Free,
            claim: None,
            stale: None,
            processes: 0,
            last_line: None,
            critical: false,
            extra: None,
        }
    );
    let claim: GateClaim = serde_json::from_str("{}").expect("decodes");
    assert_eq!(
        claim,
        GateClaim {
            pid: None,
            started: None,
            cwd: None,
            command: None,
            log: None,
            timeout_seconds: None,
            command_key: None,
            repo: None,
            reason: None,
            expected: None,
        }
    );
    let remote: GateRemotePool = serde_json::from_str("{}").expect("decodes");
    assert_eq!(remote.name, None);
    assert_eq!(remote.hold, None);
    assert_eq!(remote.held_back, []);
    assert_eq!(remote.own_slots, None);
    let builder: GateBuilderPool = serde_json::from_str(r#"{"id":"b"}"#).expect("decodes");
    assert_eq!(builder.hold, None);
    assert_eq!(builder.held_back, []);
    assert_eq!(builder.own_slots, None);
    let ticket: GateQueueTicket =
        serde_json::from_str(r#"{"kind":"heavy","pid":5}"#).expect("decodes");
    assert_eq!(ticket.also_pools, Vec::<String>::new());
    let run: GateHistoryRun = serde_json::from_str(r#"{"kind":"heavy","pid":5}"#).expect("decodes");
    assert_eq!(run.not_routed, None);
    assert_eq!(run.fell_back, []);
    let hold: GateBuilderHold = serde_json::from_str("{}").expect("decodes");
    assert_eq!(hold, GateBuilderHold::default());
    assert!(!hold.measuring);
    let held: GateHeldBackRun = serde_json::from_str("{}").expect("decodes");
    assert_eq!(held.behind, GateBehind::Unknown);
    assert_eq!(held, GateHeldBackRun::default());
    let own: GateBuilderSlots = serde_json::from_str("{}").expect("decodes");
    assert_eq!(own, GateBuilderSlots::default());
    let back: GateFellBack = serde_json::from_str("{}").expect("decodes");
    assert_eq!(back, GateFellBack::default());
    let claim: GateClaim =
        serde_json::from_str(r#"{"pid":5,"surprise":true}"#).expect("an unknown field is ignored");
    assert_eq!(claim.pid, Some(5));
    let state: GateState = serde_json::from_str("{}").expect("decodes");
    assert_eq!(state.now, None);
    assert_eq!(state.critical, None);
    assert!(
        state.pools.is_empty() && state.queue.is_empty(),
        "{state:?}"
    );
}

/// A live entry's command key and repo survive a round trip, and an
/// entry an older daemon wrote without them decodes with both `None`.
#[test]
fn gate_live_entries_carry_a_command_key_and_repo_or_none() {
    let claim = gate_claim(4100);
    let back: GateClaim =
        serde_json::from_str(&serde_json::to_string(&claim).expect("serializes")).expect("decodes");
    assert_eq!(back.command_key.as_deref(), Some("cargo nextest run"));
    assert_eq!(back.repo.as_deref(), Some("repo"));
    let waiting = gate_waiting(4300);
    let back: GateWaiting =
        serde_json::from_str(&serde_json::to_string(&waiting).expect("serializes"))
            .expect("decodes");
    assert_eq!(back, waiting);
    let ticket = gate_full_state().queue.remove(0);
    let back: GateQueueTicket =
        serde_json::from_str(&serde_json::to_string(&ticket).expect("serializes"))
            .expect("decodes");
    assert_eq!(back.command_key.as_deref(), Some("cargo build"));
    assert_eq!(back.repo.as_deref(), Some("other"));

    let claim: GateClaim =
        serde_json::from_str(r#"{"pid":5,"command":"cargo test"}"#).expect("decodes");
    assert_eq!((claim.command_key, claim.repo), (None, None));
    let waiting: GateWaiting =
        serde_json::from_str(r#"{"pid":6,"command_line":"cargo test"}"#).expect("decodes");
    assert_eq!((waiting.command_key, waiting.repo), (None, None));
    let ticket: GateQueueTicket =
        serde_json::from_str(r#"{"kind":"heavy","pid":7,"command_line":"cargo test"}"#)
            .expect("decodes");
    assert_eq!((ticket.command_key, ticket.repo), (None, None));
}

#[test]
fn gate_unknown_top_level_type_is_absorbed() {
    let parsed =
        InboundDaemonMessage::from_json_str(r#"{"type":"gate_something_new"}"#).expect("parse");
    let InboundDaemonMessage::Unknown { type_tag, .. } = parsed else {
        panic!("expected Unknown");
    };
    assert_eq!(type_tag, "gate_something_new");
}

#[test]
fn gate_set_slot_count_round_trips() {
    let cases = [
        (
            GateSlotKind::Heavy,
            Some(4),
            Some("r1"),
            r#"{"type":"set_gate_slot_count","kind":"heavy","count":4,"request_id":"r1"}"#,
        ),
        (
            GateSlotKind::Light,
            None,
            None,
            r#"{"type":"set_gate_slot_count","kind":"light","count":null}"#,
        ),
    ];
    for (kind, count, request_id, json) in cases {
        let msg = ClientMessage::SetGateSlotCount {
            kind,
            count,
            request_id: request_id.map(str::to_owned),
        };
        let sent = serde_json::to_string(&msg).expect("serializes");
        assert_eq!(sent, json, "an absent request_id is omitted");
        let back: ClientMessage = serde_json::from_str(json).expect("decodes");
        assert!(
            matches!(
                &back,
                ClientMessage::SetGateSlotCount { kind: k, count: c, request_id: id }
                    if *k == kind && *c == count && id.as_deref() == request_id
            ),
            "{back:?}"
        );
    }
    let back: ClientMessage =
        serde_json::from_str(r#"{"type":"set_gate_slot_count","kind":"light"}"#).expect("decodes");
    assert!(
        matches!(
            &back,
            ClientMessage::SetGateSlotCount {
                kind: GateSlotKind::Light,
                count: None,
                request_id: None
            }
        ),
        "{back:?}"
    );
}

#[test]
fn gate_slot_count_set_round_trips() {
    let cases = [
        (
            GateSlotKind::Light,
            Some(64),
            Some("r1"),
            r#"{"type":"gate_slot_count_set","kind":"light","count":64,"request_id":"r1"}"#,
        ),
        (
            GateSlotKind::Heavy,
            None,
            None,
            r#"{"type":"gate_slot_count_set","kind":"heavy","count":null}"#,
        ),
    ];
    for (kind, count, request_id, json) in cases {
        let msg = DaemonMessage::GateSlotCountSet {
            kind,
            count,
            request_id: request_id.map(str::to_owned),
        };
        let sent = serde_json::to_string(&msg).expect("serializes");
        assert_eq!(sent, json, "an absent request_id is omitted");
        let back: DaemonMessage = serde_json::from_str(json).expect("decodes");
        assert!(
            matches!(
                &back,
                DaemonMessage::GateSlotCountSet { kind: k, count: c, request_id: id }
                    if *k == kind && *c == count && id.as_deref() == request_id
            ),
            "{back:?}"
        );
    }
}

fn gate_history_run(state: GateRunState, pid: u32) -> GateHistoryRun {
    GateHistoryRun {
        command: "cargo nextest run".to_owned(),
        cwd: Some(r"X:\dev\repo.wt\rt-1".to_owned()),
        repo: Some("repo".to_owned()),
        kind: "heavy".to_owned(),
        slot: Some(0),
        remote: false,
        host: None,
        fallback: Some("full".to_owned()),
        reason: Some("proving".to_owned()),
        pid,
        process_start: Some(gate_time("2026-11-05T09:00:00Z")),
        parent_pid: Some(4000),
        state,
        running: false,
        queued: Some(gate_time("2026-11-05T09:00:01Z")),
        started: Some(gate_time("2026-11-05T09:00:05Z")),
        waited_seconds: Some(4.0),
        held_seconds: Some(120.5),
        status: Some(0),
        verdict: Some("passed".to_owned()),
        wall_seconds: Some(119.0),
        adjusted_seconds: Some(100.25),
        abandoned: vec![r"Local\gate-slot-1".to_owned()],
        remote_take: Some(GateRemoteTake {
            started: Some(gate_time("2026-11-05T08:59:00Z")),
            waited_seconds: Some(1.5),
            fell_back_at: Some(gate_time("2026-11-05T08:59:59Z")),
        }),
        cold: Some(true),
        critical_pid: Some(4900),
        not_routed: Some("no pattern".to_owned()),
        fell_back: vec![
            GateFellBack {
                reason: "full".to_owned(),
                host: None,
            },
            GateFellBack {
                reason: "unreachable".to_owned(),
                host: Some("builder@box".to_owned()),
            },
        ],
        log: Some(r"X:\dev\repo.wt\rt-1\.tmp\test.log".to_owned()),
        log_overwritten: false,
    }
}

#[test]
fn a_gate_history_run_without_a_log_omits_it() {
    let run = GateHistoryRun {
        log: None,
        ..gate_history_run(GateRunState::Ok, 7)
    };
    let sent = serde_json::to_string(&run).expect("serializes");
    assert!(!sent.contains("\"log\""), "{sent}");
    let back: GateHistoryRun = serde_json::from_str(&sent).expect("decodes an older daemon's row");
    assert_eq!(back, run);
}

#[test]
fn a_gate_history_run_sends_log_overwritten_only_when_set() {
    let kept = gate_history_run(GateRunState::Ok, 7);
    let sent = serde_json::to_string(&kept).expect("serializes");
    assert!(!sent.contains("log_overwritten"), "{sent}");
    let back: GateHistoryRun =
        serde_json::from_str(&sent).expect("decodes a row without the field");
    assert!(!back.log_overwritten);

    let gone = GateHistoryRun {
        log_overwritten: true,
        ..kept
    };
    let sent = serde_json::to_string(&gone).expect("serializes");
    assert!(sent.contains(r#""log_overwritten":true"#), "{sent}");
    let back: GateHistoryRun = serde_json::from_str(&sent).expect("decodes");
    assert_eq!(back, gone);
}

#[test]
fn gate_history_round_trips() {
    for (request_id, json) in [
        (Some("h1"), r#"{"type":"gate_history","request_id":"h1"}"#),
        (None, r#"{"type":"gate_history"}"#),
    ] {
        let msg = ClientMessage::GateHistory {
            request_id: request_id.map(str::to_owned),
        };
        let sent = serde_json::to_string(&msg).expect("serializes");
        assert_eq!(sent, json, "an absent request_id is omitted");
        let back: ClientMessage = serde_json::from_str(json).expect("decodes");
        assert!(
            matches!(&back, ClientMessage::GateHistory { request_id: id } if id.as_deref() == request_id),
            "{back:?}"
        );
    }

    let states = [
        (GateRunState::Ok, "ok"),
        (GateRunState::Failed, "failed"),
        (GateRunState::Abandoned, "abandoned"),
        (GateRunState::Running, "running"),
        (GateRunState::Unrecorded, "unrecorded"),
        (GateRunState::Parent, "parent"),
        (GateRunState::Covered, "covered"),
    ];
    let runs: Vec<GateHistoryRun> = (1..)
        .zip(states)
        .map(|(pid, (state, _))| gate_history_run(state, pid))
        .collect();
    let open = vec![gate_history_run(GateRunState::Running, 4)];
    let summary = vec![GateCommandSummary {
        command: "cargo nextest run".to_owned(),
        repo: Some("repo".to_owned()),
        remote: true,
        count: 9,
        p50_seconds: 60.0,
        p90_seconds: 120.0,
        max_seconds: 180.5,
    }];
    let msg = DaemonMessage::GateHistory {
        request_id: Some("h1".to_owned()),
        runs: runs.clone(),
        open: open.clone(),
        summary: summary.clone(),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    for (_, wire) in states {
        assert!(
            json.contains(&format!(r#""state":"{wire}""#)),
            "{wire}: {json}"
        );
    }
    let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
    assert!(
        matches!(
            &back,
            DaemonMessage::GateHistory { request_id: Some(id), runs: r, open: o, summary: s }
                if id == "h1" && *r == runs && *o == open && *s == summary
        ),
        "{back:?}"
    );
    let back: DaemonMessage = serde_json::from_str(r#"{"type":"gate_history"}"#).expect("decodes");
    assert!(
        matches!(
            &back,
            DaemonMessage::GateHistory { request_id: None, runs, open, summary }
                if runs.is_empty() && open.is_empty() && summary.is_empty()
        ),
        "{back:?}"
    );
}
