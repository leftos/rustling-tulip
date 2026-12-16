//! A subagent in view: its dialogs, its prompts, and the holds that feed the
//! chat.

use super::support::{
    COLS, Harness, ROWS, SESSION, SUBAGENT_IN_VIEW, advance, another_subagent_in_view,
    background_shell_frame, capture_frame, frame, has_pending, hook_record, idle_frame,
    label_less_notification, main_stamp, main_stop, ms, pass_hold, pending_input, pending_owner,
    pending_record, permission_frame, question_frame, scratch_dirs, settle, start, start_from,
    start_on_a_subagents_dialog_from, start_record, status_in, status_since,
    subagent_pending_record, subagent_permission_request, subagent_view_with_a_question,
};
use crate::pty_state::status::record_status;
use crate::pty_state::{CHECK_DEBOUNCE, CHECK_MAX_WAIT, DIALOG_DRAW_DEADLINE, FOREIGN_WRITE_HOLD};
use crate::screen::Screen;
use crate::screen::rules::rules_for;
use crate::session::{PromptOwner, SessionRegistry};
use protocol::SessionStatus;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

#[tokio::test(start_paused = true)]
async fn a_screen_sets_background_beside_idle_without_hooks() {
    let mut h = start("screen-background", false);
    let since = status_since(&h);
    pass_hold().await;
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the footer's shell set no background");
    assert_eq!(h.attentions(), 0, "background raised Attention");
    assert_eq!(status_since(&h), since, "background moved status_since");
    assert!(!h.hook_driven(), "background made the session hook-driven");
}

#[tokio::test(start_paused = true)]
async fn a_hook_driven_idle_gets_background_from_the_screen_after_a_restart() {
    let h = start_record(
        "hook-background-restart",
        false,
        hook_record(SessionStatus::Idle),
    );
    pass_hold().await;
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the footer's shell set no background");
    let read = record_status(&h.registry, SESSION).expect("session registered");
    assert!(read.hook_driven, "the screen write cleared hook_driven");
    let stamp = h
        .registry
        .get(SESSION)
        .expect("session registered")
        .lock()
        .expect("record lock")
        .last_hook_time;
    assert_eq!(stamp, Some(1), "the screen write moved the stamp");
}

const FINISHED_SUBAGENT_IN_VIEW: &str =
    include_str!("../../screen/fixtures/v2318-agent-view-subagent-finished-main-woken.txt");

#[tokio::test(start_paused = true)]
async fn a_subagent_in_view_keeps_the_main_agents_idle_and_background() {
    // The main agent's Stop listed the running subagent.
    let mut record = hook_record(SessionStatus::Idle);
    record.background = true;
    let h = start_record("agent-view-spinner", false, record);
    pass_hold().await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the subagent's spinner was read as the main agent's turn"
    );
    assert!(
        h.background(),
        "the subagent's view cleared the main Stop's flag"
    );
}

#[tokio::test(start_paused = true)]
async fn a_finished_subagent_in_view_never_ends_the_main_agents_turn() {
    // UserPromptSubmit: the subagent's report woke the main agent.
    let h = start_record(
        "agent-view-finished",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(capture_frame(FINISHED_SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the subagent's idle box ended the main agent's turn"
    );
}

/// Either agent's dialog needs the user: a question drawn in a subagent's
/// view still raises the session to `AwaitingInput`.
#[tokio::test(start_paused = true)]
async fn a_dialog_in_a_subagents_view_still_awaits_input() {
    let h = start_from("agent-view-dialog", false, SessionStatus::Working);
    pass_hold().await;
    h.chunk(subagent_view_with_a_question());
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a dialog in a subagent's view left the session working"
    );
}

/// A session asking for the owner, with `SUBAGENT_IN_VIEW`'s dialog read
/// once the watcher's first hold has passed.
async fn start_on_a_subagents_dialog(tag: &str) -> Harness {
    start_on_a_subagents_dialog_from(tag, pending_record()).await
}

/// Whether the record marks its prompt as a subagent's.
fn pending_from_subagent(h: &Harness) -> bool {
    let rec = h.registry.get(SESSION).expect("session registered");
    rec.lock().expect("record lock").pending_owner == PromptOwner::Subagent
}

/// A subagent's hook-raised prompt answered before any settled reading
/// saw its dialog: a settled reading in a subagent's view ends it once
/// its draw deadline has passed, not before.
#[tokio::test(start_paused = true)]
async fn a_subagent_raised_prompt_with_no_dialog_read_ends_at_the_draw_deadline() {
    let h = start_record(
        "agent-view-unseen",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &subagent_permission_request());
    pass_hold().await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the prompt ended before its draw deadline"
    );
    assert!(
        has_pending(&h),
        "the prompt was dropped before its deadline"
    );
    advance(DIALOG_DRAW_DEADLINE).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the answered prompt stayed up"
    );
    assert!(!has_pending(&h), "the answered prompt stayed pending");
    assert!(!pending_from_subagent(&h), "the ended prompt kept its mark");
}

