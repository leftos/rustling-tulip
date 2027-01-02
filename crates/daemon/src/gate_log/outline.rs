//! The outline of a gate log, kept line by line: the run's stages, its
//! failures, and the programs that used the most CPU.

use std::collections::HashSet;
use std::time::Duration;

use protocol::{GateLogFailure, GateLogProgram, GateLogStage, GateLogStageKind};
use tracing::debug;

use super::failure::{self, Failure, Listed};
use super::line::{Line, LineClass, PROGRAMS, starts_with_any, wait};

/// The most failures listed.
const MAX_FAILURES: usize = 200;
/// The most lines of a failure's block, its own line included.
const MAX_BLOCK: u32 = 60;
/// The most programs listed.
const MAX_PROGRAMS: usize = 5;

/// How the gate's notes about bringing a builder's results back start.
const RETURNS: [&str; 4] = [
    "gate: pulling outputs",
    "gate: installing outputs",
    "gate: syncing back",
    "gate-remote-outputs",
];

/// The outline of the lines taken so far.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Outline {
    stages: Stages,
    failures: Failures,
    programs: Vec<GateLogProgram>,
    changed: bool,
}

impl Outline {
    /// Take the log's next line. `number` is the one it has in the index,
    /// or the next line's for a line that is not indexed.
    pub(crate) fn take(&mut self, line: &Line, number: u64) {
        let staged = self.stages.take(line, number);
        let failed = self.failures.take(line, number);
        let counted = line.class == LineClass::Programs && self.take_programs(&line.text);
        self.changed |= staged || failed || counted;
    }

    /// Whether the outline changed since this was last asked.
    pub(crate) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// The run's stages, in the order it first entered them.
    pub(crate) fn stages(&self) -> &[GateLogStage] {
        &self.stages.listed
    }

    /// The first [`MAX_FAILURES`] failures, in the log's order.
    pub(crate) fn failures(&self) -> &[GateLogFailure] {
        &self.failures.listed
    }

    /// Whether the log holds more failures than are listed.
    pub(crate) fn more_failures(&self) -> bool {
        self.failures.more
    }

    /// The programs that used the most CPU, as the gate ordered them.
    pub(crate) fn programs(&self) -> &[GateLogProgram] {
        &self.programs
    }

    fn take_programs(&mut self, text: &str) -> bool {
        let pieces = text.strip_prefix(PROGRAMS).unwrap_or("").split(", ");
        let programs = pieces.filter_map(program).take(MAX_PROGRAMS).collect();
        let changed = self.programs != programs;
        self.programs = programs;
        changed
    }
}

/// The program a piece `<name> <seconds> s in <count>` describes.
fn program(piece: &str) -> Option<GateLogProgram> {
    let parsed = || {
        let (used, count) = piece.rsplit_once(" s in ")?;
        let (name, seconds) = used.rsplit_once(' ')?;
        let cpu = Duration::try_from_secs_f64(seconds.parse().ok()?).ok()?;
        Some(GateLogProgram {
            name: name.to_owned(),
            cpu_ms: u64::try_from(cpu.as_millis()).ok()?,
            count: count.parse().ok()?,
        })
    };
    let program = parsed();
    if program.is_none() {
        debug!(
            piece,
            "gate_log: a program's CPU time does not parse; left out"
        );
    }
    program
}

/// How far the run is.
#[derive(Debug, Default, PartialEq, Eq)]
enum Phase {
    /// The command has written nothing yet.
    #[default]
    Before,
    /// The command has written its first line.
    Begun,
    /// The verdict has come.
    Over,
}

/// The run's stages. It is in one at a time, the listed one that has an
/// `open_since_ms`, or in none.
#[derive(Debug, Default, PartialEq, Eq)]
struct Stages {
    phase: Phase,
    listed: Vec<GateLogStage>,
    /// Whether a builder is being made ready, so that the set-up goes on
    /// after a wait.
    setting_up: bool,
}

impl Stages {
    /// Take a line; whether a stage changed.
    fn take(&mut self, line: &Line, number: u64) -> bool {
        if self.phase == Phase::Over {
            return false;
        }
        match line.class {
            LineClass::Command => {
                self.phase = Phase::Begun;
                self.switch(Some(GateLogStageKind::Command), line.at_ms, number)
            }
            LineClass::Verdict => {
                self.phase = Phase::Over;
                self.switch(None, line.at_ms, number)
            }
            _ if self.phase == Phase::Before => self.take_before(line, number),
            _ => {
                starts_with_any(&line.text, &RETURNS)
                    && self.switch(Some(GateLogStageKind::BroughtBack), line.at_ms, number)
            }
        }
    }

