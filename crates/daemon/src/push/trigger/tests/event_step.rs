//! Tests of event-step handling and the Finished grace period.

use std::sync::Arc;
use std::time::Duration;

use protocol::{RemoteState, SessionStatus};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;

use super::support::{
    FIRST, PHONE, SECOND, Setup, one_device, raised, registry, serving, settled, setup, snapshot,
    status, trigger, update, waits,
};
use crate::presence::Presence;
use crate::push::test_fake::fake_push_service;
use crate::push::trigger::{
    FINISHED_GRACE, FinishedHolds, PushKind, Step, Trigger, deliver_finished,
};
use crate::server::test_support::idle_record;
use crate::session::{SessionEvent, SessionRegistry};
use crate::sync::lock;

#[test]
fn an_idle_session_with_a_linked_run_is_not_finished() {
    let setup = setup("linked-run");
    let sessions = registry(&setup);
    let mut linked = idle_record("s1");
    linked.conversation_id = Some("c1".to_owned());
    sessions.insert(linked);
    let read = || {
        let record = sessions.get("s1").expect("s1 is registered");
        lock(&record).snapshot()
    };

    sessions.dispatch_links().link("c1");
    let holding = read();
    assert!(holding.background, "the link reads as background work");
    assert_eq!(raised(&status("working"), &holding), None);

    sessions.dispatch_links().unlink("c1");
    assert_eq!(raised(&holding, &read()), Some(PushKind::Finished));
}

#[test]
fn event_step_raises_needs_you_on_entering_awaiting_input() {
    let setup = setup("step-needs-you");
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    let mut trigger = trigger();
    trigger.tracker.seed(&sessions.snapshots());
    let (_, working) = update("working");
    assert_eq!(trigger.step(working, &sessions), Step::Nothing);

    let (asking, event) = update("awaiting_input");

    assert_eq!(
        settled(trigger.step(event, &sessions)),
        Step::Alert {
            session: Box::new(asking),
            count: 1,
            waiting: waits(&["s1"]),
        }
    );
}

#[test]
fn event_step_holds_a_finished_turn_through_its_grace() {
    let setup = setup("step-finished-grace");
    let sessions = registry(&setup);
    let mut trigger = trigger();
    trigger.tracker.seed([&status("working")]);
    let (_, idle) = update("idle");
    assert_eq!(
        trigger.step(idle, &sessions),
        Step::Nothing,
        "Finished raised the moment the session read idle"
    );
}

/// A trigger holding `s1`'s Finished for the setup's subscriptions,
/// raised by a step over `sessions` and held per device.
fn raise_finished(setup: &Setup, sessions: &SessionRegistry) -> Trigger {
    let mut trigger = trigger();
    trigger.tracker.seed([&status("working")]);
    let (_, idle) = update("idle");
    assert_eq!(trigger.step(idle, sessions), Step::Nothing);
    trigger.hold_raised(setup.stores());
    trigger
}

/// [`raise_finished`] with one device subscribed to Finished at the
/// default grace.
fn holding_finished(setup: &Setup, sessions: &SessionRegistry) -> Trigger {
    let device = setup.pair(1);
    setup.subscribe(&device, PHONE, true, true);
    raise_finished(setup, sessions)
}

/// The sessions `holds` hands back as due at `now`.
fn due_sessions(holds: &mut FinishedHolds, now: Instant) -> Vec<String> {
    holds
        .due(now)
        .into_iter()
        .map(|(session_id, _)| session_id)
        .collect()
}

/// An instant past the grace of any hold taken before this call.
fn past_the_grace() -> Instant {
    Instant::now() + FINISHED_GRACE
}

#[test]
fn a_held_finished_is_due_after_its_grace() {
    let start = Instant::now();
    let until = start + FINISHED_GRACE;
    let mut holds = FinishedHolds::default();
    holds.hold("s1", "d1", until);

    assert_eq!(holds.next_due(), Some(until));
    assert!(
        holds.due(until - Duration::from_millis(1)).is_empty(),
        "due inside its grace"
    );
    assert_eq!(
        holds.due(until),
        vec![("s1".to_owned(), vec!["d1".to_owned()])]
    );
    assert!(holds.due(until).is_empty(), "sent once");
    assert_eq!(holds.next_due(), None);

    let setup = setup("due-after-grace");
    let sessions = registry(&setup);
    let mut trigger = holding_finished(&setup, &sessions);
    assert_eq!(
        due_sessions(&mut trigger.finishing, past_the_grace()),
        vec!["s1".to_owned()],
        "the step holds what it did not raise"
    );
}

