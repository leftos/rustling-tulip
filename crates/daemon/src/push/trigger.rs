//! The push trigger: which session changes raise a push (Needs you,
//! Finished), the notice each one carries, and the delivery round that
//! encrypts and posts it to every subscribed device through the push relay
//! and acts on the relay's answers (`docs/plans/mobile-app.md`, "Push").
//!
//! A round takes `Hub::devices` then `Hub::push` to collect its targets and
//! releases `devices` as soon as it holds `push`, so the push state's file
//! I/O runs under `push` alone; it releases `push` before any network call,
//! and takes both again the same way afterwards to delete a subscription its
//! push service dropped.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::StreamExt as _;
use protocol::{
    PUSH_NOTICE_VERSION, PushNotice, PushNoticeKind, RemoteState, SessionMode, SessionSnapshot,
    SessionStatus,
};
use push_crypto::Subscriber;
use reqwest::Url;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{Instant, sleep_until};

use super::relay;
use super::send::{self, Outcome, Post, Profile, PushPolicy};
use super::state::PushState;
use super::store::{Channel, Subscription};
use super::vapid::{JwtCache, VapidKey};
use crate::devices::DeviceStore;
use crate::presence::Presence;
use crate::session::{SessionEvent, SessionRegistry};
use crate::sync::lock;

/// The body of a push whose session has no name but its id.
const PRODUCT_NAME: &str = "Rustling Tulip";

/// The most characters of a session's name a push carries.
const LABEL_MOST: usize = 200;

/// How long a Finished push waits for its session to stay finished on a
/// device whose subscription sets no grace of its own: the default of the
/// desktop's Finished grace (`apps/native/src/notify.rs` `hold_finished`).
const FINISHED_GRACE: Duration = Duration::from_secs(5);

/// The first back-off after a push service throttled, failed or could not be
/// reached; each further one doubles up to [`BACKOFF_MOST`].
const BACKOFF_FIRST: Duration = Duration::from_secs(30);

/// The longest back-off.
const BACKOFF_MOST: Duration = Duration::from_secs(600);

/// Failures in a row after which a subscription is deleted, counted only
/// while its push service accepts another subscription in the same round.
const FAILURES_TO_DELETE: u32 = 5;

/// How many of a round's pushes are in flight at once.
const SENDS_AT_ONCE: usize = 8;

/// What a fallback push encrypts: fixed bytes, never a session's content,
/// sealed to a throwaway key so no phone can open them.
const FALLBACK_PLAINTEXT: &[u8] = b"rustling-tulip fallback test";

/// The topic every fallback push carries, so it never collapses a real
/// session's alert; it keeps Apple's rule (`send::topic`).
const FALLBACK_TOPIC: &str = "rt-fallback-test";

/// One fallback round asked of the push task by a local
/// `SendFallbackPush`; the task answers on `reply`.
pub(crate) struct FallbackRequest {
    pub reply: tokio::sync::oneshot::Sender<FallbackOutcome>,
}

/// What a fallback round did: the relay subscriptions it targeted
/// (`phones`) and how many of them the relay took the push for (`sent`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FallbackOutcome {
    pub phones: u32,
    pub sent: u32,
}

/// Which stored subscriptions a round collects.
#[derive(Debug, Clone, Copy)]
enum Pick<'a> {
    /// An alert's round: the subscriptions whose switch for `kind` is on,
    /// held at the desk while `at_desk`, only the held ones when
    /// `only_held`, and only those of `devices` when it is set.
    Alert {
        kind: PushKind,
        at_desk: bool,
        only_held: bool,
        devices: Option<&'a [String]>,
    },
    /// A fallback round: every relay subscription, whatever its switches
    /// and the desk say.
    Fallback,
    /// A clear round: the relay subscriptions whose Needs you switch is on,
    /// leaving out the ones that hold at the desk when `skip_held`, since
    /// their Needs you push was still held.
    Clear { skip_held: bool },
}

impl Pick<'_> {
    /// Whether the round pushes to `device_id`'s `subscription`; a target
    /// the desk holds back is counted in `held`.
    fn takes(self, device_id: &str, subscription: &Subscription, held: &mut u32) -> bool {
        match self {
            Self::Fallback => is_relay(subscription),
            Self::Clear { skip_held } => clear_takes(subscription, skip_held),
            Self::Alert {
                kind,
                at_desk,
                only_held,
                devices,
            } => {
                devices.is_none_or(|ids| ids.iter().any(|id| id == device_id))
                    && alert_takes(subscription, kind, at_desk, only_held, held)
            }
        }
    }
}

/// Whether `subscription` is a relay channel's.
fn is_relay(subscription: &Subscription) -> bool {
    matches!(
        subscription.channel,
        Channel::Apns { .. } | Channel::Fcm { .. }
    )
}

/// Whether a clear round pushes to `subscription`: a relay channel's with
/// its Needs you switch on, not one that holds at the desk when
/// `skip_held`.
fn clear_takes(subscription: &Subscription, skip_held: bool) -> bool {
    is_relay(subscription) && subscription.needs_you && !(skip_held && subscription.hold_at_desk)
}

/// Whether an alert round pushes to `subscription` ([`Pick::Alert`]); a
/// target the desk holds back is counted in `held`.
fn alert_takes(
    subscription: &Subscription,
    kind: PushKind,
    at_desk: bool,
    only_held: bool,
    held: &mut u32,
) -> bool {
    if !kind.wanted_by(subscription) || (only_held && !subscription.hold_at_desk) {
        return false;
    }
    if at_desk && subscription.hold_at_desk {
        *held += 1;
        return false;
    }
    true
}

/// A subscriber nobody holds the keys of, for a fallback push.
fn stranger() -> anyhow::Result<Subscriber> {
    let keys = push_crypto::InstallKeys::generate()?;
    Subscriber::from_b64url(&keys.p256dh_b64url()?, &keys.auth_b64url())
}

/// What a session change raises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PushKind {
    /// The session started waiting for an answer.
    NeedsYou,
    /// The session's turn ended.
    Finished,
}

impl PushKind {
    /// The notification's title.
    fn title(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Finished => "Finished",
        }
    }

    /// Whether the device's switch for this kind is on.
    fn wanted_by(self, subscription: &Subscription) -> bool {
        match self {
            Self::NeedsYou => subscription.needs_you,
            Self::Finished => subscription.finished,
        }
    }
}

/// What the trigger last saw of a session.
#[derive(Debug, Clone, Copy)]
struct Prior {
    status: SessionStatus,
    background: bool,
    /// Whether the session needed the user ([`needs_you`]).
    needs_you: bool,
    /// The snapshot's `status_since`.
    since: Option<DateTime<Utc>>,
}

impl Prior {
    fn of(snapshot: &SessionSnapshot) -> Self {
        Self {
            status: snapshot.status,
            background: snapshot.background,
            needs_you: needs_you(snapshot),
            since: snapshot.status_since,
        }
    }
}

/// Each session's last seen status, so a snapshot can be judged against the
/// one before it.
#[derive(Debug, Default)]
pub(crate) struct Tracker {
    prior: HashMap<String, Prior>,
}

