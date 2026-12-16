//! Prompts whose dialog has not drawn, or has drawn by half.

use super::support::{
    Harness, SESSION, SPINNER_ROW, SUBAGENT_IN_VIEW, advance, another_subagent_in_view,
    another_subagent_view_with_a_question, capture_frame, has_pending, hook_record, idle_frame,
    label_less_notification, main_permission_request, main_stop, ms, pass_hold, pending_owner,
    pending_record, permission_frame, question_frame, settle, start_on_a_subagents_dialog_from,
    start_record, subagent_pending_record, subagent_permission_request,
    subagent_view_with_a_question, transcript_overlay_frame,
};
use crate::pty_state::{CHECK_DEBOUNCE, CHECK_MAX_WAIT, DIALOG_DRAW_DEADLINE, FOREIGN_WRITE_HOLD};
use crate::session::PromptOwner;
use protocol::SessionStatus;
use std::time::Duration;

#[tokio::test(start_paused = true)]
async fn a_subagent_prompt_holds_on_the_idle_box_until_its_dialog_draws() {
    let mut h = start_record("undrawn-idle-box", false, hook_record(SessionStatus::Idle));
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    h.hook(2, &subagent_permission_request());
    advance(ms(2500)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the idle box before the draw ended the prompt"
    );
    assert!(has_pending(&h), "the prompt was dropped before its draw");
    h.chunk(permission_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(h.status(), SessionStatus::AwaitingInput);
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box after the draw did not end the prompt"
    );
    assert!(!has_pending(&h), "the answered prompt stayed pending");
    assert_eq!(h.attentions(), 0, "the drawn dialog raised an Attention");
}

#[tokio::test(start_paused = true)]
async fn a_subagent_prompt_holds_in_its_view_until_its_dialog_draws() {
    let mut h = start_record(
        "undrawn-own-view",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(1)).await;
    h.hook(2, &subagent_permission_request());
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the view before the draw ended the prompt"
    );
    h.chunk(subagent_view_with_a_question());
    advance(Duration::from_secs(1)).await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the answered dialog did not end the prompt"
    );
    assert!(!has_pending(&h), "the answered prompt stayed pending");
    assert_eq!(h.attentions(), 0, "the drawn dialog raised an Attention");
}

#[tokio::test(start_paused = true)]
async fn an_undrawn_prompt_ends_at_the_draw_deadline() {
    let h = start_record("undrawn-deadline", false, hook_record(SessionStatus::Idle));
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    h.hook(2, &main_permission_request());
    advance(DIALOG_DRAW_DEADLINE.saturating_sub(ms(50))).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the prompt ended before its draw deadline"
    );
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box past the deadline did not end the prompt"
    );
    assert!(!has_pending(&h), "the ended prompt stayed pending");
}

#[tokio::test(start_paused = true)]
async fn an_undrawn_subagent_prompt_ends_in_a_subagents_view_at_the_draw_deadline() {
    let h = start_record(
        "undrawn-view-deadline",
        false,
        hook_record(SessionStatus::Idle),
    );
    pass_hold().await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(1)).await;
    h.hook(2, &subagent_permission_request());
    advance(DIALOG_DRAW_DEADLINE.saturating_sub(ms(50))).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the prompt ended before its draw deadline"
    );
    advance(ms(500)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the view past the deadline did not end the prompt"
    );
    assert!(!has_pending(&h), "the ended prompt stayed pending");
}

/// Chunk `frame` faster than the debounce for longer than the max wait,
/// so a check reads it before the output settles: a half-drawn reading.
async fn half_drawn(h: &Harness, frame: impl Fn() -> Vec<u8>) {
    let mut since = Duration::ZERO;
    while since < CHECK_MAX_WAIT + CHECK_DEBOUNCE {
        h.chunk(frame());
        advance(ms(30)).await;
        since += ms(30);
    }
}

/// A half-drawn dialog in a subagent's view counts for nothing: the
/// settled view without it holds the hook-raised prompt to its deadline.
#[tokio::test(start_paused = true)]
async fn a_half_drawn_dialog_in_a_subagents_view_keeps_the_prompt_to_its_deadline() {
    let h = start_record(
        "half-drawn-subagent-view",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &subagent_permission_request());
    pass_hold().await;
    half_drawn(&h, subagent_view_with_a_question).await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a half-drawn dialog lifted the draw guard"
    );
    advance(DIALOG_DRAW_DEADLINE).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the view past the deadline did not end the prompt"
    );
    assert!(!has_pending(&h), "the ended prompt stayed pending");
}

/// The same in main's view: a half-drawn dialog leaves the guard up, and
/// the settled idle box ends the prompt only at its deadline.
#[tokio::test(start_paused = true)]
async fn a_half_drawn_dialog_in_mains_view_keeps_the_prompt_to_its_deadline() {
    let h = start_record(
        "half-drawn-main-view",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_permission_request());
    pass_hold().await;
    half_drawn(&h, permission_frame).await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a half-drawn dialog lifted the draw guard"
    );
    advance(DIALOG_DRAW_DEADLINE).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box past the deadline did not end the prompt"
    );
    assert!(!has_pending(&h), "the ended prompt stayed pending");
}

/// A prompt of unknown owner with no hook raise does not end on a
/// subagent's view after only a half-drawn dialog there.
#[tokio::test(start_paused = true)]
async fn an_unknown_owners_prompt_outlives_a_half_drawn_dialog_in_a_subagents_view() {
    let mut record = pending_record();
    record.pending_owner = PromptOwner::Unknown;
    let h = start_record("half-drawn-unknown-owner", false, record);
    pass_hold().await;
    half_drawn(&h, subagent_view_with_a_question).await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a half-drawn dialog counted as read"
    );
    assert!(has_pending(&h), "the prompt was dropped");
}

