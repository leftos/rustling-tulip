//! Tests of waits, clears, and the waiting-session notices.

use std::sync::Arc;

use chrono::Utc;
use protocol::SessionStatus;
use tokio::sync::broadcast::error::RecvError;

use super::support::{
    Setup, clear, registry, settled, setup, since_of, snapshot, status, trigger, update, waits,
};
use crate::push::trigger::{
    Clear, PushKind, Step, Trigger, WAITING_MOST, Waiting, cleared_notice, notice,
};
use crate::server::test_support::idle_record;
use crate::session::{SessionEvent, SessionRegistry};

/// The clear `step` raised, if it raised one.
fn cleared_step(step: Step) -> Option<Clear> {
    match step {
        Step::Clear(clear) => Some(clear),
        _ => None,
    }
}

// ---- the end of a wait ----

/// A registry holding `s1` and `s2`, both awaiting input, and a trigger
/// that has seen them so.
fn two_waiting(setup: &Setup) -> (Arc<SessionRegistry>, Trigger) {
    let sessions = registry(setup);
    for id in ["s1", "s2"] {
        sessions.insert(idle_record(id));
        sessions.update(id, |record| record.status = SessionStatus::AwaitingInput);
    }
    let mut trigger = trigger();
    trigger.tracker.seed(&sessions.snapshots());
    (sessions, trigger)
}

#[test]
fn a_wait_answered_elsewhere_raises_a_clear() {
    let setup = setup("clear-answered");
    let (sessions, mut trigger) = two_waiting(&setup);

    // The registry still shows s1 asking; the event's answer counts.
    let (_, event) = update("working");
    let waited_since = since_of(&sessions);

    assert_eq!(
        settled(trigger.step(event, &sessions)),
        Step::Clear(Clear {
            waited_since,
            waiting: waits(&["s2"]),
            ..clear(1)
        })
    );
}

#[test]
fn a_removed_waiting_session_raises_a_clear() {
    let setup = setup("clear-removed");
    let (sessions, mut trigger) = two_waiting(&setup);
    let waited_since = since_of(&sessions);
    sessions.remove("s1");

    assert_eq!(
        settled(trigger.step(Ok(SessionEvent::Removed("s1".to_owned())), &sessions)),
        Step::Clear(Clear {
            waited_since,
            waiting: waits(&["s2"]),
            ..clear(1)
        })
    );
}

#[test]
fn a_session_parked_while_waiting_raises_a_clear() {
    let setup = setup("clear-parked");
    let (sessions, mut trigger) = two_waiting(&setup);
    let parked = snapshot(&serde_json::json!({ "status": "awaiting_input", "is_inactive": true }));
    let event = Ok(SessionEvent::Updated(Box::new(parked), None));
    let waited_since = since_of(&sessions);

    assert_eq!(
        settled(trigger.step(event, &sessions)),
        Step::Clear(Clear {
            waited_since,
            waiting: waits(&["s2"]),
            ..clear(1)
        })
    );
}

#[test]
fn a_clear_names_the_sessions_still_waiting() {
    let setup = setup("clear-names-waiting");
    let (sessions, mut trigger) = two_waiting(&setup);
    sessions.insert(idle_record("s3"));

    let before = Utc::now();
    let (_, answered) = update("working");
    let step = trigger.step(answered, &sessions);
    let after = Utc::now();

    let answered = cleared_step(step).expect("an answered wait raises a clear");
    assert_eq!(
        answered.waiting.ids,
        vec!["s2".to_owned()],
        "s1 ended, s3 never waited"
    );
    assert_eq!(answered.count, 1, "the count is read with the list");
    let as_of = answered.waiting.as_of;
    assert!(
        before <= as_of && as_of <= after,
        "as_of is the read's time"
    );
    let built = cleared_notice(&answered, Some("host.tail1234.ts.net"));
    assert_eq!(built.waiting, Some(vec!["s2".to_owned()]));
    assert_eq!(built.as_of, Some(as_of));

    sessions.remove("s2");
    trigger.tracker.seed(&sessions.snapshots());
    let step = settled(trigger.step(Ok(SessionEvent::Removed("s1".to_owned())), &sessions));
    let removed = cleared_step(step).expect("a removed waiting session raises a clear");
    assert_eq!(removed.waiting, waits(&[]), "nothing else waits");
    assert_eq!(
        cleared_notice(&removed, None).waiting,
        Some(Vec::new()),
        "an empty list is sent: every other wait ended"
    );

    let many: Vec<String> = (0..=WAITING_MOST).map(|n| format!("w{n}")).collect();
    let crowded = Clear {
        waiting: Waiting { ids: many, as_of },
        ..clear(0)
    };
    let built = cleared_notice(&crowded, None);
    assert_eq!(
        (built.waiting, built.as_of),
        (None, None),
        "a list too long for one push is left out"
    );
}

#[test]
fn a_needs_you_notice_names_the_sessions_still_waiting() {
    let setup = setup("needs-you-names-waiting");
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    sessions.insert(idle_record("s2"));
    sessions.insert(idle_record("s3"));
    sessions.update("s1", |record| record.status = SessionStatus::Working);
    sessions.update("s2", |record| record.status = SessionStatus::AwaitingInput);
    let mut trigger = trigger();
    trigger.tracker.seed(&sessions.snapshots());

    let before = Utc::now();
    let (asking, event) = update("awaiting_input");
    let step = trigger.step(event, &sessions);
    let after = Utc::now();

    let (session, count, waiting) = match step {
        Step::Alert {
            session,
            count,
            waiting,
        } => Some((session, count, waiting)),
        _ => None,
    }
    .expect("entering Needs you raises an alert");
    assert_eq!(*session, asking);
    assert_eq!(count, 2);
    assert_eq!(
        waiting.ids,
        vec!["s1".to_owned(), "s2".to_owned()],
        "its own wait included"
    );
    assert!(before <= waiting.as_of && waiting.as_of <= after);
    let built = notice(PushKind::NeedsYou, &session, None, count, Some(&waiting));
    assert_eq!(built.waiting, Some(vec!["s1".to_owned(), "s2".to_owned()]));
    assert_eq!(built.as_of, Some(waiting.as_of));
    let finished = notice(PushKind::Finished, &session, None, count, Some(&waiting));
    assert_eq!(
        (finished.waiting, finished.as_of),
        (None, None),
        "a Finished notice names no waits"
    );
}

#[test]
fn a_session_that_never_waited_raises_no_clear() {
    let setup = setup("clear-never-waited");
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    let mut trigger = trigger();
    trigger.tracker.seed([&status("working")]);

    let (_, idle) = update("idle");
    assert_eq!(trigger.step(idle, &sessions), Step::Nothing);
    let (_, working) = update("working");
    assert_eq!(trigger.step(working, &sessions), Step::Nothing);
    assert_eq!(
        trigger.step(Ok(SessionEvent::Removed("s1".to_owned())), &sessions),
        Step::Nothing
    );
}

#[test]
fn a_lagged_reseed_raises_no_clear() {
    let setup = setup("clear-lagged");
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    sessions.update("s1", |record| record.status = SessionStatus::Working);
    let mut trigger = trigger();
    trigger.tracker.seed([&status("awaiting_input")]);

    assert_eq!(
        trigger.step(Err(RecvError::Lagged(3)), &sessions),
        Step::Nothing,
        "the wait ended inside the missed window"
    );
    let (_, working) = update("working");
    assert_eq!(
        trigger.step(working, &sessions),
        Step::Nothing,
        "the re-seed already saw the session working"
    );
}