impl Tracker {
    /// Forget everything and remember `snapshots` as seen: nothing they
    /// show raises a push.
    pub(crate) fn seed<'a>(&mut self, snapshots: impl IntoIterator<Item = &'a SessionSnapshot>) {
        self.prior.clear();
        for snapshot in snapshots {
            self.prior.insert(snapshot.id.clone(), Prior::of(snapshot));
        }
    }

    /// What was last seen of the session while it needed the user; `None`
    /// when it did not, or was never seen.
    fn wait(&self, session_id: &str) -> Option<Prior> {
        self.prior
            .get(session_id)
            .copied()
            .filter(|prior| prior.needs_you)
    }

    /// Forget a removed session.
    pub(crate) fn forget(&mut self, session_id: &str) {
        self.prior.remove(session_id);
    }

    /// Remember `after` and say what it raises against the copy seen
    /// before it. A session seen for the first time raises nothing.
    pub(crate) fn observe(&mut self, after: &SessionSnapshot) -> Option<PushKind> {
        let before = self.prior.insert(after.id.clone(), Prior::of(after))?;
        if finished(before, after) {
            Some(PushKind::Finished)
        } else if needs_you(after) && before.status != SessionStatus::AwaitingInput {
            Some(PushKind::NeedsYou)
        } else {
            None
        }
    }
}

/// When each session's Finished push ends its grace on each device (the
/// phone's counterpart of the desktop's `fold_state` over its held toasts).
/// A raised push is held per device by [`Trigger::hold_raised`], each device
/// waiting its own grace. A hold is only a deadline: what goes out is read
/// from the registry when it is due.
#[derive(Debug, Default)]
struct FinishedHolds {
    /// The Finished pushes raised and not yet held per device: when each
    /// session's was raised.
    raised: HashMap<String, Instant>,
    /// Each session's holds: when each device's grace ends, by device id.
    until: HashMap<String, HashMap<String, Instant>>,
}

impl FinishedHolds {
    /// Note that a session's Finished push was raised `at`, replacing any
    /// hold it had.
    fn raise(&mut self, session_id: &str, at: Instant) {
        self.until.remove(session_id);
        self.raised.insert(session_id.to_owned(), at);
    }

    /// Take the raised pushes not yet held per device.
    fn take_raised(&mut self) -> Vec<(String, Instant)> {
        self.raised.drain().collect()
    }

    /// Hold a session's Finished push for `device_id` until `until`.
    fn hold(&mut self, session_id: &str, device_id: &str, until: Instant) {
        self.until
            .entry(session_id.to_owned())
            .or_default()
            .insert(device_id.to_owned(), until);
    }

    /// Take in a session's newer copy: one that left `Idle` or shows
    /// background work drops every device's hold.
    fn fold(&mut self, snapshot: &SessionSnapshot) {
        if snapshot.status != SessionStatus::Idle || snapshot.background {
            self.forget(&snapshot.id);
        }
    }

    /// Forget a session's holds, raised or held.
    fn forget(&mut self, session_id: &str) {
        self.raised.remove(session_id);
        self.until.remove(session_id);
    }

    /// When the next hold ends; a raised push not yet held is due at once.
    fn next_due(&self) -> Option<Instant> {
        self.raised
            .values()
            .chain(self.until.values().flat_map(HashMap::values))
            .min()
            .copied()
    }

    /// Take the devices whose holds have ended by `now`, by session, each
    /// once; a session's other devices stay held.
    fn due(&mut self, now: Instant) -> Vec<(String, Vec<String>)> {
        let mut due = Vec::new();
        for (session_id, devices) in &mut self.until {
            let mut ended: Vec<String> = devices
                .extract_if(|_, until| *until <= now)
                .map(|(device_id, _)| device_id)
                .collect();
            if !ended.is_empty() {
                ended.sort();
                due.push((session_id.clone(), ended));
            }
        }
        self.until.retain(|_, devices| !devices.is_empty());
        due
    }
}

/// The desktop's Finished rule (`apps/native/src/notify.rs` `finished`):
/// `after` is idle with no background work left and is an agent rather than
/// a plain shell, and `before` was working on a turn a hook confirmed (not
/// one `after` marks `turn_unconfirmed`, such as a `/compact`'s spinner), or
/// idle waiting on background work.
fn finished(before: Prior, after: &SessionSnapshot) -> bool {
    if after.status != SessionStatus::Idle
        || after.background
        || after.mode == SessionMode::PlainShell
    {
        return false;
    }
    (before.status == SessionStatus::Working && !after.turn_unconfirmed)
        || (before.status == SessionStatus::Idle && before.background)
}

/// Whether the session needs the user: awaiting input, neither inactive nor
/// abandoned (the phone's Needs you list).
fn needs_you(snapshot: &SessionSnapshot) -> bool {
    snapshot.status == SessionStatus::AwaitingInput
        && !snapshot.is_inactive
        && !snapshot.is_abandoned
}

/// How many sessions need the user (the phone's Needs you count).
pub(crate) fn needs_you_count<'a>(snapshots: impl IntoIterator<Item = &'a SessionSnapshot>) -> u32 {
    let count = snapshots.into_iter().filter(|s| needs_you(s)).count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// The most session ids a notice names in its `waiting` list: a longer list
/// is left out, with its `as_of`, so the notice stays well inside one push
/// record and the phone keeps the per-session rule.
const WAITING_MOST: usize = 24;

/// The host's sessions in Needs you as one read of the registry saw them:
/// what a Needs you or clear notice names as still waiting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Waiting {
    /// The ids of the sessions in Needs you, sorted.
    pub ids: Vec<String>,
    /// When the registry was read, taken just before the read: a wait that
    /// began later is not covered by `ids`.
    pub as_of: DateTime<Utc>,
}

impl Waiting {
    /// The sessions in Needs you among `snapshots`, read at `as_of`.
    fn of<'a>(
        snapshots: impl IntoIterator<Item = &'a SessionSnapshot>,
        as_of: DateTime<Utc>,
    ) -> Self {
        let mut ids: Vec<String> = snapshots
            .into_iter()
            .filter(|s| needs_you(s))
            .map(|s| s.id.clone())
            .collect();
        ids.sort();
        Self { ids, as_of }
    }

    /// The notice's `waiting` and `as_of`: both absent when the list is
    /// longer than [`WAITING_MOST`].
    fn fields(&self) -> (Option<Vec<String>>, Option<DateTime<Utc>>) {
        if self.ids.len() > WAITING_MOST {
            return (None, None);
        }
        (Some(self.ids.clone()), Some(self.as_of))
    }
}

/// `snapshots` with `snapshot` in place of its session's entry; a session
/// the registry no longer holds is not added back.
fn with_snapshot(
    mut snapshots: Vec<SessionSnapshot>,
    snapshot: &SessionSnapshot,
) -> Vec<SessionSnapshot> {
    if let Some(seen) = snapshots.iter_mut().find(|seen| seen.id == snapshot.id) {
        *seen = snapshot.clone();
    }
    snapshots
}

/// The session's name in a push: its user label, else its label; the
/// product name when the only name it has is its id. A name over
/// [`LABEL_MOST`] characters is cut to that many, the last one `…`, so the
/// payload stays inside one push record.
pub(crate) fn label(snapshot: &SessionSnapshot) -> String {
    let named = |text: &str| !text.trim().is_empty() && text != snapshot.id;
    let name = snapshot
        .user_label
        .as_deref()
        .filter(|text| named(text))
        .or_else(|| Some(snapshot.label.as_str()).filter(|text| named(text)))
        .unwrap_or(PRODUCT_NAME);
    if name.chars().count() <= LABEL_MOST {
        return name.to_owned();
    }
    let mut cut: String = name.chars().take(LABEL_MOST - 1).collect();
    cut.push('…');
    cut
}

