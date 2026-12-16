//! Tests of the tracker's finished and needs-you detection and push labels.

use super::support::{raised, snapshot, status, trigger};
use crate::push::trigger::{PushKind, Tracker, label, needs_you_count};

#[test]
fn finished_fires_when_working_goes_idle() {
    assert_eq!(
        raised(&status("working"), &status("idle")),
        Some(PushKind::Finished)
    );
}

#[test]
fn finished_waits_while_background_work_runs() {
    let holding = snapshot(&serde_json::json!({ "status": "idle", "background": true }));
    assert_eq!(raised(&status("working"), &holding), None);
}

#[test]
fn finished_fires_when_background_work_ends() {
    let holding = snapshot(&serde_json::json!({ "status": "idle", "background": true }));
    assert_eq!(raised(&holding, &status("idle")), Some(PushKind::Finished));
}

#[test]
fn finished_ignores_a_screen_only_turn() {
    let idle = snapshot(&serde_json::json!({ "status": "idle", "turn_unconfirmed": true }));
    assert_eq!(
        raised(&status("working"), &idle),
        None,
        "a Working no hook confirmed is no turn"
    );
}

#[test]
fn finished_still_counts_a_background_release_after_a_screen_only_turn() {
    let holding = snapshot(&serde_json::json!({
        "status": "idle",
        "background": true,
        "turn_unconfirmed": true,
    }));
    let idle = snapshot(&serde_json::json!({ "status": "idle", "turn_unconfirmed": true }));
    assert_eq!(
        raised(&holding, &idle),
        Some(PushKind::Finished),
        "the background work really finished"
    );
}

#[test]
fn finished_ignores_a_plain_shell() {
    let working = snapshot(&serde_json::json!({ "status": "working", "mode": "plain_shell" }));
    let idle = snapshot(&serde_json::json!({ "status": "idle", "mode": "plain_shell" }));
    assert_eq!(raised(&working, &idle), None, "a shell has no turn");
}

#[test]
fn finished_ignores_a_first_sighting() {
    let mut tracker = Tracker::default();
    assert_eq!(
        tracker.observe(&status("idle")),
        None,
        "nothing says a turn ended"
    );
}

#[test]
fn finished_ignores_a_prompt_answered_to_idle() {
    assert_eq!(
        raised(&status("awaiting_input"), &status("idle")),
        None,
        "an answer is no turn's end"
    );
}

#[test]
fn observe_remembers_the_status_it_saw() {
    let mut tracker = Tracker::default();
    assert_eq!(tracker.observe(&status("working")), None, "first seen");
    assert_eq!(tracker.observe(&status("idle")), Some(PushKind::Finished));
    assert_eq!(tracker.observe(&status("idle")), None, "already idle");
}

#[test]
fn needs_you_fires_on_entering_awaiting_input() {
    assert_eq!(
        raised(&status("working"), &status("awaiting_input")),
        Some(PushKind::NeedsYou)
    );
    assert_eq!(
        raised(&status("idle"), &status("awaiting_input")),
        Some(PushKind::NeedsYou)
    );
}

#[test]
fn needs_you_does_not_fire_while_staying_in_it() {
    assert_eq!(
        raised(&status("awaiting_input"), &status("awaiting_input")),
        None
    );
}

#[test]
fn needs_you_ignores_a_first_sighting() {
    let mut trigger = trigger();
    assert_eq!(trigger.tracker.observe(&status("awaiting_input")), None);
}

#[test]
fn a_forgotten_session_is_seen_for_the_first_time_again() {
    let mut tracker = Tracker::default();
    tracker.seed([&status("working")]);
    tracker.forget("s1");
    assert_eq!(tracker.observe(&status("idle")), None);
}

#[test]
fn needs_you_count_skips_inactive_and_abandoned_sessions() {
    let sessions = [
        snapshot(&serde_json::json!({ "id": "a", "status": "awaiting_input" })),
        snapshot(&serde_json::json!({ "id": "b", "status": "awaiting_input" })),
        snapshot(
            &serde_json::json!({ "id": "c", "status": "awaiting_input", "is_inactive": true }),
        ),
        snapshot(
            &serde_json::json!({ "id": "d", "status": "awaiting_input", "is_abandoned": true }),
        ),
        snapshot(&serde_json::json!({ "id": "e", "status": "working" })),
    ];
    assert_eq!(needs_you_count(&sessions), 2);
}

#[test]
fn label_prefers_the_user_label_then_the_label_then_the_product_name() {
    let named = snapshot(
        &serde_json::json!({ "id": "s1", "label": "parser", "user_label": "fix the parser" }),
    );
    assert_eq!(label(&named), "fix the parser");
    let labelled = snapshot(&serde_json::json!({ "id": "s1", "label": "parser" }));
    assert_eq!(label(&labelled), "parser");
    let blank_user =
        snapshot(&serde_json::json!({ "id": "s1", "label": "parser", "user_label": "" }));
    assert_eq!(label(&blank_user), "parser");
    let only_id = snapshot(&serde_json::json!({ "id": "s1", "label": "s1" }));
    assert_eq!(label(&only_id), "Rustling Tulip");
}
