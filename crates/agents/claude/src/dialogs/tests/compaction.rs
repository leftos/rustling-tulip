//! Tests of the compaction row's reader, on captures of both looks.

use agent_api::CompactionRow;

use super::support::{boxed, capture, permission};
use crate::dialogs::{is_compaction_command, read_compaction, read_compaction_command};

fn running(seconds: u64) -> CompactionRow {
    CompactionRow::Running {
        seconds: Some(seconds),
    }
}

/// The reading of an idle box under `above`.
fn over_the_box(above: &[&str]) -> Option<CompactionRow> {
    read_compaction(&boxed(above, &["❯ "]))
}

#[test]
fn every_compaction_capture_reads() {
    let cases = [
        (
            "plain, 119 columns",
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2358-compacting-w119.txt"
            ),
            Some(running(1)),
        ),
        (
            "plain, 49 columns",
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2358-compacting-w49.txt"
            ),
            Some(running(1)),
        ),
        (
            "themed, 119 columns",
            include_str!("../../../../../daemon/src/screen/fixtures/c2358-compacting-w119.txt"),
            Some(running(0)),
        ),
        (
            "themed, 49 columns",
            include_str!("../../../../../daemon/src/screen/fixtures/c2358-compacting-w49.txt"),
            Some(running(0)),
        ),
        (
            "an API error's retry",
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2358-compacting-retry-w119.txt"
            ),
            Some(CompactionRow::OtherSpinner),
        ),
        (
            "an automatic one's ordinary verb",
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2358-compacting-auto-verb-w119.txt"
            ),
            Some(CompactionRow::OtherSpinner),
        ),
        (
            "done",
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2358-compacted-idle-w119.txt"
            ),
            Some(CompactionRow::NoSpinner),
        ),
    ];
    for (name, text, expected) in cases {
        assert_eq!(read_compaction(&capture(text)), expected, "{name}");
    }
}

/// [`over_the_box`] of a pane 120 columns wide, whose box no row of `above`
/// is wider than.
fn over_a_wide_box(above: &[&str]) -> Option<CompactionRow> {
    let mut screen = boxed(above, &["❯ "]);
    for row in &mut screen {
        if row.starts_with('─') {
            *row = "─".repeat(120);
        }
    }
    read_compaction(&screen)
}

#[test]
fn a_failed_request_waiting_to_be_sent_again_is_another_spinner() {
    let error = "✻ Connection refused — a firewall or proxy may be blocking it (ECONNREFUSED)";
    for wait in ["retrying in 2s", "retrying in 1s", "retrying…"] {
        for count in ["1/2", "2/2", "10/10"] {
            let row = format!("{error} · {wait} · attempt {count}");
            assert_eq!(
                over_a_wide_box(&[&row, ""]),
                Some(CompactionRow::OtherSpinner),
                "{row}"
            );
        }
    }
    let wrapped: [&[&str]; 2] = [
        &[
            "✻ Connection refused — a firewall or proxy may be",
            "  blocking it (ECONNREFUSED) · retrying in 2s ·",
            "  attempt 1/2",
            "",
        ],
        &[
            "✻ Connection refused — a firewall or proxy may be",
            "  blocking it (ECONNREFUSED) · retrying in",
            "  2s · attempt 1/2",
            "                       ◐ medium · /effort",
        ],
    ];
    for above in wrapped {
        assert_eq!(
            over_a_wide_box(above),
            Some(CompactionRow::OtherSpinner),
            "{above:?}"
        );
    }
}

#[test]
fn a_retry_quoted_or_over_is_no_spinner() {
    let retry = "Connection refused (ECONNREFUSED) · retrying in 2s · attempt 1/2";
    let quoted = format!("  ✻ {retry}");
    let result = format!("  ⎿  {retry}");
    let bare = format!("● {retry}");
    let cases: [&[&str]; 7] = [
        &["● The row reads:", &quoted, ""],
        &["❯ /compact", &result, ""],
        &[&bare, ""],
        &["✻ Baked for 4s · done 7:36 PM", "", &result, ""],
        &["✻ Baked for 4s · done 7:36 PM", ""],
        &["✻ Connection refused · retrying in 2s", ""],
        &["✻ Connection refused · gave up · attempt 2/2", ""],
    ];
    for above in cases {
        assert_eq!(
            over_a_wide_box(above),
            Some(CompactionRow::NoSpinner),
            "{above:?}"
        );
    }
}