/// The tailnet name the listener serves under, without the port: the
/// `host` of a relay push. `None` while the listener is not serving.
fn host_name(state: &RemoteState) -> Option<&str> {
    match state {
        RemoteState::Serving { name, .. } => Some(name),
        _ => None,
    }
}

/// The relay push's plaintext for an alert: the title, the session's label ([`label`]), its id, the tailnet `host` and
/// the Needs you count as the badge; a Needs you notice also carries the
/// session's `status_since`, when its wait began, and the sessions
/// `waiting` names as still in Needs you.
pub(crate) fn notice(
    kind: PushKind,
    session: &SessionSnapshot,
    host: Option<&str>,
    count: u32,
    waiting: Option<&Waiting>,
) -> PushNotice {
    let (notice_kind, waited_since) = match kind {
        PushKind::NeedsYou => (PushNoticeKind::NeedsYou, session.status_since),
        PushKind::Finished => (PushNoticeKind::Finished, None),
    };
    let (waiting, as_of) = match kind {
        PushKind::NeedsYou => waiting.map_or((None, None), Waiting::fields),
        PushKind::Finished => (None, None),
    };
    PushNotice {
        v: PUSH_NOTICE_VERSION,
        kind: notice_kind,
        title: kind.title().to_owned(),
        body: label(session),
        session_id: session.id.clone(),
        host: host.map(str::to_owned),
        badge: count,
        waited_since,
        waiting,
        as_of,
    }
}

/// The relay push's plaintext for `clear`: [`PushNoticeKind::Cleared`] with
/// an empty title and body, the session's id, the tailnet `host`, the Needs
/// you count once the wait ended as the badge, the ended wait's
/// `status_since`, and the sessions still in Needs you.
fn cleared_notice(clear: &Clear, host: Option<&str>) -> PushNotice {
    let (waiting, as_of) = clear.waiting.fields();
    PushNotice {
        v: PUSH_NOTICE_VERSION,
        kind: PushNoticeKind::Cleared,
        title: String::new(),
        body: String::new(),
        session_id: clear.session_id.clone(),
        host: host.map(str::to_owned),
        badge: clear.count,
        waited_since: clear.waited_since,
        waiting,
        as_of,
    }
}

/// `notice` serialized, `None` with a warning when it did not.
fn notice_bytes(notice: &PushNotice) -> Option<Vec<u8>> {
    match serde_json::to_vec(notice) {
        Ok(bytes) => Some(bytes),
        Err(err) => {
            tracing::warn!(
                err = format!("{err:#}"),
                "push: the relay notice did not serialize; no relay push is sent this round"
            );
            None
        }
    }
}

/// A round's plaintext, built once: the relay's [`PushNotice`] JSON, unless
/// it failed to serialize.
struct Plaintexts {
    notice: Option<Vec<u8>>,
}

impl Plaintexts {
    /// The [`notice`] for `alert`.
    fn of(alert: Alert<'_>, remote: &RemoteState) -> Self {
        let notice = notice_bytes(&notice(
            alert.kind,
            alert.session,
            host_name(remote),
            alert.count,
            alert.waiting,
        ));
        Self { notice }
    }

    /// A clear round's plaintext: the [`cleared_notice`].
    fn cleared(clear: &Clear, remote: &RemoteState) -> Self {
        Self {
            notice: notice_bytes(&cleared_notice(clear, host_name(remote))),
        }
    }

    /// A fallback round's plaintext: the fixed [`FALLBACK_PLAINTEXT`].
    fn fallback() -> Self {
        Self {
            notice: Some(FALLBACK_PLAINTEXT.to_vec()),
        }
    }

    /// The plaintext every target is sent, if the round has it.
    fn get(&self) -> Option<&[u8]> {
        self.notice.as_deref()
    }
}

/// The hub's stores a round reads and writes, locked in this order.
#[derive(Clone, Copy)]
pub(crate) struct Stores<'a> {
    /// `Hub::devices`, taken first and released once `push` is held.
    pub devices: &'a Mutex<DeviceStore>,
    /// `Hub::push`, a leaf taken after `devices`; the push state's file
    /// I/O runs under it alone.
    pub push: &'a Mutex<PushState>,
}

/// Lock `Hub::devices`, read its unrevoked ids, lock `Hub::push`, then
/// release `devices`, returning the ids and the `push` guard; the caller
/// loads the state with those ids and does its file I/O under `push` alone.
///
/// `devices` is released only once `push` is held: a revoke whose
/// `remove_device` found the state unloaded changed `devices` before this
/// read, so the first-load sweep drops its subscription, and a revoke after
/// this read waits on `push` and then deletes the subscription from the
/// loaded state.
fn lock_push(stores: Stores<'_>) -> (Option<HashSet<String>>, MutexGuard<'_, PushState>) {
    let devices = lock(stores.devices);
    let paired = super::state::unrevoked_ids(&devices);
    let push = lock(stores.push);
    drop(devices);
    (paired, push)
}

/// One push to deliver.
#[derive(Clone, Copy)]
pub(crate) struct Alert<'a> {
    /// What the session change raised.
    pub kind: PushKind,
    /// The session it is about.
    pub session: &'a SessionSnapshot,
    /// The Needs you count the badge shows.
    pub count: u32,
    /// The sessions in Needs you, read with `count`, that a Needs you notice
    /// names; `None` for a Finished push.
    pub waiting: Option<&'a Waiting>,
    /// Whether the owner was at the desk when the alert was raised, read once
    /// per alert before any `.await`.
    pub at_desk: bool,
    /// Whether only the targets whose `hold_at_desk` is on are pushed to: a
    /// held Needs you push delivered once the owner left the desk, after the
    /// other targets got it the first time.
    pub only_held: bool,
    /// The only devices pushed to, by device id: a Finished push's devices
    /// whose grace has ended. `None` leaves every device in.
    pub devices: Option<&'a [String]>,
}

/// A session that was in Needs you and left it: what its clear round needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Clear {
    /// The session whose wait ended.
    pub session_id: String,
    /// The Needs you count once the wait ended, the badge the phone shows.
    pub count: u32,
    /// Whether the session's Needs you push was still held at the desk when
    /// the wait ended: the subscriptions that hold at the desk never got it.
    pub held_at_desk: bool,
    /// The ended wait's `status_since`, when the session started waiting.
    pub waited_since: Option<DateTime<Utc>>,
    /// The sessions still in Needs you, read with `count`.
    pub waiting: Waiting,
}

/// What one session event raises.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    /// A Needs you push to deliver.
    Alert {
        /// The session it is about.
        session: Box<SessionSnapshot>,
        /// The Needs you count the badge shows.
        count: u32,
        /// The sessions in Needs you, read with `count`.
        waiting: Waiting,
    },
    /// A session's wait ended: a clear to deliver.
    Clear(Clear),
    /// Nothing to send.
    Nothing,
    /// The event stream closed; the task ends.
    End,
}