    /// Take a line of the gate from before the command's first.
    fn take_before(&mut self, line: &Line, number: u64) -> bool {
        let at_ms = line.at_ms;
        if wait(&line.text).is_some() {
            self.switch(Some(GateLogStageKind::Waited), at_ms, number)
        } else if let Some(name) = line.text.strip_prefix("gate: preflighting ") {
            self.setting_up = true;
            let switched = self.switch(Some(GateLogStageKind::SetUp), at_ms, number);
            self.name_set_up(name) || switched
        } else if falls_back(&line.text) {
            self.setting_up = false;
            self.switch(None, at_ms, number)
        } else if self.current() == Some(GateLogStageKind::Waited) {
            let resumed = self.setting_up.then_some(GateLogStageKind::SetUp);
            self.switch(resumed, at_ms, number)
        } else {
            false
        }
    }

    fn current(&self) -> Option<GateLogStageKind> {
        self.listed
            .iter()
            .find(|stage| stage.open_since_ms.is_some())
            .map(|stage| stage.kind)
    }

    /// End the present stretch at `at_ms` and begin one of `next`, unless
    /// the run is in `next` already; whether it was not. A stretch whose
    /// end is stamped before its start took no time.
    fn switch(&mut self, next: Option<GateLogStageKind>, at_ms: u64, number: u64) -> bool {
        if self.current() == next {
            return false;
        }
        for stage in &mut self.listed {
            if let Some(since) = stage.open_since_ms.take() {
                stage.took_ms += at_ms.saturating_sub(since);
            }
        }
        let Some(kind) = next else {
            return true;
        };
        match self.listed.iter_mut().find(|stage| stage.kind == kind) {
            Some(stage) => stage.open_since_ms = Some(at_ms),
            None => self.listed.push(GateLogStage {
                kind,
                label: None,
                line: number,
                took_ms: 0,
                open_since_ms: Some(at_ms),
            }),
        }
        true
    }

    /// Label the set-up with the builder `name`; whether that is news.
    fn name_set_up(&mut self, name: &str) -> bool {
        let set_up = self
            .listed
            .iter_mut()
            .find(|stage| stage.kind == GateLogStageKind::SetUp);
        match set_up {
            Some(stage) if stage.label.as_deref() != Some(name) => {
                stage.label = Some(name.to_owned());
                true
            }
            _ => false,
        }
    }
}

/// Whether a note says the command runs on this machine after all.
fn falls_back(text: &str) -> bool {
    text.ends_with("; running here") || text.contains("; running here, ")
}

/// The run's failures.
#[derive(Debug, Default, PartialEq, Eq)]
struct Failures {
    listed: Vec<GateLogFailure>,
    /// The keys of the listed ones.
    keys: HashSet<String>,
    /// Whether one was left out because the list is full.
    more: bool,
    /// Whether the next line belongs to the last failure's block unless it
    /// starts a result of its own.
    in_block: bool,
    /// Whether the test runner's summary row has come.
    summed_up: bool,
}

impl Failures {
    /// Take a line; whether the list or a block changed.
    fn take(&mut self, line: &Line, number: u64) -> bool {
        if line.class.kind().is_none() {
            return false;
        }
        let found = failure::find(line);
        if found.is_none() && !failure::starts_result(line) {
            return self.grow_block();
        }
        self.in_block = false;
        self.summed_up |= failure::is_summary(line);
        found.is_some_and(|found| self.list(found, line.at_ms, number))
    }

    fn grow_block(&mut self) -> bool {
        if !self.in_block {
            return false;
        }
        let Some(last) = self.listed.last_mut() else {
            return false;
        };
        last.lines += 1;
        self.in_block = last.lines < MAX_BLOCK;
        true
    }

    fn list(&mut self, found: Failure, at_ms: u64, number: u64) -> bool {
        let wanted = match found.listed {
            Listed::Always => true,
            Listed::AfterSummary => self.summed_up,
            Listed::First => self.listed.is_empty(),
            Listed::NewTitle => self.listed.iter().all(|held| held.title != found.title),
        };
        if !wanted || self.keys.contains(&found.key) {
            return false;
        }
        if self.listed.len() >= MAX_FAILURES {
            return !std::mem::replace(&mut self.more, true);
        }
        self.keys.insert(found.key);
        self.listed.push(GateLogFailure {
            title: found.title,
            line: number,
            lines: 1,
            at_ms,
        });
        self.in_block = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeDelta, Utc};
    use protocol::GateLogStageKind::{BroughtBack, Command, SetUp, Waited};

    use super::super::line::{Clock, read_line};
    use super::*;

