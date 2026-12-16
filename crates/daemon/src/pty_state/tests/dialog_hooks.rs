//! Prompts raised by hooks against the dialogs the screen shows.

use super::support::{
    INTERRUPT_ROW, ROWS, SESSION, SPINNER_ROW, advance, hook_record, idle_frame, main_stamp, ms,
    pass_hold, pending_input, permission_frame, question_frame, restored_prompt_record,
    scratch_dirs, settle, start, start_from, start_record, status_in, test_record,
    transcript_overlay_frame,
};
use crate::pty_state::screen_write::{ScreenWrite, apply_screen_status};
use crate::pty_state::shell_watch::{State, on_plain_shell_transition};
use crate::pty_state::status::record_status;
use crate::pty_state::{CHECK_DEBOUNCE, CONFIRM_SPACING, FOREIGN_WRITE_HOLD, IDLE_WITHOUT_STOP};
use crate::session::SessionRegistry;
use protocol::SessionStatus;
use std::time::Duration;
use tokio::sync::mpsc;

/// A hook-reported prompt dismissed without a hook (from another client)
/// leaves the idle box on screen: it demotes once the window closes.
#[tokio::test(start_paused = true)]
async fn hook_awaiting_input_demotes_on_the_idle_box_after_the_window() {
    let h = start_record(
        "hook-prompt-gone",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    pass_hold().await;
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

/// A hook-reported prompt holds while its permission dialog shows.
#[tokio::test(start_paused = true)]
async fn hook_awaiting_input_holds_while_the_permission_dialog_shows() {
    let h = start_record(
        "hook-prompt-holds",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    pass_hold().await;
    h.chunk(permission_frame());
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the permission dialog on screen did not hold the prompt"
    );
}

/// A hook-reported prompt holds while its `AskUserQuestion` dialog shows.
#[tokio::test(start_paused = true)]
async fn hook_awaiting_input_holds_while_the_question_dialog_shows() {
    let h = start_record(
        "hook-chevron-holds",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    pass_hold().await;
    h.chunk(question_frame());
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the question dialog on screen did not hold the prompt"
    );
}

#[tokio::test(start_paused = true)]
async fn a_restored_prompt_is_cleared_when_the_screen_leaves_awaiting_input() {
    let h = start_record("restored-prompt-cleared", false, restored_prompt_record());
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(ms(700)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box ends the wait"
    );
    assert_eq!(pending_input(&h), None, "the prompt left with the wait");
}

/// A question (`question_frame`, no quote on screen) holds the wait; Esc
/// cancels it and the idle box draws under a reply that quotes the
/// question's footer. No hook fires for Esc, so that idle frame must end
/// the wait, the quoted footer above the box notwithstanding.
#[tokio::test(start_paused = true)]
async fn esc_over_a_dialog_with_a_quoted_footer_ends_awaiting_input() {
    let h = start_record("esc-quoted-footer", false, restored_prompt_record());
    pass_hold().await;
    h.chunk(question_frame());
    advance(ms(800)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the question holds the wait"
    );
    h.chunk(idle_frame(&[
        "● The footer under a question reads:",
        "",
        "  Enter to select · ↑/↓ to navigate · Esc to cancel",
        "",
    ]));
    advance(ms(800)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box under a quoted footer ends the wait"
    );
    assert_eq!(pending_input(&h), None, "the prompt left with the wait");
}

#[tokio::test(start_paused = true)]
async fn a_restored_prompt_is_cleared_when_the_plain_shell_classifier_leaves_awaiting_input() {
    let h = start_record(
        "shell-restored-prompt-cleared",
        true,
        restored_prompt_record(),
    );
    pass_hold().await;
    h.heartbeat(0);
    settle().await;
    assert_eq!(h.status(), SessionStatus::Working, "shell output promotes");
    assert_eq!(pending_input(&h), None, "the prompt left with the wait");
}

/// A session with no hook events follows its screen alone: a heartbeat
/// title moves nothing, a spinner leaves its prompt after the window, and
/// the idle box then ends the turn after its own.
#[tokio::test(start_paused = true)]
async fn a_session_without_hooks_follows_its_screen() {
    let h = start_from("screen-only", false, SessionStatus::AwaitingInput);
    pass_hold().await;
    h.heartbeat(0);
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a title heartbeat moved a session without hooks"
    );
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(700)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the spinner leaves the prompt"
    );
    h.chunk(idle_frame(&[]));
    advance(ms(700)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box ends the turn"
    );
}

