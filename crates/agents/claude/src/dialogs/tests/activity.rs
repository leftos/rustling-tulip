//! Tests of the spinner row's description, on captures of both looks.

use agent_api::ActivityRow;

use super::support::{boxed, capture};
use crate::dialogs::read_activity;

macro_rules! screen {
    ($name:literal) => {
        include_str!(concat!("../../../tests/fixtures/screens/", $name, ".txt"))
    };
}

macro_rules! daemon_screen {
    ($name:literal) => {
        include_str!(concat!(
            "../../../../../daemon/src/screen/fixtures/",
            $name,
            ".txt"
        ))
    };
}

fn doing(words: &str) -> ActivityRow {
    ActivityRow::Doing(words.to_owned())
}

/// The reading of an idle box under `above`, in a pane 120 columns wide,
/// whose box no row of `above` is wider than.
fn over_the_box(above: &[&str]) -> Option<ActivityRow> {
    let mut screen = boxed(above, &["❯ "]);
    for row in &mut screen {
        if row.starts_with('─') {
            *row = "─".repeat(120);
        }
    }
    read_activity(&screen)
}

#[test]
fn every_capture_reads() {
    let issue_ref = "Look into the regression that the nightly smoke…";
    let cases = [
        (
            screen!("claude--v2.1.332-script-running-w120"),
            Some(doing("Wait out the capture probe sleep")),
        ),
        (
            screen!("claude--v2.1.332-script-running-timer-w120"),
            Some(doing("Wait on a timer with no tool call")),
        ),
        (
            screen!("narrated-reply-running-w59"),
            Some(doing("Label the spring photos")),
        ),
        (
            screen!("c2.1.332-script-running-ends-in-issue-ref-w80"),
            Some(doing(issue_ref)),
        ),
        (
            screen!("c2.1.332-script-running-wrapped-after-issue-ref-w80"),
            Some(doing(issue_ref)),
        ),
        (
            daemon_screen!("v2358-agents-panel-w59-synthesized"),
            Some(doing("Check the build +2 more")),
        ),
        (
            daemon_screen!("claude--v2358-compacting-w119"),
            Some(ActivityRow::Unsaid),
        ),
        (
            daemon_screen!("claude--v2358-compacting-auto-verb-w119"),
            Some(ActivityRow::Unsaid),
        ),
        (
            daemon_screen!("claude--v2358-compacted-idle-w119"),
            Some(ActivityRow::NoSpinner),
        ),
        (daemon_screen!("v21-perm-bash"), None),
    ];
    for (at, (text, expected)) in cases.into_iter().enumerate() {
        assert_eq!(read_activity(&capture(text)), expected, "case {at}");
    }
}

/// The rows of `running-scripts`, whose capture, as the themed look's below,
/// ends at the box with no mode line under it.
#[test]
fn a_row_wrapped_at_its_parenthesis_reads() {
    let rows = [
        "✻ Nucleating… · tool use (",
        "Write hotfix changelog and build both repos · 5m 36s ·",
        "↓ 5.2k tokens)",
    ];
    assert_eq!(
        over_the_box(&rows),
        Some(doing("Write hotfix changelog and build both repos"))
    );
}

/// The spinner row of `narrated-reply-running-themes-w120`.
#[test]
fn the_themed_looks_row_reads() {
    let row =
        "✻ Sorting… (Label the spring photos and list the ones left over · 1m 12s · ↓ 3.1k tokens)";
    assert_eq!(
        over_the_box(&[row, ""]),
        Some(doing("Label the spring photos and list the ones left over"))
    );
}

#[test]
fn a_row_with_no_description_says_nothing() {
    let rows = [
        "✻ Cooking… (21s · ↓ 1.1k tokens)",
        "✻ Cooking…",
        "✻ Cooking… (running Stop hooks… 5/6 · 5s · ↓ 236 tokens)",
        "✽ Fix the (odd) build… · thinking (5m 3s · ↓ 8.3k tokens)",
    ];
    for row in rows {
        assert_eq!(over_the_box(&[row]), Some(ActivityRow::Unsaid), "{row}");
    }
    assert_eq!(
        over_the_box(&["✻ Cooking… (Fix it", ""]),
        Some(ActivityRow::Unsaid)
    );
}

#[test]
fn the_pieces_before_the_duration_are_the_words() {
    assert_eq!(
        over_the_box(&["✻ Cooking… (Fix a · b · 1h 2m 3s · ↓ 1k tokens)"]),
        Some(doing("Fix a · b"))
    );
}

#[test]
fn a_reply_that_quotes_the_row_is_no_spinner() {
    assert_eq!(
        over_the_box(&["● Like this:", "  ✻ Cooking… (Fix it · 5s)", ""]),
        Some(ActivityRow::NoSpinner)
    );
}
