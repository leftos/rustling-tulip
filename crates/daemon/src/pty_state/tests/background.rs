//! The background flag the screen sets and clears.

use super::support::{
    SESSION, SPINNER_ROW, advance, background_shell_frame, hook_record, idle_frame, ms, pass_hold,
    pending_input, permission_frame, restored_prompt_record, scratch_dirs, settle, start,
    start_from, start_in, start_record, subagent_tool, transcript_overlay_frame,
};
use crate::pty_state::{CONFIRM_SPACING, FOREIGN_WRITE_HOLD, IDLE_WITHOUT_STOP};
use crate::screen::rules::rules_for;
use protocol::SessionStatus;
use std::time::Duration;

#[tokio::test(start_paused = true)]
async fn a_reattached_idle_restores_background_from_the_replayed_screen() {
    let h = start_from("reattach-background", false, SessionStatus::Idle);
    settle().await;
    h.chunk(background_shell_frame());
    advance(FOREIGN_WRITE_HOLD.saturating_sub(ms(10))).await;
    assert!(!h.background(), "the replay was read during the hold");
    advance(ms(20)).await;
    assert!(
        !h.background(),
        "the replay set background before the window closed"
    );
    advance(ms(800)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the replayed footer restored no background");
}

#[tokio::test(start_paused = true)]
async fn the_screen_clears_only_the_background_it_set() {
    let h = start("screen-clears-own", false);
    pass_hold().await;
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(2)).await;
    assert!(h.background(), "the footer's shell set no background");
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(
        !h.background(),
        "the footer's shell went and the screen kept its flag"
    );

    let mut record = hook_record(SessionStatus::Idle);
    record.background = true;
    let h = start_record("hook-background-survives", false, record);
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(10)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(
        h.background(),
        "a footer-less frame cleared the hooks' background"
    );
}

/// A main `Notification` `idle_prompt` moves only the main hook stamp:
/// the flag the screen set stays its own, so the footer's going clears it.
#[tokio::test(start_paused = true)]
async fn a_stamp_only_hook_event_keeps_the_screens_background_ownership() {
    let h = start_record(
        "stamp-keeps-ownership",
        false,
        hook_record(SessionStatus::Idle),
    );
    pass_hold().await;
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(2)).await;
    assert!(h.background(), "the footer's shell set no background");
    h.hook(
        2,
        &serde_json::json!({
            "hook_event_name": "Notification",
            "notification_type": "idle_prompt",
        }),
    );
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(
        !h.background(),
        "an idle_prompt took the screen's background from it"
    );
}

/// The first hook event after a restart flips only `hook_driven` in the
/// watcher's read: the flag the screen set stays its own.
#[tokio::test(start_paused = true)]
async fn a_first_hook_event_after_a_restart_keeps_the_screens_background_ownership() {
    let h = start("restart-keeps-ownership", false);
    pass_hold().await;
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(2)).await;
    assert!(h.background(), "the footer's shell set no background");
    h.hook(2, &subagent_tool());
    h.chunk(idle_frame(&[]));
    advance(Duration::from_secs(2)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(
        !h.background(),
        "the first hook event took the screen's background from it"
    );
}

#[tokio::test(start_paused = true)]
async fn a_flag_flicker_below_the_window_does_not_publish() {
    let h = start("background-flicker", false);
    pass_hold().await;
    for _ in 0..10 {
        h.chunk(background_shell_frame());
        advance(ms(50)).await;
        assert!(!h.background(), "one footer frame published background");
        h.chunk(idle_frame(&[]));
        advance(ms(50)).await;
        assert!(!h.background(), "a flickering footer published background");
    }
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(2)).await;
    assert!(h.background(), "a steady footer set no background");
}

#[tokio::test(start_paused = true)]
async fn a_status_change_clears_a_screen_set_flag() {
    let h = start("background-status-change", false);
    pass_hold().await;
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(2)).await;
    assert!(h.background(), "the footer's shell set no background");
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(50)).await;
    assert_eq!(h.status(), SessionStatus::Working);
    assert!(!h.background(), "the promotion kept background");
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(3)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(h.background(), "the window restored no background");
}

#[tokio::test(start_paused = true)]
async fn a_dialog_over_the_footer_leaves_the_flag_alone() {
    let h = start("background-overlay", false);
    pass_hold().await;
    h.chunk(background_shell_frame());
    advance(Duration::from_secs(2)).await;
    assert!(h.background(), "the footer's shell set no background");
    h.chunk(transcript_overlay_frame());
    advance(Duration::from_secs(10)).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    assert!(
        h.background(),
        "an overlay over the footer cleared background"
    );

    let h = start_record(
        "background-dialog",
        false,
        hook_record(SessionStatus::AwaitingInput),
    );
    pass_hold().await;
    let mut dialog = permission_frame();
    dialog.extend_from_slice("\r\n  ⏵⏵ auto mode on · 1 shell".as_bytes());
    h.chunk(dialog);
    advance(Duration::from_secs(10)).await;
    assert_eq!(h.status(), SessionStatus::AwaitingInput);
    assert!(!h.background(), "a dialog's screen set background");
}

#[tokio::test(start_paused = true)]
async fn a_screen_demotion_updates_the_sidecar() {
    let dirs = scratch_dirs("screen-sidecar");
    crate::history::test_support::write_meta_for(&dirs, SESSION);
    let h = start_in(
        dirs.clone(),
        false,
        hook_record(SessionStatus::Working),
        rules_for(&agent_registry::default_agent()),
    );
    pass_hold().await;
    h.chunk(idle_frame(&[]));
    advance(IDLE_WITHOUT_STOP + CONFIRM_SPACING).await;
    assert_eq!(h.status(), SessionStatus::Idle);
    let since = {
        let rec = h.registry.get(SESSION).expect("session registered");
        rec.lock().expect("record lock").status_since
    };
    let meta = crate::orphan::load_meta(&dirs, SESSION).expect("load meta");
    assert_eq!(
        meta.status,
        Some(SessionStatus::Idle),
        "the sidecar kept the old status"
    );
    assert_eq!(meta.status_since, since, "the sidecar kept the old stamp");
}

#[tokio::test(start_paused = true)]
async fn a_dialog_repainted_every_20ms_is_seen_within_two_max_waits() {
    let mut h = start("dialog-burst", false);
    pass_hold().await;
    // Checks at one and two max-waits agree: 15 repaints reach 300 ms.
    for _ in 0..15 {
        h.chunk(permission_frame());
        advance(ms(20)).await;
    }
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "continuous repaints held the check past its longest wait"
    );
    assert_eq!(h.attentions(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_restored_prompt_does_not_leave_on_its_first_spinner_chunk() {
    let h = start_record("restored-spinner", false, restored_prompt_record());
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(100)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the replayed spinner left the restored prompt at once"
    );
    pass_hold().await;
    h.chunk(idle_frame(&[SPINNER_ROW]));
    advance(ms(100)).await;
    assert_eq!(
        h.status(),
        SessionStatus::AwaitingInput,
        "the spinner left the prompt without the window"
    );
    advance(ms(600)).await;
    assert_eq!(
        h.status(),
        SessionStatus::Working,
        "the spinner leaves after the window"
    );
    assert_eq!(pending_input(&h), None, "the prompt left with the wait");
}
