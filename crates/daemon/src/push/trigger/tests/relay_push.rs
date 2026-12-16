//! Tests of push relay delivery to APNs and FCM subscriptions.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use protocol::{PUSH_NOTICE_VERSION, PushNotice, PushNoticeKind};
use tokio::time::Instant;

use super::support::{
    FIRST, PHONE, SECOND, TOKEN_A, backoff_key, one_phone, opened, relay_setup, round, serving,
    setup, trigger,
};
use crate::push::relay;
use crate::push::send::Outcome;
use crate::push::test_fake::{fake_push_service, fake_push_service_by_path, origin_of};
use crate::push::trigger::{BACKOFF_FIRST, Delivery, FALLBACK_TOPIC, FallbackOutcome, PushKind};

/// The `t=` JWT's claims and the `k=` key of a POST's `Authorization`.
fn vapid(headers: &axum::http::HeaderMap) -> (serde_json::Value, String) {
    let authorization = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .expect("an Authorization header");
    let rest = authorization.strip_prefix("vapid t=").expect("vapid t=");
    let (jwt, key) = rest.split_once(", k=").expect(", k=");
    let claims = jwt.split('.').nth(1).expect("a claims part");
    let claims = URL_SAFE_NO_PAD.decode(claims).expect("base64url claims");
    (
        serde_json::from_slice(&claims).expect("JSON claims"),
        key.to_owned(),
    )
}

#[tokio::test]
async fn an_apns_subscription_posts_the_notice_to_the_relay() {
    let (url, fake, _server) = fake_push_service(201, "").await;
    let relay_origin = origin_of(&url);
    let setup = relay_setup("relay-apns", &relay_origin);
    let device = setup.pair(1);
    let keys = setup.put_apns(&device, TOKEN_A);

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(
        delivered,
        vec![Delivery {
            device_id: device,
            outcome: Outcome::Sent
        }]
    );
    assert_eq!(fake.paths(), [format!("/v1/apns/production/{TOKEN_A}")]);
    let seen = fake.seen.lock().expect("unpoisoned");
    let (headers, body) = &seen[0];
    let (claims, key) = vapid(headers);
    assert_eq!(key, setup.public_key());
    assert_eq!(claims["aud"], relay_origin.origin().ascii_serialization());
    assert_eq!(claims["sub"], relay::SUBJECT);
    assert_eq!(
        opened(body, &keys),
        PushNotice {
            v: PUSH_NOTICE_VERSION,
            kind: PushNoticeKind::NeedsYou,
            title: "Needs you".to_owned(),
            body: "parser".to_owned(),
            session_id: "s1".to_owned(),
            host: Some("host.tail1234.ts.net".to_owned()),
            badge: 1,
            waited_since: None,
            waiting: None,
            as_of: None,
        }
    );
}

#[tokio::test]
async fn an_fcm_subscription_is_not_pushed_until_the_relay_sends_fcm() {
    let (url, fake, _server) = fake_push_service(404, "").await;
    let setup = relay_setup("relay-fcm", &origin_of(&url));
    let device = setup.pair(1);
    setup.put_fcm(&device, "cZ1:APA91bHPRgkF");

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::Finished).await;

    assert_eq!(delivered, Vec::new());
    assert_eq!(
        fake.posts(),
        0,
        "nothing is posted to the relay's fcm route"
    );
    assert_eq!(
        setup.endpoint_of(&device).as_deref(),
        Some("cZ1:APA91bHPRgkF"),
        "the subscription is kept"
    );
}

#[tokio::test]
async fn a_back_off_survives_a_round_that_skips_its_subscription() {
    let setup = setup("backoff-skipped");
    let device = setup.pair(1);
    let (url, fake, _server) = fake_push_service(429, "").await;
    setup.relay_to(&url);
    setup.subscribe(&device, PHONE, true, false);
    let mut trigger = trigger();
    let service = backoff_key(&url, PHONE);
    round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;
    trigger.backoff.get_mut(&service).expect("backed off").until = Instant::now();

    let finished = round(&mut trigger, &setup, &serving(), PushKind::Finished).await;

    assert_eq!(finished, Vec::new(), "the finished switch is off");
    assert_eq!(
        trigger.backoff.get(&service).map(|backoff| backoff.delay),
        Some(BACKOFF_FIRST),
        "the run-out back-off of a stored subscription is kept"
    );
    round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;
    assert_eq!(fake.posts(), 2);
    assert_eq!(
        trigger.backoff.get(&service).map(|backoff| backoff.delay),
        Some(BACKOFF_FIRST * 2),
        "the next throttle doubles the kept delay"
    );
}

