//! Tests of relay back-off, listener state, notice payloads, and failure counters.

use std::sync::Arc;
use std::time::Duration;

use p256::elliptic_curve::Generate;
use p256::elliptic_curve::sec1::ToSec1Point;
use protocol::{PUSH_NOTICE_VERSION, PushNotice, PushNoticeKind, RemoteState};
use push_crypto::Subscriber;
use tokio::time::Instant;

use super::support::{
    PHONE, TOKEN_A, TOKEN_B, backoff_key, one_device, opened, raised, relay_setup, round, serving,
    setup, snapshot, trigger,
};
use crate::push::send::Outcome;
use crate::push::test_fake::{
    fake_push_service, fake_push_service_by_path, fake_push_service_hooked, fake_push_service_with,
    origin_of,
};
use crate::push::trigger::{
    BACKOFF_FIRST, BACKOFF_MOST, Backoff, Delivery, PushKind, label, notice,
};
use crate::sync::lock;

#[tokio::test]
async fn with_the_listener_not_serving_a_relay_push_names_no_host() {
    let (relay_url, relay_fake, _relay_server) = fake_push_service(201, "").await;
    let setup = relay_setup("relay-not-serving", &origin_of(&relay_url));
    let phone = setup.pair(1);
    let keys = setup.put_apns(&phone, TOKEN_A);

    let delivered = round(
        &mut trigger(),
        &setup,
        &RemoteState::Unknown,
        PushKind::NeedsYou,
    )
    .await;

    assert_eq!(
        delivered,
        vec![Delivery {
            device_id: phone,
            outcome: Outcome::Sent
        }]
    );
    assert_eq!(relay_fake.posts(), 1);
    let seen = relay_fake.seen.lock().expect("unpoisoned");
    assert_eq!(opened(&seen[0].1, &keys).host, None);
}

#[tokio::test]
async fn an_expired_back_off_for_a_gone_token_is_pruned() {
    let (url, _fake, _server) =
        fake_push_service_by_path(&[(TOKEN_A, 503, &[]), (TOKEN_B, 201, &[])]).await;
    let setup = relay_setup("relay-pruned", &origin_of(&url));
    let device = setup.pair(1);
    setup.put_apns(&device, TOKEN_A);
    let mut trigger = trigger();
    round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;
    let keys: Vec<String> = trigger.backoff.keys().cloned().collect();
    assert_eq!(keys.len(), 1, "{keys:?}");
    let gone = keys[0].clone();
    assert!(!gone.contains(TOKEN_A), "the key never carries the token");
    trigger.backoff.get_mut(&gone).expect("backed off").until = Instant::now();
    let running = "https://gone.example#000000000000".to_owned();
    trigger.backoff.insert(
        running.clone(),
        Backoff {
            until: Instant::now() + Duration::from_secs(60),
            delay: BACKOFF_FIRST,
        },
    );

    setup.put_apns(&device, TOKEN_B);
    round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert!(
        !trigger.backoff.contains_key(&gone),
        "the run-out back-off of the replaced token is pruned"
    );
    assert!(
        trigger.backoff.contains_key(&running),
        "a back-off still running is kept"
    );
}

#[test]
fn the_notice_carries_the_alert() {
    let session = snapshot(&serde_json::json!({
        "id": "s1",
        "label": "parser",
        "status": "awaiting_input",
        "status_since": "2026-11-14T12:00:00Z",
    }));

    let built = notice(PushKind::Finished, &session, None, 3, None);

    let finished = PushNotice {
        v: PUSH_NOTICE_VERSION,
        kind: PushNoticeKind::Finished,
        title: "Finished".to_owned(),
        body: "parser".to_owned(),
        session_id: "s1".to_owned(),
        host: None,
        badge: 3,
        waited_since: None,
        waiting: None,
        as_of: None,
    };
    assert_eq!(built, finished, "a Finished notice carries no wait");
    assert_eq!(
        notice(PushKind::NeedsYou, &session, None, 3, None),
        PushNotice {
            kind: PushNoticeKind::NeedsYou,
            title: "Needs you".to_owned(),
            waited_since: session.status_since,
            ..finished
        },
        "a Needs you notice carries its wait's status_since"
    );
    assert!(session.status_since.is_some(), "the fixture has one");
}