#[test]
fn only_the_compaction_command_is_one() {
    for text in [
        "/compact",
        " /compact ",
        "/compact keep the plan",
        "/compact\nkeep the plan",
    ] {
        assert!(is_compaction_command(text), "{text:?}");
    }
    for text in [
        "",
        "compact",
        "/compacted",
        "/compact-foo",
        "please /compact",
        "/clear",
        "!compact",
    ] {
        assert!(!is_compaction_command(text), "{text:?}");
    }
}

/// The command read off the capture `$name` of the daemon's screen fixtures,
/// `$from` replaced by `$to` in it.
macro_rules! command_in {
    ($name:literal) => {
        command_in!($name, "", "")
    };
    ($name:literal, $from:literal, $to:literal) => {{
        let text = include_str!(concat!(
            "../../../../../daemon/src/screen/fixtures/",
            $name,
            ".txt"
        ));
        assert!(text.contains($from), "{} holds {:?}", $name, $from);
        let text = if $from.is_empty() {
            text.to_owned()
        } else {
            text.replace($from, $to)
        };
        let filled = include_str!(concat!(
            "../../../../../daemon/src/screen/fixtures/",
            $name,
            ".filled"
        ));
        let filled: Vec<bool> = filled.trim_end().chars().map(|mark| mark == '#').collect();
        let rows = capture(&text);
        assert_eq!(rows.len(), filled.len(), "{}: one mark per row", $name);
        read_compaction_command(&rows, &filled)
    }};
}

#[test]
fn the_running_command_reads_on_every_capture() {
    let running = [
        ("plain, 119", command_in!("claude--v2358-compacting-w119")),
        ("plain, 49", command_in!("claude--v2358-compacting-w49")),
        ("themed, 119", command_in!("c2358-compacting-w119")),
        ("themed, 49", command_in!("c2358-compacting-w49")),
        (
            "plain, a message queued",
            command_in!("claude--v2358-compacting-queued-w119"),
        ),
        (
            "themed, a message queued",
            command_in!("c2358-compacting-queued-w119"),
        ),
    ];
    for (name, command) in running {
        assert_eq!(command.as_deref(), Some("/compact"), "{name}");
    }
    let none = [
        (
            "a retry",
            command_in!("claude--v2358-compacting-retry-w119"),
        ),
        (
            "an ordinary verb",
            command_in!("claude--v2358-compacting-auto-verb-w119"),
        ),
        ("done", command_in!("claude--v2358-compacted-idle-w119")),
        (
            "an automatic one",
            command_in!(
                "claude--v2358-compacting-auto-verb-w119",
                "· Thundering…",
                "· Compacting conversation… (2s · ↓ 280 tokens)"
            ),
        ),
        (
            "a /compact queued in a turn",
            command_in!("c2358-queued-slash-w120", "/prepare-release", "/compact"),
        ),
    ];
    for (name, command) in none {
        assert_eq!(command, None, "{name}");
    }
}

#[test]
fn the_running_command_reads_with_its_instructions() {
    let commands = [
        command_in!(
            "claude--v2358-compacting-w119",
            "❯ /compact",
            "❯ /compact keep the plan"
        ),
        command_in!(
            "c2358-compacting-w49",
            "  /compact",
            "  /compact keep the plan"
        ),
    ];
    for command in commands {
        assert_eq!(command.as_deref(), Some("/compact keep the plan"));
    }
}