#[tokio::test]
async fn a_failure_count_survives_a_round_that_skips_its_subscription() {
    let setup = setup("failures-skipped");
    let first = setup.pair(1);
    let second = setup.pair(2);
    let (url, fake, _server) =
        fake_push_service_by_path(&[(FIRST, 201, &[]), (SECOND, 400, &[])]).await;
    setup.relay_to(&url);
    setup.subscribe(&first, FIRST, true, false);
    setup.subscribe(&second, SECOND, true, false);
    let mut trigger = trigger();
    round(&mut trigger, &setup, &serving(), PushKind::NeedsYou).await;
    let key = (second.clone(), SECOND.to_owned());
    assert_eq!(trigger.failures.get(&key), Some(&1), "a counted failure");

    let delivered = round(&mut trigger, &setup, &serving(), PushKind::Finished).await;

    assert_eq!(delivered, Vec::new(), "the finished switches are off");
    assert_eq!(fake.posts(), 2);
    assert_eq!(
        trigger.failures.get(&key),
        Some(&1),
        "the count is unchanged"
    );
}

#[tokio::test]
async fn a_relay_gone_answer_deletes_the_subscription() {
    let (setup, device, fake, _server) = one_phone("relay-gone", TOKEN_A, 410).await;

    let delivered = round(&mut trigger(), &setup, &serving(), PushKind::NeedsYou).await;

    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].outcome, Outcome::Gone);
    assert_eq!(fake.posts(), 1);
    assert_eq!(
        setup.endpoint_of(&device),
        None,
        "the subscription is deleted"
    );
}

// ---- the fallback round ----

#[tokio::test]
async fn the_fallback_round_posts_an_unopenable_push_to_each_relay_phone_only() {
    let (url, fake, _server) = fake_push_service(201, "").await;
    let setup = relay_setup("fallback-round", &origin_of(&url));
    let apns = setup.pair(1);
    let fcm = setup.pair(2);
    // Both switches off, held at the desk: the fallback round ignores them.
    let keys = setup.put_apns_quiet(&apns, TOKEN_A);
    setup.put_fcm(&fcm, "cZ1:APA91bHPRgkF");

    let outcome = trigger().deliver_fallback(setup.stores(), Utc::now()).await;

    assert_eq!(outcome, FallbackOutcome { phones: 1, sent: 1 });
    assert_eq!(
        fake.paths(),
        [format!("/v1/apns/production/{TOKEN_A}")],
        "one post, to the APNs phone; none to the fcm route"
    );
    let seen = fake.seen.lock().expect("unpoisoned");
    let (headers, body) = &seen[0];
    assert!(
        push_crypto::decrypt(body, &keys.secret, &keys.auth).is_err(),
        "the phone's own keys do not open the body"
    );
    assert_eq!(
        headers.get("topic").and_then(|v| v.to_str().ok()),
        Some(FALLBACK_TOPIC)
    );
    assert!(FALLBACK_TOPIC.len() <= 32 && FALLBACK_TOPIC.len() % 4 != 1);
    assert!(
        FALLBACK_TOPIC
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "the topic keeps Apple's rule"
    );
    assert_eq!(
        setup.endpoint_of(&fcm).as_deref(),
        Some("cZ1:APA91bHPRgkF"),
        "the fcm subscription is kept"
    );
}

#[tokio::test]
async fn a_gone_answer_to_a_fallback_push_deletes_the_subscription() {
    let (setup, device, fake, _server) = one_phone("fallback-gone", TOKEN_A, 410).await;

    let outcome = trigger().deliver_fallback(setup.stores(), Utc::now()).await;

    assert_eq!(outcome, FallbackOutcome { phones: 1, sent: 0 });
    assert_eq!(fake.posts(), 1);
    assert_eq!(
        setup.endpoint_of(&device),
        None,
        "the subscription is deleted"
    );
}
