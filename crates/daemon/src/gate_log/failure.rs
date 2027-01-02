//! Which lines of a gate log name a failure, and which end the block of the
//! failure before them. Best effort: each shape is one a known tool prints.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::line::{Line, LineClass};

/// The most characters of a title.
const TITLE_CHARS: usize = 300;

/// How an error that only sums up the ones before it starts.
const SUMS_UP: [&str; 4] = [
    "test run failed",
    "could not compile ",
    "aborting due to ",
    "test failed, to rerun",
];

/// A failure a line names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) title: String,
    /// What a repeat of the failure has in common with it.
    pub(crate) key: String,
    pub(crate) listed: Listed,
}

/// When a [`Failure`] is one to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Listed {
    Always,
    /// After the test runner's summary row: a try before it may yet pass.
    AfterSummary,
    /// While no failure is listed.
    First,
    /// While no listed failure has its title.
    NewTitle,
}

/// What a pattern of [`FAILURES`] matches, which decides the key and when
/// the failure is listed.
#[derive(Debug, Clone, Copy)]
enum Shape {
    /// A nextest status row, told apart by its binary and its test.
    Nextest,
    /// An error at the start of a line, told apart by its message.
    Message,
    /// An error at a place in a file, told apart by the whole line.
    Placed,
    /// A test of Rust's own harness, which nextest may have named already.
    Harness,
    /// A test or a hook, told apart by its name.
    Named,
}

/// The lines that name a failure; the first that matches decides.
const FAILURES: [(Shape, &str); 10] = [
    (
        Shape::Nextest,
        concat!(
            r"^\s*(?P<retry>TRY \d+ )?(?:FAIL(?: \+ LEAK)?|TIMEOUT|ABORT|LEAK-FAIL|XFAIL|SIG[A-Z0-9]+) ",
            r"\[[^\]]*\] +(?:\([^)]*\) +)?(?P<binary>\S+) (?P<title>\S.*)$",
        ),
    ),
    (
        Shape::Nextest,
        r"^\s*(?P<retry>TRY \d+ )(?:TMT|FL\+LK|LKFAIL) \[[^\]]*\] +(?:\([^)]*\) +)?(?P<binary>\S+) (?P<title>\S.*)$",
    ),
    (Shape::Message, r"^error(?:\[E\d+\])?: (?P<title>.+)$"),
    (
        Shape::Placed,
        r"(?:^|: | - )(?:fatal )?error (?P<title>[A-Za-z]+\d+: .+?)(?:\s+\[[^\[\]]+\])?$",
    ),
    (Shape::Placed, r":\d+: (?:fatal )?error: (?P<title>.+)$"),
    (
        Shape::Harness,
        r"^test (?P<title>.+?)(?: - should panic)? \.\.\. FAILED$",
    ),
    (
        Shape::Named,
        r"^ ?FAIL  (?P<title>\S.*?)(?: \[ [^\[\]]+ \])?$",
    ),
    (Shape::Named, r"^FAILED (?P<title>\S.*?::.+?)(?: - .*)?$"),
    (
        Shape::Named,
        r"^\s*[Ff]ailed (?P<title>\S.*?) (?:\[<?[\s\d.,]+(?:ms|s|m|h)[\s\d.,hms]*\]|\(<?[\s\d.,]+(?:ms|s|m|h)[\s\d.,hms]*\))$",
    ),
    (Shape::Named, r"^\s*(?P<title>[^\s.].*?)\.{3,}Failed$"),
];

/// The command's lines that start a result of their own, beside the ones
/// that name a failure: test status rows, ruled lines, warnings and
/// errors, passed tests, build progress and a hook's row.
const RESULTS: [&str; 8] = [
    r"^(?:\s+[A-Z][A-Z0-9-]*(?: [A-Z0-9/+-]+)*|TRY \d+ [A-Z+-]+) \[",
    r"^\s+Summary \[",
    r"^\s*─{4,}\s*$",
    r"^\s*⎯{4,}",
    r"^(?:warning[:\[]|error)",
    r"^test .+ \.\.\. (?:ok|ignored)",
    r"^\s+(?:Compiling|Checking|Finished|Building|Running|Doc-tests) ",
    r"\.{3,}(?:\([^)]*\))?(?:Passed|Skipped|Failed)$",
];

static FAILURE_PATTERNS: LazyLock<Vec<(Shape, Regex)>> = LazyLock::new(|| {
    FAILURES
        .iter()
        .filter_map(|(shape, pattern)| Some((*shape, compiled(pattern)?)))
        .collect()
});

static RESULT_PATTERNS: LazyLock<Vec<Regex>> =
    LazyLock::new(|| RESULTS.iter().copied().filter_map(compiled).collect());