/// The answer one device's push service gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Delivery {
    pub device_id: String,
    pub outcome: Outcome,
}

/// One subscription a round posts to, with everything it needs once the
/// locks are released.
struct Target {
    device_id: String,
    /// The token the subscription is reached at: the key its failures and a
    /// late "gone" are recorded under.
    address: String,
    url: Url,
    /// The relay's origin: the JWT's audience, and what a round's accepted
    /// pushes are counted by for the failure rule.
    audience: String,
    /// The key the back-off is kept under: the audience and the token's
    /// [`relay::fingerprint`], so one phone's throttling pauses no other
    /// phone. Never logged.
    backoff_key: String,
    subscriber: Subscriber,
    jwt: String,
}

/// Where a target's push goes and how it is signed, before its keys are
/// read: one arm of [`Trigger::target`].
struct Route {
    url: Url,
    audience: String,
    backoff_key: String,
    /// The JWT's `sub`.
    subject: &'static str,
}

/// A round's targets, the daemon's VAPID public key, how many targets the
/// desk held back, and what the store holds.
struct Round {
    public_key: String,
    targets: Vec<Target>,
    held: u32,
    live: Live,
}

/// What a round signs its JWTs with: the daemon's key, its public point
/// (base64url, computed once a round), the relay's origin (`None` when
/// [`send::check_relay`] refused it, when no target is built), and the time.
struct Signer<'a> {
    key: &'a VapidKey,
    public_key: &'a str,
    relay: Option<&'a Url>,
    now: DateTime<Utc>,
}

/// The relay origin a round posts under: `origin` when [`send::check_relay`]
/// admits it, else `None`, warned once for the round.
fn checked_relay(origin: &Url, policy: PushPolicy) -> Option<Url> {
    match send::check_relay(origin, policy) {
        Ok(()) => Some(origin.clone()),
        Err(err) => {
            tracing::warn!(
                err = format!("{err:#}"),
                "push: the relay origin is refused; this round sends no relay push"
            );
            None
        }
    }
}

/// The p256dh and auth keys of any channel.
fn channel_keys(channel: &Channel) -> (&str, &str) {
    match channel {
        Channel::Apns { p256dh, auth, .. } | Channel::Fcm { p256dh, auth, .. } => (p256dh, auth),
    }
}

/// A relay subscription's route: the relay URL for its token, the relay's
/// origin as audience, a per-token back-off key and the fixed product
/// subject. `None` when the round's relay origin was refused, and for an
/// `fcm` subscription until the relay sends FCM (it answers 404 there, which
/// would delete the subscription).
fn relay_route(signer: &Signer<'_>, device_id: &str, channel: &Channel) -> Option<Route> {
    if matches!(channel, Channel::Fcm { .. }) {
        tracing::debug!(
            %device_id,
            "push: the relay has no FCM sender yet; the fcm subscription is skipped"
        );
        return None;
    }
    let origin = signer.relay?;
    let url = relay::relay_url(origin, channel)?;
    let audience = origin.origin().ascii_serialization();
    let backoff_key = relay_backoff_key(&audience, channel);
    Some(Route {
        url,
        audience,
        backoff_key,
        subject: relay::SUBJECT,
    })
}

/// A relay subscription's back-off key under the relay `audience`: the
/// audience and its token's [`relay::fingerprint`], never the token.
fn relay_backoff_key(audience: &str, channel: &Channel) -> String {
    format!("{audience}#{}", relay::fingerprint(channel.address()))
}

/// The back-off key a stored subscription's targets have:
/// [`relay_backoff_key`] under `relay_origin`.
fn backoff_key_of(channel: &Channel, relay_origin: &Url) -> String {
    relay_backoff_key(&relay_origin.origin().ascii_serialization(), channel)
}

/// What the store holds, whichever subscriptions a round pushes to: the
/// back-off keys and the (device id, address) pairs of every stored
/// subscription of a paired device. A back-off or a failure count goes only
/// once its subscription leaves the store.
#[derive(Default)]
struct Live {
    keys: HashSet<String>,
    addresses: HashSet<(String, String)>,
}

impl Live {
    /// The live sets of `subs`, relay keys under `relay_origin`.
    fn of<'s>(subs: impl Iterator<Item = (&'s str, &'s Subscription)>, relay_origin: &Url) -> Self {
        let mut live = Self::default();
        for (device_id, subscription) in subs {
            let channel = &subscription.channel;
            live.keys.insert(backoff_key_of(channel, relay_origin));
            live.addresses
                .insert((device_id.to_owned(), channel.address().to_owned()));
        }
        live
    }
}

/// A push service skipped until `until`.
struct Backoff {
    until: Instant,
    delay: Duration,
}

/// The trigger's own state, owned by its task: the sessions it has seen,
/// the signed tokens, the push services backed off and each subscription's
/// failures in a row. None of it is kept on disk.
pub(crate) struct Trigger {
    /// Each session's last seen status.
    pub tracker: Tracker,
    client: reqwest::Client,
    jwt: JwtCache,
    /// Back-offs by [`Target::backoff_key`]: a push service's origin, or a
    /// relay origin and a token's fingerprint.
    backoff: HashMap<String, Backoff>,
    /// Failures in a row by (device id, address), so a new address starts at
    /// zero.
    failures: HashMap<(String, String), u32>,
    /// The sessions whose Needs you push was held at the desk; it is
    /// delivered to the held subscriptions when the owner leaves, if the
    /// session still needs the user then.
    held: HashSet<String>,
    /// The Finished pushes waiting out their grace.
    finishing: FinishedHolds,
    /// The Finished grace every device waits in place of its own: `None`,
    /// but for a test's.
    finished_grace: Option<Duration>,
}

impl Trigger {
    /// A trigger posting on `client` ([`send::client`]).
    pub(crate) fn new(client: reqwest::Client) -> Self {
        Self {
            tracker: Tracker::default(),
            client,
            jwt: JwtCache::default(),
            backoff: HashMap::new(),
            failures: HashMap::new(),
            held: HashSet::new(),
            finishing: FinishedHolds::default(),
            finished_grace: None,
        }
    }

    /// Hold each raised Finished push for every subscription that wants
    /// Finished, until its raise plus that device's grace
    /// ([`Trigger::grace_of`]).
    fn hold_raised(&mut self, stores: Stores<'_>) {
        let raised = self.finishing.take_raised();
        if raised.is_empty() {
            return;
        }
        let graces = self.finished_graces(stores);
        for (session_id, at) in raised {
            for (device_id, grace) in &graces {
                self.finishing.hold(&session_id, device_id, at + *grace);
            }
        }
    }

    /// Each paired device whose subscription wants Finished, with its grace,
    /// read under the locks [`Trigger::collect`] takes. None when the push
    /// state does not load, since no round could send then either.
    fn finished_graces(&self, stores: Stores<'_>) -> Vec<(String, Duration)> {
        let (paired, mut push) = lock_push(stores);
        let loaded = match push.load(paired.as_ref()) {
            Ok(loaded) => loaded,
            Err(err) => {
                tracing::warn!(
                    err = format!("{err:#}"),
                    "push: the push state did not load; no Finished push is held"
                );
                return Vec::new();
            }
        };
        loaded
            .subs
            .iter()
            .filter(|(id, _)| paired.as_ref().is_none_or(|ids| ids.contains(*id)))
            .filter(|(_, subscription)| PushKind::Finished.wanted_by(subscription))
            .map(|(id, subscription)| (id.to_owned(), self.grace_of(subscription)))
            .collect()
    }

