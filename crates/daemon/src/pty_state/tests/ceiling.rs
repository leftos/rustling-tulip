//! Dialogs at the turn-end ceiling, and the stamps of subagents.

use super::support::{
    SESSION, SPINNER_ROW, STOP_HOOKS_ROW, advance, has_pending, hook_record, idle_frame, main_stop,
    main_tool, ms, pass_hold, pending_input, pending_record, permission_frame, question_frame,
    settle, start, start_record, subagent_panel_frame, subagent_tool,
};
use crate::pty_state::{CONFIRM_SPACING, FOREIGN_WRITE_HOLD, IDLE_WITHOUT_STOP};
use protocol::SessionStatus;
use std::time::Duration;

/// A dialog `frame` still on screen at the ceiling, over a `Working`
/// status: a chat answer cleared its wait and Claude never redrew, so the
/// dialog edge stays disarmed, then a tool call and a held `Stop` follow.
/// The ceiling raises the dialog and drops the hold; it never lands
/// `Idle` over the card.
async fn ceiling_raises_a_dialog_on_screen(tag: &str, frame: fn() -> Vec<u8>) {
    let mut h = start_record(tag, false, hook_record(SessionStatus::AwaitingInput));
    h.chunk(frame());
    pass_hold().await;
    h.registry
        .clear_answered_prompt_if(SESSION, "test", |_| true);
    settle().await;
    pass_hold().await;
    h.hook(2, &main_tool());
    pass_hold().await;
    h.hook(3, &main_stop(false));
    h.chunk(frame());
    advance(Duration::from_secs(59)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the stale dialog raised the prompt before the ceiling"
    );
    assert!(h.holds_turn_end(), "before the ceiling");
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the ceiling did not raise the dialog on screen"
    );
    assert!(!h.holds_turn_end(), "the ceiling kept the held turn end");
    assert_eq!(h.attentions(), 1, "one Attention for the raised dialog");
}

#[tokio::test(start_paused = true)]
async fn the_ceiling_raises_a_question_still_on_screen() {
    ceiling_raises_a_dialog_on_screen("ceiling-question", question_frame).await;
}

#[tokio::test(start_paused = true)]
async fn the_ceiling_raises_a_permission_dialog_too() {
    ceiling_raises_a_dialog_on_screen("ceiling-permission", permission_frame).await;
}

/// A question pending while a `Stop` is held: at the ceiling the question
/// stays pending, no status is written, and the hold is dropped, so the
/// frames after it do not run the ceiling again. Every status change
/// settles a held turn end, so the question's hook drops it; the test
/// puts it back to reach the state the ceiling guards against.
#[tokio::test(start_paused = true)]
async fn the_ceiling_keeps_a_pending_question() {
    let h = start_record(
        "ceiling-pending-question",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_stop(false));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    pass_hold().await;
    let held = {
        let rec = h.registry.get(SESSION).expect("session registered");
        rec.lock().expect("record lock").turn_end.clone()
    };
    assert!(held.is_some(), "the Stop is held");
    h.hook(
        3,
        &serde_json::json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "AskUserQuestion",
            "tool_input": {"questions": [{
                "question": "Which function should be added to calc.py next?",
                "header": "Next fn",
                "multiSelect": false,
                "options": [{"label": "sub"}, {"label": "div"}, {"label": "pow"}],
            }]},
        }),
    );
    h.set_record(|record| record.turn_end = held);
    h.chunk(question_frame());
    pass_hold().await;
    assert_eq!(h.status(), SessionStatus::AwaitingInput);
    assert!(h.holds_turn_end(), "the held Stop is back");
    let seq = h.status_seq();
    advance(Duration::from_secs(61)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the ceiling ended the question"
    );
    assert!(
        pending_input(&h).is_some(),
        "the question is no longer pending"
    );
    assert!(!h.holds_turn_end(), "the ceiling kept the held turn end");
    assert_eq!(h.status_seq(), seq, "the ceiling wrote a status");
    for _ in 0..20 {
        h.chunk(question_frame());
        advance(ms(50)).await;
    }
    assert_eq!(h.status(), SessionStatus::AwaitingInput);
    assert_eq!(h.status_seq(), seq, "a later frame wrote a status");
}

/// A wait the screen raised (the raise disarms the dialog edge), ended by
/// a main hook that is not spared while the card stays on screen: the
/// move re-arms the edge, so the next settled reading raises it again.
#[tokio::test(start_paused = true)]
async fn a_screen_raised_wait_ended_by_a_hook_raises_again() {
    let mut h = start_record(
        "screen-raised-hook-ended",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(question_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the screen did not raise the question"
    );
    assert_eq!(h.attentions(), 1);
    h.hook(2, &serde_json::json!({"hook_event_name": "PostToolUse"}));
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the hook ended the wait"
    );
    pass_hold().await;
    h.chunk(question_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the card still on screen did not raise the question again"
    );
    assert_eq!(h.attentions(), 1, "one Attention for the second raise");
}