/// A subagent's prompt whose dialog was read in its view, answered from
/// the chat; the agent repaints the view without it, and a second
/// subagent's prompt lands inside that hold, so no reading came between.
/// Returns once the second prompt's own hold has passed.
async fn answer_then_raise_another_inside_the_hold(tag: &str) -> Harness {
    let h = start_on_a_subagents_dialog_from(tag, subagent_pending_record()).await;
    h.registry
        .clear_answered_prompt_if(SESSION, "test", |_| true);
    settle().await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the chat answer ended nothing"
    );
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(ms(300)).await;
    h.hook(3, &subagent_permission_request());
    pass_hold().await;
    h
}

#[tokio::test(start_paused = true)]
async fn a_new_prompt_raised_inside_the_hold_forgets_the_last_dialog_read() {
    let h = answer_then_raise_another_inside_the_hold("new-prompt-forgets").await;
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the last prompt's dialog read ended the new one"
    );
    h.chunk(another_subagent_view_with_a_question());
    advance(Duration::from_secs(1)).await;
    h.chunk(another_subagent_in_view());
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the new prompt's answered dialog did not end it"
    );
    assert!(!has_pending(&h), "the answered prompt stayed pending");
}

#[tokio::test(start_paused = true)]
async fn a_new_subagent_prompt_answered_unread_ends_at_its_deadline() {
    let h = answer_then_raise_another_inside_the_hold("new-prompt-unread").await;
    advance(DIALOG_DRAW_DEADLINE.saturating_sub(FOREIGN_WRITE_HOLD + ms(50))).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the new prompt ended before its draw deadline"
    );
    advance(ms(500)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the new prompt outlived its draw deadline"
    );
    assert!(!has_pending(&h), "the ended prompt stayed pending");
}

#[tokio::test(start_paused = true)]
async fn a_dialog_noted_during_the_hooks_hold_counts_for_the_new_prompt() {
    let h = start_record("noted-in-hold", false, hook_record(SessionStatus::Idle));
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    h.hook(2, &subagent_permission_request());
    advance(ms(100)).await;
    h.chunk(permission_frame());
    advance(ms(150)).await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a dialog seen in the hook's hold did not count as drawn"
    );
    assert!(!has_pending(&h), "the answered prompt stayed pending");
}

#[tokio::test(start_paused = true)]
async fn a_permission_request_over_its_questions_pre_tool_use_keeps_the_dialog_read() {
    let h = start_record(
        "question-then-permission",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(
        2,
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
    h.chunk(question_frame());
    pass_hold().await;
    h.chunk(transcript_overlay_frame());
    advance(ms(200)).await;
    h.hook(
        3,
        &serde_json::json!({
            "hook_event_name": "PermissionRequest",
            "tool_name": "AskUserQuestion",
            "tool_input": {"questions": []},
        }),
    );
    advance(ms(100)).await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the question's PermissionRequest forgot its dialog was read"
    );
}

#[tokio::test(start_paused = true)]
async fn a_main_prompt_with_a_late_dialog_holds_through_the_spinner() {
    let mut h = start_record(
        "late-dialog-spinner",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(1)).await;
    h.hook(2, &main_permission_request());
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the spinner before the draw ended the prompt"
    );
    assert!(has_pending(&h), "the prompt was dropped before its draw");
    h.chunk(permission_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(h.status(), SessionStatus::AwaitingInput);
    assert_eq!(h.attentions(), 0, "the late dialog raised an Attention");
    h.hook(
        3,
        &serde_json::json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"}),
    );
    assert_eq!(h.status(), SessionStatus::Working);
    assert!(
        !has_pending(&h),
        "the tool's own PostToolUse kept the prompt"
    );
}

#[tokio::test(start_paused = true)]
async fn a_notification_filled_prompt_ends_in_the_view_its_dialog_was_read() {
    let mut h = start_record(
        "notification-filled-read",
        false,
        hook_record(SessionStatus::Idle),
    );
    pass_hold().await;
    h.chunk(subagent_view_with_a_question());
    advance(Duration::from_secs(1)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the screen raised no wait"
    );
    assert_eq!(h.attentions(), 1, "the screen's wait raised no Attention");
    h.hook(2, &label_less_notification());
    assert_eq!(pending_owner(&h), PromptOwner::Unknown);
    advance(Duration::from_secs(1)).await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the answered dialog did not end the filled prompt"
    );
    assert!(!has_pending(&h), "the answered prompt stayed pending");
}

#[tokio::test(start_paused = true)]
async fn a_notification_filled_prompt_is_kept_in_a_subagents_view_with_no_dialog_read() {
    let h = start_record(
        "notification-filled-unread",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    pass_hold().await;
    h.hook(2, &label_less_notification());
    pass_hold().await;
    for _ in 0..2 {
        h.chunk(capture_frame(SUBAGENT_IN_VIEW));
        advance(Duration::from_secs(2)).await;
    }
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a subagent's view ended a prompt no dialog was read for"
    );
    assert!(has_pending(&h), "a subagent's view dropped the prompt");
    assert_eq!(pending_owner(&h), PromptOwner::Unknown);
}

/// A held `Stop` lands on its first settled frame even with another
/// agent's conversation in view, through the turn end's `no_evidence`
/// path.
#[tokio::test(start_paused = true)]
async fn a_held_stop_lands_while_a_subagent_is_in_view() {
    let h = start_record(
        "agent-view-held-stop",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    h.hook(2, &main_stop(false));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the held Stop was dropped while a subagent was in view"
    );
    assert!(!h.holds_turn_end(), "the held turn end was not landed");
}