/// Main's prompt behind a subagent's view is out of sight, not answered.
#[tokio::test(start_paused = true)]
async fn a_main_prompt_hidden_by_a_subagent_view_is_kept() {
    let h = start_record("agent-view-main-hidden", false, pending_record());
    pass_hold().await;
    for _ in 0..3 {
        h.chunk(capture_frame(SUBAGENT_IN_VIEW));
        advance(Duration::from_secs(2)).await;
    }
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a subagent's view ended main's prompt"
    );
    assert!(has_pending(&h), "a subagent's view dropped main's prompt");
}

/// A subagent's dialog drawn in front of main's question and answered
/// ends nothing: the question is still main's, and it raises no second
/// Attention when it is read again.
#[tokio::test(start_paused = true)]
async fn an_answered_subagent_dialog_keeps_a_pending_main_question() {
    let mut h = start_on_a_subagents_dialog("agent-view-main-kept").await;
    let asked = pending_input(&h);
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the subagent's answer ended main's question"
    );
    assert_eq!(pending_input(&h), asked, "main's question was dropped");
    h.chunk(question_frame());
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::AwaitingInput);
    assert_eq!(
        h.attentions(),
        0,
        "main's question raised a second Attention"
    );
}

/// A subagent's `PermissionRequest` raises the prompt and its dialog is
/// drawn and replaced inside the debounce, so no settled reading sees it:
/// a settled reading in the subagent's view still ends the prompt, once
/// its draw deadline has passed.
#[tokio::test(start_paused = true)]
async fn a_subagent_dialog_replaced_inside_the_debounce_still_ends_its_prompt() {
    let h = start_record(
        "agent-view-debounced",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(
        2,
        &serde_json::json!({
            "hook_event_name": "PermissionRequest",
            "agent_id": "a0123456789abcdef",
            "tool_name": "Write",
            "tool_input": {"file_path": "notes.txt"},
        }),
    );
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the hook raised no prompt"
    );
    assert!(
        pending_from_subagent(&h),
        "the prompt is not marked as the subagent's"
    );
    settle().await;
    h.chunk(subagent_view_with_a_question());
    advance(CHECK_DEBOUNCE / 2).await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(DIALOG_DRAW_DEADLINE.saturating_sub(CHECK_DEBOUNCE / 2 + ms(50))).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the prompt ended before its draw deadline"
    );
    advance(ms(500)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the answered prompt stayed up"
    );
    assert!(!has_pending(&h), "the answered prompt stayed pending");
}

/// Back in a subagent's view after another's, a settled reading with its
/// dialog gone ends its prompt, with no Attention beyond the prompt's own.
#[tokio::test(start_paused = true)]
async fn returning_to_a_subagents_view_with_its_dialog_gone_ends_its_prompt() {
    let mut h =
        start_on_a_subagents_dialog_from("agent-view-return", subagent_pending_record()).await;
    h.chunk(another_subagent_in_view());
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "another subagent's view ended the prompt"
    );
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the answered prompt stayed up"
    );
    assert!(!has_pending(&h), "the answered prompt stayed pending");
    assert_eq!(h.attentions(), 0, "the watcher raised an Attention");
}

