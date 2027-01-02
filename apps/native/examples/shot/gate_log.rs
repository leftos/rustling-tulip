//! The `gate-log` shots: one gate log tab of a finished, failed run, its log
//! made up line by line, and with `gate-log-find` its find bar open.

use chrono::{DateTime, Duration, Utc};
use protocol::{
    ClientMessage, DaemonMessage, FollowSource, GateLogFailure, GateLogLine, GateLogLineKind,
    GateLogProgram, GateLogStage, GateLogStageKind, GateRunState, TabContent, TabEntry,
};

use crate::gates::shot_gate_reply;
use crate::view::View;

/// The tab's id.
const GATE_LOG_TAB: &str = "t-gate-log";

/// What the `gate-log-find` shot looks for.
pub(super) const GATE_LOG_WORD: &str = "watered";

const PID: u32 = 7300;
const COMMAND: &str = "cargo nextest run --workspace";
const LOG: &str = r"X:\dev\garden\.tmp\test.log";

/// The run's tests, one result line each.
const TESTS: u64 = 380;
/// The tests that fail, by their place in the run.
const FAILS: [u64; 2] = [214, 301];
/// When the command began and how long a test takes, in milliseconds.
const COMMAND_AT: u64 = 218_000;
const TEST_MS: u64 = 40;

/// The line numbers and times of the log's marks.
#[derive(Default)]
struct Marks {
    set_up: u64,
    command: u64,
    back: u64,
    failures: Vec<GateLogFailure>,
}

/// When the run took its slot, for a shot taken at `now`.
fn started(now: DateTime<Utc>) -> DateTime<Utc> {
    now - Duration::minutes(9)
}

/// The tab list: the gate log tab alone.
fn gate_log_tabs(now: DateTime<Utc>) -> DaemonMessage {
    DaemonMessage::Tabs {
        tabs: vec![TabEntry {
            id: GATE_LOG_TAB.to_owned(),
            name: "cargo nextest run".to_owned(),
            content: TabContent::Follow {
                source: FollowSource::GateLog {
                    pid: PID,
                    started: started(now),
                },
                host: None,
            },
            created_at: now,
            picked_layout: None,
        }],
    }
}

/// The `GateHistory` reply to `request_id`: the `gates` shot's, with the
/// tab's run first, failed after 3m 54s.
pub(super) fn gate_log_history(now: DateTime<Utc>, request_id: Option<String>) -> DaemonMessage {
    let mut reply = shot_gate_reply(View::Gates, now, request_id);
    if let DaemonMessage::GateHistory { runs, .. } = &mut reply
        && let Some(mut run) = runs.first().cloned()
    {
        run.pid = PID;
        COMMAND.clone_into(&mut run.command);
        run.repo = Some("garden".to_owned());
        run.state = GateRunState::Failed;
        run.status = Some(100);
        run.started = Some(started(now));
        run.held_seconds = Some(234.0);
        run.log = Some(LOG.to_owned());
        runs.insert(0, run);
    }
    reply
}

/// The replies to a `ViewGateLog`: the whole log, then its outline; `None`
/// for any other message.
pub(super) fn gate_log_view(msg: &ClientMessage) -> Option<Vec<DaemonMessage>> {
    let ClientMessage::ViewGateLog { pid, started, .. } = msg else {
        return None;
    };
    let (pid, started) = (*pid, *started);
    let (lines, marks) = log();
    let stage = |kind, label: Option<&str>, line, took_ms| GateLogStage {
        kind,
        label: label.map(str::to_owned),
        line,
        took_ms,
        open_since_ms: None,
    };
    let program = |name: &str, count, cpu_ms| GateLogProgram {
        name: name.to_owned(),
        cpu_ms,
        count,
    };
    let outline = DaemonMessage::GateLogOutline {
        pid,
        started,
        begun_at: Some(started),
        stages: vec![
            stage(GateLogStageKind::Waited, None, 0, 216_000),
            stage(
                GateLogStageKind::SetUp,
                Some("builder@plum"),
                marks.set_up,
                2000,
            ),
            stage(GateLogStageKind::Command, None, marks.command, 15_900),
            stage(GateLogStageKind::BroughtBack, None, marks.back, 300),
        ],
        failures: marks.failures,
        more_failures: false,
        programs: vec![
            program("rustc.exe", 412, 3_002_500),
            program("link.exe", 1270, 368_200),
            program("garden_tests.exe", 380, 91_200),
        ],
    };
    let lines = DaemonMessage::GateLogLines {
        pid,
        started,
        first: 0,
        total: lines.len() as u64,
        lines,
        reset: true,
        request_id: None,
    };
    Some(vec![lines, outline])
}

