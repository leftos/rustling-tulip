//! The gates shots: gate history and slot state.

use chrono::{DateTime, Utc};
use protocol::DaemonMessage;

/// The fake daemon's `GateHistory` reply to `request_id` at `now`: four
/// finished runs (an ok `cargo nextest run --workspace` in rustling-tulip,
/// a failed `dotnet test` in yaat, a timed-out run in claude-config and an
/// ok run that fell back from the remote pool), one running run, and five
/// seven-day summary rows.
#[expect(
    clippy::too_many_lines,
    reason = "one literal fixture, read top to bottom like the mock's state"
)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "a fixture's held seconds are far inside i64"
)]
pub(super) fn shot_gate_history(now: DateTime<Utc>, request_id: Option<String>) -> DaemonMessage {
    use protocol::{GateCommandSummary, GateHistoryRun, GateRunState};
    let run = |pid: u32,
               command: &str,
               repo: &str,
               slot: Option<u32>,
               state: GateRunState,
               status: Option<i64>,
               ended: i64,
               held: f64| {
        let started = now
            - chrono::Duration::minutes(ended)
            - chrono::Duration::milliseconds((held * 1000.0) as i64);
        GateHistoryRun {
            command: command.to_owned(),
            cwd: Some(format!(r"X:\dev\{repo}")),
            repo: Some(repo.to_owned()),
            kind: "heavy".to_owned(),
            slot,
            remote: false,
            host: None,
            fallback: None,
            reason: None,
            pid,
            process_start: Some(started - chrono::Duration::seconds(3)),
            parent_pid: None,
            state,
            running: false,
            queued: Some(started - chrono::Duration::seconds(3)),
            started: Some(started),
            waited_seconds: Some(3.0),
            held_seconds: Some(held),
            status,
            verdict: None,
            wall_seconds: None,
            adjusted_seconds: None,
            abandoned: Vec::new(),
            remote_take: None,
            cold: None,
            critical_pid: None,
            log: None,
            log_overwritten: false,
        }
    };
    let mut running = run(
        4100,
        r"C:\Users\me\.cargo\bin\cargo.exe nextest run -p rustling-tulip-native",
        "rustling-tulip",
        Some(0),
        GateRunState::Running,
        None,
        0,
        360.0,
    );
    running.running = true;
    running.held_seconds = None;
    let mut fell_back = run(
        3980,
        "cargo build --release",
        "rustling-tulip",
        Some(2),
        GateRunState::Ok,
        Some(0),
        41,
        203.0,
    );
    fell_back.fallback = Some("full".to_owned());
    let runs = vec![
        run(
            3990,
            "cargo nextest run --workspace",
            "rustling-tulip",
            Some(1),
            GateRunState::Ok,
            Some(0),
            4,
            108.0,
        ),
        run(
            3985,
            "dotnet test",
            "yaat",
            Some(0),
            GateRunState::Failed,
            Some(1),
            3,
            42.0,
        ),
        run(
            3982,
            "pwsh -NoProfile -File tools/check.ps1",
            "claude-config",
            None,
            GateRunState::Failed,
            Some(124),
            26,
            600.0,
        ),
        fell_back,
    ];
    let summary = |command: &str, repo: &str, count: u32, p90: f64| GateCommandSummary {
        command: command.to_owned(),
        repo: Some(repo.to_owned()),
        remote: false,
        count,
        p50_seconds: p90 * 0.7,
        p90_seconds: p90,
        max_seconds: p90 * 1.4,
    };
    DaemonMessage::GateHistory {
        request_id,
        runs,
        open: vec![running],
        summary: vec![
            summary("cargo nextest run --workspace", "rustling-tulip", 42, 118.0),
            summary("cargo clippy --workspace", "rustling-tulip", 31, 64.0),
            summary("dotnet test", "yaat", 18, 252.0),
            summary("cargo build --release", "rustling-tulip", 9, 3780.0),
            summary("pwsh tools/check.ps1", "claude-config", 6, 37.0),
            // The live gates' rows, past the four the week block shows.
            summary(
                r"C:\Users\me\.cargo\bin\cargo.exe nextest run -p rustling-tulip-native",
                "rustling-tulip",
                5,
                343.0,
            ),
            summary("cargo clippy --workspace -- -D warnings", "gate", 5, 257.0),
            summary("cargo fmt --all --check", "rustling-tulip", 5, 129.0),
            summary("cargo nextest run --workspace", "ops-tower", 5, 343.0),
            GateCommandSummary {
                remote: true,
                ..summary("dotnet test yaat.slnx", "yaat", 5, 429.0)
            },
        ],
    }
}

