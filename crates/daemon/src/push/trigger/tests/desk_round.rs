//! Tests of desk-held pushes, device locks, and back-off during a delivery round.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use protocol::{RemoteState, SessionStatus};
use tokio::time::Instant;

use super::support::{
    FIRST, PHONE, SECOND, backoff_key, issue, one_device, put, registry, relay_setup, round,
    serving, session, setup, trigger,
};
use crate::devices::DeviceStore;
use crate::push::send::{Outcome, topic};
use crate::push::state::PushState;
use crate::push::test_fake::{
    fake_push_service, fake_push_service_hooked, fake_push_service_in_turn, fake_relay_holding,
    origin_of,
};
use crate::push::trigger::{Alert, BACKOFF_FIRST, Delivery, PushKind, deliver_held, lock_push};
use crate::server::test_support::idle_record;
use crate::sync::lock;

/// Block `device_id` as the pairing path does: revoke its record, then
/// delete its subscription from the push state.
fn block(devices: &Mutex<DeviceStore>, push: &Mutex<PushState>, device_id: &str) {
    lock(devices).revoke(device_id).expect("revoke");
    lock(push).remove_device(device_id);
}

/// Two paired devices on one fake relay: the first held at the desk, the
/// second not. Drives one round with `at_desk` and returns how many POSTs
/// each device's token got.
async fn posts_at_the_desk(tag: &str, at_desk: bool) -> (usize, usize) {
    let (url, fake, _server) = fake_push_service(201, "").await;
    let setup = relay_setup(tag, &origin_of(&url));
    let held = setup.pair(1);
    let sent = setup.pair(2);
    setup.subscribe_holding(&held, FIRST, true, true, true);
    setup.subscribe_holding(&sent, SECOND, true, true, false);

    let session = session();
    trigger()
        .deliver(
            setup.stores(),
            &serving(),
            Alert {
                kind: PushKind::NeedsYou,
                session: &session,
                count: 1,
                waiting: None,
                at_desk,
                only_held: false,
                devices: None,
            },
            Utc::now(),
        )
        .await;

    (fake.posts_to(FIRST), fake.posts_to(SECOND))
}

#[tokio::test]
async fn a_held_subscription_gets_nothing_at_the_desk() {
    let (held_posts, sent_posts) = posts_at_the_desk("hold-at-desk", true).await;

    assert_eq!(held_posts, 0, "the held device gets no POST at the desk");
    assert_eq!(sent_posts, 1, "the device that is not held gets its POST");
}

#[tokio::test]
async fn nothing_is_held_away_from_the_desk() {
    let (held_posts, sent_posts) = posts_at_the_desk("hold-away", false).await;

    assert_eq!(held_posts, 1, "away from the desk the held device gets one");
    assert_eq!(sent_posts, 1, "and so does the other device");
}

#[tokio::test]
async fn a_held_session_removed_during_an_earlier_held_push_is_skipped() {
    let setup = setup("held-removed");
    let device = setup.pair(1);
    let sessions = registry(&setup);
    for id in ["s1", "s2"] {
        sessions.insert(idle_record(id));
        sessions.update(id, |record| record.status = SessionStatus::AwaitingInput);
    }
    let mut trigger = trigger();
    trigger.held.extend(["s1".to_owned(), "s2".to_owned()]);
    // The held list's order decides which session is delivered first;
    // the fake removes the other one while that round is in flight.
    let due = trigger.held_now(&sessions);
    assert_eq!(due.len(), 2, "both held sessions are due");
    let second = due[1].id.clone();
    let hook = {
        let sessions = Arc::clone(&sessions);
        Box::new(move || sessions.remove(&second))
    };
    let (url, fake, _server) = fake_push_service_hooked(201, hook).await;
    setup.relay_to(&url);
    setup.subscribe(&device, PHONE, true, true);
    let remote: Arc<dyn Fn() -> RemoteState + Send + Sync> = Arc::new(serving);

    deliver_held(&mut trigger, &sessions, setup.stores(), &remote).await;

    assert_eq!(
        fake.posts(),
        1,
        "the session removed during the first push is not pushed to"
    );
}

