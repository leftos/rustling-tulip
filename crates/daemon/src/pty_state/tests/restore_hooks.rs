//! Restored and replayed sessions, and hook writes a check races.

use super::support::{
    Harness, PRE_TOOL_HOOKS_ROW, SPINNER_ROW, advance, background_shell_frame, frame, hook_record,
    idle_frame, main_stamp, ms, pass_hold, pending_input, permission_frame, restored_prompt_record,
    settle, shell_output, start_from, start_record,
};
use crate::pty_state::shell_watch::State;
use crate::pty_state::{CONFIRM_SPACING, FOREIGN_WRITE_HOLD, IDLE_WITHOUT_STOP};
use protocol::SessionStatus;
use std::time::Duration;

/// A plain shell never waits for input, and its idle timer only fires from
/// `Working`: seeded `AwaitingInput` it would never leave it.
#[test]
fn plain_shell_seeded_awaiting_input_starts_idle() {
    assert_eq!(
        State::seed_plain_shell(SessionStatus::AwaitingInput),
        State::Idle
    );
    assert_eq!(
        State::seed_plain_shell(SessionStatus::Working),
        State::Working
    );
    assert_eq!(State::seed_plain_shell(SessionStatus::Idle), State::Idle);
}

/// A session reattached `AwaitingInput` keeps it while its screen matches
/// no rule, however long the PTY is quiet, and leaves it once the idle
/// box has shown for the whole window.
#[tokio::test(start_paused = true)]
async fn a_restored_prompt_holds_on_an_unmatched_screen_and_demotes_on_the_idle_box() {
    let h = start_from("restored-awaiting", false, SessionStatus::AwaitingInput);
    pass_hold().await;
    h.chunk(frame(&["PS C:\\> "]));
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a screen no rule matches moved the restored prompt"
    );
    h.chunk(idle_frame(&[]));
    advance(ms(299)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the idle box demoted before the window closed"
    );
    advance(ms(401)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box demotes after the window"
    );
}

/// A replay that lands during the startup hold promotes the seeded `Idle`
/// to `Working` once the hold ends.
#[tokio::test(start_paused = true)]
async fn a_reattach_replay_with_the_spinner_restores_working() {
    let mut h = start_from("reattach-spinner", false, SessionStatus::Idle);
    settle().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(FOREIGN_WRITE_HOLD.saturating_sub(ms(10))).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the replay was read during the hold"
    );
    advance(ms(20)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the replayed spinner did not restore Working"
    );
    assert_eq!(h.attentions(), 0, "the replay raised Attention");
}

/// A replay of the idle box clears a restored `AwaitingInput` once the
/// leave window closes, dropping the pending prompt with it.
#[tokio::test(start_paused = true)]
async fn a_reattach_replay_of_the_idle_box_clears_the_restored_prompt() {
    let mut h = start_record("reattach-answered", false, restored_prompt_record());
    settle().await;
    h.chunk(idle_frame(&[]));
    advance(FOREIGN_WRITE_HOLD.saturating_sub(ms(10))).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the replay was read during the hold"
    );
    advance(ms(20)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the idle box cleared the prompt before the window closed"
    );
    advance(ms(800)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box did not clear the restored prompt"
    );
    assert_eq!(pending_input(&h), None, "the prompt left with the wait");
    assert_eq!(h.attentions(), 0, "the replay raised Attention");
}

/// A replay of the dialog the session was waiting on keeps the restored
/// prompt, and raises no second Attention.
#[tokio::test(start_paused = true)]
async fn a_reattach_replay_of_the_open_dialog_keeps_the_restored_prompt() {
    let mut h = start_record("reattach-dialog", false, restored_prompt_record());
    settle().await;
    h.chunk(permission_frame());
    advance(FOREIGN_WRITE_HOLD.saturating_sub(ms(10))).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the replay was read during the hold"
    );
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the replayed dialog moved the restored prompt"
    );
    assert!(
        pending_input(&h).is_some(),
        "the replayed dialog dropped the pending prompt"
    );
    assert_eq!(
        h.attentions(),
        0,
        "the replayed dialog raised Attention again"
    );
}