/// A subagent's prompt whose dialog a settled reading saw in main's view
/// is still up when a subagent's view hides it.
#[tokio::test(start_paused = true)]
async fn a_subagent_prompt_whose_dialog_was_read_in_mains_view_is_kept_in_a_subagents_view() {
    let mut h = start_record(
        "agent-view-main-read",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &subagent_permission_request());
    assert!(
        pending_from_subagent(&h),
        "the prompt is not the subagent's"
    );
    pass_hold().await;
    h.chunk(permission_frame());
    advance(Duration::from_secs(2)).await;
    for _ in 0..2 {
        h.chunk(capture_frame(SUBAGENT_IN_VIEW));
        advance(Duration::from_secs(2)).await;
    }
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a subagent's view ended a prompt whose dialog is up"
    );
    assert!(has_pending(&h), "a subagent's view dropped the prompt");
    h.chunk(permission_frame());
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.attentions(), 0, "the dialog raised a second Attention");
}

/// The watcher's own end of a prompt forgets its dialog was read, so a
/// subagent's next prompt answered unseen still ends, at its draw
/// deadline.
#[tokio::test(start_paused = true)]
async fn a_new_subagent_prompt_after_an_answered_one_ends_unseen() {
    let h = start_on_a_subagents_dialog_from("agent-view-next", subagent_pending_record()).await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the answered prompt stayed up"
    );
    h.hook(3, &subagent_permission_request());
    assert_eq!(h.status(), SessionStatus::AwaitingInput, "no new prompt");
    pass_hold().await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the next prompt ended before its draw deadline"
    );
    advance(DIALOG_DRAW_DEADLINE).await;
    assert_eq!(h.status(), SessionStatus::Idle, "the next prompt stayed up");
    assert!(!has_pending(&h), "the next prompt stayed pending");
}

/// No subagent hook ends a subagent's prompt, so the screen does: the
/// reading after its dialog, in the same view, shows it answered.
#[tokio::test(start_paused = true)]
async fn an_answered_subagent_dialog_ends_the_status() {
    let h =
        start_on_a_subagents_dialog_from("agent-view-answered", subagent_pending_record()).await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle, "the answer ended nothing");
    assert!(!has_pending(&h), "the answered prompt stayed pending");
}

/// A subagent's view over main's pending question hides the question
/// without answering it.
#[tokio::test(start_paused = true)]
async fn peeking_at_a_subagent_keeps_mains_question() {
    let h = start_record("agent-view-peek", false, pending_record());
    pass_hold().await;
    h.chunk(question_frame());
    advance(Duration::from_secs(2)).await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "looking at a subagent ended main's question"
    );
    assert!(has_pending(&h), "looking at a subagent dropped the prompt");
}

/// Moving from one subagent's dialog to another subagent's view leaves
/// the dialog up, out of sight.
#[tokio::test(start_paused = true)]
async fn leaving_a_subagents_dialog_for_another_view_does_not_end_it() {
    let h = start_on_a_subagents_dialog_from("agent-view-left", subagent_pending_record()).await;
    for _ in 0..2 {
        h.chunk(another_subagent_in_view());
        advance(Duration::from_secs(2)).await;
    }
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "leaving the subagent's view ended its dialog"
    );
    assert!(has_pending(&h), "leaving the view dropped the prompt");
}

/// A dialog read again in the same view is still up.
#[tokio::test(start_paused = true)]
async fn a_subagent_dialog_still_up_keeps_counting() {
    let h = start_on_a_subagents_dialog("agent-view-still-up").await;
    h.chunk(subagent_view_with_a_question());
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "a dialog still up stopped counting"
    );
    assert!(has_pending(&h), "a dialog still up dropped its prompt");
}

/// A permission dialog in a subagent's view with `footer` under its
/// options: the options block of `v23-amend-open.txt`, then the rule the
/// agent in view rides on.
fn subagent_permission(footer: &str) -> Vec<u8> {
    let capture: Vec<&str> = include_str!("../../screen/fixtures/v23-amend-open.txt")
        .lines()
        .collect();
    let kind = capture
        .iter()
        .position(|row| row.trim() == "Bash command")
        .expect("the capture draws the dialog's kind");
    let label = SUBAGENT_IN_VIEW
        .lines()
        .find(|row| row.trim_matches('─').trim() == "Agent C sleep")
        .expect("the view labels the rule with the agent in view");
    let mut rows = capture[kind - 1..capture.len() - 1].to_vec();
    rows.push(footer);
    rows.push(label);
    frame(&rows)
}

