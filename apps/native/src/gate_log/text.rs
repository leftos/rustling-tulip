//! The words and numbers a gate log tab shows of its log: times, a stage's
//! name and how long it took, a program's CPU time, and the one word of a
//! line drawn in a colour of its own.

use std::ops::Range;

use chrono::{DateTime, Utc};
use protocol::{GateLogLine, GateLogLineKind, GateLogProgram, GateLogStage, GateLogStageKind};
use unicode_width::UnicodeWidthChar as _;

use crate::gates;

/// A time under this many milliseconds reads "<1s".
const UNDER_A_SECOND_MS: u64 = 500;

/// `at_ms` since the run's start as `m:ss`, or `h:mm:ss` from an hour on.
pub(crate) fn clock_text(at_ms: u64) -> String {
    let seconds = at_ms / 1000;
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    if minutes < 60 {
        return format!("{minutes}:{seconds:02}");
    }
    format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60)
}

/// What the side list calls `stage`; none for a kind this build does not
/// know.
pub(crate) fn stage_name(stage: &GateLogStage) -> Option<String> {
    match stage.kind {
        GateLogStageKind::Waited => Some("Waited".to_owned()),
        GateLogStageKind::SetUp => Some(stage.label.as_ref().map_or_else(
            || "Set up".to_owned(),
            |label| {
                let builder = label.split_once('@').map_or(label.as_str(), |(_, at)| at);
                format!("Set up {builder}")
            },
        )),
        GateLogStageKind::Command => Some("Command".to_owned()),
        GateLogStageKind::BroughtBack => Some("Brought results back".to_owned()),
        GateLogStageKind::Unknown => None,
    }
}

/// How long `stage` has taken at `now`, in milliseconds: the stage the run is
/// in counts on, never below what its finished stretches took.
pub(crate) fn stage_took(
    stage: &GateLogStage,
    begun_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> u64 {
    let open = stage.open_since_ms.zip(begun_at).map_or(0, |(since, at)| {
        let now = u64::try_from((now - at).num_milliseconds()).unwrap_or(0);
        now.saturating_sub(since)
    });
    stage.took_ms.saturating_add(open)
}

/// How long a stage took as its row shows it.
pub(crate) fn took_text(ms: u64) -> String {
    if ms < UNDER_A_SECOND_MS {
        return "<1s".to_owned();
    }
    let seconds = u32::try_from(whole_seconds(ms)).unwrap_or(u32::MAX);
    gates::held_text(Some(f64::from(seconds)))
}

/// A program's CPU time as its row shows it: whole seconds.
pub(crate) fn cpu_text(ms: u64) -> String {
    if ms < UNDER_A_SECOND_MS {
        return "<1s".to_owned();
    }
    format!("{}s", grouped(whole_seconds(ms)))
}

fn whole_seconds(ms: u64) -> u64 {
    ms.saturating_add(UNDER_A_SECOND_MS) / 1000
}

/// A program and how many of its processes ran.
pub(crate) fn program_name(program: &GateLogProgram) -> String {
    format!("{} \u{d7} {}", program.name, grouped(program.count.into()))
}

/// `number` with commas between its thousands.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// How many cells apart a line's tab stops are, as a terminal's.
const TAB_STOP: usize = 8;

/// `text` with each tab as the spaces to the next tab stop, and how many
/// cells of the terminal font it takes.
pub(crate) fn drawn(text: &str) -> (String, usize) {
    let mut spread = String::with_capacity(text.len());
    let mut cells = 0;
    for c in text.chars() {
        if c == '\t' {
            let stop = TAB_STOP - cells % TAB_STOP;
            spread.extend(std::iter::repeat_n(' ', stop));
            cells += stop;
        } else {
            spread.push(c);
            cells += c.width().unwrap_or(0);
        }
    }
    (spread, cells)
}

/// What opens a test's arguments or a quoted text in a title.
const QUOTING: [char; 5] = ['(', '[', '"', '\'', '`'];

/// The most letters of a file name's extension.
const EXTENSION: usize = 4;

/// A failure's title cut to the test's own name: its last part after the last
/// ` > ` before any argument or quoted text (vitest), else after `::` when that part is a bare name, else after the
/// last `.` before any `(` when what leads there is a dotted name (.NET); whole
/// otherwise, as a compiler error that quotes a path is.
pub(crate) fn short_title(title: &str) -> &str {
    let splits = |c: char| c.is_whitespace() || matches!(c, '`' | '\'' | '"');
    let head = &title[..title.find(QUOTING).unwrap_or(title.len())];
    if let Some(at) = head.rfind(" > ")
        && at + 3 < title.len()
    {
        return &title[at + 3..];
    }
    match title.rsplit_once("::") {
        Some((_, last)) if !last.is_empty() && !last.contains(splits) => last,
        _ => dotted_name(title).unwrap_or(title),
    }
}

/// The last part of a dotted test name, with the brackets after it kept; none
/// for a file's name.
fn dotted_name(title: &str) -> Option<&str> {
    let stretch = &title[..title.find('(').unwrap_or(title.len())];
    if stretch.contains(|c: char| c.is_whitespace() || matches!(c, '/' | '\\')) {
        return None;
    }
    let (_, last) = stretch.rsplit_once('.')?;
    let extension = stretch.len() == title.len()
        && last.len() <= EXTENSION
        && last
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    (!last.is_empty() && !extension).then(|| &title[stretch.len() - last.len()..])
}

/// What a line's status word says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WordTone {
    Good,
    Bad,
    Warning,
}

