//! End-to-end tests of the push task's run loop.

use std::sync::Arc;
use std::time::Duration;

use protocol::{RemoteState, SessionStatus};
use tokio::time::Instant;

use super::support::{FIRST, PHONE, SECOND, Setup, one_device, registry, serving, setup, trigger};
use crate::presence::Presence;
use crate::push::send::topic;
use crate::push::test_fake::{Fake, fake_push_service};
use crate::push::trigger::{Sources, deliver_finished, run, spawn};
use crate::server::test_support::idle_record;
use crate::session::SessionRegistry;

// ---- the task ----

/// Wait until the fake has seen `want` POSTs to `token`; the hang guard
/// fails the test as hung.
async fn wait_for_posts_to(fake: &Fake, token: &str, want: usize) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.posts_to(token) < want {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the push arrives");
}

/// Wait until the fake has seen `want` POSTs; the hang guard fails the
/// test as hung.
async fn wait_for_posts(fake: &Fake, want: usize) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.posts() < want {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the push arrives");
}

/// The task's sources over the setup's stores, the listener serving.
fn sources(
    setup: &Setup,
    sessions: &Arc<SessionRegistry>,
    presence: &Arc<Presence>,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> Sources {
    Sources {
        sessions: Arc::clone(sessions),
        devices: Arc::clone(&setup.devices),
        push: Arc::clone(&setup.push),
        presence: Arc::clone(presence),
        remote: Arc::new(serving),
        shutdown,
        // No fallback round is asked of these tasks.
        fallback: tokio::sync::mpsc::channel(1).1,
    }
}

#[tokio::test]
async fn a_due_finished_is_not_sent_when_the_session_works_again_by_delivery() {
    let (setup, device, _url, fake, _server) = one_device("due-at-delivery", 201).await;
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    sessions.update("s1", |record| record.status = SessionStatus::Working);
    let presence = Presence::default();
    let remote: Arc<dyn Fn() -> RemoteState + Send + Sync> = Arc::new(serving);
    let mut trigger = trigger();

    trigger.finishing.hold("s1", &device, Instant::now());
    deliver_finished(&mut trigger, &sessions, setup.stores(), &presence, &remote).await;
    assert_eq!(fake.posts(), 0, "the registry says the session works");

    sessions.update("s1", |record| record.status = SessionStatus::Idle);
    trigger.finishing.hold("s1", &device, Instant::now());
    deliver_finished(&mut trigger, &sessions, setup.stores(), &presence, &remote).await;
    assert_eq!(fake.posts(), 1, "the registry says the session is idle");
}

/// The push task with no Finished grace: its pushes go on a real socket,
/// which a paused clock would not wait for.
fn run_with_no_grace(sources: Sources) -> tokio::task::JoinHandle<()> {
    let mut trigger = trigger();
    trigger.finished_grace = Some(Duration::ZERO);
    run(trigger, sources)
}

#[tokio::test]
async fn the_task_pushes_needs_you_and_finished() {
    let setup = setup("task-pushes");
    let device = setup.pair(1);
    let (url, fake, _server) = fake_push_service(201, "").await;
    setup.relay_to(&url);
    setup.subscribe(&device, PHONE, true, true);
    let sessions = registry(&setup);
    let presence = Arc::new(Presence::default());
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let handle = run_with_no_grace(sources(&setup, &sessions, &presence, shutdown_rx));
    // Let the task subscribe and seed before the changes it must see.
    tokio::task::yield_now().await;

    sessions.insert(idle_record("s1"));
    sessions.update("s1", |record| record.status = SessionStatus::Working);
    sessions.update("s1", |record| record.status = SessionStatus::AwaitingInput);
    wait_for_posts(&fake, 1).await;
    sessions.update("s1", |record| record.status = SessionStatus::Working);
    sessions.update("s1", |record| record.status = SessionStatus::Idle);
    wait_for_posts(&fake, 2).await;

    let header = {
        let seen = fake.seen.lock().expect("unpoisoned");
        let second = &seen[1];
        second
            .0
            .get("topic")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    assert_eq!(
        header.as_deref(),
        Some(topic("s1").as_str()),
        "the Finished push's topic"
    );

    shutdown_tx.send_replace(true);
    let joined = tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .expect("the task ends");
    joined.expect("the task ends cleanly");
}

#[tokio::test]
async fn a_session_present_at_start_raises_nothing_until_it_changes() {
    let setup = setup("task-first-seen");
    let device = setup.pair(1);
    let (url, fake, _server) = fake_push_service(201, "").await;
    setup.relay_to(&url);
    setup.subscribe(&device, PHONE, true, true);
    let sessions = registry(&setup);
    let presence = Arc::new(Presence::default());
    sessions.insert(idle_record("s1"));
    sessions.update("s1", |record| record.status = SessionStatus::AwaitingInput);
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let handle = run_with_no_grace(sources(&setup, &sessions, &presence, shutdown_rx));
    // The task seeds with the session already asking; that raises nothing.
    tokio::task::yield_now().await;

    sessions.update("s1", |record| record.status = SessionStatus::Working);
    sessions.update("s1", |record| record.status = SessionStatus::Idle);
    // Leaving the wait also sends the phone a background clear; only
    // alerts, which carry no push type, count here.
    let alerts = || {
        fake.seen
            .lock()
            .expect("unpoisoned")
            .iter()
            .filter(|(headers, _)| !headers.contains_key("x-rt-push-type"))
            .count()
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        while alerts() < 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the push arrives");

    assert_eq!(alerts(), 1, "the start state raised nothing");

    shutdown_tx.send_replace(true);
    let joined = tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .expect("the task ends");
    joined.expect("the task ends cleanly");
}

#[tokio::test]
async fn a_needs_you_held_at_the_desk_arrives_when_the_owner_leaves() {
    let setup = setup("task-held-left");
    let holding = setup.pair(1);
    let other = setup.pair(2);
    let (url, fake, _server) = fake_push_service(201, "").await;
    setup.relay_to(&url);
    setup.subscribe_holding(&holding, FIRST, true, true, true);
    setup.subscribe_holding(&other, SECOND, true, true, false);
    let sessions = registry(&setup);
    let presence = Arc::new(Presence::default());
    presence.report(1, true);
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let handle =
        spawn(sources(&setup, &sessions, &presence, shutdown_rx)).expect("the push task starts");
    tokio::task::yield_now().await;

    sessions.insert(idle_record("s1"));
    sessions.update("s1", |record| record.status = SessionStatus::Working);
    sessions.update("s1", |record| record.status = SessionStatus::AwaitingInput);
    // The other device's push proves the round ran while the owner was at
    // the desk, where the held device got nothing.
    wait_for_posts_to(&fake, SECOND, 1).await;
    assert_eq!(
        fake.posts_to(FIRST),
        0,
        "the push is held while the owner is at the desk"
    );

    presence.report(1, false);

    wait_for_posts_to(&fake, FIRST, 1).await;
    assert_eq!(
        fake.posts_to(FIRST),
        1,
        "the held push arrives once he leaves"
    );
    assert_eq!(
        fake.posts_to(SECOND),
        1,
        "the other device is not pushed twice"
    );
    let header = {
        let held_at = fake
            .paths()
            .iter()
            .position(|path| path.ends_with(&format!("/{FIRST}")))
            .expect("the held push arrived");
        let seen = fake.seen.lock().expect("unpoisoned");
        seen[held_at]
            .0
            .get("topic")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    assert_eq!(
        header.as_deref(),
        Some(topic("s1").as_str()),
        "the late push is about the held session"
    );

    shutdown_tx.send_replace(true);
    let joined = tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .expect("the task ends");
    joined.expect("the task ends cleanly");
}

#[tokio::test]
async fn a_held_session_answered_before_the_owner_leaves_sends_nothing() {
    let setup = setup("task-held-answered");
    let holding = setup.pair(1);
    let other = setup.pair(2);
    let (url, fake, _server) = fake_push_service(201, "").await;
    setup.relay_to(&url);
    setup.subscribe_holding(&holding, FIRST, true, true, true);
    setup.subscribe_holding(&other, SECOND, true, true, false);
    let sessions = registry(&setup);
    let presence = Arc::new(Presence::default());
    presence.report(1, true);
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let handle =
        spawn(sources(&setup, &sessions, &presence, shutdown_rx)).expect("the push task starts");
    tokio::task::yield_now().await;

    sessions.insert(idle_record("s1"));
    sessions.update("s1", |record| record.status = SessionStatus::Working);
    sessions.update("s1", |record| record.status = SessionStatus::AwaitingInput);
    // The other device's push proves the round ran while the owner was at
    // the desk; then the session is answered, all before he leaves.
    wait_for_posts_to(&fake, SECOND, 1).await;
    sessions.update("s1", |record| record.status = SessionStatus::Working);
    presence.report(1, false);

    // The later session's push, raised away from the desk, is the only
    // one the held device gets: the answered session's never arrives.
    sessions.insert(idle_record("s2"));
    sessions.update("s2", |record| record.status = SessionStatus::Working);
    sessions.update("s2", |record| record.status = SessionStatus::AwaitingInput);
    wait_for_posts_to(&fake, FIRST, 1).await;

    assert_eq!(
        fake.posts_to(FIRST),
        1,
        "only the later session's push arrives; the answered one never did"
    );

    shutdown_tx.send_replace(true);
    let joined = tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .expect("the task ends");
    joined.expect("the task ends cleanly");
}

#[tokio::test]
async fn the_late_push_skips_devices_that_got_it_the_first_time() {
    let setup = setup("task-late-held-only");
    let holding = setup.pair(1);
    let other = setup.pair(2);
    let (url, fake, _server) = fake_push_service(201, "").await;
    setup.relay_to(&url);
    setup.subscribe_holding(&holding, FIRST, true, true, true);
    setup.subscribe_holding(&other, SECOND, true, true, false);
    let sessions = registry(&setup);
    let presence = Arc::new(Presence::default());
    presence.report(1, true);
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let handle =
        spawn(sources(&setup, &sessions, &presence, shutdown_rx)).expect("the push task starts");
    tokio::task::yield_now().await;

    sessions.insert(idle_record("s1"));
    sessions.update("s1", |record| record.status = SessionStatus::Working);
    sessions.update("s1", |record| record.status = SessionStatus::AwaitingInput);
    wait_for_posts_to(&fake, SECOND, 1).await;
    assert_eq!(
        fake.posts_to(FIRST),
        0,
        "the first push reaches only the device that is not held"
    );

    presence.report(1, false);

    wait_for_posts_to(&fake, FIRST, 1).await;
    assert_eq!(
        (fake.posts_to(FIRST), fake.posts_to(SECOND)),
        (1, 1),
        "the leaving sends one more, to the held device only"
    );

    shutdown_tx.send_replace(true);
    let joined = tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .expect("the task ends");
    joined.expect("the task ends cleanly");
}

#[tokio::test]
async fn shutdown_ends_the_task() {
    let setup = setup("task-shutdown");
    let sessions = registry(&setup);
    let presence = Arc::new(Presence::default());
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let handle =
        spawn(sources(&setup, &sessions, &presence, shutdown_rx)).expect("the push task starts");

    shutdown_tx.send_replace(true);

    let joined = tokio::time::timeout(Duration::from_secs(10), handle)
        .await
        .expect("the task ends");
    joined.expect("the task ends cleanly");
}