/// The rules' and the plugin's readings of `bytes` on a fresh grid.
fn read_frame(
    bytes: &[u8],
) -> (
    crate::screen::rules::Reading,
    Option<agent_api::ViewReading>,
) {
    let mut screen = Screen::new(COLS, ROWS);
    screen.feed(bytes);
    let agent = agent_registry::default_agent();
    (
        rules_for(&agent).read(&screen),
        crate::screen::dialogs::read_view(&agent, &screen),
    )
}

/// Tab and Down take the hint off a permission dialog's footer, and its
/// row then changes while the dialog stays up: nothing has answered it.
#[tokio::test(start_paused = true)]
async fn a_permission_dialog_without_its_hint_keeps_counting_under_a_subagent() {
    for footer in [" Esc to cancel", " Esc to cancel · ctrl+e to explain"] {
        let hinted = subagent_permission(" Esc to cancel · Tab to amend");
        let unhinted = subagent_permission(footer);
        let (_, view) = read_frame(&unhinted);
        let view = view.expect("the plugin reads the view");
        assert!(view.agent_in_view.is_some(), "{footer}: no agent in view");
        assert!(view.dialog, "{footer}: the view reads no dialog");
        let h = start_record("agent-view-no-hint", false, pending_record());
        pass_hold().await;
        h.chunk(hinted);
        advance(Duration::from_secs(2)).await;
        h.chunk(unhinted);
        advance(Duration::from_secs(2)).await;
        assert_eq!(
            h.status(),
            SessionStatus::AwaitingInput,
            "{footer}: the dialog is still up"
        );
        assert!(has_pending(&h), "{footer}: the prompt must stay pending");
    }
}

/// A main hook event starts a hold, which no screen write
/// passes: a dialog painted around it and answered inside it was still
/// up, so the first reading after the hold ends the status.
#[tokio::test(start_paused = true)]
async fn a_dialog_seen_during_the_hold_still_releases() {
    // Painted once the hold has begun.
    let h = start_record(
        "agent-view-in-hold",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    pass_hold().await;
    h.set_record(main_stamp);
    settle().await;
    h.chunk(subagent_view_with_a_question());
    advance(CHECK_DEBOUNCE + ms(10)).await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle, "painted in the hold");
    assert!(
        !has_pending(&h),
        "painted in the hold: prompt still pending"
    );
    // Painted just before the hold, whose start replaces the debounced
    // check with one that only notes the dialog and feeds the chat.
    let h = start_record(
        "agent-view-before-hold",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    pass_hold().await;
    h.chunk(subagent_view_with_a_question());
    settle().await;
    h.set_record(main_stamp);
    settle().await;
    h.chunk(capture_frame(SUBAGENT_IN_VIEW));
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle, "painted before the hold");
    assert!(!has_pending(&h), "painted before the hold: still pending");
}

/// A dialog already whole and quiet on the grid when a main hook moves
/// the record reaches the chat at the next settle point, inside the hold,
/// while the status stays as the hook left it.
#[tokio::test(start_paused = true)]
async fn a_dialog_drawn_before_a_hook_reaches_the_chat_during_the_hold() {
    let mut h = start_record(
        "chat-hold-drawn",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    let _loader = h.load_chat();
    h.draw_quietly(&permission_frame());
    assert!(!h.chat_shows_prompt(), "no check has read the dialog yet");
    h.set_record(main_stamp);
    settle().await;
    advance(CHECK_DEBOUNCE + ms(10)).await;
    assert!(h.chat_shows_prompt(), "the chat waited out the hold");
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the screen wrote a status"
    );
    assert!(!has_pending(&h), "the screen raised a prompt");
    assert_eq!(h.attentions(), 0, "the screen raised Attention in the hold");
}

/// A dialog whose tool marker blinks every frame never lets the output
/// settle: the burst's max-wait check inside the hold still feeds it to
/// the chat, long before the hold ends.
#[tokio::test(start_paused = true)]
async fn a_blinking_dialog_reaches_the_chat_during_the_hold() {
    let h = start_record(
        "chat-hold-blinking",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    let _loader = h.load_chat();
    h.chunk(permission_frame());
    settle().await;
    h.set_record(main_stamp);
    settle().await;
    let mut since_hook = Duration::ZERO;
    while since_hook < CHECK_MAX_WAIT + CHECK_DEBOUNCE {
        advance(ms(30)).await;
        since_hook += ms(30);
        h.chunk(permission_frame());
    }
    settle().await;
    assert!(
        h.chat_shows_prompt(),
        "the blinking dialog waited out the hold"
    );
    assert!(
        since_hook < FOREIGN_WRITE_HOLD / 2,
        "the hold had long ended"
    );
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the screen wrote a status"
    );
    assert!(!has_pending(&h), "the screen raised a prompt");
}