#[test]
fn a_held_finished_is_dropped_when_the_session_works_again() {
    let setup = setup("due-works-again");
    let sessions = registry(&setup);
    let mut trigger = holding_finished(&setup, &sessions);

    let (_, working) = update("working");
    assert_eq!(trigger.step(working, &sessions), Step::Nothing);

    assert_eq!(
        due_sessions(&mut trigger.finishing, past_the_grace()),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn a_zero_grace_device_gets_finished_at_once() {
    let (setup, device, _url, fake, _server) = one_device("grace-zero", 201).await;
    setup.set_grace(&device, Some(0));
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    let presence = Presence::default();
    let remote: Arc<dyn Fn() -> RemoteState + Send + Sync> = Arc::new(serving);
    let mut trigger = raise_finished(&setup, &sessions);

    assert!(
        trigger
            .finishing
            .next_due()
            .is_some_and(|due| due <= Instant::now()),
        "a zero grace is due at once"
    );
    deliver_finished(&mut trigger, &sessions, setup.stores(), &presence, &remote).await;
    assert_eq!(fake.posts(), 1, "the Finished push went without waiting");
}

#[test]
fn a_twenty_second_device_waits_its_own_grace() {
    let setup = setup("grace-twenty");
    let sessions = registry(&setup);
    let device = setup.pair(1);
    setup.subscribe(&device, PHONE, true, true);
    setup.set_grace(&device, Some(20));
    let start = Instant::now();
    let mut trigger = raise_finished(&setup, &sessions);

    assert!(
        trigger.finishing.due(start + FINISHED_GRACE).is_empty(),
        "due at the default grace"
    );
    assert_eq!(
        trigger
            .finishing
            .due(Instant::now() + Duration::from_secs(20)),
        vec![("s1".to_owned(), vec![device])]
    );
}

#[test]
fn a_device_without_a_grace_waits_five_seconds() {
    let setup = setup("grace-absent");
    let sessions = registry(&setup);
    let device = setup.pair(1);
    setup.subscribe(&device, PHONE, true, true);
    let start = Instant::now();
    let mut trigger = raise_finished(&setup, &sessions);

    assert!(
        trigger
            .finishing
            .due(start + FINISHED_GRACE - Duration::from_millis(1))
            .is_empty(),
        "due inside the default grace"
    );
    assert_eq!(
        trigger.finishing.due(Instant::now() + FINISHED_GRACE),
        vec![("s1".to_owned(), vec![device])]
    );
}

#[test]
fn a_held_finished_per_device_is_dropped_when_the_session_works_again() {
    let setup = setup("grace-works-again");
    let sessions = registry(&setup);
    let device = setup.pair(1);
    setup.subscribe(&device, PHONE, true, true);
    setup.set_grace(&device, Some(20));
    let mut trigger = raise_finished(&setup, &sessions);

    let (_, working) = update("working");
    assert_eq!(trigger.step(working, &sessions), Step::Nothing);

    assert!(
        trigger
            .finishing
            .due(Instant::now() + Duration::from_secs(20))
            .is_empty(),
        "the device's hold went when the session worked again"
    );
    assert_eq!(trigger.finishing.next_due(), None);
}

#[tokio::test]
async fn two_devices_get_finished_at_their_own_graces() {
    let setup = setup("grace-two");
    let at_once = setup.pair(1);
    let later = setup.pair(2);
    let (url, fake, _server) = fake_push_service(201, "").await;
    setup.relay_to(&url);
    setup.subscribe(&at_once, FIRST, true, true);
    setup.subscribe(&later, SECOND, true, true);
    setup.set_grace(&at_once, Some(0));
    setup.set_grace(&later, Some(20));
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    let presence = Presence::default();
    let remote: Arc<dyn Fn() -> RemoteState + Send + Sync> = Arc::new(serving);
    let mut trigger = raise_finished(&setup, &sessions);

    deliver_finished(&mut trigger, &sessions, setup.stores(), &presence, &remote).await;
    assert_eq!(
        (fake.posts_to(FIRST), fake.posts_to(SECOND)),
        (1, 0),
        "only the zero-grace device gets it now"
    );
    assert_eq!(
        trigger
            .finishing
            .due(Instant::now() + Duration::from_secs(20)),
        vec![("s1".to_owned(), vec![later])],
        "the second device is due at its own grace, the first never again"
    );
}

#[test]
fn a_held_finished_is_dropped_when_background_work_starts() {
    let setup = setup("due-background");
    let sessions = registry(&setup);
    let mut trigger = holding_finished(&setup, &sessions);

    let holding = snapshot(&serde_json::json!({ "status": "idle", "background": true }));
    let event = Ok(SessionEvent::Updated(Box::new(holding), None));
    assert_eq!(trigger.step(event, &sessions), Step::Nothing);

    assert_eq!(
        due_sessions(&mut trigger.finishing, past_the_grace()),
        Vec::<String>::new()
    );
}

#[test]
fn a_lag_keeps_a_finished_that_is_still_idle() {
    let setup = setup("due-lag");
    let sessions = registry(&setup);
    let mut trigger = holding_finished(&setup, &sessions);

    assert_eq!(
        trigger.step(Err(RecvError::Lagged(1)), &sessions),
        Step::Nothing
    );

    assert_eq!(
        due_sessions(&mut trigger.finishing, past_the_grace()).len(),
        1
    );
}

#[test]
fn a_removed_sessions_held_finished_is_forgotten() {
    let setup = setup("due-removed");
    let sessions = registry(&setup);
    let mut trigger = holding_finished(&setup, &sessions);

    let removed = Ok(SessionEvent::Removed("s1".to_owned()));
    assert_eq!(trigger.step(removed, &sessions), Step::Nothing);
    assert_eq!(
        due_sessions(&mut trigger.finishing, past_the_grace()),
        Vec::<String>::new()
    );
}

#[test]
fn event_step_counts_the_triggering_session_by_its_event() {
    let setup = setup("step-count");
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    sessions.update("s1", |record| record.status = SessionStatus::Working);
    let mut trigger = trigger();
    trigger.tracker.seed(&sessions.snapshots());

    // The registry still shows the session working; the event shows it
    // asking, and the count must follow the event.
    let (asking, event) = update("awaiting_input");

    assert_eq!(
        settled(trigger.step(event, &sessions)),
        Step::Alert {
            session: Box::new(asking),
            count: 1,
            waiting: waits(&["s1"]),
        }
    );
}

#[test]
fn event_step_skips_a_session_the_registry_no_longer_holds() {
    let setup = setup("step-gone");
    let sessions = registry(&setup);
    let mut trigger = trigger();
    trigger.tracker.seed([&status("working")]);

    // The session was removed from the registry while its `Removed`
    // event still sits behind this update, so the registry no longer
    // holds it: no alert is raised for a session that is gone.
    let (_, event) = update("awaiting_input");

    assert!(matches!(trigger.step(event, &sessions), Step::Nothing));
}

#[test]
fn event_step_reseeds_on_lag_and_raises_nothing() {
    let setup = setup("step-lag");
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    sessions.update("s1", |record| record.status = SessionStatus::AwaitingInput);
    let mut trigger = trigger();
    trigger.tracker.seed([&status("working")]);

    assert_eq!(
        trigger.step(Err(RecvError::Lagged(5)), &sessions),
        Step::Nothing
    );

    let (_, event) = update("awaiting_input");
    assert_eq!(
        trigger.step(event, &sessions),
        Step::Nothing,
        "the re-seed already saw this state"
    );
}

#[test]
fn event_step_forgets_a_removed_session() {
    let setup = setup("step-removed");
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    let mut trigger = trigger();
    trigger.tracker.seed([&status("working")]);

    assert_eq!(
        trigger.step(Ok(SessionEvent::Removed("s1".to_owned())), &sessions),
        Step::Nothing
    );
    let (_, event) = update("idle");
    assert_eq!(
        trigger.step(event, &sessions),
        Step::Nothing,
        "seen for the first time again"
    );
}

#[test]
fn event_step_ends_when_the_stream_closes() {
    let setup = setup("step-closed");
    let sessions = registry(&setup);
    let mut trigger = trigger();

    assert_eq!(trigger.step(Err(RecvError::Closed), &sessions), Step::End);
}