/// The one word of `line` drawn in a colour of its own, and its tone: a
/// verdict's after `gate: `, the result a `test …` line ends in, else the
/// line's first word when it is a result's.
pub(crate) fn status_word(line: &GateLogLine) -> Option<(Range<usize>, WordTone)> {
    let text = line.text.as_str();
    if line.kind == GateLogLineKind::Verdict {
        return verdict_word(text);
    }
    if text.starts_with("test ") {
        let end = text.trim_end().len();
        let start = text[..end].rfind(' ')? + 1;
        let tone = match &text[start..end] {
            "ok" => WordTone::Good,
            "FAILED" => WordTone::Bad,
            _ => return None,
        };
        return Some((start..end, tone));
    }
    let start = text.len() - text.trim_start().len();
    let word = text[start..].split_whitespace().next()?;
    Some((start..start + word.len(), word_tone(word)?))
}

/// The words of a verdict that say how the run ended.
fn verdict_word(text: &str) -> Option<(Range<usize>, WordTone)> {
    let start = "gate: ".len();
    let said = text.strip_prefix("gate: ")?;
    if said.starts_with("passed") {
        return Some((start..start + "passed".len(), WordTone::Good));
    }
    let capitals = |c: char| c.is_ascii_uppercase() || c == ' ';
    let end = said.find(|c| !capitals(c)).unwrap_or(said.len());
    let word = said[..end].trim_end();
    (!word.is_empty()).then(|| (start..start + word.len(), WordTone::Bad))
}