#[tokio::test]
async fn a_created_push_carries_the_push_headers() {
    let (setup, device, _url, fake, _server) = one_device("created", 201).await;

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(
        delivered,
        vec![Delivery {
            device_id: device,
            outcome: Outcome::Sent
        }]
    );
    let seen = fake.seen.lock().expect("unpoisoned");
    assert_eq!(seen.len(), 1, "one POST");
    let (headers, body) = &seen[0];
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    assert_eq!(header("ttl").as_deref(), Some("21600"));
    assert_eq!(header("urgency").as_deref(), Some("high"));
    assert_eq!(header("topic"), Some(topic("s1")));
    assert_eq!(header("content-encoding").as_deref(), Some("aes128gcm"));
    let authorization = header("authorization").expect("an Authorization header");
    assert!(authorization.starts_with("vapid t="), "{authorization}");
    assert!(authorization.contains(", k="), "{authorization}");
    assert!(body.len() > 86, "an encrypted record");
}

#[tokio::test]
async fn a_device_whose_switch_is_off_gets_nothing() {
    let setup = setup("switch-off");
    let quiet = setup.pair(1);
    let loud = setup.pair(2);
    let (url, fake, _server) = fake_push_service(201, "").await;
    setup.relay_to(&url);
    setup.subscribe(&quiet, FIRST, false, true);
    setup.subscribe(&loud, SECOND, true, false);

    let needs_you = round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;
    assert_eq!(
        needs_you,
        vec![Delivery {
            device_id: loud.clone(),
            outcome: Outcome::Sent
        }]
    );
    let finished = round(&mut trigger(), &setup, &serving(), PushKind::Finished).await;
    assert_eq!(
        finished,
        vec![Delivery {
            device_id: quiet,
            outcome: Outcome::Sent
        }]
    );
    assert_eq!(fake.posts(), 2, "one POST per round");
}

#[tokio::test]
async fn a_gone_subscription_is_removed() {
    let (setup, device, _url, fake, _server) = one_device("gone", 410).await;

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::Finished).await;

    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].outcome, Outcome::Gone);
    assert_eq!(fake.posts(), 1);
    assert_eq!(
        setup.endpoint_of(&device),
        None,
        "the subscription is deleted"
    );
}

#[tokio::test]
async fn collect_skips_a_revoked_device() {
    let (setup, device, _url, fake, _server) = one_device("revoked", 201).await;
    // Revoked, with its subscription still stored: a push request's
    // write that a block raced, before the request's re-check undoes it.
    lock(&setup.devices).revoke(&device).expect("revoke");

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::Finished).await;

    assert!(delivered.is_empty(), "{delivered:?}");
    assert_eq!(fake.posts(), 0, "no POST to a revoked device");
}

#[tokio::test]
async fn a_gone_answer_keeps_a_token_registered_during_the_post() {
    let setup = setup("gone-race");
    let device = setup.pair(1);
    let fresh = "fresh";
    let hook = {
        let devices = Arc::clone(&setup.devices);
        let push = Arc::clone(&setup.push);
        let device = device.clone();
        Box::new(move || put(&devices, &push, &device, fresh, true, true, true))
    };
    let (url, fake, _server) = fake_push_service_hooked(410, hook).await;
    setup.relay_to(&url);
    setup.subscribe(&device, PHONE, true, true);

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].outcome, Outcome::Gone);
    assert_eq!(fake.posts(), 1);
    assert_eq!(
        setup.endpoint_of(&device).as_deref(),
        Some(fresh),
        "the re-registered token stays"
    );
}

#[test]
fn the_round_holds_no_device_lock_during_its_push_work() {
    let setup = setup("lock-push");

    let (_paired, push) = lock_push(setup.stores());

    assert!(
        setup.devices.try_lock().is_ok(),
        "devices is free while the round holds push"
    );
    drop(push);
}

#[tokio::test]
async fn a_round_after_a_block_sends_the_device_nothing() {
    let (setup, device, _url, fake, _server) = one_device("after-block", 201).await;
    block(&setup.devices, &setup.push, &device);

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;

    assert!(delivered.is_empty(), "{delivered:?}");
    assert_eq!(fake.posts(), 0, "no POST to a blocked device");
    assert!(!setup.filed(&device), "the file no longer holds the device");
    assert_eq!(setup.endpoint_of(&device), None, "nor does memory");
}

#[tokio::test]
async fn a_round_that_loads_the_state_sweeps_a_device_blocked_while_unloaded() {
    let (setup, device, _url, fake, _server) = one_device("blocked-unloaded", 201).await;
    lock(&setup.push).unload();
    block(&setup.devices, &setup.push, &device);
    assert!(
        setup.filed(&device),
        "the block found the state unloaded, so the file still holds the device"
    );

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;

    assert!(delivered.is_empty(), "{delivered:?}");
    assert_eq!(fake.posts(), 0, "no POST to a blocked device");
    assert!(!setup.filed(&device), "the round's load swept the device");
}