/// The reply to a `FindInGateLog`: every line that holds its query; `None` for
/// any other message.
pub(super) fn gate_log_matches(msg: &ClientMessage) -> Option<DaemonMessage> {
    let ClientMessage::FindInGateLog {
        pid,
        started,
        query,
        from,
        request_id,
    } = msg
    else {
        return None;
    };
    let (lines, _) = log();
    let held = |line: &GateLogLine| line.text.to_lowercase().contains(&query.to_lowercase());
    Some(DaemonMessage::GateLogMatches {
        pid: *pid,
        started: *started,
        request_id: request_id.clone(),
        searched: lines.len() as u64,
        lines: (0..)
            .zip(&lines)
            .filter(|(number, line)| number >= from && held(line))
            .map(|(number, _)| number)
            .collect(),
        more: false,
    })
}

/// Whether the find bar counts its matches.
pub(super) fn gate_log_found(root: &rustling_tulip_native::RootView) -> bool {
    let count = root.gate_log_find_count(GATE_LOG_TAB);
    count.is_some_and(|count| count.contains(" of "))
}

/// Whether the log's lines are drawn.
pub(super) fn gate_log_reached(root: &rustling_tulip_native::RootView) -> bool {
    root.active_tab_id() == Some(GATE_LOG_TAB)
        && root
            .follow_tab_lines(GATE_LOG_TAB)
            .is_some_and(|lines| lines.iter().any(|line| line.contains("FAIL [")))
}

/// The run's lines and their marks.
fn log() -> (Vec<GateLogLine>, Marks) {
    use GateLogLineKind::{Command, Note, Verdict};
    let mut lines = Vec::new();
    let mut marks = Marks::default();
    let mut say = |at_ms: u64, kind, text: &str| {
        let text = text.to_owned();
        lines.push(GateLogLine { at_ms, kind, text });
        lines.len() as u64
    };
    say(0, Note, "gate: waiting for a builder: plum is full");
    marks.set_up = say(210_000, Note, "gate: still waiting for a builder (3m 30s)");
    say(216_000, Note, "gate: preflighting builder@plum");
    marks.command = say(217_500, Note, "gate: running on builder@plum");
    say(COMMAND_AT, Command, "   Compiling garden-beds v0.3.0");
    say(COMMAND_AT, Command, "warning: unused variable: `spade`");
    say(COMMAND_AT, Command, "    Finished `test` profile in 0.4s");
    for test in 1..=TESTS {
        let at = COMMAND_AT + test * TEST_MS;
        let name = format!("garden::suite {}", test_name(test));
        if !FAILS.contains(&test) {
            say(
                at,
                Command,
                &format!(
                    "        PASS [   0.{:03}s] ({test:>3}/{TESTS}) {name}",
                    test * 7 % 900
                ),
            );
            continue;
        }
        let fail = format!("        FAIL [   0.678s] ({test:>3}/{TESTS}) {name}");
        let line = say(at, Command, &fail) - 1;
        for text in [
            "  stderr \u{2500}\u{2500}\u{2500}".to_owned(),
            format!("    thread '{}' panicked at tests\\beds.rs:{}:5:", test_name(test), test * 3),
            "    assertion failed: every bed is watered before the sun is up, and no bed is watered twice on one day".to_owned(),
            "    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace".to_owned(),
        ] {
            say(at, Command, &text);
        }
        marks.failures.push(GateLogFailure {
            title: name,
            line,
            lines: 5,
            at_ms: at,
        });
    }
    let end = COMMAND_AT + TESTS * TEST_MS;
    say(
        end,
        Command,
        "     Summary [  15.200s] 380 tests run: 378 passed, 2 failed, 0 skipped",
    );
    marks.back = say(end, Command, "error: test run failed");
    say(
        end + 400,
        Note,
        "gate: the command changed no file on builder@plum; nothing to bring back",
    );
    say(
        end + 700,
        Verdict,
        "gate: FAILED (status 100) on builder@plum",
    );
    (lines, marks)
}

/// The made-up name of test `test`.
fn test_name(test: u64) -> String {
    const BEDS: [&str; 5] = ["roses", "tulips", "herbs", "beans", "ferns"];
    const ACTS: [&str; 7] = [
        "are_watered_before_the_sun_is_up",
        "keep_their_label_after_a_move",
        "close_for_the_winter",
        "share_one_hose",
        "are_planted_in_rows",
        "are_weeded_once_a_week",
        "lose_no_seed_when_the_wind_turns",
    ];
    let pick = |from: &[&'static str], at: u64| {
        let index = usize::try_from(at).unwrap_or(0) % from.len();
        from[index]
    };
    format!("{}::{}", pick(&BEDS, test), pick(&ACTS, test))
}

/// The tab list `view` opens with: the fixture's `tabs`, or the gate log tab.
pub(super) fn tab_list(view: View, now: DateTime<Utc>, tabs: &DaemonMessage) -> DaemonMessage {
    if matches!(view, View::GateLog | View::GateLogFind) {
        gate_log_tabs(now)
    } else {
        tabs.clone()
    }
}