#[test]
fn the_count_reads_in_every_form() {
    let cases = [
        ("(0s)", Some(0)),
        ("(2s · ↓ 170 tokens)", Some(2)),
        ("(1m 3s)", Some(63)),
        ("(1h 2m 3s)", Some(3723)),
        ("(1d 1h 0m)", Some(90_000)),
        ("· requesting (4s)", Some(4)),
        ("· responding (5s · ↓ 1.1k tokens)", Some(5)),
        ("(12", None),
        ("()", None),
        ("(↓ 3 tokens)", None),
        ("(running stop hooks… 1/2)", None),
        ("(99999999999999999999s)", None),
    ];
    for (details, seconds) in cases {
        let row = format!("✻ Compacting conversation… {details}");
        assert_eq!(
            over_the_box(&[&row, ""]),
            Some(CompactionRow::Running { seconds }),
            "{row}"
        );
    }
}

#[test]
fn a_row_with_no_count_on_it_still_reads() {
    let uncounted = Some(CompactionRow::Running { seconds: None });
    let cases: [&[&str]; 4] = [
        &["✢ Compacting conversation… · responding", ""],
        &["✢ Compacting conversation…", ""],
        &["✢ Compacting conversation", ""],
        &["✢ Compacting conversation… · responding", "  (2s)", ""],
    ];
    for above in cases {
        assert_eq!(over_the_box(above), uncounted, "{above:?}");
    }
}

#[test]
fn a_reply_that_quotes_the_row_is_not_it() {
    let quoted = "  ✻ Compacting conversation… (3s)";
    assert_eq!(
        over_the_box(&["● The row reads:", quoted, ""]),
        Some(CompactionRow::NoSpinner)
    );
    assert_eq!(
        over_the_box(&["● The row reads:", quoted, "", "✻ Cooking… (4s)", ""]),
        Some(CompactionRow::OtherSpinner)
    );
}

/// The rows a spinner `rows_up` rows over the box heads: a block of
/// indented rows between them.
fn over_a_block(spinner: &str, rows_up: usize) -> Vec<&str> {
    let mut above = vec![spinner];
    above.extend(vec!["     ◻ A task"; rows_up - 2]);
    above.push("");
    above
}

#[test]
fn a_tall_indented_block_under_the_spinner_does_not_hide_it() {
    let words = "✻ Compacting conversation… (3s)";
    for rows_up in [8, 9, 20] {
        assert_eq!(
            over_the_box(&over_a_block(words, rows_up)),
            Some(running(3)),
            "{rows_up} rows up"
        );
        assert_eq!(
            over_the_box(&over_a_block("✻ Cooking… (4s)", rows_up)),
            Some(CompactionRow::OtherSpinner),
            "{rows_up} rows up"
        );
    }
}

#[test]
fn a_notice_near_the_box_is_stepped_over() {
    let above = [
        "✻ Compacting conversation… (3s)",
        "",
        "✦ Heads up · A note",
        "  1: Learn more",
        "",
    ];
    assert_eq!(over_the_box(&above), Some(running(3)));
}

#[test]
fn a_reply_above_the_eighth_row_ends_the_search() {
    let mut above = vec!["✻ Compacting conversation… (3s)", ""];
    above.extend(over_a_block("● A long reply that quotes a row:", 9));
    above[5] = "  ✻ Compacting conversation… (3s)";
    assert_eq!(over_the_box(&above), Some(CompactionRow::NoSpinner));
}

#[test]
fn a_frame_that_cannot_say_reads_nothing() {
    let mut dialog = capture("✻ Compacting conversation… (3s)");
    dialog.extend(permission(
        &[" ❯ 1. Yes", "   2. No"],
        Some(" Esc to cancel · Tab to amend"),
    ));
    assert_eq!(read_compaction(&dialog), None, "a dialog");
    let subagent = capture(include_str!(
        "../../../../../daemon/src/screen/fixtures/v162-agent-view-idle.txt"
    ));
    assert_eq!(read_compaction(&subagent), None, "a subagent's view");
}

#[test]
fn a_screen_with_no_box_has_no_spinner() {
    let shell = capture("✻ Compacting conversation… (3s)\n\nPS C:\\work> ");
    assert_eq!(read_compaction(&shell), Some(CompactionRow::NoSpinner));
}
