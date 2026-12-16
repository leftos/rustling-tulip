//! Held stops, the turn-end ceiling, and which turns count as finished.

use super::support::{
    Harness, INTERRUPT_ROW, SESSION, SPINNER_ROW, STOP_HOOKS_ROW, WORKING_TITLE, advance,
    background_shell_frame, box_frame, frame, has_pending, hook_record, idle_frame, main_stop,
    main_tool, ms, pass_hold, permission_frame, rule, scratch_dirs, settle, start, start_record,
    subagent_permission_request, transcript_overlay_frame, under_title, updates,
};
use crate::pty_state::screen_write::hand_shell_back;
use crate::pty_state::status::record_status;
use crate::pty_state::{
    CONFIRM_SPACING, DIALOG_DRAW_DEADLINE, FOREIGN_WRITE_HOLD, IDLE_WITHOUT_STOP,
};
use crate::session::SessionRegistry;
use protocol::SessionStatus;
use std::time::Duration;
use tokio::sync::broadcast;

#[tokio::test(start_paused = true)]
async fn a_blocked_stop_never_leaves_working() {
    let h = start_record("blocked-stop", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    let seq = h.status_seq();
    h.hook(2, &main_stop(false));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    pass_hold().await;
    for tick in 0..3 {
        let row = format!("✢ Simmering… (running Stop hooks… {tick}/2 · 5s · ↓ 621 tokens)");
        h.chunk(idle_frame(&[row.as_str()]));
        advance(ms(300)).await;
        assert_eq!(h.status(), SessionStatus::Working, "hooks row {tick}");
        assert!(h.holds_turn_end(), "the hooks row resolves nothing");
    }
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Working);
    let tool = serde_json::json!({"hook_event_name": "PostToolUse", "tool_name": "Read"});
    h.hook(3, &tool);
    settle().await;
    assert!(!h.holds_turn_end(), "the next main tool event drops it");
    assert_eq!(h.status(), SessionStatus::Working);
    assert_eq!(h.status_seq(), seq, "a status was written");
}

#[tokio::test(start_paused = true)]
async fn a_spinner_between_the_hooks_row_and_the_idle_box_keeps_the_held_background() {
    let h = start_record(
        "spinner-between",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_stop(true));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(1)).await;
    assert!(h.holds_turn_end(), "a spinner resolves nothing");
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the held flag lands");
}

#[tokio::test(start_paused = true)]
async fn the_ceiling_waits_for_a_settled_frame() {
    let h = start_record(
        "ceiling-settled",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    let seq = h.status_seq();
    h.hook(2, &main_stop(false));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    advance(ms(59_900)).await;
    // Chunks closer than the debounce, on past the ceiling and past
    // `CHECK_MAX_WAIT` beyond it, so checks run on unsettled frames.
    for chunk in 0..12 {
        h.chunk(frame(&["half a frame"]));
        advance(ms(30)).await;
        assert!(h.holds_turn_end(), "chunk {chunk}: read an unsettled frame");
    }
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(100)).await;
    assert!(h.holds_turn_end(), "the settled frame decides");
    assert_eq!(h.status(), SessionStatus::Working);
    assert_eq!(h.status_seq(), seq, "a status was written");
}

#[tokio::test(start_paused = true)]
async fn a_working_title_is_not_no_evidence() {
    let h = start_record("working-title", false, hook_record(SessionStatus::Working));
    let mut titled = "\x1b]0;◐ Fixing tests\x07".as_bytes().to_vec();
    titled.extend(frame(&["something no rule reads"]));
    h.chunk(titled);
    pass_hold().await;
    h.hook(2, &main_stop(false));
    pass_hold().await;
    advance(Duration::from_secs(1)).await;
    assert_eq!(h.status(), SessionStatus::Working);
    assert!(h.holds_turn_end(), "the title says the turn runs");
    advance(Duration::from_secs(60)).await;
    assert_eq!(h.status(), SessionStatus::Working, "the ceiling landed it");
    assert!(!h.holds_turn_end(), "the ceiling drops it");
}