    /// How long `subscription`'s Finished push waits: the test's override,
    /// else its own grace (at most
    /// [`FINISHED_GRACE_MOST_SECS`](crate::push::store::FINISHED_GRACE_MOST_SECS)),
    /// else [`FINISHED_GRACE`].
    fn grace_of(&self, subscription: &Subscription) -> Duration {
        self.finished_grace.unwrap_or_else(|| {
            subscription
                .finished_grace_secs
                .map_or(FINISHED_GRACE, |secs| {
                    let secs = secs.min(crate::push::store::FINISHED_GRACE_MOST_SECS);
                    Duration::from_secs(u64::from(secs))
                })
        })
    }

    /// Push `alert` to every subscribed device whose switch for its kind is
    /// on, signing at `now`, and act on the answers: a dropped subscription
    /// is deleted, a throttled or failing push service or relay token is
    /// backed off. Returns each answer.
    pub(crate) async fn deliver(
        &mut self,
        stores: Stores<'_>,
        remote: &RemoteState,
        alert: Alert<'_>,
        now: DateTime<Utc>,
    ) -> Vec<Delivery> {
        let pick = Pick::Alert {
            kind: alert.kind,
            at_desk: alert.at_desk,
            only_held: alert.only_held,
            devices: alert.devices,
        };
        let Some(mut round) = self.collect(stores, pick, now) else {
            return Vec::new();
        };
        if alert.kind == PushKind::NeedsYou && round.held > 0 {
            self.held.insert(alert.session.id.clone());
        }
        let live = std::mem::take(&mut round.live);
        self.failures.retain(|key, _| live.addresses.contains(key));
        let plaintexts = Plaintexts::of(alert, remote);
        let answers = self
            .send_all(
                round,
                &plaintexts,
                &send::topic(&alert.session.id),
                Profile::Alert,
            )
            .await;
        self.prune_backoff(&live.keys);
        self.apply(stores, answers, Profile::Alert)
    }

    /// Tell every relay phone whose Needs you switch is on that `clear`'s
    /// wait ended, signing at `now`: a background push of the
    /// [`cleared_notice`] under the session's topic, with a `TTL` of 0, so
    /// it is never stored for a phone that is offline. When the wait's push
    /// was still held at the desk, the subscriptions that hold at the desk
    /// never got it and are left out. A backed-off token is skipped. A gone answer deletes the subscription;
    /// no answer starts or extends a back-off or counts as a failure.
    pub(crate) async fn deliver_clear(
        &mut self,
        stores: Stores<'_>,
        remote: &RemoteState,
        clear: &Clear,
        now: DateTime<Utc>,
    ) -> Vec<Delivery> {
        let pick = Pick::Clear {
            skip_held: clear.held_at_desk,
        };
        let Some(mut round) = self.collect(stores, pick, now) else {
            return Vec::new();
        };
        tracing::debug!(
            session = %clear.session_id,
            targets = round.targets.len(),
            "push: a clear round"
        );
        let live = std::mem::take(&mut round.live);
        self.failures.retain(|key, _| live.addresses.contains(key));
        let plaintexts = Plaintexts::cleared(clear, remote);
        let answers = self
            .send_all(
                round,
                &plaintexts,
                &send::topic(&clear.session_id),
                Profile::Background,
            )
            .await;
        self.prune_backoff(&live.keys);
        self.apply(stores, answers, Profile::Background)
    }

    /// Push every stored relay subscription one push its phone cannot open,
    /// signing at `now`: [`FALLBACK_PLAINTEXT`] sealed to a throwaway key
    /// under [`FALLBACK_TOPIC`], whatever the switches and the desk say, so
    /// the relay's fallback alert shows. The answers are acted on as [`Trigger::deliver`] acts on them.
    pub(crate) async fn deliver_fallback(
        &mut self,
        stores: Stores<'_>,
        now: DateTime<Utc>,
    ) -> FallbackOutcome {
        let stranger = match stranger() {
            Ok(stranger) => stranger,
            Err(err) => {
                tracing::warn!(
                    err = format!("{err:#}"),
                    "push: no throwaway key for the fallback push; nothing is sent"
                );
                return FallbackOutcome::default();
            }
        };
        let Some(mut round) = self.collect(stores, Pick::Fallback, now) else {
            return FallbackOutcome::default();
        };
        let live = std::mem::take(&mut round.live);
        self.failures.retain(|key, _| live.addresses.contains(key));
        for target in &mut round.targets {
            target.subscriber = stranger.clone();
        }
        let phones = u32::try_from(round.targets.len()).unwrap_or(u32::MAX);
        let answers = self
            .send_all(
                round,
                &Plaintexts::fallback(),
                FALLBACK_TOPIC,
                Profile::Alert,
            )
            .await;
        self.prune_backoff(&live.keys);
        let delivered = self.apply(stores, answers, Profile::Alert);
        let sent = delivered
            .iter()
            .filter(|delivery| delivery.outcome == Outcome::Sent)
            .count();
        let sent = u32::try_from(sent).unwrap_or(u32::MAX);
        tracing::info!(phones, sent, "push: a fallback round is done");
        FallbackOutcome { phones, sent }
    }

    /// Drop every back-off that has run out and whose key no stored
    /// subscription has, so a token deleted or replaced while backed off
    /// leaves no entry behind.
    fn prune_backoff(&mut self, keys: &HashSet<String>) {
        let now = Instant::now();
        self.backoff
            .retain(|key, backoff| keys.contains(key) || now < backoff.until);
    }

    /// The round's targets: [`lock_push`] reads `devices` and releases it
    /// once `push` is held, and the state is loaded and read under `push`
    /// alone, released when it returns. `pick` says which subscriptions are
    /// targets ([`Pick::takes`]): for an alert, a target whose subscription
    /// holds at the desk is left out while the owner is at it, and counted in
    /// [`Round::held`], so its session can be delivered when the owner
    /// leaves. `None` when the push state does not load.
    fn collect(&mut self, stores: Stores<'_>, pick: Pick<'_>, now: DateTime<Utc>) -> Option<Round> {
        // A push request stores a subscription under `push` alone and
        // undoes it if the device was revoked meanwhile; until it does, the
        // subscription of a device that is not an unrevoked record is skipped.
        let (paired, mut push) = lock_push(stores);
        let policy = push.policy();
        let relay_origin = push.relay_origin().clone();
        let relay = checked_relay(&relay_origin, policy);
        let loaded = match push.load(paired.as_ref()) {
            Ok(loaded) => loaded,
            Err(err) => {
                tracing::warn!(
                    err = format!("{err:#}"),
                    "push: the push state did not load; no push is sent"
                );
                return None;
            }
        };
        let public_key = loaded.key.public_b64url();
        let signer = Signer {
            key: &loaded.key,
            public_key: &public_key,
            relay: relay.as_ref(),
            now,
        };
        let mut targets = Vec::new();
        let mut held = 0_u32;
        let stored = || {
            loaded
                .subs
                .iter()
                .filter(|(id, _)| paired.as_ref().is_none_or(|ids| ids.contains(*id)))
        };
        let live = Live::of(stored(), &relay_origin);
        for (device_id, subscription) in stored() {
            if !pick.takes(device_id, subscription, &mut held) {
                continue;
            }
            match self.target(&signer, device_id, subscription) {
                Ok(Some(target)) => targets.push(target),
                Ok(None) => {}
                Err(err) => tracing::warn!(
                    %device_id,
                    kind = subscription.channel.kind(),
                    err = format!("{err:#}"),
                    "push: the device's subscription cannot be pushed to"
                ),
            }
        }
        if held > 0 {
            tracing::debug!(
                held,
                pick = ?pick,
                "push: the owner is at the desk; the round's held pushes wait for the owner to leave"
            );
        }
        Some(Round {
            public_key,
            targets,
            held,
            live,
        })
    }