/// A device blocked by the fake's hook while its POST is in flight, the
/// fake answering `code`; checks that only that POST went out, that the
/// device's subscription is gone and that a second round sends nothing.
/// Returns the first round's outcome.
async fn block_during_the_post(tag: &str, code: u16) -> Outcome {
    let setup = setup(tag);
    let device = setup.pair(1);
    let hook = {
        let devices = Arc::clone(&setup.devices);
        let push = Arc::clone(&setup.push);
        let device = device.clone();
        Box::new(move || block(&devices, &push, &device))
    };
    let (url, fake, _server) = fake_push_service_hooked(code, hook).await;
    setup.relay_to(&url);
    setup.subscribe(&device, PHONE, true, true);
    let mut trigger = trigger();

    let delivered = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(fake.posts(), 1, "only the POST in flight at the block");
    assert!(lock(&setup.push).is_loaded(), "the state stays loaded");
    assert!(!setup.filed(&device), "the file no longer holds the device");
    assert_eq!(setup.endpoint_of(&device), None, "nor does memory");
    let again = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;
    assert!(again.is_empty(), "{again:?}");
    assert_eq!(fake.posts(), 1, "no later push to the blocked device");
    delivered[0].outcome.clone()
}

#[tokio::test]
async fn a_block_during_the_post_leaves_no_subscription_and_no_later_push() {
    let outcome = block_during_the_post("block-during-post", 201).await;

    assert_eq!(outcome, Outcome::Sent);
}

#[tokio::test]
async fn a_block_during_the_post_leaves_no_subscription_and_no_later_push_with_a_gone_answer() {
    // `remove_if_address` finds nothing to delete and reports no error.
    let outcome = block_during_the_post("block-during-post-gone", 410).await;

    assert_eq!(outcome, Outcome::Gone);
}

#[tokio::test]
async fn a_gone_answer_that_reloads_the_state_sweeps_a_device_blocked_meanwhile() {
    let setup = setup("gone-reload-sweep");
    let resting = setup.pair(1);
    let target = setup.pair(2);
    let hook = {
        let devices = Arc::clone(&setup.devices);
        let push = Arc::clone(&setup.push);
        let resting = resting.clone();
        Box::new(move || {
            lock(&push).unload();
            block(&devices, &push, &resting);
        })
    };
    let (url, fake, _server) = fake_push_service_hooked(410, hook).await;
    setup.relay_to(&url);
    setup.subscribe(&resting, FIRST, false, true);
    setup.subscribe(&target, SECOND, true, true);

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].outcome, Outcome::Gone);
    assert_eq!(
        fake.posts(),
        1,
        "only the device wanting Needs you is pushed"
    );
    assert!(
        !setup.filed(&resting),
        "the reload's sweep dropped the blocked device"
    );
    assert!(!setup.filed(&target), "the gone answer dropped the target");
    assert_eq!(setup.endpoint_of(&resting), None);
    assert_eq!(setup.endpoint_of(&target), None);
}

#[tokio::test]
async fn a_re_pair_during_the_post_leaves_no_subscription_for_the_old_record() {
    let setup = setup("re-pair-during-post");
    let old = setup.pair(1);
    let hook = {
        let devices = Arc::clone(&setup.devices);
        let push = Arc::clone(&setup.push);
        let old = old.clone();
        Box::new(move || {
            let new = issue(&devices, 1);
            assert_ne!(new, old, "the re-pair replaced the record");
            lock(&push).remove_device(&old);
        })
    };
    let (url, fake, _server) = fake_push_service_hooked(201, hook).await;
    setup.relay_to(&url);
    setup.subscribe(&old, PHONE, true, true);
    let mut trigger = trigger();

    let delivered = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(fake.posts(), 1);
    assert!(
        !setup.filed(&old),
        "the file no longer holds the old record"
    );
    assert_eq!(setup.endpoint_of(&old), None, "nor does memory");
    let again = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;
    assert!(again.is_empty(), "{again:?}");
    assert_eq!(fake.posts(), 1, "nothing more is sent to the old record");
}

#[tokio::test]
async fn a_forbidden_push_keeps_the_subscription() {
    let (setup, device, _url, fake, _server) = one_device("forbidden", 403).await;

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;

    assert!(
        matches!(delivered[0].outcome, Outcome::Rejected { status: 403, .. }),
        "{delivered:?}"
    );
    assert_eq!(fake.posts(), 1);
    assert_eq!(
        setup.endpoint_of(&device).as_deref(),
        Some(PHONE),
        "a 403 is the sender's fault"
    );
}