/// A hook that ends a question's wait while its card stays on screen
/// (not a chat answer) leaves the dialog edge armed: the next settled
/// reading of the card raises `AwaitingInput` again.
#[tokio::test(start_paused = true)]
async fn a_hook_ended_wait_lets_the_screen_raise_the_question_again() {
    let mut h = start_record(
        "hook-ended-wait",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    h.chunk(question_frame());
    pass_hold().await;
    h.hook(2, &main_tool());
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the hook ended the wait"
    );
    pass_hold().await;
    h.chunk(question_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the card still on screen did not raise the question again"
    );
    assert_eq!(h.attentions(), 1, "one Attention for the raised question");
}

#[tokio::test(start_paused = true)]
async fn subagent_stamps_do_not_delay_the_landing() {
    let h = start_record(
        "subagent-stamps",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_stop(false));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    settle().await;
    for time in 3..12 {
        h.hook(time, &subagent_tool());
        advance(ms(100)).await;
    }
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "subagent stamps starved the window"
    );
}

/// A prompt answered by key, with subagents firing hooks all along: the
/// idle box ends it as if they were quiet.
#[tokio::test(start_paused = true)]
async fn subagent_stamps_do_not_delay_an_answered_prompt_ending() {
    let mut h = start_record("subagent-stamps-prompt", false, pending_record());
    pass_hold().await;
    h.chunk(question_frame());
    advance(ms(100)).await;
    h.chunk(idle_frame(&[]));
    settle().await;
    for time in 2..32 {
        h.hook(time, &subagent_tool());
        advance(ms(100)).await;
    }
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "subagent stamps held the answered prompt"
    );
    assert!(!has_pending(&h), "the answered prompt stayed pending");
    assert_eq!(h.attentions(), 0, "no new Attention");
}

/// An Esc with no `Stop`, with subagents firing hooks all along: the idle
/// box still ends the turn.
#[tokio::test(start_paused = true)]
async fn subagent_stamps_do_not_starve_working_to_idle_after_esc() {
    let h = start_record(
        "subagent-stamps-esc",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    settle().await;
    for time in 2..52 {
        h.hook(time, &subagent_tool());
        advance(ms(100)).await;
    }
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "subagent stamps starved the turn's end"
    );
}

/// A subagent's permission request.
fn subagent_permission_hook() -> serde_json::Value {
    serde_json::json!({
        "hook_event_name": "PermissionRequest",
        "agent_id": "a0123456789abcdef",
        "tool_name": "Write",
        "tool_input": {"file_path": "notes.txt"},
    })
}

/// A wait the screen raised with no prompt pending, answered by key; a
/// subagent's prompt lands inside the leave window, before its dialog
/// paints. The window's read predates that prompt, so it must not clear
/// it.
#[tokio::test(start_paused = true)]
async fn a_subagent_prompt_on_a_screen_raised_wait_is_not_dropped_by_a_stale_read() {
    let mut h = start_record(
        "subagent-prompt-stale-read",
        false,
        hook_record(SessionStatus::Idle),
    );
    pass_hold().await;
    h.chunk(permission_frame());
    advance(ms(100)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the screen raised it"
    );
    assert!(!has_pending(&h), "no hook named the prompt");
    h.chunk(idle_frame(&[]));
    advance(ms(100)).await;
    h.hook(2, &subagent_permission_hook());
    advance(ms(400)).await;
    h.chunk(permission_frame());
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::AwaitingInput);
    let rec = h.registry.get(SESSION).expect("session registered");
    let pending = rec.lock().expect("record lock").pending_input.clone();
    assert!(
        matches!(pending, Some(protocol::PendingInput::Permission { .. })),
        "the subagent's prompt was dropped: {pending:?}"
    );
    assert_eq!(h.attentions(), 1, "one Attention for the wait");
}

/// A main agent's hook inside a window still refuses its publish; the
/// idle box still on screen after the hold opens a fresh window.
#[tokio::test(start_paused = true)]
async fn a_main_hook_mid_window_still_cancels_the_publish() {
    let h = start_record(
        "main-hook-mid-window",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(ms(2500)).await;
    h.hook(2, &main_tool());
    advance(ms(690)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a window opened before a main hook event still published"
    );
    advance(FOREIGN_WRITE_HOLD + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box after the hold did not demote"
    );
}

#[tokio::test(start_paused = true)]
async fn stop_hooks_running_keep_idle_and_background() {
    let mut record = hook_record(SessionStatus::Idle);
    record.background = true;
    let h = start_record("stop-hooks", false, record);
    pass_hold().await;
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    advance(Duration::from_secs(10)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the Stop hooks' spinner promoted"
    );
    assert!(h.background(), "the Stop hooks' spinner cleared background");
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(50)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "a turn's spinner promotes at once"
    );
    assert!(!h.background(), "the promotion clears background");
}

#[tokio::test(start_paused = true)]
async fn subagent_rows_and_a_working_title_keep_idle() {
    let h = start("subagent-rows", false);
    pass_hold().await;
    h.chunk(subagent_panel_frame());
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "subagent rows read as a turn"
    );
    assert!(h.background(), "running subagent rows set no background");
    let mut titled = "\x1b]0;◐ Fixing tests\x07".as_bytes().to_vec();
    titled.extend(idle_frame(&[]));
    h.chunk(titled);
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a working title over the idle box promoted"
    );
}
