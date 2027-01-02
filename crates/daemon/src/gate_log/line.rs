//! What one line of a gate log is: `<RFC 3339 stamp> <out|err|gat> <text>`.

use std::iter::Peekable;
use std::str::Chars;

use chrono::{DateTime, Utc};
use protocol::GateLogLineKind;

/// How the line naming the programs that used the most CPU starts.
pub(crate) const PROGRAMS: &str = "gate: cpu by program: ";

/// How the gate's process lines start; its CPU total is one too.
const PROCESS: [&str; 5] = [
    "spawn pid=",
    "exit pid=",
    "gate pid=",
    "left pid=",
    "process lines:",
];

/// What follows `gate: ` in the line that ends a run.
const VERDICTS: [&str; 7] = [
    "passed in ",
    "FAILED",
    "TIMED OUT",
    "STALLED",
    "BACKSTOP",
    "TRANSFER TIMED OUT",
    "TRANSFER FAILED",
];

/// What a line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineClass {
    /// The gate, about one of the run's processes.
    Process,
    /// The gate, naming the programs that used the most CPU.
    Programs,
    /// The gate, saying how the run ended.
    Verdict,
    /// The gate, about anything else.
    Note,
    /// The command, or a line that does not have a gate log line's form.
    Command,
}

impl LineClass {
    /// The kind an indexed line has; `None` for a line that is not indexed.
    pub(crate) fn kind(self) -> Option<GateLogLineKind> {
        match self {
            Self::Process | Self::Programs => None,
            Self::Verdict => Some(GateLogLineKind::Verdict),
            Self::Note => Some(GateLogLineKind::Note),
            Self::Command => Some(GateLogLineKind::Command),
        }
    }
}

/// One line, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Line {
    /// Milliseconds since the run's first line. Not in order: a builder's
    /// clock can be behind this machine's.
    pub(crate) at_ms: u64,
    pub(crate) class: LineClass,
    /// The text after the stamp and the tag, without escape sequences.
    pub(crate) text: String,
}

/// When the run began, and the time of the last line read.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Clock {
    begun_at: Option<DateTime<Utc>>,
    last_ms: u64,
}

impl Clock {
    /// The stamp of the first stamped line that is no process or programs
    /// line: the gate stamps some of those ahead of the lines they precede.
    pub(crate) fn begun_at(&self) -> Option<DateTime<Utc>> {
        self.begun_at
    }

    /// The time of a line of `class` stamped `stamp`: 0 when that is before
    /// the run's start or the run has none yet, and the time of the line
    /// before when there is no stamp.
    fn at(&mut self, stamp: Option<DateTime<Utc>>, class: LineClass) -> u64 {
        if let Some(stamp) = stamp {
            if self.begun_at.is_none() && class.kind().is_some() {
                self.begun_at = Some(stamp);
            }
            let since = self
                .begun_at
                .map_or(0, |begun| (stamp - begun).num_milliseconds());
            self.last_ms = u64::try_from(since).unwrap_or(0);
        }
        self.last_ms
    }
}

/// Read one line's `bytes`, given without their newline.
pub(crate) fn read_line(bytes: &[u8], clock: &mut Clock) -> Line {
    let (stamp, class, text) = parts(bytes);
    Line {
        at_ms: clock.at(stamp, class),
        class,
        text,
    }
}

/// What a gate's note of a wait says of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wait {
    Begun,
    GoesOn,
}

/// The wait `text`, a note of the gate, tells of, if any.
pub(crate) fn wait(text: &str) -> Option<Wait> {
    let said = text.strip_prefix("gate: ")?;
    let said = said.strip_prefix("remote ").unwrap_or(said);
    let (said, wait) = match said.strip_prefix("still ") {
        Some(said) => (said, Wait::GoesOn),
        None => (said, Wait::Begun),
    };
    let what = said.strip_prefix("waiting ")?;
    starts_with_any(what, &["for ", "behind ", "in "]).then_some(wait)
}