/// A held `Stop` the ceiling dropped over a working title and a body no
/// rule reads, with the session left `Working`.
async fn drop_a_stop_under_a_working_title(tag: &str) -> Harness {
    let h = start_record(tag, false, hook_record(SessionStatus::Working));
    h.chunk(under_title(
        WORKING_TITLE,
        frame(&["something no rule reads"]),
    ));
    pass_hold().await;
    h.hook(2, &main_stop(false));
    pass_hold().await;
    advance(Duration::from_secs(61)).await;
    assert_eq!(h.status(), SessionStatus::Working, "the ceiling landed it");
    assert!(!h.holds_turn_end(), "the ceiling drops it");
    h
}

/// The `Stop` came: once the ceiling dropped it, the working title no
/// longer holds the idle box, which ends the turn in the window of a turn
/// with no `Stop`.
#[tokio::test(start_paused = true)]
async fn an_idle_box_after_a_dropped_stop_lands_idle_under_a_working_title() {
    let h = drop_a_stop_under_a_working_title("dropped-stop-idle").await;
    h.chunk(under_title(WORKING_TITLE, idle_frame(&[])));
    advance(FOREIGN_WRITE_HOLD + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the working title held a turn whose Stop the ceiling dropped"
    );
}

/// A real spinner row that repaints past the ceiling under a working
/// title keeps the held `Stop` and writes nothing: only the title alone
/// drops it.
#[tokio::test(start_paused = true)]
async fn a_repainting_spinner_under_a_working_title_keeps_the_held_stop() {
    let h = start_record(
        "spinner-title-held-stop",
        false,
        hook_record(SessionStatus::Working),
    );
    h.chunk(under_title(WORKING_TITLE, idle_frame(&[SPINNER_ROW])));
    pass_hold().await;
    h.hook(2, &main_stop(false));
    let seq = h.status_seq();
    for _ in 0..65 {
        h.chunk(under_title(WORKING_TITLE, idle_frame(&[SPINNER_ROW])));
        advance(Duration::from_secs(1)).await;
    }
    assert!(
        h.holds_turn_end(),
        "a repainting spinner dropped the held Stop"
    );
    assert_eq!(h.status(), SessionStatus::Working);
    assert_eq!(h.status_seq(), seq, "a status was written");
}

/// A main hook after the drop is a turn that runs on: the working title
/// holds its idle box again.
#[tokio::test(start_paused = true)]
async fn a_main_hook_after_a_dropped_stop_restores_the_title_hold() {
    let h = drop_a_stop_under_a_working_title("dropped-stop-hook").await;
    h.hook(
        3,
        &serde_json::json!({"hook_event_name": "PostToolUse", "tool_name": "Read"}),
    );
    pass_hold().await;
    h.chunk(under_title(WORKING_TITLE, idle_frame(&[])));
    advance(FOREIGN_WRITE_HOLD + IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the dropped Stop outlived a main hook"
    );
}

#[tokio::test(start_paused = true)]
async fn a_title_that_stops_working_lands_no_evidence() {
    let h = start_record("title-stops", false, hook_record(SessionStatus::Working));
    let mut titled = "\x1b]0;◐ Fixing tests\x07".as_bytes().to_vec();
    titled.extend(frame(&["something no rule reads"]));
    h.chunk(titled);
    pass_hold().await;
    h.hook(2, &main_stop(true));
    pass_hold().await;
    assert!(h.holds_turn_end(), "the title says the turn runs");
    let mut titled = "\x1b]0;✳ Fixing tests\x07".as_bytes().to_vec();
    titled.extend(frame(&["something no rule reads"]));
    h.chunk(titled);
    advance(ms(100)).await;
    assert_eq!(h.status(), SessionStatus::Idle, "waited for the ceiling");
    assert!(h.background(), "the held flag lands");
    assert!(!h.holds_turn_end());
}