fn word_tone(word: &str) -> Option<WordTone> {
    let signal = |word: &str| {
        word.strip_prefix("SIG")
            .is_some_and(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_uppercase()))
    };
    match word {
        "PASS" => Some(WordTone::Good),
        "FAIL" | "TIMEOUT" | "ABORT" | "FAILED" | "error" | "error:" => Some(WordTone::Bad),
        "warning" | "warning:" => Some(WordTone::Warning),
        _ if word.starts_with("error[") && word.ends_with("]:") => Some(WordTone::Bad),
        _ => signal(word).then_some(WordTone::Bad),
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    fn stage(kind: GateLogStageKind) -> GateLogStage {
        GateLogStage {
            kind,
            label: None,
            line: 0,
            took_ms: 0,
            open_since_ms: None,
        }
    }

    fn line(text: &str) -> GateLogLine {
        let kind = if text.starts_with("gate: ") {
            GateLogLineKind::Verdict
        } else {
            GateLogLineKind::Command
        };
        GateLogLine {
            at_ms: 0,
            kind,
            text: text.to_owned(),
        }
    }

    #[test]
    fn the_stage_the_run_is_in_counts_on() {
        let begun = DateTime::from_timestamp(1_700_000_000, 0).expect("a time");
        let mut open = stage(GateLogStageKind::Command);
        (open.took_ms, open.open_since_ms) = (2000, Some(5000));
        let at = |ms| begun + TimeDelta::milliseconds(ms);
        assert_eq!(stage_took(&open, Some(begun), at(9000)), 6000);
        assert_eq!(
            stage_took(&open, Some(begun), at(1000)),
            2000,
            "a clock behind"
        );
        assert_eq!(
            stage_took(&open, None, at(9000)),
            2000,
            "no start to count from"
        );
        open.open_since_ms = None;
        assert_eq!(stage_took(&open, Some(begun), at(9000)), 2000);
    }

    #[test]
    fn labels_and_numbers_read_as_the_side_list_shows_them() {
        let mut set_up = stage(GateLogStageKind::SetUp);
        assert_eq!(stage_name(&set_up).as_deref(), Some("Set up"));
        set_up.label = Some("builder@box".to_owned());
        assert_eq!(stage_name(&set_up).as_deref(), Some("Set up box"));
        assert_eq!(stage_name(&stage(GateLogStageKind::Unknown)), None);
        assert_eq!([499, 500, 108_000].map(took_text), ["<1s", "1s", "1m 48s"]);
        assert_eq!(
            [499, 91_200, 3_002_500].map(cpu_text),
            ["<1s", "91s", "3,003s"]
        );
        let program = |count| GateLogProgram {
            name: "git.exe".to_owned(),
            cpu_ms: 0,
            count,
        };
        assert_eq!(program_name(&program(33_870)), "git.exe \u{d7} 33,870");
        assert_eq!(program_name(&program(116)), "git.exe \u{d7} 116");
        assert_eq!(short_title("app::ui panes::closes"), "closes");
        for (title, short) in [
            ("a/b.test.ts > Lamp > draws the lamps", "draws the lamps"),
            (
                "Garden.Tests.BedTests.Is_watered(at: \"6.30\")",
                "Is_watered(at: \"6.30\")",
            ),
            ("Garden.Tests.BedTests.Is_watered", "Is_watered"),
            (
                "Garden.Tests.BedTests.Parses(expr: \"a > b\")",
                "Parses(expr: \"a > b\")",
            ),
            ("tests/test_a.py::test_b[x>1]", "test_b[x>1]"),
            (
                "tests/test_a.py::test_b[x > 1]",
                "tests/test_a.py::test_b[x > 1]",
            ),
            ("a.test.ts > Bed > says \"a > b\"", "says \"a > b\""),
            ("beds.test.ts", "beds.test.ts"),
            ("src/beds.rs", "src/beds.rs"),
            (
                "cannot find value x.y in scope",
                "cannot find value x.y in scope",
            ),
        ] {
            assert_eq!(short_title(title), short, "{title}");
        }
        for whole in [
            "cannot find `a::b` in scope",
            "cannot find type `a::B`",
            "mismatched types",
        ] {
            assert_eq!(short_title(whole), whole);
        }
    }

    #[test]
    fn a_line_is_drawn_to_its_tab_stops_and_measured_in_cells() {
        for (text, want, cells) in [
            ("plain", "plain", 5),
            ("\tat Bed.water", "        at Bed.water", 20),
            ("bed\t\tok", "bed             ok", 18),
            ("seedbeds\tok", "seedbeds        ok", 18),
            ("花\tok", "花      ok", 10),
            ("── é", "── é", 4),
            ("", "", 0),
        ] {
            assert_eq!(drawn(text), (want.to_owned(), cells), "{text:?}");
        }
    }

    #[test]
    fn a_lines_status_word_has_its_tone() {
        use WordTone::{Bad, Good, Warning};
        let cases = [
            ("    PASS [ 0.1s] a::b", Some(("PASS", Good))),
            ("FAIL [ 0.1s] a::b", Some(("FAIL", Bad))),
            (" SIGSEGV [ 0.1s] a::b", Some(("SIGSEGV", Bad))),
            ("SIGNAL8 x", None),
            ("error[E0308]: mismatched", Some(("error[E0308]:", Bad))),
            ("warning: unused", Some(("warning:", Warning))),
            ("test a::b ... ok", Some(("ok", Good))),
            ("test a::b ... FAILED", Some(("FAILED", Bad))),
            ("test result: fine", None),
            ("gate: passed in 4 s", Some(("passed", Good))),
            ("gate: TIMED OUT (600 s)", Some(("TIMED OUT", Bad))),
            ("compiling", None),
            ("", None),
        ];
        for (text, want) in cases {
            let word = status_word(&line(text)).map(|(at, tone)| (&text[at], tone));
            assert_eq!(word, want, "{text}");
        }
    }
}