/// A hook event that lands between the screen check's read of the record
/// and its write must keep the hook's status: the write is refused because
/// the hook-driven flag or the hook stamp moved since that read.
#[test]
fn a_hook_landing_after_the_read_keeps_its_awaiting_input() {
    let registry = SessionRegistry::new(scratch_dirs("hook-race-agent"));
    registry.insert(test_record(SESSION));
    let read = record_status(&registry, SESSION).expect("the session is registered");
    assert!(!read.hook_driven, "the read saw no hooks");
    // A hook event lands after the read and before the screen writes.
    registry.update(SESSION, |record| {
        record.status = SessionStatus::AwaitingInput;
        record.hook_driven = true;
        record.last_hook_time = Some(7);
    });
    let (attention, mut receiver) = mpsc::unbounded_channel();
    let wrote = apply_screen_status(
        &registry,
        SESSION,
        read,
        ScreenWrite {
            next: SessionStatus::Working,
            shown: false,
        },
        &attention,
    );
    assert!(!wrote, "the guard let a stale read write");
    assert_eq!(
        status_in(&registry),
        SessionStatus::AwaitingInput,
        "the screen overwrote a hook prompt that landed after its read"
    );
    assert!(
        receiver.try_recv().is_err(),
        "a refused write raised Attention"
    );
}

/// A status another writer moved since the read (an exit, a chat answer)
/// is never overwritten, and the refused write is not broadcast.
#[test]
fn a_status_moved_since_the_read_refuses_the_screen_write() {
    let registry = SessionRegistry::new(scratch_dirs("status-moved"));
    let mut record = test_record(SESSION);
    record.status = SessionStatus::Working;
    registry.insert(record);
    let read = record_status(&registry, SESSION).expect("the session is registered");
    for moved in [SessionStatus::Stopped, SessionStatus::AwaitingInput] {
        registry.update(SESSION, |record| record.status = moved);
        let mut events = registry.subscribe();
        let (attention, _receiver) = mpsc::unbounded_channel();
        let wrote = apply_screen_status(
            &registry,
            SESSION,
            read,
            ScreenWrite {
                next: SessionStatus::Idle,
                shown: false,
            },
            &attention,
        );
        assert!(!wrote, "the guard let a write over {moved:?} land");
        assert_eq!(
            status_in(&registry),
            moved,
            "the screen overwrote {moved:?}"
        );
        assert!(
            events.try_recv().is_err(),
            "a refused write over {moved:?} was broadcast"
        );
    }
}

/// The plain shell's write carries no stamp check at all: a hook event
/// landing after the classifier's read must survive that write too.
#[test]
fn a_hook_landing_after_the_plain_shell_read_keeps_its_awaiting_input() {
    let registry = SessionRegistry::new(scratch_dirs("hook-race-shell"));
    registry.insert(test_record(SESSION));
    let read = record_status(&registry, SESSION).expect("the session is registered");
    assert!(!read.hook_driven, "the read saw no hooks");
    registry.update(SESSION, |record| {
        record.status = SessionStatus::AwaitingInput;
        record.hook_driven = true;
        record.last_hook_time = Some(7);
    });
    let mut state = State::Idle;
    on_plain_shell_transition(&registry, SESSION, &mut state, State::Working, read);
    assert_eq!(
        status_in(&registry),
        SessionStatus::AwaitingInput,
        "the shell classifier's unguarded write overwrote a hook prompt"
    );
}

/// The guard refuses only a stale read: a write taken with the record
/// unchanged since the read still lands.
#[test]
fn a_write_after_the_read_still_applies_without_a_hook() {
    let registry = SessionRegistry::new(scratch_dirs("classifier-write"));
    registry.insert(test_record(SESSION));
    let read = record_status(&registry, SESSION).expect("the session is registered");
    let (attention, _receiver) = mpsc::unbounded_channel();
    let wrote = apply_screen_status(
        &registry,
        SESSION,
        read,
        ScreenWrite {
            next: SessionStatus::Working,
            shown: false,
        },
        &attention,
    );
    assert!(wrote);
    assert_eq!(status_in(&registry), SessionStatus::Working);
}