#[tokio::test(start_paused = true)]
async fn an_overlay_at_the_ceiling_writes_no_idle() {
    let h = start_record(
        "ceiling-overlay",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    let seq = h.status_seq();
    h.hook(2, &main_stop(true));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    pass_hold().await;
    h.chunk(transcript_overlay_frame());
    advance(Duration::from_secs(61)).await;
    assert_eq!(h.status(), SessionStatus::Working);
    assert_eq!(h.status_seq(), seq, "a status was written");
    assert!(h.holds_turn_end(), "the overlay keeps it");
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the frame after the overlay lands it"
    );
    assert!(!h.holds_turn_end());
}

#[tokio::test(start_paused = true)]
async fn an_overlay_at_the_ceiling_keeps_the_held_flag_for_its_idle() {
    let h = start_record(
        "ceiling-overlay-flag",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_stop(true));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    pass_hold().await;
    h.chunk(transcript_overlay_frame());
    advance(Duration::from_secs(61)).await;
    assert_eq!(h.status(), SessionStatus::Working);
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(5)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the Stop reported running work");
}

/// A frame no state rule reads, with a background shell on its footer.
fn unread_frame_with_a_shell() -> Vec<u8> {
    let rule = rule();
    frame(&[
        "something no rule reads",
        rule.as_str(),
        "  ⏵⏵ bypass permissions on · 1 shell · ← for agents · ↓ to manage",
    ])
}