#[tokio::test]
async fn a_huge_retry_after_backs_off_at_most_ten_minutes() {
    let setup = setup("huge-retry-after");
    let device = setup.pair(1);
    let (url, fake, _server) =
        fake_push_service_with(429, "", &[("retry-after", "18446744073709551615")]).await;
    setup.relay_to(&url);
    setup.subscribe(&device, PHONE, true, true);
    let mut trigger = trigger();

    let delivered = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert!(
        matches!(delivered[0].outcome, Outcome::Retry { status: 429, .. }),
        "{delivered:?}"
    );
    assert_eq!(fake.posts(), 1);
    let backoff = trigger
        .backoff
        .get(&backoff_key(&url, PHONE))
        .expect("the token is backed off");
    assert!(
        backoff.until <= Instant::now() + BACKOFF_MOST,
        "backed off past ten minutes"
    );
}

#[test]
fn a_long_label_is_cut_so_the_payload_encrypts() {
    let long = snapshot(&serde_json::json!({ "user_label": "x".repeat(4000) }));

    let cut = label(&long);

    assert_eq!(cut.chars().count(), 200, "{cut}");
    assert!(cut.ends_with('…'), "{cut}");
    let body = serde_json::to_vec(&notice(
        PushKind::NeedsYou,
        &long,
        Some("host.tail1234.ts.net"),
        999,
        None,
    ))
    .expect("the notice serializes");
    let secret = p256::SecretKey::try_generate().expect("a P-256 key");
    let subscriber = Subscriber {
        p256dh: secret
            .public_key()
            .to_sec1_point(false)
            .as_bytes()
            .try_into()
            .expect("65 octets"),
        auth: [7; 16],
    };
    push_crypto::encrypt(&subscriber, &body).expect("the payload fits one record");
}

#[tokio::test]
async fn a_gone_answer_after_the_state_unloaded_still_removes_the_subscription() {
    let setup = setup("gone-unloaded");
    let device = setup.pair(1);
    let hook = {
        let push = Arc::clone(&setup.push);
        Box::new(move || lock(&push).unload())
    };
    let (url, fake, _server) = fake_push_service_hooked(410, hook).await;
    setup.relay_to(&url);
    setup.subscribe(&device, PHONE, true, true);

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(delivered[0].outcome, Outcome::Gone);
    assert_eq!(fake.posts(), 1);
    assert_eq!(
        setup.endpoint_of(&device),
        None,
        "the subscription is deleted"
    );
}

#[test]
fn needs_you_ignores_an_abandoned_or_inactive_session() {
    for flag in ["is_abandoned", "is_inactive"] {
        let working = snapshot(&serde_json::json!({ "status": "working", flag: true }));
        let asking = snapshot(&serde_json::json!({ "status": "awaiting_input", flag: true }));
        assert_eq!(raised(&working, &asking), None, "{flag}");
    }
}

#[tokio::test]
async fn any_answer_clears_the_back_off() {
    let (setup, device, url, fake, _server) = one_device("answer-clears", 503).await;
    let mut trigger = trigger();
    let service = backoff_key(&url, PHONE);

    round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;
    let backoff = trigger.backoff.get_mut(&service).expect("backed off");
    assert_eq!(backoff.delay, BACKOFF_FIRST);
    backoff.until = Instant::now();

    fake.set_status(410);
    let gone = round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;
    assert_eq!(gone[0].outcome, Outcome::Gone);

    setup.subscribe(&device, PHONE, true, true);
    fake.set_status(503);
    round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(fake.posts(), 3);
    assert_eq!(
        trigger
            .backoff
            .get(&service)
            .expect("backed off again")
            .delay,
        BACKOFF_FIRST,
        "the 410 ended the back-off, so it starts over"
    );
}

#[tokio::test]
async fn the_failure_counter_forgets_a_replaced_token() {
    let (setup, device, _url, _fake, _server) = one_device("failures-pruned", 201).await;
    let mut trigger = trigger();
    let replaced = (device.clone(), "old".to_owned());
    trigger.failures.insert(replaced.clone(), 1);

    round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;

    assert!(
        !trigger.failures.contains_key(&replaced),
        "the old token's count is dropped"
    );
    assert!(!trigger.failures.contains_key(&(device, PHONE.to_owned())));
}