/// The fake daemon's gate state at `now`, after lane A's busy state: heavy
/// 4 with two busy slots, a held one and a free one with a stale claim, and
/// a gate waiting for it; light 2 with one busy; one queue ticket; a remote
/// pool of 2 with one busy.
#[expect(
    clippy::too_many_lines,
    reason = "one literal fixture, read top to bottom like the mock's state"
)]
pub(super) fn shot_gate_state(now: DateTime<Utc>) -> protocol::GateState {
    use protocol::{
        GateClaim, GatePool, GateQueueTicket, GateRemotePool, GateSlot, GateSlotKind,
        GateSlotState, GateWaiting,
    };
    let slot = |index: u32, state: GateSlotState| GateSlot {
        index,
        name: format!("gate-slot-{index}"),
        state,
        claim: None,
        stale: None,
        processes: 0,
        last_line: None,
        critical: false,
        extra: Some(false),
    };
    let claim = |pid: u32, minutes: i64, cwd: &str, command: &str| GateClaim {
        pid: Some(pid),
        started: Some(now - chrono::Duration::minutes(minutes)),
        cwd: Some(cwd.to_owned()),
        command: Some(command.to_owned()),
        log: Some(format!(r"C:\Users\me\AppData\Local\gate\logs\{pid}.log")),
        timeout_seconds: Some(1800.0),
        command_key: None,
        repo: None,
        reason: None,
        expected: None,
    };
    // A busy slot's claim carries the key and repo of its summary row in
    // `shot_gate_history`, so its row shows the usual time.
    let busy = |index: u32,
                pid: u32,
                minutes: i64,
                cwd: &str,
                command: &str,
                line: &str,
                (repo, key): (&str, &str)| GateSlot {
        claim: Some(GateClaim {
            command_key: Some(key.to_owned()),
            repo: Some(repo.to_owned()),
            ..claim(pid, minutes, cwd, command)
        }),
        processes: 4,
        last_line: Some(line.to_owned()),
        ..slot(index, GateSlotState::Busy)
    };
    let waiting_since = now - chrono::Duration::minutes(1);
    let mut heavy = GatePool {
        kind: GateSlotKind::Heavy,
        count: 4,
        default: 4,
        set: Some(4),
        problem: None,
        slots: vec![
            busy(
                0,
                4100,
                6,
                r"X:\dev\rustling-tulip.wt\rt-1001",
                r"C:\Users\me\.cargo\bin\cargo.exe nextest run -p rustling-tulip-native",
                "PASS [ 0.071s] ui_gates::the_badge_counts_busy_and_held_slots",
                (
                    "rustling-tulip",
                    r"C:\Users\me\.cargo\bin\cargo.exe nextest run -p rustling-tulip-native",
                ),
            ),
            busy(
                1,
                4102,
                2,
                r"X:\dev\gate.wt\g-41",
                "cargo clippy --workspace -- -D warnings",
                "Checking gate-state v0.4.0",
                ("gate", "cargo clippy --workspace -- -D warnings"),
            ),
            slot(2, GateSlotState::Held),
            GateSlot {
                stale: Some(claim(3920, 40, r"X:\dev\repo", "cargo build")),
                ..slot(3, GateSlotState::Free)
            },
        ],
        waiting: vec![GateWaiting {
            pid: 4210,
            since: Some(waiting_since),
            cwd: Some(r"X:\dev\ops-tower".to_owned()),
            command_line: "cargo nextest run --workspace".to_owned(),
            command_key: Some("cargo nextest run --workspace".to_owned()),
            repo: Some("ops-tower".to_owned()),
        }],
    };
    if let Some(claim) = heavy.slots[0].claim.as_mut() {
        claim.reason = Some("full suite before landing".to_owned());
        claim.expected = Some(protocol::GateExpected {
            p50: Some(240.0),
            p90: Some(420.0),
            n: Some(12),
            key: claim.command_key.clone(),
        });
    }
    let light = GatePool {
        kind: GateSlotKind::Light,
        count: 2,
        default: 2,
        set: None,
        problem: None,
        slots: vec![
            busy(
                0,
                4120,
                1,
                r"X:\dev\rustling-tulip",
                "cargo fmt --all --check",
                "Diff in apps/native/src/gates_view.rs",
                ("rustling-tulip", "cargo fmt --all --check"),
            ),
            slot(1, GateSlotState::Free),
        ],
        waiting: Vec::new(),
    };
    protocol::GateState {
        now: Some(now),
        machine: "LEFTOS-DESK".to_owned(),
        processors: 16,
        critical: None,
        queue: vec![GateQueueTicket {
            kind: "heavy".to_owned(),
            holds: false,
            remote: false,
            pool: None,
            pinned: false,
            pid: 4210,
            arrived: Some(waiting_since),
            age_seconds: 60.0,
            cwd: Some(r"X:\dev\ops-tower".to_owned()),
            command_line: Some("cargo nextest run --workspace".to_owned()),
            reason: None,
            expected: None,
            command_key: Some("cargo nextest run --workspace".to_owned()),
            repo: Some("ops-tower".to_owned()),
        }],
        pools: vec![heavy, light],
        remote: Some(GateRemotePool {
            count: 2,
            problem: None,
            name: Some("builder@leftos-buildbox".to_owned()),
            slots: vec![
                busy(
                    0,
                    5100,
                    3,
                    r"X:\dev\yaat",
                    "dotnet test yaat.slnx",
                    "Passed!  - Failed: 0, Passed: 412",
                    ("yaat", "dotnet test yaat.slnx"),
                ),
                slot(1, GateSlotState::Free),
            ],
        }),
        builders: Vec::new(),
        covered: Vec::new(),
    }
}

/// A host's gate state in the `gates-hosts` shot at `now`: the `gates`
/// shot's local pools on `machine` with `processors` cores, with nothing
/// queued, waiting or remote, so two hosts' sections fit the window.
pub(super) fn shot_host_gate_state(
    now: DateTime<Utc>,
    machine: &str,
    processors: u32,
) -> protocol::GateState {
    let mut state = shot_gate_state(now);
    machine.clone_into(&mut state.machine);
    state.processors = processors;
    state.queue.clear();
    state.remote = None;
    for pool in &mut state.pools {
        pool.waiting.clear();
    }
    state
}