    /// The outline of a log whose lines are given as milliseconds since its
    /// first line, tag and text.
    fn outline(lines: &[(i64, &str, &str)]) -> Outline {
        let mut outline = Outline::default();
        let mut clock = Clock::default();
        let mut number = 0;
        for (at, tag, text) in lines {
            let stamp = DateTime::<Utc>::UNIX_EPOCH + TimeDelta::milliseconds(*at);
            let whole = format!("{} {tag} {text}", stamp.to_rfc3339());
            let line = read_line(whole.as_bytes(), &mut clock);
            outline.take(&line, number);
            number += u64::from(line.class.kind().is_some());
        }
        outline
    }

    /// The outline of a command's `lines`, one each millisecond.
    fn of_command(lines: &[&str]) -> Outline {
        let lines: Vec<_> = (0i64..)
            .zip(lines)
            .map(|(at, text)| (at, "err", *text))
            .collect();
        outline(&lines)
    }

    /// A finished stage's kind, line and time.
    fn done(outline: &Outline) -> Vec<(GateLogStageKind, u64, u64)> {
        let stages = outline.stages().iter();
        stages
            .map(|stage| {
                assert_eq!(stage.open_since_ms, None, "{stage:?} is over");
                (stage.kind, stage.line, stage.took_ms)
            })
            .collect()
    }

    /// Each failure's title, line and block length.
    fn failures(outline: &Outline) -> Vec<(&str, u64, u32)> {
        let failures = outline.failures().iter();
        failures
            .map(|failure| (failure.title.as_str(), failure.line, failure.lines))
            .collect()
    }

    #[test]
    fn a_local_run_waits_for_its_slot_then_runs() {
        let outline = outline(&[
            (0, "gat", "gate: waiting for a light slot: 1 of 1 held"),
            (2000, "gat", "gate: still waiting for a light slot (2 s)"),
            (5000, "gat", "spawn pid=10 parent=9 tool.exe"),
            (5200, "err", "   Compiling my-crate v0.1.0"),
            (9000, "out", "done"),
            (9500, "gat", "exit pid=10 code=0"),
            (9550, "gat", "gate: cpu 3.5 s in 2 processes"),
            (9600, "gat", "gate: passed in 4 s"),
            (
                9600,
                "gat",
                "gate: cpu by program: a.exe 695.6 s in 9, b c.exe 47.4 s in 15",
            ),
        ]);
        assert_eq!(
            done(&outline),
            [(Waited, 0, 5000), (Command, 2, 4400)],
            "the wait ends at the next line of the gate, a process line included"
        );
        assert_eq!(failures(&outline), []);
        let program = |name: &str, cpu_ms, count| GateLogProgram {
            name: name.to_owned(),
            cpu_ms,
            count,
        };
        assert_eq!(
            outline.programs(),
            [program("a.exe", 695_600, 9), program("b c.exe", 47_400, 15)]
        );
    }

    #[test]
    fn a_routed_run_sets_up_waits_inside_it_and_brings_results_back() {
        let outline = outline(&[
            (0, "gat", "gate: preflighting builder@box-1"),
            (
                1000,
                "gat",
                "gate: remote waiting for a slot on builder@box-1",
            ),
            (4000, "gat", "gate: sending 3 files"),
            // The builder's clock is behind this machine's.
            (3900, "err", "   Compiling my-crate v0.1.0"),
            (8900, "out", "done"),
            (9500, "gat", "gate: pulling outputs from builder@box-1"),
            (11_000, "gat", "gate: syncing back 3 files"),
            (12_000, "gat", "gate: passed in 12 s"),
        ]);
        assert_eq!(
            done(&outline),
            [
                (SetUp, 0, 1000),
                (Waited, 1, 3000),
                (Command, 3, 5600),
                (BroughtBack, 5, 2500)
            ],
            "the set-up's second stretch ends before it starts, and took nothing"
        );
        let labels: Vec<_> = outline
            .stages()
            .iter()
            .map(|stage| stage.label.as_deref())
            .collect();
        assert_eq!(labels, [Some("builder@box-1"), None, None, None]);
    }

    #[test]
    fn a_run_that_falls_back_here_sets_up_no_more() {
        let outline = outline(&[
            (0, "gat", "gate: preflighting builder@box-2"),
            (300, "gat", "gate: preflighting builder@box-1"),
            (700, "gat", "gate: remote builder@box-1 full; running here"),
            (800, "gat", "gate: waiting for a heavy slot: 1 of 1 held"),
            (1800, "gat", "gate: heavy slot 0"),
            (2000, "err", "   Compiling my-crate v0.1.0"),
            (3000, "gat", "gate: FAILED (status 101)"),
        ]);
        assert_eq!(
            done(&outline),
            [(SetUp, 0, 700), (Waited, 3, 1000), (Command, 5, 1000)]
        );
        assert_eq!(
            outline.stages()[0].label.as_deref(),
            Some("builder@box-1"),
            "the builder named last"
        );
    }

