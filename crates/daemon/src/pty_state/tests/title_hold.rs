//! Working titles and interrupt rows at the end of a turn.

use super::support::{
    Harness, INTERRUPT_ROW, SPINNER_ROW, WORKING_TITLE, advance, hook_record, idle_frame,
    main_stop, ms, pass_hold, set_hook_working, start, start_record, under_title,
};
use crate::pty_state::{CONFIRM_SPACING, FOREIGN_WRITE_HOLD, IDLE_WITHOUT_STOP, TITLE_QUIET_LIMIT};
use protocol::SessionStatus;
use std::time::Duration;

/// A hook-reported turn after a long idle, while the grid still shows the
/// idle box: that stale frame does not demote before the window, and the
/// spinner the turn paints inside the window cancels it.
async fn assert_a_stale_idle_box_waits_for_the_window(h: &Harness) {
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(10)).await;
    assert_eq!(h.status(), SessionStatus::Idle, "idle from the start");
    set_hook_working(h, 1);
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(ms(100)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a stale idle box demoted the fresh hook-reported turn at once"
    );
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the turn's spinner did not cancel the window"
    );
}

#[tokio::test(start_paused = true)]
async fn a_stale_idle_box_waits_for_the_window_and_a_spinner_cancels_it() {
    let h = start("hook-working-long-idle", false);
    assert_a_stale_idle_box_waits_for_the_window(&h).await;
}

#[tokio::test(start_paused = true)]
async fn a_stale_idle_box_waits_for_the_window_and_a_spinner_cancels_it_plain_shell() {
    let h = start("shell-hook-working-long-idle", true);
    assert_a_stale_idle_box_waits_for_the_window(&h).await;
}

/// The OSC title of an idle CLI.
const IDLE_TITLE: &str = "\x1b]0;✳ Fixing tests\x07";

/// The rows a task subject wider than the pane leaves: the spinner wraps
/// over rows no rule reads, and the idle box under it wins.
const WRAPPED_SPINNER_ROWS: [&str; 2] = [
    "✶ Fix the widget",
    "the fetch boundary (first pass), then run the full gate…… · thinking",
];

