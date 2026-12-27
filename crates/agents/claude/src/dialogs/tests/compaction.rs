//! Tests of the compaction row's reader, on captures of both looks.

use agent_api::CompactionRow;

use super::support::{boxed, capture, permission};
use crate::dialogs::read_compaction;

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
            "an API error's retry, whose row has no spinner's form",
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2358-compacting-retry-w119.txt"
            ),
            Some(CompactionRow::NoSpinner),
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