    /// The held sessions still present and still needing the user, as their
    /// current snapshots.
    fn held_now(&self, sessions: &SessionRegistry) -> Vec<SessionSnapshot> {
        let snapshots = sessions.snapshots();
        self.held
            .iter()
            .filter_map(|id| snapshots.iter().find(|seen| &seen.id == id).cloned())
            .filter(needs_you)
            .collect()
    }

    /// One subscription as a target: the relay URL built for its token, its
    /// keys read and the JWT for the audience. A subscription is skipped
    /// (`Ok(None)`) while the relay origin is refused.
    fn target(
        &mut self,
        signer: &Signer<'_>,
        device_id: &str,
        subscription: &Subscription,
    ) -> anyhow::Result<Option<Target>> {
        let channel = &subscription.channel;
        let Some(route) = relay_route(signer, device_id, channel) else {
            return Ok(None);
        };
        let (p256dh, auth) = channel_keys(channel);
        let subscriber = Subscriber::from_b64url(p256dh, auth)?;
        let jwt = self.jwt.token(
            signer.key,
            signer.public_key,
            &route.audience,
            route.subject,
            signer.now,
        )?;
        Ok(Some(Target {
            device_id: device_id.to_owned(),
            address: channel.address().to_owned(),
            url: route.url,
            audience: route.audience,
            backoff_key: route.backoff_key,
            subscriber,
            jwt,
        }))
    }

    /// Encrypt every target that is not backed off with the plaintext it
    /// takes, then post them: at most [`SENDS_AT_ONCE`] pushes are in flight
    /// at once, and each back-off key is noted once, after every answer is
    /// in, for an alert profile only. Each POST carries `topic` and
    /// `profile`'s headers. Holds no lock;
    /// returns the answers in target order.
    async fn send_all(
        &mut self,
        round: Round,
        plaintexts: &Plaintexts,
        topic: &str,
        profile: Profile,
    ) -> Vec<(Target, Outcome)> {
        let prepared = self.prepare(round.targets, plaintexts);
        let client = &self.client;
        let public_key = &round.public_key;
        let answers: Vec<(Target, anyhow::Result<Outcome>)> = futures::stream::iter(prepared)
            .map(|(target, body)| async move {
                let post = Post {
                    topic,
                    profile,
                    jwt: &target.jwt,
                    public_key_b64: public_key,
                };
                let answer = send::send(client, &target.url, body, post).await;
                (target, answer)
            })
            .buffered(SENDS_AT_ONCE)
            .collect()
            .await;
        // A background push's answer leaves every back-off as it was.
        if profile == Profile::Alert {
            self.note_round(&answers);
        }
        let mut delivered = Vec::new();
        for (target, answer) in answers {
            match answer {
                Ok(outcome) => delivered.push((target, outcome)),
                Err(err) => {
                    tracing::warn!(device_id = %target.device_id, err = format!("{err:#}"), "push: no answer from the push service");
                }
            }
        }
        delivered
    }

    /// The targets to post, each with its body: a target whose back-off key
    /// is backed off is skipped, and every target when the round has no
    /// plaintext.
    fn prepare(&self, targets: Vec<Target>, plaintexts: &Plaintexts) -> Vec<(Target, Vec<u8>)> {
        let mut prepared = Vec::new();
        for target in targets {
            if self.backed_off(&target.backoff_key) {
                tracing::debug!(device_id = %target.device_id, push_service = %target.audience, "push: the push service is backed off; skipped");
                continue;
            }
            let Some(plaintext) = plaintexts.get() else {
                tracing::debug!(device_id = %target.device_id, "push: no plaintext for the target; skipped");
                continue;
            };
            match push_crypto::encrypt(&target.subscriber, plaintext) {
                Ok(body) => prepared.push((target, body)),
                Err(err) => {
                    tracing::warn!(device_id = %target.device_id, err = format!("{err:#}"), "push: the payload did not encrypt");
                }
            }
        }
        prepared
    }

    /// Note each back-off key's answers once for the round: a key with a
    /// throttled, failed or unreachable answer is backed off once, at the
    /// longest `Retry-After` it asked for; a key whose answers all arrived
    /// and none asked to retry has its back-off cleared.
    fn note_round(&mut self, answers: &[(Target, anyhow::Result<Outcome>)]) {
        let mut keys: Vec<(&str, &str)> = Vec::new();
        for (target, _) in answers {
            if !keys.iter().any(|(key, _)| *key == target.backoff_key) {
                keys.push((target.backoff_key.as_str(), target.audience.as_str()));
            }
        }
        for (key, service) in keys {
            self.note_key(key, service, answers);
        }
    }

    /// One back-off key's answers, noted once for the round; `service` is
    /// its audience, the origin the log names.
    fn note_key(
        &mut self,
        key: &str,
        service: &str,
        answers: &[(Target, anyhow::Result<Outcome>)],
    ) {
        let mut back_off = false;
        let mut longest: Option<(Option<Duration>, &Outcome)> = None;
        let mut first_ok: Option<&Outcome> = None;
        for (_, answer) in answers
            .iter()
            .filter(|(target, _)| target.backoff_key == key)
        {
            match answer {
                Err(_) => back_off = true,
                Ok(outcome @ Outcome::Retry { retry_after, .. }) => {
                    back_off = true;
                    let asked = *retry_after;
                    if longest.is_none_or(|(seen, _)| asked > seen) {
                        longest = Some((asked, outcome));
                    }
                }
                Ok(outcome) => {
                    first_ok.get_or_insert(outcome);
                }
            }
        }
        if back_off {
            self.note_push_service(key, service, longest.map(|(_, outcome)| outcome));
        } else if let Some(outcome) = first_ok {
            self.note_push_service(key, service, Some(outcome));
        }
    }

    /// Whether `key`'s back-off is still running.
    fn backed_off(&self, key: &str) -> bool {
        self.backoff
            .get(key)
            .is_some_and(|backoff| Instant::now() < backoff.until)
    }

