//! Tests of clear pushes sent to relay phones.

use std::sync::Arc;

use chrono::Utc;
use protocol::{PUSH_NOTICE_VERSION, PushNotice, PushNoticeKind, RemoteState, SessionStatus};

use super::support::{
    TOKEN_A, TOKEN_B, clear, one_phone, opened, registry, relay_setup, round, serving, settled,
    since_of, trigger, update,
};
use crate::push::send::{Outcome, topic};
use crate::push::test_fake::{fake_push_service, fake_push_service_by_path, origin_of};
use crate::push::trigger::{Clear, Delivery, PushKind, Step, deliver_held};
use crate::server::test_support::idle_record;

/// A POST's header `name`, if it has one.
fn header_of(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

#[tokio::test]
async fn a_clear_goes_to_each_relay_phone_as_a_background_push() {
    let (url, fake, _server) = fake_push_service(201, "").await;
    let setup = relay_setup("clear-round", &origin_of(&url));
    let wanted = setup.pair(1);
    let quiet = setup.pair(2);
    let fcm = setup.pair(3);
    let keys = setup.put_apns(&wanted, TOKEN_A);
    setup.put_apns_quiet(&quiet, TOKEN_B);
    setup.put_fcm(&fcm, "cZ1:APA91bHPRgkF");
    let since = "2026-11-14T12:00:00Z".parse().expect("a timestamp");
    let ended = Clear {
        waited_since: Some(since),
        ..clear(2)
    };

    let delivered = trigger()
        .deliver_clear(setup.stores(), &serving(), &ended, Utc::now())
        .await;

    assert_eq!(
        delivered,
        vec![Delivery {
            device_id: wanted,
            outcome: Outcome::Sent
        }]
    );
    assert_eq!(
        fake.paths(),
        [format!("/v1/apns/production/{TOKEN_A}")],
        "one post, to the phone whose Needs you switch is on"
    );
    let seen = fake.seen.lock().expect("unpoisoned");
    let (headers, body) = &seen[0];
    assert_eq!(
        header_of(headers, "x-rt-push-type").as_deref(),
        Some("background")
    );
    assert_eq!(header_of(headers, "urgency").as_deref(), Some("low"));
    assert_eq!(header_of(headers, "ttl").as_deref(), Some("0"));
    assert_eq!(header_of(headers, "topic"), Some(topic("s1")));
    assert_eq!(
        opened(body, &keys),
        PushNotice {
            v: PUSH_NOTICE_VERSION,
            kind: PushNoticeKind::Cleared,
            title: String::new(),
            body: String::new(),
            session_id: "s1".to_owned(),
            host: Some("host.tail1234.ts.net".to_owned()),
            badge: 2,
            waited_since: Some(since),
            waiting: Some(Vec::new()),
            as_of: Some(ended.waiting.as_of),
        }
    );
}

#[tokio::test]
async fn a_clear_for_a_wait_held_at_the_desk_skips_held_subscriptions() {
    let (url, fake, _server) = fake_push_service(201, "").await;
    let setup = relay_setup("clear-held", &origin_of(&url));
    let holding = setup.pair(1);
    let unheld = setup.pair(2);
    setup.put_apns(&holding, TOKEN_A);
    setup.put_apns_unheld(&unheld, TOKEN_B);
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    sessions.update("s1", |record| record.status = SessionStatus::AwaitingInput);
    let mut trigger = trigger();
    trigger.tracker.seed(&sessions.snapshots());
    trigger.held.insert("s1".to_owned());

    let (_, answered) = update("working");
    let held = Clear {
        held_at_desk: true,
        waited_since: since_of(&sessions),
        ..clear(0)
    };
    assert_eq!(
        settled(trigger.step(answered, &sessions)),
        Step::Clear(held.clone()),
        "the wait's push was still held"
    );
    assert!(!trigger.held.contains("s1"), "the hold is dropped");
    let delivered = trigger
        .deliver_clear(setup.stores(), &serving(), &held, Utc::now())
        .await;

    assert_eq!(delivered.len(), 1);
    assert_eq!(
        fake.paths(),
        [format!("/v1/apns/production/{TOKEN_B}")],
        "only the phone that does not hold at the desk got the alert"
    );
}

#[tokio::test]
async fn an_alert_push_still_has_no_push_type_header() {
    let (setup, _device, fake, _server) = one_phone("alert-no-push-type", TOKEN_A, 201).await;

    round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;

    let seen = fake.seen.lock().expect("unpoisoned");
    assert_eq!(seen.len(), 1, "one POST");
    let headers = &seen[0].0;
    assert_eq!(header_of(headers, "x-rt-push-type"), None);
    assert_eq!(header_of(headers, "urgency").as_deref(), Some("high"));
    assert_eq!(header_of(headers, "ttl").as_deref(), Some("21600"));
}

#[tokio::test]
async fn a_wait_answered_before_the_owner_leaves_still_skips_held_subscriptions() {
    let (url, fake, _server) = fake_push_service(201, "").await;
    let setup = relay_setup("clear-desk-race", &origin_of(&url));
    let holding = setup.pair(1);
    let unheld = setup.pair(2);
    setup.put_apns(&holding, TOKEN_A);
    setup.put_apns_unheld(&unheld, TOKEN_B);
    let sessions = registry(&setup);
    sessions.insert(idle_record("s1"));
    sessions.update("s1", |record| record.status = SessionStatus::AwaitingInput);
    let mut trigger = trigger();
    trigger.tracker.seed(&sessions.snapshots());
    trigger.held.insert("s1".to_owned());
    // The registry shows s1 answered; its event has not arrived yet.
    sessions.update("s1", |record| record.status = SessionStatus::Working);
    let remote: Arc<dyn Fn() -> RemoteState + Send + Sync> = Arc::new(serving);

    deliver_held(&mut trigger, &sessions, setup.stores(), &remote).await;
    assert_eq!(
        fake.posts(),
        0,
        "the answered session's held push is not sent"
    );

    let (_, answered) = update("working");
    let step = trigger.step(answered, &sessions);
    assert!(
        matches!(&step, Step::Clear(clear) if clear.held_at_desk),
        "the wait's push never reached the held phone: {step:?}"
    );
    if let Step::Clear(clear) = &step {
        trigger
            .deliver_clear(setup.stores(), &serving(), clear, Utc::now())
            .await;
    }
    assert_eq!(
        fake.paths(),
        [format!("/v1/apns/production/{TOKEN_B}")],
        "the clear skips the phone that holds at the desk"
    );
}

#[tokio::test]
async fn a_throttled_clear_leaves_the_next_alert_unblocked() {
    let (setup, _device, fake, _server) = one_phone("clear-throttled", TOKEN_A, 429).await;
    let mut trigger = trigger();

    trigger
        .deliver_clear(setup.stores(), &serving(), &clear(0), Utc::now())
        .await;
    assert!(
        trigger.backoff.is_empty(),
        "a clear's answer starts no back-off"
    );
    fake.set_status(201);
    let delivered = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(fake.posts(), 2, "the Needs you alert is still posted");
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].outcome, Outcome::Sent);
}