/// `pattern` compiled; one that does not compile is logged and left out,
/// which a test catches.
fn compiled(pattern: &str) -> Option<Regex> {
    Regex::new(pattern)
        .inspect_err(
            |error| tracing::error!(pattern, %error, "a gate log pattern does not compile"),
        )
        .ok()
}

/// The failure `line` names, if any.
pub(crate) fn find(line: &Line) -> Option<Failure> {
    match line.class {
        LineClass::Command => FAILURE_PATTERNS.iter().find_map(|(shape, pattern)| {
            let found = pattern.captures(&line.text)?;
            shape.failure(&line.text, &found)
        }),
        LineClass::Verdict => verdict(&line.text),
        LineClass::Process | LineClass::Programs | LineClass::Note => None,
    }
}

/// Whether `line`, an indexed one that names no failure, starts a result of
/// its own and so ends the block of the failure before it.
pub(crate) fn starts_result(line: &Line) -> bool {
    line.class != LineClass::Command
        || RESULT_PATTERNS
            .iter()
            .any(|pattern| pattern.is_match(&line.text))
}

/// Whether `line` is the test runner's summary row, which its failed tests
/// follow once more.
pub(crate) fn is_summary(line: &Line) -> bool {
    line.class == LineClass::Command
        && line.text.starts_with(' ')
        && line.text.trim_start().starts_with("Summary [")
}

impl Shape {
    fn failure(self, text: &str, found: &Captures<'_>) -> Option<Failure> {
        let title = found.name("title")?.as_str().trim();
        if title.is_empty() {
            return None;
        }
        let (key, listed) = match self {
            Self::Nextest => {
                let key = format!("{} {title}", found.name("binary")?.as_str());
                let retry = found.name("retry").is_some();
                (
                    key,
                    if retry {
                        Listed::AfterSummary
                    } else {
                        Listed::Always
                    },
                )
            }
            Self::Message => (title.to_owned(), message_listed(title)),
            Self::Placed => (text.trim().to_owned(), Listed::Always),
            Self::Harness => (title.to_owned(), Listed::NewTitle),
            Self::Named => (title.to_owned(), Listed::Always),
        };
        Some(Failure {
            title: cut(title),
            key,
            listed,
        })
    }
}

fn message_listed(message: &str) -> Listed {
    if SUMS_UP.iter().any(|start| message.starts_with(start)) {
        Listed::First
    } else {
        Listed::Always
    }
}

/// The failure a verdict names: why the gate itself ended the run. A
/// command that failed has its causes in lines of its own.
fn verdict(text: &str) -> Option<Failure> {
    let said = text.strip_prefix("gate: ")?;
    if said.starts_with("passed in ") || said.starts_with("FAILED") {
        return None;
    }
    let title = said.split_once(". ").map_or(said, |(first, _)| first);
    Some(Failure {
        title: cut(title),
        key: title.to_owned(),
        listed: Listed::Always,
    })
}