/// A resize's hold feeds the chat nothing: the frame under the new size
/// may be reflowed, so the chat keeps the old screen until the hold ends.
#[tokio::test(start_paused = true)]
async fn a_resize_hold_feeds_the_chat_nothing() {
    let h = start_record(
        "chat-hold-resize",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    let _loader = h.load_chat();
    h.chunk(permission_frame());
    advance(CHECK_DEBOUNCE + ms(10)).await;
    assert!(h.chat_shows_prompt(), "the dialog never reached the chat");
    crate::sync::lock(&h.screen).resize(160, ROWS);
    h.chunk(idle_frame(&[]));
    // The check at 40 ms finds the new size and holds until 740 ms.
    advance(ms(100)).await;
    h.chunk(idle_frame(&[]));
    advance(ms(200)).await;
    assert!(
        h.chat_shows_prompt(),
        "the chat was fed in the resize's hold"
    );
    advance(FOREIGN_WRITE_HOLD).await;
    assert!(
        !h.chat_shows_prompt(),
        "the hold's end check fed the chat nothing"
    );
}

/// The watcher's starting hold (a reattached session's replay) feeds the
/// chat nothing until it ends.
#[tokio::test(start_paused = true)]
async fn the_starting_hold_feeds_the_chat_nothing() {
    let h = start_record(
        "chat-hold-start",
        false,
        hook_record(SessionStatus::Working),
    );
    settle().await;
    let _loader = h.load_chat();
    h.chunk(permission_frame());
    advance(CHECK_DEBOUNCE + ms(10)).await;
    assert!(
        !h.chat_shows_prompt(),
        "the chat was fed in the starting hold"
    );
    pass_hold().await;
    assert!(
        h.chat_shows_prompt(),
        "the hold's end check fed the chat nothing"
    );
}

/// A dialog drawn in two chunks during a hold reaches the chat once the
/// second chunk's output settles, still inside the hold.
#[tokio::test(start_paused = true)]
async fn output_during_a_hold_reaches_the_chat_once_it_settles() {
    let h = start_record(
        "chat-hold-output",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    let _loader = h.load_chat();
    h.set_record(main_stamp);
    settle().await;
    let bytes = permission_frame();
    let mid = bytes.len() / 2;
    let cut = bytes[mid..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(mid, |at| mid + at + 1);
    h.chunk(bytes[..cut].to_vec());
    advance(CHECK_DEBOUNCE / 2).await;
    h.chunk(bytes[cut..].to_vec());
    // No check runs between the chunks: the second one moved the check
    // on to its own settle point.
    advance(CHECK_DEBOUNCE + CHECK_DEBOUNCE / 2).await;
    assert!(
        h.chat_shows_prompt(),
        "the settled dialog never reached the chat"
    );
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the screen wrote a status"
    );
}

/// The chat fed during a hold writes no status: an idle box drawn over
/// the dialog demotes `AwaitingInput` only once the hold has ended.
#[tokio::test(start_paused = true)]
async fn a_hold_still_holds_status_writes_while_the_chat_is_fed() {
    let h = start_record(
        "chat-hold-status",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    pass_hold().await;
    let _loader = h.load_chat();
    h.chunk(permission_frame());
    advance(CHECK_DEBOUNCE + ms(10)).await;
    assert!(h.chat_shows_prompt(), "the dialog never reached the chat");
    h.set_record(main_stamp);
    settle().await;
    h.chunk(idle_frame(&[]));
    advance(CHECK_DEBOUNCE + ms(10)).await;
    assert!(
        !h.chat_shows_prompt(),
        "the idle box never reached the chat"
    );
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "written in the hold"
    );
    advance(FOREIGN_WRITE_HOLD.saturating_sub(CHECK_DEBOUNCE + ms(20))).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "written in the hold"
    );
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the hold's end check never ran"
    );
}