#[tokio::test]
async fn a_gone_answer_to_a_clear_deletes_the_subscription() {
    let (setup, device, fake, _server) = one_phone("clear-gone", TOKEN_A, 410).await;

    let delivered = trigger()
        .deliver_clear(setup.stores(), &serving(), &clear(0), Utc::now())
        .await;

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
async fn a_throttled_relay_token_backs_off_only_that_phone() {
    let (url, fake, _server) =
        fake_push_service_by_path(&[(TOKEN_A, 429, &[]), (TOKEN_B, 201, &[])]).await;
    let setup = relay_setup("relay-throttled", &origin_of(&url));
    let throttled = setup.pair(1);
    let other = setup.pair(2);
    setup.put_apns(&throttled, TOKEN_A);
    setup.put_apns(&other, TOKEN_B);
    let mut trigger = trigger();

    let first = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;
    assert_eq!(first.len(), 2, "{first:?}");
    assert_eq!(fake.posts(), 2);

    let second = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(
        second,
        vec![Delivery {
            device_id: other,
            outcome: Outcome::Sent
        }],
        "the throttled phone is backed off, the other is not"
    );
    assert_eq!(fake.posts(), 3);
    assert_eq!(
        fake.paths().last().map(String::as_str),
        Some(format!("/v1/apns/production/{TOKEN_B}").as_str())
    );
}