#[tokio::test(start_paused = true)]
async fn a_no_evidence_landing_keeps_the_footers_background_flag() {
    let h = start_record(
        "no-evidence-footer",
        false,
        hook_record(SessionStatus::Working),
    );
    h.chunk(unread_frame_with_a_shell());
    pass_hold().await;
    h.hook(2, &main_stop(false));
    settle().await;
    advance(ms(800)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the footer shows a shell");
}

#[tokio::test(start_paused = true)]
async fn a_ceiling_landing_keeps_the_footers_background_flag() {
    let h = start_record("ceiling-footer", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.hook(2, &main_stop(false));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    pass_hold().await;
    h.chunk(unread_frame_with_a_shell());
    advance(Duration::from_secs(61)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the footer shows a shell");
}

#[tokio::test(start_paused = true)]
async fn a_held_turn_end_under_an_overlay_still_hands_a_shell_back() {
    let h = start_record(
        "ceiling-overlay-hand-back",
        true,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_stop(true));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    pass_hold().await;
    h.chunk(transcript_overlay_frame());
    advance(Duration::from_secs(61)).await;
    assert!(h.holds_turn_end(), "the overlay keeps it");
    assert!(h.hook_driven());
    let mut with_prompt = transcript_overlay_frame();
    with_prompt.extend_from_slice("\r\nPS C:\\Users\\me> ".as_bytes());
    h.chunk(with_prompt);
    advance(Duration::from_secs(2)).await;
    assert!(!h.hook_driven(), "the agent's end hands the shell back");
}

#[tokio::test(start_paused = true)]
async fn a_kept_spinner_hold_still_hands_a_shell_back() {
    let h = start_record(
        "ceiling-spinner-hand-back",
        true,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_stop(true));
    for _ in 0..65 {
        h.chunk(idle_frame(&[SPINNER_ROW]));
        advance(Duration::from_secs(1)).await;
    }
    assert!(h.holds_turn_end(), "the repainting spinner keeps it");
    assert!(h.hook_driven());
    let mut with_prompt = idle_frame(&[SPINNER_ROW]);
    with_prompt.extend_from_slice("\r\nPS C:\\Users\\me> ".as_bytes());
    h.chunk(with_prompt);
    advance(Duration::from_secs(2)).await;
    assert!(!h.hook_driven(), "the agent's end hands the shell back");
}

#[tokio::test(start_paused = true)]
async fn an_interrupt_row_ends_a_hook_driven_turn_without_the_long_window() {
    let h = start_record(
        "interrupt-short-window",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[INTERRUPT_ROW]));
    advance(ms(850)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
}

#[tokio::test(start_paused = true)]
async fn a_bare_task_subject_row_does_not_end_a_hook_driven_turn() {
    for (tag, row) in [
        ("bare-subject", "✽ Build the thing and check it by hand…"),
        (
            "bare-phase",
            "✽ Build unsigned installer and ask owner for iPhone hand check (RT-369)… · responding",
        ),
    ] {
        let h = start_record(tag, false, hook_record(SessionStatus::Working));
        pass_hold().await;
        h.chunk(idle_frame(&["❯ go", "", row]));
        advance(ms(1100)).await;
        assert_eq!(
            h.status(),
            SessionStatus::Working,
            "{row}: the row ended the turn a second in"
        );
    }
}

/// A lost `Stop` cannot leave a session stuck: an idle box that holds
/// through the window still ends the turn.
#[tokio::test(start_paused = true)]
async fn a_bare_idle_box_still_ends_a_hook_driven_turn_with_no_stop() {
    let h = start_record("lost-stop", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(5)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
}

#[tokio::test(start_paused = true)]
async fn a_compact_over_a_background_shell_never_reads_idle_without_the_flag() {
    let mut record = hook_record(SessionStatus::Idle);
    record.background = true;
    let h = start_record("compact-shell", false, record);
    let mut events = h.registry.subscribe();
    pass_hold().await;
    h.chunk(box_frame(
        &["✶ Compacting conversation… (2s)"],
        &["  ⏵⏵ bypass permissions on · 1 shell · esc to interrupt · ↓ to manage"],
    ));
    advance(ms(200)).await;
    assert_eq!(h.status(), SessionStatus::Working, "the spinner promotes");
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(10)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the screen shows the shell");
    let mut idle_without_flag = 0;
    while let Ok(event) = events.try_recv() {
        if let crate::session::SessionEvent::Updated(snapshot, _) = event
            && snapshot.status == SessionStatus::Idle
            && !snapshot.background
        {
            idle_without_flag += 1;
        }
    }
    assert_eq!(
        idle_without_flag, 0,
        "a broadcast read Idle with no background work"
    );
}

/// A phone push tracker that has already seen the session as it stands.
fn seeded_tracker(h: &Harness) -> crate::push::trigger::Tracker {
    let rec = h.registry.get(SESSION).expect("session registered");
    let snapshot = rec.lock().expect("record lock").snapshot();
    let mut tracker = crate::push::trigger::Tracker::default();
    tracker.seed([&snapshot]);
    tracker
}

/// How many of the session's snapshots `events` carried raise a Finished
/// push on `tracker`, fed in order.
fn finished_pushes(
    tracker: &mut crate::push::trigger::Tracker,
    events: &mut broadcast::Receiver<crate::session::SessionEvent>,
) -> usize {
    let mut finished = 0;
    while let Ok(event) = events.try_recv() {
        if let crate::session::SessionEvent::Updated(snapshot, _) = event
            && tracker.observe(&snapshot) == Some(crate::push::trigger::PushKind::Finished)
        {
            finished += 1;
        }
    }
    finished
}

/// A main-agent prompt, the way the owner submits one.
fn prompt_submit() -> serde_json::Value {
    serde_json::json!({
        "hook_event_name": "UserPromptSubmit",
        "prompt": "go",
    })
}

#[tokio::test(start_paused = true)]
async fn a_compact_with_nothing_running_is_not_a_finished_turn() {
    let h = start_record("compact-idle", false, hook_record(SessionStatus::Idle));
    let mut events = h.registry.subscribe();
    let mut tracker = seeded_tracker(&h);
    pass_hold().await;
    h.chunk(box_frame(
        &["✶ Compacting conversation… (2s)"],
        &["  ⏵⏵ bypass permissions on · esc to interrupt"],
    ));
    advance(ms(200)).await;
    assert_eq!(h.status(), SessionStatus::Working, "the spinner promotes");
    h.chunk(idle_frame(&[]));
    advance(IDLE_WITHOUT_STOP + Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert_eq!(
        finished_pushes(&mut tracker, &mut events),
        0,
        "a compact is no turn the owner started"
    );
}

#[tokio::test(start_paused = true)]
async fn a_hook_started_turn_whose_stop_is_lost_still_finishes() {
    let h = start_record(
        "lost-stop-finishes",
        false,
        hook_record(SessionStatus::Idle),
    );
    let mut events = h.registry.subscribe();
    let mut tracker = seeded_tracker(&h);
    pass_hold().await;
    h.hook(2, &prompt_submit());
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the prompt starts a turn"
    );
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(IDLE_WITHOUT_STOP + Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert_eq!(finished_pushes(&mut tracker, &mut events), 1);
}

#[tokio::test(start_paused = true)]
async fn a_screen_promoted_turn_confirmed_by_a_late_prompt_hook_finishes() {
    let h = start_record("late-prompt", false, hook_record(SessionStatus::Idle));
    let mut events = h.registry.subscribe();
    let mut tracker = seeded_tracker(&h);
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(200)).await;
    assert_eq!(h.status(), SessionStatus::Working, "the spinner promotes");
    h.hook(2, &prompt_submit());
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(IDLE_WITHOUT_STOP + Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert_eq!(finished_pushes(&mut tracker, &mut events), 1);
}

#[tokio::test(start_paused = true)]
async fn a_compact_with_background_work_finishes_only_when_the_work_ends() {
    let mut record = hook_record(SessionStatus::Idle);
    record.background = true;
    let h = start_record("compact-shell-finishes", false, record);
    let mut events = h.registry.subscribe();
    let mut tracker = seeded_tracker(&h);
    pass_hold().await;
    h.chunk(box_frame(
        &["✶ Compacting conversation… (2s)"],
        &["  ⏵⏵ bypass permissions on · 1 shell · esc to interrupt · ↓ to manage"],
    ));
    advance(ms(200)).await;
    assert_eq!(h.status(), SessionStatus::Working, "the spinner promotes");
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(10)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the screen shows the shell");
    assert_eq!(
        finished_pushes(&mut tracker, &mut events),
        0,
        "the compact's landing is no turn's end"
    );
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(10)).await;
    assert!(!h.background(), "the shell ended");
    assert_eq!(
        finished_pushes(&mut tracker, &mut events),
        1,
        "the background work finished"
    );
}

#[tokio::test(start_paused = true)]
async fn a_screen_turn_with_no_hooks_still_finishes() {
    let h = start("hookless-turn", false);
    let mut events = h.registry.subscribe();
    let mut tracker = seeded_tracker(&h);
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(200)).await;
    assert_eq!(h.status(), SessionStatus::Working, "the spinner promotes");
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(5)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert_eq!(finished_pushes(&mut tracker, &mut events), 1);
}

#[tokio::test(start_paused = true)]
async fn a_compact_while_background_work_ends_during_it_still_finishes() {
    let mut record = hook_record(SessionStatus::Idle);
    record.background = true;
    let h = start_record("compact-shell-ends", false, record);
    let mut events = h.registry.subscribe();
    let mut tracker = seeded_tracker(&h);
    pass_hold().await;
    h.chunk(box_frame(
        &["✶ Compacting conversation… (2s)"],
        &["  ⏵⏵ bypass permissions on · 1 shell · esc to interrupt · ↓ to manage"],
    ));
    advance(ms(200)).await;
    assert_eq!(h.status(), SessionStatus::Working, "the spinner promotes");
    h.chunk(box_frame(
        &["✶ Compacting conversation… (4s)"],
        &["  ⏵⏵ bypass permissions on · esc to interrupt"],
    ));
    advance(ms(200)).await;
    h.chunk(idle_frame(&[]));
    advance(IDLE_WITHOUT_STOP + Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(!h.background(), "the shell ended during the compact");
    assert_eq!(
        finished_pushes(&mut tracker, &mut events),
        1,
        "the held background work finished"
    );
}

#[tokio::test(start_paused = true)]
async fn a_compact_after_a_reattach_is_not_a_finished_turn() {
    let h = start("compact-reattached", false);
    let mut events = h.registry.subscribe();
    let mut tracker = seeded_tracker(&h);
    pass_hold().await;
    h.chunk(box_frame(
        &["✶ Compacting conversation… (2s)"],
        &["  ⏵⏵ bypass permissions on · esc to interrupt"],
    ));
    advance(ms(200)).await;
    assert_eq!(h.status(), SessionStatus::Working, "the spinner promotes");
    h.hook(
        2,
        &serde_json::json!({
            "hook_event_name": "SessionStart",
            "source": "compact",
            "session_id": "c1",
        }),
    );
    assert!(h.hook_driven(), "the compact's hook drives the session");
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(IDLE_WITHOUT_STOP + Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert_eq!(
        finished_pushes(&mut tracker, &mut events),
        0,
        "a compact is no turn the owner started"
    );
}

#[tokio::test(start_paused = true)]
async fn a_prompt_answered_at_the_terminal_keeps_its_turn_confirmed() {
    let h = start_record("answered-prompt", false, hook_record(SessionStatus::Idle));
    let mut events = h.registry.subscribe();
    let mut tracker = seeded_tracker(&h);
    pass_hold().await;
    h.hook(2, &prompt_submit());
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the prompt starts a turn"
    );
    pass_hold().await;
    h.chunk(permission_frame());
    advance(ms(200)).await;
    assert_eq!(h.status(), SessionStatus::AwaitingInput, "the dialog asks");
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the answer resumes the turn"
    );
    h.chunk(idle_frame(&[]));
    advance(IDLE_WITHOUT_STOP + Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert_eq!(finished_pushes(&mut tracker, &mut events), 1);
}

#[test]
fn handing_the_shell_back_keeps_the_held_alert() {
    let registry = SessionRegistry::new(scratch_dirs("hand-back-alert"));
    let mut record = hook_record(SessionStatus::Working);
    record.agent_in_shell = true;
    record.turn_end = Some(crate::session::TurnEnd {
        event_time: 1,
        background: true,
        alert: Some(crate::session::TurnAlert {
            kind: None,
            notification: "held".to_owned(),
            source: protocol::SummarySource::Model,
        }),
        held_at: tokio::time::Instant::now(),
    });
    registry.insert(record);
    let mut events = registry.subscribe();
    let read = record_status(&registry, SESSION).expect("the session is registered");
    assert!(hand_shell_back(&registry, SESSION, read, 0).is_some());
    let mut alerts = 0;
    let mut landed = None;
    while let Ok(event) = events.try_recv() {
        match event {
            crate::session::SessionEvent::WaitingAlert { .. } => alerts += 1,
            crate::session::SessionEvent::Updated(snapshot, _) => {
                landed = Some((snapshot.status, snapshot.background));
            }
            _ => {}
        }
    }
    assert_eq!(alerts, 1, "the alert goes out");
    assert_eq!(
        landed,
        Some((SessionStatus::Idle, false)),
        "the agent's work ended with it"
    );
}

#[tokio::test(start_paused = true)]
async fn an_unblocked_stop_lands_idle_when_the_hooks_row_clears() {
    let h = start_record("unblocked-stop", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    let mut events = h.registry.subscribe();
    h.hook(2, &main_stop(true));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    pass_hold().await;
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    advance(ms(300)).await;
    assert_eq!(h.status(), SessionStatus::Working);
    assert!(!h.background(), "the flag waits for Idle");
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the held flag lands");
    assert!(!h.holds_turn_end());
    let landed = updates(&mut events)
        .into_iter()
        .find(|(status, _)| *status == SessionStatus::Idle);
    assert_eq!(
        landed,
        Some((SessionStatus::Idle, true)),
        "Idle and its flag land in one update"
    );
}

#[tokio::test(start_paused = true)]
async fn the_flag_a_held_turn_end_landed_is_not_the_screens_to_clear() {
    let h = start_record("landed-flag", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.hook(2, &main_stop(true));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(1)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    advance(Duration::from_secs(5)).await;
    assert!(h.background(), "the screen cleared a flag it never set");
}

/// A main `Stop` that a subagent's prompt spares writes its background
/// flag beside `AwaitingInput`; the screen's `Idle` that ends the wait
/// keeps it, in the same update, and a footer-less frame leaves it.
#[tokio::test(start_paused = true)]
async fn a_spared_stops_background_flag_survives_the_idle_that_ends_the_wait() {
    let h = start_record("spared-stop-bg", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    let mut events = h.registry.subscribe();
    h.hook(2, &subagent_permission_request());
    h.hook(3, &main_stop(true));
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "main's Stop ended the subagent's prompt"
    );
    assert!(h.background(), "the spared Stop wrote no flag");
    assert!(!h.holds_turn_end(), "the spared Stop was held");
    h.chunk(idle_frame(&[]));
    advance(DIALOG_DRAW_DEADLINE + Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box past the deadline did not end the prompt"
    );
    assert!(
        h.background(),
        "the screen's Idle dropped the spared Stop's flag"
    );
    let idles: Vec<_> = updates(&mut events)
        .into_iter()
        .filter(|(status, _)| *status == SessionStatus::Idle)
        .collect();
    assert!(
        !idles.is_empty() && idles.iter().all(|(_, background)| *background),
        "an Idle went out without the flag: {idles:?}"
    );
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(3)).await;
    assert!(
        h.background(),
        "a footer-less frame cleared the hook's flag"
    );
}

/// A session idle with work still running: a background subagent's
/// prompt must not drop the flag, since the screen's `Idle` that ends the
/// wait keeps it and the session would otherwise be reported finished
/// while its work runs on.
#[tokio::test(start_paused = true)]
async fn a_background_flag_survives_a_subagent_prompt_after_idle() {
    let h = start_record(
        "subagent-bg-after-idle",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_stop(true));
    h.chunk(idle_frame(&[]));
    advance(ms(2500)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the held Stop's Idle did not land"
    );
    assert!(h.background(), "the held Stop's flag did not land");
    h.hook(3, &subagent_permission_request());
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the subagent's prompt raised no wait"
    );
    assert!(h.background(), "the subagent's prompt dropped the flag");
    assert!(has_pending(&h), "the prompt is not up");
    h.chunk(idle_frame(&[]));
    advance(DIALOG_DRAW_DEADLINE + Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the idle box past the deadline did not end the prompt"
    );
    assert!(
        h.background(),
        "the screen's Idle dropped the flag the subagent's prompt kept"
    );
}

#[tokio::test(start_paused = true)]
async fn no_evidence_of_hooks_lands_idle_after_the_hold() {
    let overlay = transcript_overlay_frame();
    let unmatched = frame(&["something no rule reads"]);
    for (tag, screen) in [("overlay", overlay), ("no-match", unmatched)] {
        let mut h = start_record(
            &format!("no-evidence-{tag}"),
            false,
            hook_record(SessionStatus::Working),
        );
        h.chunk(screen);
        pass_hold().await;
        h.hook(2, &main_stop(true));
        settle().await;
        assert_eq!(h.status(), SessionStatus::Working, "{tag}: held");
        advance(ms(600)).await;
        assert_eq!(h.status(), SessionStatus::Working, "{tag}: inside the hold");
        advance(ms(200)).await;
        assert_eq!(h.status(), SessionStatus::Idle, "{tag}");
        assert!(h.background(), "{tag}: the held flag lands");
        assert!(!h.holds_turn_end(), "{tag}");
        assert_eq!(h.attentions(), 0, "{tag}: resolution raises no Attention");
    }
}

#[tokio::test(start_paused = true)]
async fn a_stale_spinner_before_the_hooks_row_keeps_the_hold() {
    let h = start_record("stale-spinner", false, hook_record(SessionStatus::Working));
    h.chunk(idle_frame(&[SPINNER_ROW]));
    pass_hold().await;
    h.hook(2, &main_stop(true));
    pass_hold().await;
    advance(Duration::from_secs(1)).await;
    assert!(h.holds_turn_end(), "a spinner alone drops nothing");
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    advance(ms(300)).await;
    assert!(h.holds_turn_end());
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(1)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the held flag lands");
}

#[tokio::test(start_paused = true)]
async fn the_ceiling_lands_a_frozen_spinner() {
    let h = start_record(
        "ceiling-hooks-spinner",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_stop(false));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(61)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "a spinner drawn 61 s before held the Stop"
    );

    let h = start_record(
        "ceiling-spinner",
        false,
        hook_record(SessionStatus::Working),
    );
    h.chunk(idle_frame(&[SPINNER_ROW]));
    pass_hold().await;
    h.hook(2, &main_stop(false));
    advance(Duration::from_secs(59)).await;
    assert!(h.holds_turn_end(), "only the ceiling decides this one");
    assert_eq!(h.status(), SessionStatus::Working);
    advance(Duration::from_secs(2)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Idle,
        "the frozen spinner held the Stop"
    );
    assert!(!h.holds_turn_end(), "the ceiling lands the held turn end");
}

#[tokio::test(start_paused = true)]
async fn a_repainting_spinner_keeps_a_held_stop_past_the_ceiling() {
    let h = start_record(
        "ceiling-repainting-spinner",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_stop(false));
    let seq = h.status_seq();
    for _ in 0..120 {
        h.chunk(idle_frame(&[SPINNER_ROW]));
        advance(Duration::from_secs(1)).await;
    }
    assert_eq!(h.status(), SessionStatus::Working);
    assert!(
        h.holds_turn_end(),
        "a repainting spinner dropped the held Stop"
    );
    assert_eq!(h.status_seq(), seq, "a status was written");

    advance(Duration::from_secs(58)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "before the terminal went quiet"
    );
    assert!(h.holds_turn_end());
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
}

#[tokio::test(start_paused = true)]
async fn a_main_hook_after_the_ceiling_leaves_a_frozen_spinner_working() {
    let h = start_record(
        "ceiling-spinner-tool",
        false,
        hook_record(SessionStatus::Working),
    );
    pass_hold().await;
    h.hook(2, &main_stop(false));
    for _ in 0..70 {
        h.chunk(idle_frame(&[SPINNER_ROW]));
        advance(Duration::from_secs(1)).await;
    }
    h.hook(3, &main_tool());
    pass_hold().await;
    assert!(!h.holds_turn_end(), "the tool call settles the held Stop");
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(Duration::from_secs(130)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "silence alone ended a turn no Stop is held for"
    );
}

#[tokio::test(start_paused = true)]
async fn a_frozen_spinner_lands_the_frames_background_flag() {
    let h = start_record(
        "ceiling-spinner-background",
        false,
        hook_record(SessionStatus::Working),
    );
    h.chunk(box_frame(
        &["● ok", "", SPINNER_ROW],
        &["  ⏵⏵ bypass permissions on · 1 shell · ← for agents · ↓ to manage"],
    ));
    pass_hold().await;
    h.hook(2, &main_stop(false));
    advance(Duration::from_secs(59)).await;
    assert!(h.holds_turn_end());
    assert_eq!(h.status(), SessionStatus::Working);
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the frame's flag lands");
}

#[tokio::test(start_paused = true)]
async fn the_ceiling_lands_idle_otherwise() {
    let mut h = start_record("ceiling-hooks", false, hook_record(SessionStatus::Working));
    pass_hold().await;
    h.hook(2, &main_stop(true));
    h.chunk(idle_frame(&[STOP_HOOKS_ROW]));
    advance(Duration::from_secs(59)).await;
    assert_eq!(h.status(), SessionStatus::Working, "before the ceiling");
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the held flag lands");
    assert!(!h.holds_turn_end());
    assert_eq!(h.attentions(), 0);
}