    #[test]
    fn every_form_of_a_wait_is_a_wait() {
        for text in [
            "gate: waiting behind the builder drain (raised 00:01 UTC, lapses 00:31 UTC); place 3 in line",
            "gate: still waiting behind the builder drain (30 s; place 2)",
            "gate: waiting in this PC's desktop queue behind another locked desktop run",
            "gate: remote waiting in the queue",
            "gate: remote still waiting for a slot (2 s)",
        ] {
            let waited = outline(&[(0, "gat", text), (5000, "gat", "gate: light slot 0")]);
            assert_eq!(done(&waited), [(Waited, 0, 5000)], "{text}");
        }
        for text in [
            "gate: waiting",
            "gate: waiting a while",
            "waiting for a slot",
        ] {
            assert_eq!(outline(&[(0, "gat", text)]).stages(), [], "{text}");
        }
    }

    #[test]
    fn a_fallback_that_says_more_ends_the_set_up_and_a_note_on_the_run_does_not() {
        let after = |text| {
            outline(&[
                (0, "gat", "gate: preflighting builder@box-1"),
                (700, "gat", text),
            ])
        };
        let fallback = "gate: remote builder@box-1 unreachable; running here, \
                        builder@box-2 not tried: the hooks here need the time left";
        assert_eq!(done(&after(fallback)), [(SetUp, 0, 700)]);
        let note =
            "gate: still running after 41 s, 4x its usual p90 of 10 s; running here for 41 s";
        assert_eq!(after(note).stages()[0].open_since_ms, Some(0));
    }

    #[test]
    fn the_gates_lines_change_no_stage_after_the_command_began_or_the_run_ended() {
        let quiet = [
            "gate: waiting for a light slot: 1 of 1 held",
            "gate: still waiting for a light slot (2 s)",
            "gate: remote waiting for a slot",
            "gate: remote still waiting for a slot (2 s)",
            "gate: preflighting builder@box-1",
            "gate: remote builder@box-1 full; running here",
            "gate: a note",
        ];
        let returns = [
            "gate: pulling outputs",
            "gate: installing outputs",
            "gate: syncing back",
            "gate-remote-outputs 3",
        ];
        for text in quiet {
            let begun = outline(&[(0, "out", "x"), (5, "gat", text)]);
            assert_eq!(begun.stages().len(), 1, "{text}");
            assert_eq!(begun.stages()[0].open_since_ms, Some(0), "{text}");
        }
        for text in returns {
            let before = outline(&[(0, "gat", text)]);
            assert_eq!(before.stages(), [], "{text}");
            let begun = outline(&[(0, "out", "x"), (5, "gat", text)]);
            assert_eq!(begun.stages()[1].kind, BroughtBack, "{text}");
        }
        for text in quiet.into_iter().chain(returns) {
            let over = outline(&[
                (0, "out", "x"),
                (5, "gat", "gate: passed in 1 s"),
                (7, "gat", text),
                (9, "out", "late"),
            ]);
            assert_eq!(done(&over), [(Command, 0, 5)], "{text}");
        }
    }

    #[test]
    fn a_run_still_going_is_in_its_command() {
        let outline = outline(&[
            (0, "gat", "gate: light slot 0"),
            (400, "err", "   Compiling my-crate v0.1.0"),
            (900, "gat", "spawn pid=11 parent=10 tool.exe"),
        ]);
        let [stage] = outline.stages() else {
            unreachable!("one stage: {:?}", outline.stages());
        };
        assert_eq!(
            (stage.kind, stage.line, stage.took_ms, stage.open_since_ms),
            (Command, 1, 0, Some(400))
        );
    }

    #[test]
    fn a_commit_that_prints_here_once_the_builder_is_done_is_in_its_command_again() {
        let outline = outline(&[
            (0, "err", "check yaml...........................Passed"),
            (1000, "gat", "gate: pulling outputs from builder@box-1"),
            (1500, "out", "[main 1234567] a change"),
            (1700, "gat", "gate: passed in 2 s"),
        ]);
        assert_eq!(done(&outline), [(Command, 0, 1200), (BroughtBack, 1, 500)]);
    }

