//! Shared helpers for the push trigger tests: setups, push fixtures, and small constructors.

use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use p256::elliptic_curve::Generate;
use p256::elliptic_curve::sec1::ToSec1Point;
use protocol::{PushNotice, RemoteState, SessionSnapshot};
use reqwest::Url;
use tokio::sync::broadcast::error::RecvError;

use crate::devices::DeviceStore;
use crate::paths::Dirs;
use crate::push::relay;
use crate::push::send::client;
use crate::push::state::{PushState, unrevoked_ids};
use crate::push::store::{
    ApnsEnvironment, Channel, SUBSCRIPTIONS_FILE, Subscription, SubscriptionStore,
};
use crate::push::test_fake::{Fake, Server, TESTS, fake_push_service, origin_of};
use crate::push::trigger::{
    Alert, Clear, Delivery, PushKind, Step, Stores, Tracker, Trigger, Waiting,
};
use crate::session::{SessionEvent, SessionRegistry};
use crate::sync::lock;

pub(super) fn snapshot(fields: &serde_json::Value) -> SessionSnapshot {
    let mut session = serde_json::json!({
        "id": "s1",
        "label": "s1",
        "kind": "single",
        "members": [],
        "status": "idle",
        "mode": "interactive",
        "started_at": "2026-01-01T00:00:00Z",
        "exit_code": null,
        "metrics": { "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "last_activity_at": null },
        "recent_actions": [],
        "agent": "claude",
    });
    if let (Some(into), Some(from)) = (session.as_object_mut(), fields.as_object()) {
        into.extend(from.clone());
    }
    serde_json::from_value(session).expect("session fixture")
}

pub(super) fn status(status: &str) -> SessionSnapshot {
    snapshot(&serde_json::json!({ "status": status }))
}

/// A tracker that has already seen `before`, then what `after` raises.
pub(super) fn raised(before: &SessionSnapshot, after: &SessionSnapshot) -> Option<PushKind> {
    let mut tracker = Tracker::default();
    tracker.seed([before]);
    tracker.observe(after)
}

// ---- delivery against the fake relay ----

/// A devices store and a push state over a scratch folder, removed on drop.
pub(super) struct Setup {
    dir: std::path::PathBuf,
    pub(super) devices: Arc<Mutex<DeviceStore>>,
    pub(super) push: Arc<Mutex<PushState>>,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// [`relay_setup`] with a relay origin nothing listens on: a test that
/// never stores a relay subscription posts nothing to it.
pub(super) fn setup(tag: &str) -> Setup {
    relay_setup(tag, &Url::parse("http://127.0.0.1:9").expect("a URL"))
}

/// A [`Setup`] whose push state posts relay pushes under `relay`, a fake
/// relay's loopback origin.
pub(super) fn relay_setup(tag: &str, relay: &Url) -> Setup {
    let dir = std::env::temp_dir().join(format!("rt-push-trigger-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let devices = DeviceStore::load(&dir.join("devices.json"));
    let push = PushState::new(Some(dir.join("push")), TESTS, relay.clone());
    Setup {
        dir,
        devices: Arc::new(Mutex::new(devices)),
        push: Arc::new(Mutex::new(push)),
    }
}

impl Setup {
    pub(super) fn stores(&self) -> Stores<'_> {
        Stores {
            devices: &self.devices,
            push: &self.push,
        }
    }

    /// Pair a device; returns its id.
    pub(super) fn pair(&self, n: u32) -> String {
        issue(&self.devices, n)
    }

    /// Whether `subscriptions.json` holds a subscription for
    /// `device_id`, read from the file without loading the state.
    pub(super) fn filed(&self, device_id: &str) -> bool {
        SubscriptionStore::load(&self.dir.join("push").join(SUBSCRIPTIONS_FILE))
            .get(device_id)
            .is_some()
    }

    /// Post relay pushes to the fake relay at `url` from now on.
    pub(super) fn relay_to(&self, url: &Url) {
        *lock(&self.push) = PushState::new(Some(self.dir.join("push")), TESTS, origin_of(url));
    }

    /// Store an `apns` subscription for `token` with the given switches,
    /// held at the desk.
    pub(super) fn subscribe(&self, device_id: &str, token: &str, needs_you: bool, finished: bool) {
        self.subscribe_holding(device_id, token, needs_you, finished, true);
    }

    /// Set `device_id`'s stored Finished grace.
    pub(super) fn set_grace(&self, device_id: &str, secs: Option<u32>) {
        let devices = lock(&self.devices);
        let mut push = lock(&self.push);
        let subs = &mut push
            .load(unrevoked_ids(&devices).as_ref())
            .expect("load the push state")
            .subs;
        let mut subscription = subs
            .get(device_id)
            .expect("the device is subscribed")
            .clone();
        subscription.finished_grace_secs = secs;
        subs.put(device_id, subscription)
            .expect("store the subscription");
    }

    /// [`Setup::subscribe`] with the at-desk hold switch set.
    pub(super) fn subscribe_holding(
        &self,
        device_id: &str,
        token: &str,
        needs_you: bool,
        finished: bool,
        hold_at_desk: bool,
    ) {
        put(
            &self.devices,
            &self.push,
            device_id,
            token,
            needs_you,
            finished,
            hold_at_desk,
        );
    }

    /// Store an `apns` subscription for `device_id` (both switches on,
    /// held at the desk); returns the phone's keys.
    pub(super) fn put_apns(&self, device_id: &str, token: &str) -> PhoneKeys {
        let keys = phone_keys();
        self.store(
            device_id,
            Channel::Apns {
                token: token.to_owned(),
                environment: ApnsEnvironment::Production,
                p256dh: keys.p256dh.clone(),
                auth: keys.auth_b64.clone(),
            },
        );
        keys
    }

    /// Store an `fcm` subscription for `device_id`; returns the phone's
    /// keys.
    pub(super) fn put_fcm(&self, device_id: &str, token: &str) -> PhoneKeys {
        let keys = phone_keys();
        self.store(
            device_id,
            Channel::Fcm {
                token: token.to_owned(),
                p256dh: keys.p256dh.clone(),
                auth: keys.auth_b64.clone(),
            },
        );
        keys
    }

    /// Store an `apns` subscription for `device_id` with both switches
    /// off, held at the desk; returns the phone's keys.
    pub(super) fn put_apns_quiet(&self, device_id: &str, token: &str) -> PhoneKeys {
        let keys = phone_keys();
        self.store_switched(
            device_id,
            Channel::Apns {
                token: token.to_owned(),
                environment: ApnsEnvironment::Production,
                p256dh: keys.p256dh.clone(),
                auth: keys.auth_b64.clone(),
            },
            false,
        );
        keys
    }

    fn store(&self, device_id: &str, channel: Channel) {
        self.store_switched(device_id, channel, true);
    }

    /// Store an `apns` subscription for `device_id` with both switches
    /// on, not held at the desk; returns the phone's keys.
    pub(super) fn put_apns_unheld(&self, device_id: &str, token: &str) -> PhoneKeys {
        let keys = phone_keys();
        let devices = lock(&self.devices);
        let mut push = lock(&self.push);
        push.load(unrevoked_ids(&devices).as_ref())
            .expect("load the push state")
            .subs
            .put(
                device_id,
                Subscription {
                    channel: Channel::Apns {
                        token: token.to_owned(),
                        environment: ApnsEnvironment::Production,
                        p256dh: keys.p256dh.clone(),
                        auth: keys.auth_b64.clone(),
                    },
                    needs_you: true,
                    finished: true,
                    hold_at_desk: false,
                    finished_grace_secs: None,
                    created_at: "2026-11-07T00:00:00Z".to_owned(),
                },
            )
            .expect("store the subscription");
        keys
    }

    /// Store `channel` for `device_id` with both switches `on`, held at
    /// the desk.
    fn store_switched(&self, device_id: &str, channel: Channel, on: bool) {
        let devices = lock(&self.devices);
        let mut push = lock(&self.push);
        push.load(unrevoked_ids(&devices).as_ref())
            .expect("load the push state")
            .subs
            .put(
                device_id,
                Subscription {
                    channel,
                    needs_you: on,
                    finished: on,
                    hold_at_desk: true,
                    finished_grace_secs: None,
                    created_at: "2026-11-07T00:00:00Z".to_owned(),
                },
            )
            .expect("store the subscription");
    }

    /// The daemon's VAPID public key, base64url.
    pub(super) fn public_key(&self) -> String {
        let devices = lock(&self.devices);
        let mut push = lock(&self.push);
        push.load(unrevoked_ids(&devices).as_ref())
            .expect("load the push state")
            .key
            .public_b64url()
    }

    pub(super) fn endpoint_of(&self, device_id: &str) -> Option<String> {
        let devices = lock(&self.devices);
        let mut push = lock(&self.push);
        let loaded = push
            .load(unrevoked_ids(&devices).as_ref())
            .expect("load the push state");
        loaded
            .subs
            .get(device_id)
            .map(|sub| sub.channel.address().to_owned())
    }
}

/// Pair (or pair again) the device of peer `n`; returns its id.
pub(super) fn issue(devices: &Mutex<DeviceStore>, n: u32) -> String {
    let peer = tailnet::PeerIdentity {
        stable_id: format!("nPeer{n}"),
        name: format!("phone{n}.tail1234.ts.net"),
        user_id: 2,
        login: "owner@example.com".to_owned(),
    };
    lock(devices)
        .issue(&peer, Utc::now())
        .expect("issue a device token")
        .0
}

/// Store an `apns` subscription for `token` with fresh keys.
pub(super) fn put(
    devices: &Mutex<DeviceStore>,
    push: &Mutex<PushState>,
    device_id: &str,
    token: &str,
    needs_you: bool,
    finished: bool,
    hold_at_desk: bool,
) {
    let secret = p256::SecretKey::try_generate().expect("a P-256 key");
    let p256dh = URL_SAFE_NO_PAD.encode(secret.public_key().to_sec1_point(false).as_bytes());
    let auth = URL_SAFE_NO_PAD.encode(<[u8; 16]>::try_generate().expect("16 random bytes"));
    let devices = lock(devices);
    let mut push = lock(push);
    push.load(unrevoked_ids(&devices).as_ref())
        .expect("load the push state")
        .subs
        .put(
            device_id,
            Subscription {
                channel: Channel::Apns {
                    token: token.to_owned(),
                    environment: ApnsEnvironment::Production,
                    p256dh,
                    auth,
                },
                needs_you,
                finished,
                hold_at_desk,
                finished_grace_secs: None,
                created_at: "2026-11-07T00:00:00Z".to_owned(),
            },
        )
        .expect("store the subscription");
}

/// A phone's key pair and auth secret, the private halves kept so a
/// test can decrypt what it was sent.
pub(super) struct PhoneKeys {
    pub(super) secret: [u8; 32],
    pub(super) auth: [u8; 16],
    pub(super) p256dh: String,
    auth_b64: String,
}

fn phone_keys() -> PhoneKeys {
    let secret = p256::SecretKey::try_generate().expect("a P-256 key");
    let auth = <[u8; 16]>::try_generate().expect("16 random bytes");
    PhoneKeys {
        p256dh: URL_SAFE_NO_PAD.encode(secret.public_key().to_sec1_point(false).as_bytes()),
        auth_b64: URL_SAFE_NO_PAD.encode(auth),
        secret: secret.to_bytes().into(),
        auth,
    }
}

/// The notice a relay POST's `body` decrypts to with `keys`.
pub(super) fn opened(body: &[u8], keys: &PhoneKeys) -> PushNotice {
    let plaintext =
        push_crypto::decrypt(body, &keys.secret, &keys.auth).expect("the body decrypts");
    serde_json::from_slice(&plaintext).expect("a push notice")
}

/// A paired device with an `apns` subscription for `token` on a fake
/// relay answering `code`.
pub(super) async fn one_phone(
    tag: &str,
    token: &str,
    code: u16,
) -> (Setup, String, Arc<Fake>, Server) {
    let (url, fake, server) = fake_push_service(code, "").await;
    let setup = relay_setup(tag, &origin_of(&url));
    let device = setup.pair(1);
    setup.put_apns(&device, token);
    (setup, device, fake, server)
}

pub(super) fn serving() -> RemoteState {
    RemoteState::Serving {
        name: "host.tail1234.ts.net".to_owned(),
        port: 8787,
        cert_expires_at: None,
        cli_slow: false,
    }
}

pub(super) fn session() -> SessionSnapshot {
    snapshot(&serde_json::json!({ "id": "s1", "label": "parser", "status": "awaiting_input" }))
}

pub(super) async fn round(
    trigger: &mut Trigger,
    setup: &Setup,
    remote: &RemoteState,
    kind: PushKind,
) -> Vec<Delivery> {
    let session = session();
    trigger
        .deliver(
            setup.stores(),
            remote,
            Alert {
                kind,
                session: &session,
                count: 1,
                waiting: None,
                at_desk: false,
                only_held: false,
                devices: None,
            },
            Utc::now(),
        )
        .await
}

pub(super) fn trigger() -> Trigger {
    Trigger::new(client().expect("a client"))
}

/// The token most tests' devices subscribe with.
pub(super) const PHONE: &str = "a1b2c3d4";

/// Two devices' tokens, for tests that tell their posts apart.
pub(super) const FIRST: &str = "aa01";

pub(super) const SECOND: &str = "bb02";

/// A paired device subscribed for [`PHONE`] with both switches on, on a
/// fake relay answering `code`.
pub(super) async fn one_device(tag: &str, code: u16) -> (Setup, String, Url, Arc<Fake>, Server) {
    let (url, fake, server) = fake_push_service(code, "").await;
    let setup = relay_setup(tag, &origin_of(&url));
    let device = setup.pair(1);
    setup.subscribe(&device, PHONE, true, true);
    (setup, device, url, fake, server)
}

/// The back-off key of `token`'s pushes to the fake relay at `url`.
pub(super) fn backoff_key(url: &Url, token: &str) -> String {
    format!(
        "{}#{}",
        url.origin().ascii_serialization(),
        relay::fingerprint(token)
    )
}

// ---- relay pushes against a fake relay ----

pub(super) const TOKEN_A: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9";

pub(super) const TOKEN_B: &str = "f9e8d7c6b5a4938271605f4e3d2c1b0af9e8d7c6b5a4938271605f4e3d2c1b0a";

// ---- the clear round ----

/// `s1`'s clear with the badge `count`, not held at the desk.
pub(super) fn clear(count: u32) -> Clear {
    Clear {
        session_id: "s1".to_owned(),
        count,
        held_at_desk: false,
        waited_since: None,
        waiting: waits(&[]),
    }
}

/// `ids` as waiting, read at the epoch.
pub(super) fn waits(ids: &[&str]) -> Waiting {
    Waiting {
        ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        as_of: chrono::DateTime::<Utc>::UNIX_EPOCH,
    }
}

/// `step` with its `as_of` moved to the epoch, so it compares with a
/// step built by hand with [`waits`].
pub(super) fn settled(step: Step) -> Step {
    match step {
        Step::Alert {
            session,
            count,
            waiting,
        } => Step::Alert {
            session,
            count,
            waiting: Waiting {
                as_of: chrono::DateTime::<Utc>::UNIX_EPOCH,
                ..waiting
            },
        },
        Step::Clear(clear) => Step::Clear(Clear {
            waiting: Waiting {
                as_of: chrono::DateTime::<Utc>::UNIX_EPOCH,
                ..clear.waiting
            },
            ..clear
        }),
        other => other,
    }
}

/// `s1`'s `status_since` as the registry holds it now.
pub(super) fn since_of(sessions: &SessionRegistry) -> Option<chrono::DateTime<Utc>> {
    sessions
        .snapshots()
        .iter()
        .find(|seen| seen.id == "s1")
        .and_then(|seen| seen.status_since)
}

// ---- the event step ----

/// A registry over the setup's scratch dir, its sessions folder made.
pub(super) fn registry(setup: &Setup) -> Arc<SessionRegistry> {
    let dirs = Dirs {
        config: setup.dir.clone(),
        state_file: setup.dir.join("state.json"),
        handshake_file: setup.dir.join("daemon.json"),
        remote_config_file: setup.dir.join("remote.json"),
        sessions_dir: setup.dir.join("sessions"),
        worktrees_dir: setup.dir.join("worktrees"),
        binaries_dir: setup.dir.join("binaries"),
        bin_templates: None,
    };
    std::fs::create_dir_all(&dirs.sessions_dir).expect("create sessions dir");
    SessionRegistry::new(dirs)
}

/// The snapshot an update of `s1` to `status` carries, and its event.
pub(super) fn update(status: &str) -> (SessionSnapshot, Result<SessionEvent, RecvError>) {
    let snapshot = snapshot(&serde_json::json!({ "status": status }));
    let event = Ok(SessionEvent::Updated(Box::new(snapshot.clone()), None));
    (snapshot, event)
}