fn cut(title: &str) -> String {
    title.chars().take(TITLE_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::super::line::{Clock, read_line};
    use super::*;

    fn line(tag: &str, text: &str) -> Line {
        let whole = format!("2026-11-05T10:00:00Z {tag} {text}");
        read_line(whole.as_bytes(), &mut Clock::default())
    }

    /// The title, the key and when it is listed, for a line of the command.
    fn found(text: &str) -> Option<(String, String, Listed)> {
        find(&line("err", text)).map(|found| (found.title, found.key, found.listed))
    }

    fn named(title: &str, key: &str, listed: Listed) -> (String, String, Listed) {
        (title.to_owned(), key.to_owned(), listed)
    }

    #[test]
    fn every_pattern_compiles() {
        assert_eq!(FAILURE_PATTERNS.len(), FAILURES.len());
        assert_eq!(RESULT_PATTERNS.len(), RESULTS.len());
    }

    #[test]
    fn a_nextest_row_is_named_by_its_test_and_keyed_with_its_binary() {
        assert_eq!(
            found("        FAIL [   0.050s] (17/23) my-crate store::tests::keeps_order"),
            Some(named(
                "store::tests::keeps_order",
                "my-crate store::tests::keeps_order",
                Listed::Always
            ))
        );
        for status in [
            "TIMEOUT",
            "ABORT",
            "LEAK-FAIL",
            "XFAIL",
            "SIGSEGV",
            "SIG11",
            "FAIL + LEAK",
        ] {
            assert_eq!(
                found(&format!(
                    "{status:>12} [  60.004s] (  3/90) my-crate::ui ui_a::b"
                )),
                Some(named("ui_a::b", "my-crate::ui ui_a::b", Listed::Always)),
                "{status}"
            );
        }
        for row in [
            "  TRY 2 FAIL [   0.050s] my-crate a::b",
            "TRY 1 LEAK-FAIL [   0.050s] (1/2) my-crate a::b",
            "  TRY 1 TMT [  60.000s] (1/2) my-crate a::b",
            "  TRY 2 FL+LK [   0.050s] (1/2) my-crate a::b",
            "TRY 3 LKFAIL [   0.050s] (1/2) my-crate a::b",
        ] {
            assert_eq!(
                found(row),
                Some(named("a::b", "my-crate a::b", Listed::AfterSummary)),
                "{row}"
            );
        }
    }

    #[test]
    fn an_error_at_the_start_of_a_line_is_named_by_its_message() {
        assert_eq!(
            found("error[E0308]: mismatched types"),
            Some(named(
                "mismatched types",
                "mismatched types",
                Listed::Always
            ))
        );
        assert_eq!(
            found("\u{1b}[1m\u{1b}[31merror\u{1b}[0m: unused variable: `x`"),
            Some(named(
                "unused variable: `x`",
                "unused variable: `x`",
                Listed::Always
            )),
            "in colour"
        );
        for message in [
            "test run failed",
            "could not compile `my-crate` (lib) due to 1 previous error",
            "aborting due to 2 previous errors",
            "test failed, to rerun pass `--lib`",
        ] {
            assert_eq!(
                found(&format!("error: {message}")),
                Some(named(message, message, Listed::First)),
                "{message}"
            );
        }
    }

    #[test]
    fn an_error_at_a_place_is_keyed_by_its_whole_line() {
        for (text, title) in [
            (
                r"X:\src\A.cs(12,5): error CS1002: ; expected [X:\src\A.csproj]",
                "CS1002: ; expected",
            ),
            (
                "src/a.ts(3,5): error TS2304: Cannot find name 'x'.",
                "TS2304: Cannot find name 'x'.",
            ),
            (
                "error TS18003: No inputs were found.",
                "TS18003: No inputs were found.",
            ),
            (
                r"X:\src\A.cs(12,5): error xUnit1031: Do not block [X:\src\A.csproj]",
                "xUnit1031: Do not block",
            ),
            (
                "a.cpp(3): fatal error C1083: Cannot open include file",
                "C1083: Cannot open include file",
            ),
            (
                "LINK : fatal error LNK1120: 1 unresolved externals",
                "LNK1120: 1 unresolved externals",
            ),
            ("src/a.c:3:5: error: expected ';'", "expected ';'"),
            (
                "  src/a.c:3: fatal error: a.h: no such file",
                "a.h: no such file",
            ),
        ] {
            assert_eq!(
                found(text),
                Some(named(title, text.trim(), Listed::Always)),
                "{text}"
            );
        }
    }

    #[test]
    fn a_failed_test_or_hook_is_named() {
        let harness = "store::tests::keeps_order";
        for text in [
            "test store::tests::keeps_order ... FAILED",
            "test store::tests::keeps_order - should panic ... FAILED",
        ] {
            assert_eq!(
                found(text),
                Some(named(harness, harness, Listed::NewTitle)),
                "{text}"
            );
        }
        for (text, title) in [
            (
                "FAILED tests/test_a.py::test_b - AssertionError: x",
                "tests/test_a.py::test_b",
            ),
            ("FAILED tests/test_a.py::test_b", "tests/test_a.py::test_b"),
            (
                "  Failed My.Tests.Keeps_order [12 ms]",
                "My.Tests.Keeps_order",
            ),
            (
                "  Failed My.Tests.Keeps_order [< 1 ms]",
                "My.Tests.Keeps_order",
            ),
            (
                "  Failed My.Tests.Adds(a: 1, b: 2) [1 m 2 s]",
                "My.Tests.Adds(a: 1, b: 2)",
            ),
            ("failed My.Tests.Keeps_order (12ms)", "My.Tests.Keeps_order"),
            (
                "failed My.Tests.Keeps_order (1s 204ms)",
                "My.Tests.Keeps_order",
            ),
            (
                "cargo fmt --check....................................Failed",
                "cargo fmt --check",
            ),
            (
                " FAIL  tests/a.test.ts > a group > does a thing",
                "tests/a.test.ts > a group > does a thing",
            ),
            (
                "FAIL  tests/a.test.ts [ tests/a.test.ts ]",
                "tests/a.test.ts",
            ),
        ] {
            assert_eq!(
                found(text),
                Some(named(title, title, Listed::Always)),
                "{text}"
            );
        }
    }

    #[test]
    fn a_line_that_names_no_failure_has_none() {
        for text in [
            "        LEAK [   3.1s] (1/2) my-crate a::b",
            "        PASS [   0.1s] (1/2) my-crate a::b",
            "   FLAKY 2/3 [   0.1s] (1/2) my-crate a::b",
            "        SLOW [> 60.0s] (1/2) my-crate a::b",
            " TERMINATING [> 60.0s] (1/2) my-crate a::b",
            "  TRY 2 PASS [   0.1s] (1/2) my-crate a::b",
            "Failed!  - Failed:     1, Passed:    20",
            "    error: indented prose",
            "0 errors",
            "  × does a thing 20ms",
            "  FAIL  tests/a.test.ts > does a thing",
            " FAIL tests/a.test.ts",
            "        TMT [   0.1s] (1/2) my-crate a::b",
            "no error: fine",
            "  test store::tests::keeps_order ... FAILED",
            "test store::tests::keeps_order ... ok",
            "  FAILED tests/test_a.py::test_b",
            "FAILED (failures=1)",
            "failed to fetch the list (3 retries)",
            "cargo fmt --check....................................Passed",
            "cargo fmt --check..Failed",
        ] {
            assert_eq!(found(text), None, "{text}");
        }
    }

    #[test]
    fn the_gate_ending_the_run_itself_is_a_failure() {
        let verdict = |text: &str| find(&line("gat", text)).map(|found| found.title);
        assert_eq!(
            verdict("gate: TIMED OUT (the ceiling 600 s passed). Log: x.log. More."),
            Some("TIMED OUT (the ceiling 600 s passed)".to_owned())
        );
        for said in [
            "STALLED",
            "BACKSTOP",
            "TRANSFER TIMED OUT",
            "TRANSFER FAILED",
        ] {
            assert_eq!(
                verdict(&format!("gate: {said} (why)")),
                Some(format!("{said} (why)"))
            );
        }
        assert_eq!(verdict("gate: FAILED (status 100). Log: x.log"), None);
        assert_eq!(verdict("gate: passed in 3 s"), None);
        assert_eq!(
            verdict("error: a note"),
            None,
            "the gate's notes name no failure"
        );
    }

    #[test]
    fn a_title_is_cut_and_its_key_is_not() {
        let message = "é".repeat(301);
        let sizes = found(&format!("error: {message}"))
            .map(|(title, key, _)| (title.chars().count(), key.chars().count()));
        assert_eq!(sizes, Some((300, 301)));
    }

    #[test]
    fn a_result_of_its_own_ends_a_block() {
        for text in [
            "        PASS [   0.1s] (1/2) my-crate a::b",
            "   FLAKY 2/3 [   0.1s] (1/2) my-crate a::b",
            "  TRY 2 PASS [   0.1s] (1/2) my-crate a::b",
            "TRY 1 LEAK-FAIL [   0.1s] my-crate a::b",
            "        FAIL + LEAK [   0.1s] (1/2) my-crate a::b",
            "  TRY 1 TMT [   0.1s] (1/2) my-crate a::b",
            "  TRY 2 FL+LK [   0.1s] (1/2) my-crate a::b",
            "TRY 3 LKFAIL [   0.1s] my-crate a::b",
            "TRY 2 FL+LK [   0.1s] my-crate a::b",
            "⎯⎯⎯⎯",
            "⎯⎯⎯⎯⎯⎯ Failed Tests 1 ⎯⎯⎯⎯⎯⎯",
            "⎯⎯⎯⎯⎯⎯⎯⎯[1/2]⎯",
            "     Summary [   1.2s] 2 tests run: 1 passed, 1 failed",
            "────────────",
            "warning: unused import",
            "warning[E0001]: x",
            "error",
            "test a::b ... ok",
            "test a::b ... ignored, slow",
            "   Compiling my-crate v0.1.0",
            "    Checking my-crate v0.1.0",
            "    Finished in 2 s",
            "    Building [==> ] 1/2",
            "     Running unittests src/lib.rs",
            "   Doc-tests my-crate",
            "check yaml........................................Passed",
            "check toml....................(no files to check)Skipped",
        ] {
            assert!(starts_result(&line("err", text)), "{text}");
        }
        for text in [
            "",
            "  stdout ───",
            "⎯⎯⎯",
            "    running 1 test",
            "  --> src/a.rs:3:5",
            "Running with one thread",
            "    test a::b ... ok",
            "assertion failed: left == right",
        ] {
            assert!(!starts_result(&line("err", text)), "{text}");
        }
        assert!(starts_result(&line("gat", "gate: anything")));
    }
}