/// A task subject wider than the pane wraps the spinner over rows no rule
/// reads, so the body reads the idle box while the title says the turn
/// runs.
#[tokio::test(start_paused = true)]
async fn a_wrapped_spinner_under_a_working_title_keeps_a_turn_with_no_stop_working() {
    let h = start_record(
        "wrapped-spinner",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(under_title(
        WORKING_TITLE,
        idle_frame(&WRAPPED_SPINNER_ROWS),
    ));
    advance(FOREIGN_WRITE_HOLD + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "an idle box under a working title ended a turn with no Stop"
    );
}

/// The same rows in a shell the spawn typed the agent into: the shell's
/// watcher runs the one check too.
#[tokio::test(start_paused = true)]
async fn a_shell_hosted_wrapped_spinner_under_a_working_title_keeps_its_turn_working() {
    let h = start_record(
        "shell-wrapped-spinner",
        true,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(under_title(
        WORKING_TITLE,
        idle_frame(&WRAPPED_SPINNER_ROWS),
    ));
    advance(FOREIGN_WRITE_HOLD + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a shell-hosted idle box under a working title ended the turn"
    );
}

/// A CLI that keeps repainting holds its turn past the quiet limit: the
/// limit counts silence, never the turn.
#[tokio::test(start_paused = true)]
async fn a_repainting_wrapped_spinner_outlasts_the_quiet_limit() {
    let h = start_record(
        "repainting-spinner",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    for repaint in 0..3 {
        h.chunk(under_title(
            WORKING_TITLE,
            idle_frame(&WRAPPED_SPINNER_ROWS),
        ));
        advance(Duration::from_secs(30)).await;
        assert_eq!(
            h.status(),
            SessionStatus::Working,
            "repaint {repaint} let the turn end"
        );
    }
}

/// A dead CLI's title holds the turn only until the terminal has been
/// quiet for the limit; the check it scheduled then lets the idle box's
/// window open.
#[tokio::test(start_paused = true)]
async fn a_dead_cli_under_a_stale_working_title_ends_after_the_quiet_limit() {
    let h = start_record("dead-cli-title", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.chunk(under_title(
        WORKING_TITLE,
        idle_frame(&WRAPPED_SPINNER_ROWS),
    ));
    advance(TITLE_QUIET_LIMIT.saturating_sub(IDLE_WITHOUT_STOP)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the title let go of the turn before its quiet limit"
    );
    advance(IDLE_WITHOUT_STOP + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a dead CLI's title held the turn past its quiet limit"
    );
}

/// A title that turns working inside the idle box's window cancels it: the
/// screen is no longer evidence the turn ended.
#[tokio::test(start_paused = true)]
async fn a_title_turning_working_mid_window_cancels_it() {
    let h = start_record(
        "title-mid-window",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(IDLE_WITHOUT_STOP / 2).await;
    h.chunk(WORKING_TITLE.as_bytes().to_vec());
    advance(IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a title turning working mid-window did not cancel it"
    );
}

/// A title that turns idle ends the turn the working title was holding,
/// through the idle box's own window.
#[tokio::test(start_paused = true)]
async fn a_lost_stop_under_a_working_title_ends_when_the_title_turns() {
    let h = start_record(
        "title-turns-idle",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(under_title(
        WORKING_TITLE,
        idle_frame(&WRAPPED_SPINNER_ROWS),
    ));
    advance(IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the working title did not hold the lost Stop"
    );
    h.chunk(IDLE_TITLE.as_bytes().to_vec());
    advance(IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle title left a lost Stop standing"
    );
}

/// A lost `Stop` still lands: the same rows under the idle title demote.
#[tokio::test(start_paused = true)]
async fn a_wrapped_spinner_row_under_the_idle_title_still_demotes_a_lost_stop() {
    let h = start_record("wrapped-idle", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.chunk(under_title(IDLE_TITLE, idle_frame(&WRAPPED_SPINNER_ROWS)));
    advance(FOREIGN_WRITE_HOLD + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a lost Stop stayed Working"
    );
}

/// A shell's title over the idle box is no sign of a turn on its own.
#[tokio::test(start_paused = true)]
async fn a_shell_title_over_the_idle_box_does_not_hold_a_turn() {
    let h = start_record("shell-title", true, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.chunk(under_title("\x1b]0;MINGW64:/c\x07", idle_frame(&[])));
    advance(FOREIGN_WRITE_HOLD + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a shell title held a hook-driven turn"
    );
}

/// A real `Stop` waits for nothing: the working title over the idle box
/// lands it in the short window.
#[tokio::test(start_paused = true)]
async fn a_real_stop_under_a_working_title_lands_in_the_short_window() {
    let h = start_record(
        "stop-under-title",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_stop(false));
    h.chunk(under_title(WORKING_TITLE, idle_frame(&[])));
    pass_hold().await;
    advance(ms(850)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the title delayed a held Stop"
    );
    assert!(!h.holds_turn_end(), "the held turn end stayed");
}

/// An Esc interrupt fires no `Stop`: the interrupt row under the working
/// title keeps the short window.
#[tokio::test(start_paused = true)]
async fn an_interrupt_row_under_a_working_title_keeps_the_short_window() {
    let h = start_record(
        "interrupt-title",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(under_title(WORKING_TITLE, idle_frame(&[INTERRUPT_ROW])));
    advance(ms(850)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the title lengthened the interrupt's window"
    );
}

/// The interrupt row as Claude draws it: a no-break space after the `⎿`.
const DRAWN_INTERRUPT_ROW: &str = "  ⎿ \u{a0}Interrupted · What should Claude do instead?";

/// A subagent's message starts a turn with no prompt echo: the interrupt
/// row above it is an earlier turn's.
#[tokio::test(start_paused = true)]
async fn an_interrupt_row_above_a_subagent_message_does_not_end_the_turn() {
    let h = start_record(
        "interrupt-subagent-message",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[
        DRAWN_INTERRUPT_ROW,
        "",
        "› Message from @general-purpose (ctrl+o to expand)",
        "",
        "● The README agent is done.",
        "",
        "✽ Build the thing and check it by hand…",
    ]));
    advance(ms(1100)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "an old interrupt row ended a subagent's turn"
    );
}

/// A tool's output quoting an interrupt row is no interrupt.
#[tokio::test(start_paused = true)]
async fn a_quoted_interrupt_row_in_tool_output_does_not_end_the_turn() {
    let h = start_record(
        "interrupt-quoted",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[
        "❯ go",
        "",
        "● Bash(rg -n \"Interrupted ·\" crates/daemon/src/screen/fixtures)",
        "  ⎿  …/v26-deny.txt:46:  ⎿  Interrupted · What should Claude do instead?",
        "     … +19 lines (ctrl+o to expand)",
        "",
        "✽ Build the thing and check it by hand…",
    ]));
    advance(ms(1100)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a quoted interrupt row ended the turn"
    );
}

/// The rows above the box after an interrupted turn and a follow-up
/// prompt: the old interrupt row, the prompt's echo and the new turn's
/// spinner, wrapped over rows no rule reads.
const STALE_INTERRUPT_ROWS: [&str; 6] = [
    INTERRUPT_ROW,
    "",
    "❯ next task",
    "",
    WRAPPED_SPINNER_ROWS[0],
    WRAPPED_SPINNER_ROWS[1],
];

/// An interrupt row the follow-up turn has scrolled up is not that
/// turn's end: the working title holds it as for any turn with no `Stop`.
#[tokio::test(start_paused = true)]
async fn a_stale_interrupt_row_under_a_working_title_does_not_end_a_new_turn() {
    let h = start_record(
        "stale-interrupt-title",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(under_title(
        WORKING_TITLE,
        idle_frame(&STALE_INTERRUPT_ROWS),
    ));
    advance(ms(850)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a stale interrupt row ended the new turn"
    );
}

/// The same frame from a CLI that went quiet still ends once the title's
/// quiet limit has passed.
#[tokio::test(start_paused = true)]
async fn a_stale_interrupt_row_under_a_dead_cli_title_ends_after_the_quiet_limit() {
    let h = start_record(
        "stale-interrupt-quiet",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(under_title(
        WORKING_TITLE,
        idle_frame(&STALE_INTERRUPT_ROWS),
    ));
    advance(TITLE_QUIET_LIMIT.saturating_sub(IDLE_WITHOUT_STOP)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the title let go of the turn before its quiet limit"
    );
    advance(IDLE_WITHOUT_STOP + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a dead CLI's title held the turn past its quiet limit"
    );
}