#[tokio::test]
async fn too_many_requests_backs_the_token_off() {
    let (setup, device, _url, fake, _server) = one_device("throttled", 429).await;
    let mut trigger = trigger();

    let first = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;
    assert_eq!(
        first,
        vec![Delivery {
            device_id: device.clone(),
            outcome: Outcome::Retry {
                status: 429,
                retry_after: None
            }
        }]
    );
    let second = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(second, Vec::new(), "the token is backed off");
    assert_eq!(fake.posts(), 1, "no second POST inside the back-off");
    assert_eq!(setup.endpoint_of(&device).as_deref(), Some(PHONE));
}

#[tokio::test]
async fn a_slow_answer_holds_no_other_device() {
    let setup = setup("slow-answer");
    let first = setup.pair(1);
    let second = setup.pair(2);
    // A round posts in device-id order and the ids are random, so the
    // held token goes on whichever device sorts first.
    let (gated_device, other_device) = if first < second {
        (first, second)
    } else {
        (second, first)
    };
    let (url, fake, _server) = fake_relay_holding(201, FIRST).await;
    setup.relay_to(&url);
    setup.subscribe(&gated_device, FIRST, true, true);
    setup.subscribe(&other_device, SECOND, true, true);

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(delivered.len(), 2, "{delivered:?}");
    assert!(
        delivered
            .iter()
            .all(|delivery| delivery.outcome == Outcome::Sent),
        "{delivered:?}"
    );
    assert_eq!(
        delivered
            .iter()
            .map(|delivery| delivery.device_id.as_str())
            .collect::<Vec<_>>(),
        [gated_device.as_str(), other_device.as_str()],
        "the answers come back in target order, though the first one answered last"
    );
    assert_eq!(fake.posts_to(FIRST), 1, "the held token was posted to");
    assert_eq!(
        fake.posts_to(SECOND),
        1,
        "the other device got its POST too"
    );
}

#[tokio::test]
async fn a_sent_and_a_throttled_answer_back_the_token_off() {
    let setup = setup("sent-and-throttled");
    let first = setup.pair(1);
    let second = setup.pair(2);
    let (url, fake, _server) = fake_push_service_in_turn(&[(201, &[]), (429, &[])]).await;
    setup.relay_to(&url);
    setup.subscribe(&first, PHONE, true, true);
    setup.subscribe(&second, PHONE, true, true);
    let mut trigger = trigger();

    let delivered = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(delivered.len(), 2, "both targets were in flight");
    assert_eq!(fake.posts(), 2);
    let backoff = trigger
        .backoff
        .get(&backoff_key(&url, PHONE))
        .expect("the token is backed off");
    assert_eq!(
        backoff.delay, BACKOFF_FIRST,
        "a throttled answer wins over a sent one"
    );
}

#[tokio::test]
async fn the_longest_retry_after_wins() {
    let setup = setup("longest-retry-after");
    let first = setup.pair(1);
    let second = setup.pair(2);
    let (url, fake, _server) = fake_push_service_in_turn(&[
        (429, &[("retry-after", "60")]),
        (429, &[("retry-after", "120")]),
    ])
    .await;
    setup.relay_to(&url);
    setup.subscribe(&first, PHONE, true, true);
    setup.subscribe(&second, PHONE, true, true);
    let mut trigger = trigger();

    let before = Instant::now();
    let delivered = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(delivered.len(), 2);
    assert_eq!(fake.posts(), 2);
    let backoff = trigger
        .backoff
        .get(&backoff_key(&url, PHONE))
        .expect("the token is backed off");
    assert!(
        backoff.until >= before + Duration::from_secs(120),
        "the longest retry-after decides the wait"
    );
}

#[tokio::test]
async fn two_throttled_answers_on_one_token_back_it_off_once() {
    let setup = setup("throttled-twice");
    let first = setup.pair(1);
    let second = setup.pair(2);
    let (url, fake, _server) = fake_push_service(429, "").await;
    setup.relay_to(&url);
    setup.subscribe(&first, PHONE, true, true);
    setup.subscribe(&second, PHONE, true, true);
    let mut trigger = trigger();

    let delivered = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(delivered.len(), 2, "both targets were in flight");
    assert_eq!(fake.posts(), 2);
    let backoff = trigger
        .backoff
        .get(&backoff_key(&url, PHONE))
        .expect("the token is backed off");
    assert_eq!(
        backoff.delay, BACKOFF_FIRST,
        "one back-off for the round, not one per answer"
    );
}