/// A hook landing between a reading and its clear refuses the clear, and
/// the next reading in that view tries it again.
#[tokio::test]
async fn a_refused_clear_is_tried_again_on_the_next_reading() {
    let registry = SessionRegistry::new(scratch_dirs("agent-view-refused"));
    registry.insert(hook_record(SessionStatus::AwaitingInput));
    let (reading, view) = read_frame(&capture_frame(SUBAGENT_IN_VIEW));
    let agent = agent_registry::default_agent();
    let chat = crate::chat_mirror::ChatMirror::new(
        Arc::clone(&registry),
        crate::live_lines::LiveLines::default(),
        Arc::new(tokio::sync::watch::channel(0usize).0),
    )
    .tap(SESSION, &agent);
    let sight = crate::pty_state::Sight {
        screen: Arc::new(Mutex::new(Screen::new(COLS, ROWS))),
        rules: rules_for(&agent),
        chat,
    };
    let (attention, _attention_rx) = mpsc::unbounded_channel();
    let mut watch = crate::pty_state::screen_watch::ScreenWatch::new(
        &registry,
        SESSION.to_string(),
        sight,
        attention,
    );
    watch.subagent_dialog = view.as_ref().and_then(|view| view.agent_in_view.clone());
    assert!(watch.subagent_dialog.is_some(), "the view names its agent");

    let stale = record_status(&registry, SESSION).expect("session registered");
    registry.update(SESSION, main_stamp);
    watch.follow_subagent_dialog(stale, &reading, view.as_ref(), true);
    assert_eq!(
        status_in(&registry),
        SessionStatus::AwaitingInput,
        "a clear must be refused over a record moved since the read"
    );

    let fresh = record_status(&registry, SESSION).expect("session registered");
    watch.follow_subagent_dialog(fresh, &reading, view.as_ref(), true);
    assert_eq!(
        status_in(&registry),
        SessionStatus::Idle,
        "the next reading must try the refused clear again"
    );
}

/// Back in main's view the screen writes again: an idle box leaves
/// `AwaitingInput` after its window, as it does with no subagent involved.
#[tokio::test(start_paused = true)]
async fn returning_to_main_follows_the_main_rules() {
    let h = start_on_a_subagents_dialog("agent-view-return").await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "main's idle box did not end the status"
    );
    assert!(!has_pending(&h), "main's idle box kept the prompt pending");
}

/// The order measured with a background subagent: main's `Stop`, the
/// subagent's `PermissionRequest` 2.5 s later over the idle box, its
/// dialog drawn 3 s after that, the label-less notification 6 s after the
/// draw, then the answer. The prompt stays up until it is answered, its
/// owner stays the subagent, and the watcher raises no Attention of its
/// own (the hook's is the hook route's).
#[tokio::test(start_paused = true)]
async fn the_measured_background_subagent_order_raises_one_attention_and_keeps_its_prompt() {
    let mut h = start_record("measured-order", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.hook(2, &main_stop(false));
    h.chunk(idle_frame(&[]));
    advance(ms(2500)).await;
    assert_eq!(h.status(), SessionStatus::Idle, "main's turn did not end");
    h.hook(3, &subagent_permission_request());
    advance(ms(1600)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the idle box before the draw ended the prompt"
    );
    assert!(has_pending(&h), "the prompt was dropped before its draw");
    advance(ms(1400)).await;
    h.chunk(permission_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(h.status(), SessionStatus::AwaitingInput);
    advance(Duration::from_secs(5)).await;
    h.hook(4, &label_less_notification());
    settle().await;
    assert_eq!(
        pending_owner(&h),
        PromptOwner::Subagent,
        "the notification relabelled the prompt"
    );
    assert!(
        matches!(
            pending_input(&h),
            Some(protocol::PendingInput::Permission { .. })
        ),
        "the notification replaced the prompt: {:?}",
        pending_input(&h)
    );
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle, "the answer ended nothing");
    assert!(!has_pending(&h), "the answered prompt stayed pending");
    h.hook(
        5,
        &serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": "go on"}),
    );
    assert_eq!(h.status(), SessionStatus::Working);
    assert_eq!(h.attentions(), 0, "the watcher raised a second Attention");
}