pub(crate) fn starts_with_any(text: &str, starts: &[&str]) -> bool {
    starts.iter().any(|start| text.starts_with(start))
}

/// The text [`read_line`] gives for `bytes`.
pub(crate) fn line_text(bytes: &[u8]) -> String {
    parts(bytes).2
}

fn parts(bytes: &[u8]) -> (Option<DateTime<Utc>>, LineClass, String) {
    let line = without_escapes(&String::from_utf8_lossy(bytes));
    match tagged(&line) {
        Some((stamp, class, text)) => (Some(stamp), class, text.to_owned()),
        None => (None, LineClass::Command, line),
    }
}

/// The stamp, class and text of a line that has a gate log line's form.
fn tagged(line: &str) -> Option<(DateTime<Utc>, LineClass, &str)> {
    let (stamp, rest) = line.split_once(' ')?;
    let stamp = DateTime::parse_from_rfc3339(stamp)
        .ok()?
        .with_timezone(&Utc);
    let (tag, text) = rest.split_once(' ').unwrap_or((rest, ""));
    let class = match tag {
        "gat" => gate_class(text),
        "out" | "err" => LineClass::Command,
        _ => return None,
    };
    Some((stamp, class, text))
}

fn gate_class(text: &str) -> LineClass {
    let said = text.strip_prefix("gate: ").unwrap_or("");
    let is_total = said
        .strip_prefix("cpu ")
        .is_some_and(|rest| rest.starts_with(|first: char| first.is_ascii_digit()));
    if is_total || starts_with_any(text, &PROCESS) {
        LineClass::Process
    } else if text.starts_with(PROGRAMS) {
        LineClass::Programs
    } else if starts_with_any(said, &VERDICTS) {
        LineClass::Verdict
    } else {
        LineClass::Note
    }
}

/// `text` without CSI and OSC sequences, lone escapes and carriage returns.
fn without_escapes(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(next) = chars.next() {
        match next {
            '\u{1b}' => skip_escape(&mut chars),
            '\r' => {}
            _ => kept.push(next),
        }
    }
    kept
}