    /// Back `key` off when it throttled, failed (`Retry`) or could not be
    /// reached (`None`), for at most [`BACKOFF_MOST`]; any other answer ends
    /// its back-off. The log names `service`, the key's origin, never the key.
    fn note_push_service(&mut self, key: &str, service: &str, outcome: Option<&Outcome>) {
        let retry_after = match outcome {
            Some(Outcome::Retry { retry_after, .. }) => *retry_after,
            None => None,
            Some(_) => {
                self.backoff.remove(key);
                return;
            }
        };
        let delay = self.backoff.get(key).map_or(BACKOFF_FIRST, |backoff| {
            (backoff.delay * 2).min(BACKOFF_MOST)
        });
        let wait = retry_after
            .map_or(delay, |asked| asked.max(delay))
            .min(BACKOFF_MOST);
        tracing::info!(push_service = %service, wait_secs = wait.as_secs(), "push: backing the push service off");
        let now = Instant::now();
        let until = now
            .checked_add(wait)
            .or_else(|| now.checked_add(BACKOFF_MOST))
            .unwrap_or(now);
        self.backoff
            .insert(key.to_owned(), Backoff { until, delay });
    }

    /// Act on the answers: count failures and delete each subscription that
    /// is gone or failed too often, under `push` alone once [`lock_push`]
    /// has read `devices`, loading the state again if it was unloaded since
    /// the round collected. A [`Profile::Background`] round's answers count
    /// no failure: only a gone subscription is deleted.
    fn apply(
        &mut self,
        stores: Stores<'_>,
        answers: Vec<(Target, Outcome)>,
        profile: Profile,
    ) -> Vec<Delivery> {
        let accepted: HashSet<String> = answers
            .iter()
            .filter(|(_, outcome)| *outcome == Outcome::Sent)
            .map(|(target, _)| target.audience.clone())
            .collect();
        let doomed: Vec<&Target> = answers
            .iter()
            .filter(|(target, outcome)| match profile {
                Profile::Alert => self.judge(target, outcome, &accepted),
                Profile::Background => *outcome == Outcome::Gone,
            })
            .map(|(target, _)| target)
            .collect();
        if !doomed.is_empty() {
            let (paired, mut push) = lock_push(stores);
            match push.load(paired.as_ref()).map(|_| ()) {
                Ok(()) => {
                    for target in doomed {
                        push.remove_if_address(&target.device_id, &target.address);
                    }
                }
                Err(err) => tracing::warn!(
                    err = format!("{err:#}"),
                    "push: the push state did not load; a dropped subscription is kept until the next round"
                ),
            }
        }
        answers
            .into_iter()
            .map(|(target, outcome)| Delivery {
                device_id: target.device_id,
                outcome,
            })
            .collect()
    }

    /// Whether `target`'s subscription is to be deleted after `outcome`;
    /// `accepted` holds the push services that took a push this round.
    fn judge(&mut self, target: &Target, outcome: &Outcome, accepted: &HashSet<String>) -> bool {
        let key = (target.device_id.clone(), target.address.clone());
        match outcome {
            Outcome::Sent => {
                self.failures.remove(&key);
                false
            }
            Outcome::Gone => {
                self.failures.remove(&key);
                true
            }
            Outcome::Rejected { status: 403, .. } => {
                tracing::info!(device_id = %target.device_id, "push: the push service refused the daemon's token; the subscription is kept");
                false
            }
            Outcome::Rejected { status, .. } => {
                self.count_failure(&key, *status, accepted.contains(&target.audience))
            }
            Outcome::PayloadTooLarge { .. } | Outcome::Retry { .. } => false,
        }
    }

    /// Count a failure against `key` when its push service accepted another
    /// subscription this round; true at the fifth in a row.
    fn count_failure(&mut self, key: &(String, String), status: u16, counted: bool) -> bool {
        if !counted {
            tracing::info!(device_id = %key.0, status, "push: a failure is not counted: no other subscription on its push service was accepted");
            return false;
        }
        let failures = self.failures.entry(key.clone()).or_insert(0);
        *failures += 1;
        if *failures < FAILURES_TO_DELETE {
            return false;
        }
        tracing::warn!(device_id = %key.0, status, "push: the subscription failed five times in a row; it is deleted");
        self.failures.remove(key);
        true
    }

    /// What one broadcast event raises. A lag re-seeds from the registry and
    /// raises nothing for the missed window, keeping the Finished holds, which
    /// read the registry when they end; a removal is forgotten, and an
    /// update is judged against what was seen before it; the count takes the
    /// event's own snapshot as its session's current state, and an update for
    /// a session the registry no longer holds raises nothing. A Finished raises
    /// no push here: it is held through its grace, and any update first
    /// drops a hold its session no longer earns. No I/O.
    pub(crate) fn step(
        &mut self,
        event: Result<SessionEvent, RecvError>,
        sessions: &SessionRegistry,
    ) -> Step {
        match event {
            Err(RecvError::Lagged(missed)) => {
                tracing::warn!(missed, "push: the session event stream lagged; re-seeded");
                let snapshots = sessions.snapshots();
                self.tracker.seed(&snapshots);
                self.held.retain(|id| {
                    snapshots
                        .iter()
                        .any(|seen| &seen.id == id && needs_you(seen))
                });
                Step::Nothing
            }
            Err(RecvError::Closed) => Step::End,
            Ok(SessionEvent::Updated(snapshot, _origin)) => self.updated(snapshot, sessions),
            Ok(SessionEvent::Removed(id)) => self.removed(id, sessions),
            Ok(_) => Step::Nothing,
        }
    }

    /// What an update raises: a clear when the session was in Needs you
    /// and has left it, else what [`Tracker::observe`] raised. Whether its
    /// Needs you push is still held at the desk is read before the hold is
    /// dropped.
    fn updated(&mut self, snapshot: Box<SessionSnapshot>, sessions: &SessionRegistry) -> Step {
        let wait = self.tracker.wait(&snapshot.id);
        let held_at_desk = self.held.contains(&snapshot.id);
        let waits = needs_you(&snapshot);
        if !waits {
            self.held.remove(&snapshot.id);
        }
        self.finishing.fold(&snapshot);
        let raised = self.tracker.observe(&snapshot);
        if let Some(wait) = wait.filter(|_| !waits) {
            let as_of = Utc::now();
            let snapshots = with_snapshot(sessions.snapshots(), &snapshot);
            return Step::Clear(Clear {
                session_id: snapshot.id,
                count: needs_you_count(snapshots.iter()),
                held_at_desk,
                waited_since: wait.since,
                waiting: Waiting::of(&snapshots, as_of),
            });
        }
        match raised {
            None => Step::Nothing,
            Some(PushKind::Finished) => {
                self.finishing.raise(&snapshot.id, Instant::now());
                Step::Nothing
            }
            Some(PushKind::NeedsYou) => {
                let as_of = Utc::now();
                let snapshots = sessions.snapshots();
                if !snapshots.iter().any(|seen| seen.id == snapshot.id) {
                    return Step::Nothing;
                }
                let snapshots = with_snapshot(snapshots, &snapshot);
                Step::Alert {
                    session: snapshot,
                    count: needs_you_count(snapshots.iter()),
                    waiting: Waiting::of(&snapshots, as_of),
                }
            }
        }
    }

    /// What a removal raises: a clear when the session was in Needs you,
    /// its count taken from the registry without it; nothing otherwise.
    /// The tracker's prior is read before it is forgotten.
    fn removed(&mut self, id: String, sessions: &SessionRegistry) -> Step {
        let wait = self.tracker.wait(&id);
        let held_at_desk = self.held.remove(&id);
        self.finishing.forget(&id);
        self.tracker.forget(&id);
        let Some(wait) = wait else {
            return Step::Nothing;
        };
        let as_of = Utc::now();
        let snapshots = sessions.snapshots();
        let others = || snapshots.iter().filter(|seen| seen.id != id);
        let count = needs_you_count(others());
        let waiting = Waiting::of(others(), as_of);
        Step::Clear(Clear {
            session_id: id,
            count,
            held_at_desk,
            waited_since: wait.since,
            waiting,
        })
    }
}