    #[test]
    fn a_test_run_lists_each_failed_test_once() {
        let outline = of_command(&[
            "  TRY 1 FAIL [   0.1s] (1/4) my-crate a::flaky",
            "   FLAKY 2/2 [   0.1s] (1/4) my-crate a::flaky",
            "        FAIL [   0.1s] (2/4) my-crate a::first",
            "  stdout ───",
            "    assertion failed",
            "        PASS [   0.1s] (3/4) my-crate a::good",
            "  TRY 2 FAIL [   0.1s] (4/4) my-crate a::second",
            "────────────",
            "     Summary [   1.2s] 4 tests run: 2 passed, 2 failed",
            "        FAIL [   0.1s] (2/4) my-crate a::first",
            "  TRY 2 FAIL [   0.1s] (4/4) my-crate a::second",
            "error: test run failed",
        ]);
        assert_eq!(
            failures(&outline),
            [("a::first", 2, 3), ("a::second", 10, 1)]
        );
    }

    #[test]
    fn a_harness_row_is_listed_unless_its_test_already_is() {
        let outline = of_command(&[
            "        FAIL [   0.1s] (1/2) my-crate a::first",
            "test a::first ... FAILED",
            "test a::second ... FAILED",
        ]);
        assert_eq!(
            failures(&outline),
            [("a::first", 0, 1), ("a::second", 2, 1)]
        );
    }

    #[test]
    fn an_error_that_only_sums_up_is_listed_when_nothing_else_is() {
        let message = "could not compile `my-crate` (lib) due to 1 previous error";
        let summed = format!("error: {message}");
        assert_eq!(
            failures(&of_command(&[
                &summed,
                "error: aborting due to 1 previous error"
            ])),
            [(message, 0, 1)]
        );
        assert_eq!(
            failures(&of_command(&["error[E0308]: mismatched types", &summed])),
            [("mismatched types", 0, 1)]
        );
    }

    #[test]
    fn a_block_passes_over_process_lines_and_stops_at_the_next_result() {
        let outline = outline(&[
            (0, "err", "error[E0308]: mismatched types"),
            (1, "err", "  --> src/a.rs:3:5"),
            (2, "gat", "exit pid=11 code=0"),
            (3, "err", "   |"),
            (4, "err", "warning: unused import"),
            (5, "err", "  --> src/b.rs:1:1"),
            (6, "err", "error: another"),
            (7, "gat", "gate: a note"),
            (8, "err", "not in its block"),
        ]);
        assert_eq!(
            failures(&outline),
            [("mismatched types", 0, 3), ("another", 5, 1)]
        );
    }

    #[test]
    fn a_block_holds_at_most_sixty_lines() {
        let mut lines = vec!["error: long"];
        lines.extend(["  more"; 59]);
        assert_eq!(failures(&of_command(&lines)), [("long", 0, 60)]);
        lines.push("  more");
        assert_eq!(failures(&of_command(&lines)), [("long", 0, 60)]);
    }

    #[test]
    fn the_list_holds_two_hundred_failures_and_says_there_are_more() {
        let lines: Vec<String> = (0..201).map(|n| format!("error: number {n}")).collect();
        let mut lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let last = lines.pop();
        let full = of_command(&lines);
        assert_eq!((full.failures().len(), full.more_failures()), (200, false));
        lines.extend(last);
        lines.push("  not in the last listed one's block");
        let over = of_command(&lines);
        assert_eq!((over.failures().len(), over.more_failures()), (200, true));
        assert_eq!(over.failures().last().map(|last| last.lines), Some(1));
    }

    #[test]
    fn a_later_programs_line_replaces_the_list_and_keeps_five() {
        let outline = outline(&[
            (0, "gat", "gate: cpu by program: old.exe 1.0 s in 1"),
            (
                1,
                "gat",
                "gate: cpu by program: a 6.0 s in 1, odd, b 5.0 s in 1, c 4.0 s in 1, d 3.0 s in 1, e 2.0 s in 1, f 1.0 s in 1",
            ),
        ]);
        let names: Vec<_> = outline.programs().iter().map(|held| &held.name).collect();
        assert_eq!(names, ["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn only_a_line_that_changes_the_outline_says_so() {
        let mut outline = of_command(&["building"]);
        let mut take = |text: &str| {
            let whole = format!("2026-11-05T10:00:00Z err {text}");
            outline.take(&read_line(whole.as_bytes(), &mut Clock::default()), 1);
            outline.take_changed()
        };
        assert!(take("still building"), "the command's stage began");
        assert!(!take("still building"));
        assert!(take("error: x"), "a failure");
        assert!(take("  its block"), "a longer block");
        assert!(!take("warning: y"));
        assert!(!take("error: x"), "a repeat");
    }
}