/// Skip the rest of the sequence an escape character began.
fn skip_escape(chars: &mut Peekable<Chars<'_>>) {
    if chars.next_if_eq(&'[').is_some() {
        for next in chars.by_ref() {
            if ('@'..='~').contains(&next) {
                break;
            }
        }
    } else if chars.next_if_eq(&']').is_some() {
        while let Some(next) = chars.next() {
            if next == '\u{7}' || (next == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAMP: &str = "2026-11-05T09:58:00.250Z";

    fn read(line: &str) -> Line {
        read_line(line.as_bytes(), &mut Clock::default())
    }

    #[test]
    fn each_gate_line_has_its_class() {
        for (text, class) in [
            ("spawn pid=10 parent=9 tool.exe", LineClass::Process),
            ("exit pid=10 code=0", LineClass::Process),
            ("gate pid=9", LineClass::Process),
            ("left pid=11 helper.exe", LineClass::Process),
            ("process lines: 4 left out", LineClass::Process),
            ("gate: cpu 743.0 s in 24 processes", LineClass::Process),
            (
                "gate: cpu by program: tool.exe 1.0 s in 2",
                LineClass::Programs,
            ),
            ("gate: passed in 12 s", LineClass::Verdict),
            ("gate: FAILED (status 100)", LineClass::Verdict),
            (
                "gate: TIMED OUT (the ceiling 600 s passed)",
                LineClass::Verdict,
            ),
            ("gate: STALLED (no output)", LineClass::Verdict),
            ("gate: BACKSTOP (wall time)", LineClass::Verdict),
            ("gate: TRANSFER TIMED OUT", LineClass::Verdict),
            ("gate: TRANSFER FAILED", LineClass::Verdict),
            ("gate: cpu heavy run ahead", LineClass::Note),
            ("gate: preflighting builder@box-1", LineClass::Note),
            ("the run passed in 12 s", LineClass::Note),
            ("", LineClass::Note),
        ] {
            let line = read(&format!("{STAMP} gat {text}"));
            assert_eq!((line.class, line.text.as_str()), (class, text), "{text}");
        }
    }

    #[test]
    fn both_command_tags_are_command_lines_whatever_they_say() {
        for tag in ["out", "err"] {
            for text in ["gate: passed in 1 s", "spawn pid=1", "  indented", ""] {
                let line = read(&format!("{STAMP} {tag} {text}"));
                assert_eq!(
                    (line.class, line.text.as_str()),
                    (LineClass::Command, text),
                    "{tag} {text}"
                );
            }
        }
        assert_eq!(read(&format!("{STAMP} out")).text, "", "no space, no text");
    }

    #[test]
    fn only_process_and_program_lines_have_no_kind() {
        assert_eq!(LineClass::Process.kind(), None);
        assert_eq!(LineClass::Programs.kind(), None);
        assert_eq!(LineClass::Verdict.kind(), Some(GateLogLineKind::Verdict));
        assert_eq!(LineClass::Note.kind(), Some(GateLogLineKind::Note));
        assert_eq!(LineClass::Command.kind(), Some(GateLogLineKind::Command));
    }

    #[test]
    fn a_carriage_return_and_colours_are_dropped_and_other_text_is_kept() {
        let line = read(&format!(
            "{STAMP} err \u{1b}[1m\u{1b}[38;5;9merror\u{1b}[0m: \u{1b}]8;;https://example.com\u{1b}\\größe\u{1b}]8;;\u{7} ────\r"
        ));
        assert_eq!(line.text, "error: größe ────");
    }

    #[test]
    fn bytes_that_are_not_utf_8_are_read_lossily() {
        let mut bytes = format!("{STAMP} out a").into_bytes();
        bytes.extend_from_slice(b"\xffb");
        assert_eq!(line_text(&bytes), "a\u{fffd}b");
    }

    #[test]
    fn times_count_from_the_first_stamp_and_never_go_below_it() {
        let mut clock = Clock::default();
        let mut at = |line: &str| read_line(line.as_bytes(), &mut clock).at_ms;
        assert_eq!(at("no stamp yet"), 0);
        assert_eq!(at("2026-11-05T10:00:00Z gat gate: one"), 0);
        assert_eq!(at("2026-11-05T10:00:01.5000000+00:00 out two"), 1500);
        assert_eq!(at("2026-11-05T09:59:59Z out behind"), 0);
        assert_eq!(at("2026-11-05T12:00:03+02:00 out zoned"), 3000);
        assert_eq!(at("a line of its own"), 3000);
    }

    #[test]
    fn a_process_or_programs_line_never_sets_the_start() {
        let mut clock = Clock::default();
        let mut at = |line: &str| read_line(line.as_bytes(), &mut clock).at_ms;
        assert_eq!(at("2026-11-05T10:00:30Z gat gate pid=1 ppid=2"), 0);
        assert_eq!(
            at("2026-11-05T10:00:31Z gat gate: cpu by program: a.exe 1.0 s in 1"),
            0
        );
        assert_eq!(
            at("2026-11-05T10:00:00Z gat gate: waiting for a builder"),
            0
        );
        assert_eq!(at("2026-11-05T10:00:30Z gat gate: light slot 0"), 30_000);
        assert_eq!(
            clock.begun_at().map(|at| at.to_rfc3339()),
            Some("2026-11-05T10:00:00+00:00".to_owned())
        );
    }

    #[test]
    fn a_line_without_the_form_is_a_command_line_with_all_its_text() {
        for text in [
            "plain words here",
            "2026-11-05T10:00:00Z warn not a tag",
            "yesterday gat gate: passed in 1 s",
            "",
        ] {
            let line = read(text);
            assert_eq!(
                (line.class, line.text.as_str()),
                (LineClass::Command, text),
                "{text}"
            );
        }
    }
}