#[tokio::test(start_paused = true)]
async fn a_quiet_screen_with_the_spinner_keeps_hook_working() {
    let h = start_record("quiet-spinner", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a quiet screen still showing the spinner demoted hook-reported work"
    );
}

#[tokio::test(start_paused = true)]
async fn an_interrupt_row_demotes_working_after_the_window() {
    let h = start_record("interrupt-row", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.chunk(idle_frame(&[INTERRUPT_ROW]));
    advance(ms(299)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the interrupt row demoted before the window closed"
    );
    advance(ms(401)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the interrupt row demotes once the window closes"
    );
}

/// The first half of a repaint still shows the dialog the turn already
/// answered; the second half paints the spinner over it.
#[tokio::test(start_paused = true)]
async fn a_half_drawn_frame_raises_no_attention() {
    let mut h = start_from("half-drawn", false, SessionStatus::Working);
    pass_hold().await;
    h.chunk(permission_frame());
    advance(CHECK_DEBOUNCE / 2).await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(1)).await;
    assert_eq!(h.attentions(), 0, "a half-drawn frame raised Attention");
    assert_eq!(h.status(), SessionStatus::Working);
}

/// A chat answer clears the prompt at once; the dialog still on the
/// grid, repainted before Claude redraws, must not raise it again.
#[tokio::test(start_paused = true)]
async fn a_foreign_clear_holds_off_a_stale_dialog() {
    let mut h = start_record(
        "foreign-clear-hold",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    h.chunk(permission_frame());
    pass_hold().await;
    h.registry
        .clear_answered_prompt_if(SESSION, "test", |_| true);
    settle().await;
    advance(CHECK_DEBOUNCE + ms(10)).await;
    // Arrow keys move the cursor in the dialog Claude still paints, past
    // the hold the clear began.
    for _ in 0..60 {
        h.chunk(permission_frame());
        advance(ms(50)).await;
    }
    assert_eq!(h.attentions(), 0, "a stale dialog raised Attention");
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a stale dialog undid the clear"
    );
}