/// What the push task reads and watches.
pub(crate) struct Sources {
    /// Every session's registry: the event stream and the Needs you count.
    pub sessions: Arc<SessionRegistry>,
    /// `Hub::devices`, taken first.
    pub devices: Arc<Mutex<DeviceStore>>,
    /// `Hub::push`, a leaf taken after `devices`.
    pub push: Arc<Mutex<PushState>>,
    /// The live connections reporting the owner at the desk, a leaf lock read
    /// once per alert.
    pub presence: Arc<Presence>,
    /// The tailnet listener's current state, read once per alert.
    pub remote: Arc<dyn Fn() -> RemoteState + Send + Sync>,
    /// Flips to `true` when the daemon is stopping.
    pub shutdown: tokio::sync::watch::Receiver<bool>,
    /// The fallback rounds asked for, `Hub::fallback_push`'s other end.
    pub fallback: tokio::sync::mpsc::Receiver<FallbackRequest>,
}

/// Run the trigger for the daemon's lifetime, clients or none: every session
/// change it raises a push for is delivered. The HTTP client is built here;
/// a failed build logs and starts nothing.
pub(crate) fn spawn(sources: Sources) -> Option<tokio::task::JoinHandle<()>> {
    let client = match send::client() {
        Ok(client) => client,
        Err(err) => {
            tracing::error!(
                err = format!("{err:#}"),
                "push: the HTTP client did not build; no push is sent until the daemon restarts"
            );
            return None;
        }
    };
    Some(run(Trigger::new(client), sources))
}

/// Start the push task with `trigger`.
fn run(mut trigger: Trigger, sources: Sources) -> tokio::task::JoinHandle<()> {
    let Sources {
        sessions,
        devices,
        push,
        presence,
        remote,
        mut shutdown,
        mut fallback,
    } = sources;
    tokio::spawn(async move {
        let stores = Stores {
            devices: &devices,
            push: &push,
        };
        // Subscribe before seeding, so no change after the seed is lost.
        let mut desk = presence.subscribe();
        let mut events = sessions.subscribe();
        trigger.tracker.seed(&sessions.snapshots());
        if *shutdown.borrow() {
            return;
        }
        loop {
            trigger.hold_raised(stores);
            let next_finished = trigger.finishing.next_due();
            // In arm order: an event waiting is folded before a hold it may
            // drop can end.
            tokio::select! {
                biased;
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return;
                    }
                }
                // A closed channel matches no `Some` and leaves this arm off.
                Some(request) = fallback.recv() => {
                    let outcome = trigger.deliver_fallback(stores, Utc::now()).await;
                    // The asker may have gone; the round stands either way.
                    let _ = request.reply.send(outcome);
                }
                event = events.recv() => match trigger.step(event, &sessions) {
                    Step::Alert { session, count, waiting } => {
                        let alert = Alert {
                            kind: PushKind::NeedsYou,
                            session: &session,
                            count,
                            waiting: Some(&waiting),
                            at_desk: presence.at_desk(),
                            only_held: false,
                            devices: None,
                        };
                        deliver_alert(&mut trigger, stores, &remote, alert).await;
                    }
                    Step::Clear(clear) => {
                        trigger.deliver_clear(stores, &remote(), &clear, Utc::now()).await;
                    }
                    Step::Nothing => {}
                    Step::End => return,
                },
                changed = desk.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    // The owner left the desk: what was held now arrives,
                    // to the subscriptions that held it only.
                    if !*desk.borrow_and_update() {
                        deliver_held(&mut trigger, &sessions, stores, &remote).await;
                    }
                }
                () = sleep_until(next_finished.unwrap_or_else(Instant::now)), if next_finished.is_some() => {
                    deliver_finished(&mut trigger, &sessions, stores, &presence, &remote).await;
                }
            }
        }
    })
}

/// Deliver `alert` as one round, with the listener's state read just before
/// it, so no watch guard or lock is held across an `.await`.
async fn deliver_alert(
    trigger: &mut Trigger,
    stores: Stores<'_>,
    remote: &Arc<dyn Fn() -> RemoteState + Send + Sync>,
    alert: Alert<'_>,
) {
    let remote_state = remote();
    let answered = trigger
        .deliver(stores, &remote_state, alert, Utc::now())
        .await;
    tracing::debug!(
        session = %alert.session.id,
        kind = ?alert.kind,
        only_held = alert.only_held,
        answered = answered.len(),
        "push: a round is done"
    );
}

/// Hold the Finished pushes raised since the last turn, then deliver those
/// whose grace has ended, each to the devices it ended for, read from the
/// registry just before its round: only a session that still exists, reads
/// `Idle` and shows no background work is sent, with the Needs you count as
/// it stands then.
async fn deliver_finished(
    trigger: &mut Trigger,
    sessions: &SessionRegistry,
    stores: Stores<'_>,
    presence: &Presence,
    remote: &Arc<dyn Fn() -> RemoteState + Send + Sync>,
) {
    trigger.hold_raised(stores);
    for (session_id, devices) in trigger.finishing.due(Instant::now()) {
        let snapshots = sessions.snapshots();
        let Some(session) = snapshots.iter().find(|seen| {
            seen.id == session_id && seen.status == SessionStatus::Idle && !seen.background
        }) else {
            continue;
        };
        let alert = Alert {
            kind: PushKind::Finished,
            session,
            count: needs_you_count(&snapshots),
            waiting: None,
            at_desk: presence.at_desk(),
            only_held: false,
            devices: Some(&devices),
        };
        deliver_alert(trigger, stores, remote, alert).await;
    }
}

/// Deliver the held Needs you pushes once the owner left the desk, to the
/// subscriptions whose `hold_at_desk` is on only: the others got the push
/// when it was raised. A session that no longer needs the user or is gone
/// sends nothing. Only a delivered session leaves the held list: every other
/// one stays until its own update or removal drops it, so the clear that
/// ends its wait still knows the held subscriptions never got the push.
async fn deliver_held(
    trigger: &mut Trigger,
    sessions: &SessionRegistry,
    stores: Stores<'_>,
    remote: &Arc<dyn Fn() -> RemoteState + Send + Sync>,
) {
    let sessions_due = trigger.held_now(sessions);
    for session in &sessions_due {
        let as_of = Utc::now();
        let snapshots = sessions.snapshots();
        if !snapshots.iter().any(|seen| seen.id == session.id) {
            continue;
        }
        trigger.held.remove(&session.id);
        let snapshots = with_snapshot(snapshots, session);
        let waiting = Waiting::of(&snapshots, as_of);
        let alert = Alert {
            kind: PushKind::NeedsYou,
            session,
            count: needs_you_count(snapshots.iter()),
            waiting: Some(&waiting),
            at_desk: false,
            only_held: true,
            devices: None,
        };
        deliver_alert(trigger, stores, remote, alert).await;
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests;