/// A replay no rule matches leaves a restored `AwaitingInput` as it was.
#[tokio::test(start_paused = true)]
async fn a_reattach_replay_no_rule_matches_keeps_the_restored_status() {
    let mut h = start_from("reattach-unmatched", false, SessionStatus::AwaitingInput);
    settle().await;
    h.chunk(frame(&["PS C:\\> "]));
    advance(FOREIGN_WRITE_HOLD.saturating_sub(ms(10))).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the replay was read during the hold"
    );
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a screen no rule matches moved the restored prompt"
    );
    assert_eq!(h.attentions(), 0, "the replay raised Attention");
}

/// A hook-reported prompt holds while its dialog repaints, and while a
/// spinner shows `PreToolUse` hooks running.
#[tokio::test(start_paused = true)]
async fn hook_awaiting_input_holds_through_dialog_repaints_and_running_hooks() {
    let h = start_record(
        "hook-survives-output",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    pass_hold().await;
    for _ in 0..50 {
        h.chunk(permission_frame());
        advance(ms(20)).await;
    }
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "dialog repaints moved a hook-reported prompt"
    );
    h.chunk(idle_frame(&[PRE_TOOL_HOOKS_ROW]));
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the running hooks' spinner moved a hook-reported prompt"
    );
}

/// A finished turn with a background shell still running keeps `Idle` and
/// the background flag, however long the PTY is quiet.
#[tokio::test(start_paused = true)]
async fn a_turn_end_with_a_background_shell_keeps_idle_and_background() {
    let mut record = hook_record(SessionStatus::Idle);
    record.background = true;
    let h = start_record("hook-idle-background", false, record);
    pass_hold().await;
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(10)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the screen cleared the background flag");
}

/// While hooks own a plain shell, output the shell classifier would read
/// as work must not promote a hook-reported `Idle`.
#[tokio::test(start_paused = true)]
async fn hook_plain_shell_idle_survives_working_output() {
    let h = start_record("shell-hook-idle", true, hook_record(SessionStatus::Idle));
    for tick in 0..3 {
        h.chunk(shell_output());
        settle().await;
        assert_eq!(
            h.status(),
            SessionStatus::Idle,
            "chunk {tick}: shell output promoted a hook-reported idle"
        );
        advance(ms(50)).await;
    }
}

/// A hook event already on the record but not yet broadcast, landing
/// inside a window, refuses that window's publish: the next check reads
/// the moved record and holds off the screen as for a broadcast write.
/// The idle box still on screen after the hold opens a fresh window.
async fn assert_unbroadcast_hook_write_refuses_the_publish(h: &Harness) {
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(ms(2500)).await;
    h.set_record_unbroadcast(main_stamp);
    // The window's next check reads the moved record and holds; unrefused,
    // the window opened 2.5 s ago would publish at 3 s.
    advance(ms(780)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a window published over a hook event its broadcast had not reached"
    );
    advance(FOREIGN_WRITE_HOLD + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box after the hold did not demote"
    );
}

#[tokio::test(start_paused = true)]
async fn an_unbroadcast_hook_write_during_a_window_refuses_the_publish() {
    let h = start_record(
        "hook-unbroadcast",
        false,
        hook_record(SessionStatus::Working),
    );
    assert_unbroadcast_hook_write_refuses_the_publish(&h).await;
}

#[tokio::test(start_paused = true)]
async fn an_unbroadcast_hook_write_during_a_window_refuses_the_publish_plain_shell() {
    let h = start_record(
        "shell-hook-unbroadcast",
        true,
        hook_record(SessionStatus::Working),
    );
    assert_unbroadcast_hook_write_refuses_the_publish(&h).await;
}