/// After a clear, a dialog that goes away (the idle box) and
/// comes back (a new prompt) raises `AwaitingInput` again, once.
#[tokio::test(start_paused = true)]
async fn a_dialog_after_the_box_returns_raises_again() {
    let mut h = start_record(
        "dialog-returns",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    h.chunk(permission_frame());
    pass_hold().await;
    h.registry
        .clear_answered_prompt_if(SESSION, "test", |_| true);
    settle().await;
    for _ in 0..20 {
        h.chunk(permission_frame());
        advance(ms(50)).await;
    }
    assert_eq!(h.attentions(), 0, "the stale dialog raised Attention");
    h.chunk(idle_frame(&[]));
    advance(ms(100)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    h.chunk(permission_frame());
    advance(ms(100)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a new dialog after the box did not raise the prompt"
    );
    assert_eq!(h.attentions(), 1, "one Attention for the new dialog");
}

/// A newer hook stamp inside a window refuses its publish; the idle box
/// still on screen after the hold opens a fresh window that publishes.
#[tokio::test(start_paused = true)]
async fn a_newer_hook_stamp_mid_window_cancels_the_publish() {
    let h = start_record(
        "stamp-mid-window",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(ms(2500)).await;
    h.set_record(main_stamp);
    advance(ms(690)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a window opened before a newer hook event still published"
    );
    advance(FOREIGN_WRITE_HOLD + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box after the hold did not demote"
    );
}

/// A foreign write with the idle box already on screen and no output
/// after it: the screen is read once the hold ends.
#[tokio::test(start_paused = true)]
async fn a_quiet_idle_box_after_a_foreign_write_still_demotes() {
    let h = start_record(
        "quiet-after-hold",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(100)).await;
    h.chunk(idle_frame(&[]));
    advance(ms(2500)).await;
    h.set_record(main_stamp);
    advance(ms(690)).await;
    assert_eq!(h.status(), SessionStatus::Working, "read inside the hold");
    advance(FOREIGN_WRITE_HOLD + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a quiet idle box was never read after the hold"
    );
}

/// A max-wait check under continuous output catches a half-drawn frame
/// whose bottom still holds the answered dialog's footer; the next chunk
/// paints the spinner over it. That one read raises nothing.
#[tokio::test(start_paused = true)]
async fn a_half_frame_under_continuous_output_raises_no_attention() {
    let mut h = start_from("half-frame-burst", false, SessionStatus::Working);
    pass_hold().await;
    for tick in 0..20 {
        // The chunk just before the 150 ms max-wait check.
        if tick == 7 {
            h.chunk(permission_frame());
        } else {
            h.chunk(idle_frame(&[SPINNER_ROW]));
        }
        advance(ms(20)).await;
    }
    advance(ms(200)).await;
    assert_eq!(h.attentions(), 0, "a half frame raised Attention");
    assert_eq!(h.status(), SessionStatus::Working);
}

/// The grid resized inside a window: the frame under the new size is
/// only read after a hold, so nothing publishes until hold and window.
#[tokio::test(start_paused = true)]
async fn a_resize_holds_before_the_next_read() {
    let h = start_record("resize-hold", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(ms(100)).await;
    crate::sync::lock(&h.screen).resize(160, ROWS);
    // The window's next check, at 190 ms, finds the new size and holds
    // until 890 ms.
    advance(ms(780)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a check read the grid across a resize"
    );
    advance(FOREIGN_WRITE_HOLD + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box after the hold did not demote"
    );
}

#[tokio::test(start_paused = true)]
async fn an_exit_mid_window_writes_nothing() {
    let h = start_record(
        "exit-mid-window",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(ms(100)).await;
    h.set_record(|record| record.status = SessionStatus::Stopped);
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(3)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Stopped,
        "the screen revived a stopped session"
    );
    assert!(
        events.try_recv().is_err(),
        "the watcher broadcast an update for a stopped session"
    );
}

#[tokio::test(start_paused = true)]
async fn a_detailed_transcript_overlay_holds_working_and_restarts_the_count() {
    let h = start_record(
        "transcript-overlay",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(transcript_overlay_frame());
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the overlay demoted hook-reported work"
    );
    // A window the overlay breaks counts again from its next check.
    h.chunk(idle_frame(&[]));
    advance(ms(200)).await;
    h.chunk(transcript_overlay_frame());
    advance(ms(60)).await;
    h.chunk(idle_frame(&[]));
    advance(IDLE_WITHOUT_STOP).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the window kept its count across the overlay"
    );
    advance(ms(240)).await;
    assert_eq!(h.status(), SessionStatus::Idle, "the new window publishes");
}

#[tokio::test(start_paused = true)]
async fn a_non_hook_dialog_raises_one_attention() {
    let mut h = start("dialog-attention", false);
    pass_hold().await;
    h.chunk(permission_frame());
    advance(ms(50)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the dialog raises the prompt at once"
    );
    assert_eq!(h.attentions(), 1, "one Attention on entry");
    for _ in 0..20 {
        h.chunk(permission_frame());
        advance(ms(20)).await;
    }
    assert_eq!(
        h.attentions(),
        0,
        "repaints of the same dialog raised Attention"
    );
    // The `PermissionRequest` hook for the same prompt: hook_status
    // raises Attention only when `apply_status` enters the prompt.
    h.set_record(|record| {
        record.hook_driven = true;
        record.last_hook_time = Some(1);
        record.pending_input = Some(protocol::PendingInput::Permission {
            tool_name: "Bash".to_owned(),
            summary: "python -c \"print(6*7)\"".to_owned(),
        });
        assert!(
            !crate::pty_state::apply_status(record, SessionStatus::AwaitingInput),
            "the hook found the prompt already raised"
        );
    });
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        h.attentions(),
        0,
        "the hook's prompt raised a second Attention"
    );
    assert_eq!(h.status(), SessionStatus::AwaitingInput);
    assert!(pending_input(&h).is_some(), "the hook's prompt is pending");
}
