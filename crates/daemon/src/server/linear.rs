//! The daemon's Linear wiring: the one Linear client every connection and the
//! Dashboard share, the title scan that fetches the issues session titles and
//! labels name, the 5-minute refresh of the issues live sessions name, the
//! answer to [`ClientMessage::GetLinearIssues`], the Linear settings messages
//! (the key, the switch and the Test) and the `LinearContext`,
//! `LinearIssues` and `LinearStatus` broadcasts.
//!
//! The client, its key, the switch, its cache and the identifiers Linear did
//! not know are read and written only under [`LinearHub`]'s one async lock,
//! so while the switch is off no request starts, and the key in use never
//! changes during a fetch. What the clients were last sent (the context, the
//! status and every issue) is mirrored under a plain lock, written while the
//! async lock is held and broadcast under the mirror's lock, so a
//! connection's initial state, read under that lock, never lands after a
//! newer broadcast. The Test's request runs with neither lock held. Other
//! readers of Linear follow the hub's [`LinearFeed`] and borrow its key as a
//! [`LinearLoan`] for requests made without the hub's lock.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context as _;
use chrono::{DateTime, TimeDelta, Utc};
use futures::future::BoxFuture;
use protocol::{
    ClientMessage, DaemonMessage, LinearIssue, LinearKeyState, ReleaseProgress, SessionSnapshot,
    SessionStatus,
};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc, watch};
use tracing::{debug, error, info, warn};

use super::connection::ConnCtx;
use super::{Hub, StateEvent};
use crate::linear::rate::{RateSlot, RateState};
use crate::linear::{
    Failure, LinearCache, LinearClient, LinearContextData, LinearError, LinearReply,
    LinearTransport, ReleaseCounts, ReqwestTransport, identifiers_in,
};
use crate::linear_key::REJECTION_ID;
use crate::session::{SessionEvent, SessionRegistry};
use crate::state::AppState;
use crate::summarizer::keys::Rejections;
use crate::user_env::Secret;

/// The check the account service's base URL passes too.
#[cfg(any(feature = "e2e-loopback-peers", test))]
pub(crate) use super::accounts::is_loopback_origin;

/// The Test's answer when the daemon has no key to test.
const NO_KEY_ERROR: &str = "No Linear API key is set.";
/// The Test's answer on a daemon taken off Linear.
const OFFLINE_ERROR: &str =
    "Linear is turned off for this daemon (RUSTLING_TULIP_LINEAR_OFFLINE=1).";

/// Where the hub chooses its key: the key and its state. It may block on the
/// secret store, so an async caller runs it on a blocking thread.
type KeySource = fn() -> (Option<Secret>, LinearKeyState);

/// How often the issues live sessions name are fetched again.
pub(crate) const REFRESH_TICK: Duration = Duration::from_secs(300);
/// How long an identifier Linear answered without is not asked for again.
const UNKNOWN_TTL: TimeDelta = TimeDelta::minutes(10);
/// How long the title scan leaves an identifier it asked for, whatever came
/// of it: a title that changes many times a second (an agent's spinner)
/// never asks again after a failed batch. The refresh and a hover still do.
const SCAN_RETRY: TimeDelta = TimeDelta::minutes(5);

/// Where the wiring reads the time from: the wall clock, or in tests tokio's
/// clock, so a paused test moves it with `tokio::time::advance`.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Clock {
    System,
    #[cfg(test)]
    Tokio {
        base: DateTime<Utc>,
        start: tokio::time::Instant,
    },
}

impl Clock {
    #[cfg(test)]
    pub(crate) fn tokio() -> Self {
        Self::Tokio {
            base: Utc::now(),
            start: tokio::time::Instant::now(),
        }
    }

    pub(crate) fn now(self) -> DateTime<Utc> {
        match self {
            Self::System => Utc::now(),
            #[cfg(test)]
            Self::Tokio { base, start } => {
                base + TimeDelta::from_std(start.elapsed()).unwrap_or_default()
            }
        }
    }
}

/// The transport of a daemon whose HTTP client could not start: every
/// request fails. It is never called, since such a daemon has no key.
struct NoTransport;

impl LinearTransport for NoTransport {
    fn post<'a>(
        &'a self,
        _key: &'a Secret,
        _body: Value,
    ) -> BoxFuture<'a, Result<LinearReply, LinearError>> {
        Box::pin(async { Err(LinearError::Shape("no HTTP client".to_owned())) })
    }
}

/// A transport that holds in the rate slot the wait each reply asks for, as
/// soon as the reply arrives: for the key of `generation`, or with none for
/// the slot's key, which the service lock its caller holds keeps the one in
/// use.
struct Meter {
    inner: Arc<dyn LinearTransport>,
    rate: Arc<RateSlot>,
    clock: Clock,
    generation: Option<u64>,
}

impl LinearTransport for Meter {
    fn post<'a>(
        &'a self,
        key: &'a Secret,
        body: Value,
    ) -> BoxFuture<'a, Result<LinearReply, LinearError>> {
        Box::pin(async move {
            let held = self.generation.is_none()
                && self
                    .rate
                    .waiting(self.rate.generation(), tokio::time::Instant::now());
            if held {
                return Err(LinearError::Held);
            }
            let reply = self.inner.post(key, body).await?;
            let generation = self.generation.unwrap_or_else(|| self.rate.generation());
            self.rate.report(generation, &reply, epoch_ms(self.clock));
            Ok(reply)
        })
    }
}

/// The time on `clock` in epoch milliseconds.
fn epoch_ms(clock: Clock) -> u64 {
    u64::try_from(clock.now().timestamp_millis()).unwrap_or(0)
}

/// Say at start which endpoint the daemon's Linear requests go to, unless it
/// is Linear's own. A wrong base URL is named without its value.
fn log_endpoint(endpoint: Option<&str>) {
    let offline = std::env::var(crate::linear::OFFLINE_VARIABLE).ok();
    match endpoint {
        Some(crate::linear::ENDPOINT) => {}
        Some(endpoint) => warn!(
            endpoint,
            "built with e2e-loopback-peers: Linear requests go to RUSTLING_TULIP_LINEAR_BASE_URL; never ship this build"
        ),
        None if crate::linear::is_offline(offline.as_deref()) => info!(
            "linear offline: RUSTLING_TULIP_LINEAR_OFFLINE is 1, so this daemon reads no \
             Linear key and never calls Linear"
        ),
        None => warn!(
            "RUSTLING_TULIP_LINEAR_BASE_URL is not a loopback http(s) origin; Linear stays offline"
        ),
    }
}

/// The key source of a daemon that never reads one.
fn no_key() -> (Option<Secret>, LinearKeyState) {
    (None, LinearKeyState::Missing)
}

/// A copy of `key`.
fn copy(key: &Secret) -> Secret {
    Secret::new(key.expose().to_owned())
}

/// Run `source` on a blocking thread; `None` when that thread failed.
async fn choose_key(source: KeySource) -> Option<(Option<Secret>, LinearKeyState)> {
    match tokio::task::spawn_blocking(source).await {
        Ok(chosen) => Some(chosen),
        Err(err) => {
            warn!(error = %err, "linear: choosing the key failed; the key in use stays");
            None
        }
    }
}

/// `LinearContext` as the clients were sent it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct WireContext {
    team_keys: Vec<String>,
    workspace: Option<String>,
    key_configured: bool,
}

impl WireContext {
    /// The context to publish: empty, with no key configured, while the
    /// switch is off, so an older client draws nothing either.
    fn of(service: &Service) -> Self {
        if !service.enabled {
            return Self::default();
        }
        let client = &service.client;
        let data = client.context().cloned().unwrap_or_default();
        Self {
            team_keys: data.team_keys,
            workspace: data.workspace,
            key_configured: client.key_configured(),
        }
    }

    fn message(&self) -> DaemonMessage {
        DaemonMessage::LinearContext {
            team_keys: self.team_keys.clone(),
            workspace: self.workspace.clone(),
            key_configured: self.key_configured,
        }
    }

    fn event(&self) -> StateEvent {
        StateEvent::LinearContext {
            team_keys: self.team_keys.clone(),
            workspace: self.workspace.clone(),
            key_configured: self.key_configured,
        }
    }
}

/// `LinearStatus` as the clients were sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WireStatus {
    enabled: bool,
    key: LinearKeyState,
    workspace_name: Option<String>,
    team_keys: Vec<String>,
    last_error: Option<String>,
    /// Whether the key in use is the saved one.
    key_saved: bool,
}

impl WireStatus {
    fn of(service: &Service) -> Self {
        let data = service.client.context().cloned().unwrap_or_default();
        Self {
            enabled: service.enabled,
            key: service.key_state(),
            workspace_name: data.workspace_name,
            team_keys: data.team_keys,
            last_error: service.last_error.clone(),
            key_saved: service.chosen == LinearKeyState::Stored,
        }
    }

    fn message(&self) -> DaemonMessage {
        DaemonMessage::LinearStatus {
            enabled: self.enabled,
            key: self.key,
            workspace_name: self.workspace_name.clone(),
            team_keys: self.team_keys.clone(),
            last_error: self.last_error.clone(),
            key_saved: self.key_saved,
        }
    }
}

/// What the clients were last sent.
struct Published {
    context: WireContext,
    status: WireStatus,
    issues: HashMap<String, LinearIssue>,
    /// Each release's last counts, by release id.
    releases: HashMap<String, ReleaseCounts>,
    /// The ids of the releases each fetched issue belongs to, by identifier.
    release_ids: HashMap<String, Vec<String>>,
}

/// The client, the switch, the key's state and the identifiers Linear did
/// not know, behind the one lock.
struct Service {
    client: LinearClient,
    /// Each identifier a batch Linear answered came back without, with when.
    unknown: HashMap<String, DateTime<Utc>>,
    /// Each identifier the title scan asked for in the last 5 minutes, with
    /// when; only the scan reads it.
    scan_tried: HashMap<String, DateTime<Utc>>,
    /// The ids of the releases each fetched issue belongs to, by the
    /// identifier it was asked for.
    release_ids: HashMap<String, Vec<String>>,
    /// Each release's last counts, by release id; replaced only by a reply
    /// that carries the release.
    release_counts: HashMap<String, ReleaseCounts>,
    /// Each release id the scan asked counts for in the last 5 minutes, with
    /// when; only the scan reads it.
    counts_tried: HashMap<String, DateTime<Utc>>,
    /// The host's Linear switch; off, no request is made.
    enabled: bool,
    /// The state the key in use was chosen with.
    chosen: LinearKeyState,
    /// The key Linear refused, if it did, until the key changes or a Test
    /// with it succeeds.
    rejections: Rejections,
    /// The display text of the last failed request, until the next success.
    last_error: Option<String>,
    /// Raised each time the key in use changes, so a borrowed key's outcome is
    /// settled only against the key it was lent at.
    generation: u64,
    /// Linear's rate-limit wait, shared with every reader of the hub's key.
    rate: Arc<RateSlot>,
}

impl Service {
    fn new(client: LinearClient, chosen: LinearKeyState, enabled: bool) -> Self {
        Self {
            client,
            unknown: HashMap::new(),
            scan_tried: HashMap::new(),
            release_ids: HashMap::new(),
            release_counts: HashMap::new(),
            counts_tried: HashMap::new(),
            enabled,
            chosen,
            rejections: Rejections::default(),
            last_error: None,
            generation: 0,
            rate: Arc::new(RateSlot::new(0)),
        }
    }

    /// Whether Linear refused the key in use.
    fn key_rejected(&self) -> bool {
        self.client
            .key()
            .is_some_and(|key| self.rejections.is_rejected(REJECTION_ID, key))
    }

    /// Whether a request may be made: the switch is on, a key Linear has not
    /// refused is in use and its rate limit does not hold it.
    fn usable(&self) -> bool {
        self.enabled && self.client.key_configured() && !self.key_rejected() && !self.waiting()
    }

    /// Whether Linear's rate limit holds the key in use now.
    fn waiting(&self) -> bool {
        self.rate
            .waiting(self.generation, tokio::time::Instant::now())
    }

    /// The key's state as clients are told it.
    fn key_state(&self) -> LinearKeyState {
        if self.key_rejected() {
            LinearKeyState::Rejected
        } else {
            self.chosen
        }
    }

    /// Use `key`, chosen with `state`. A different key forgets what the old
    /// one was refused or answered without, so it is asked again, and raises
    /// the generation, dropping the old key's rate-limit wait.
    fn use_key(&mut self, (key, state): (Option<Secret>, LinearKeyState)) {
        if self.client.key().map(Secret::expose) != key.as_ref().map(Secret::expose) {
            self.forget_tries();
            self.generation += 1;
            self.rate.renew(self.generation);
        }
        self.client.set_key(key);
        self.chosen = state;
    }

    /// Forget the identifiers the scan asked for and the ones Linear
    /// answered without, so the next scan and request ask for them again.
    fn forget_tries(&mut self) {
        self.scan_tried.clear();
        self.unknown.clear();
        self.counts_tried.clear();
    }

    /// Record how a request ended: a success clears the last error; a
    /// failure becomes it, and a refused key is remembered.
    fn record(&mut self, failure: Option<&Failure>) {
        let Some(failure) = failure else {
            self.last_error = None;
            return;
        };
        self.last_error = Some(failure.text.clone());
        if failure.rejected
            && let Some(key) = self.client.key()
        {
            self.rejections.reject(REJECTION_ID, key);
        }
    }

    /// Of the scan's `wanted`, the ones it has not asked for in the last 5
    /// minutes, each recorded as asked at `now`.
    fn scan_due(&mut self, wanted: Vec<String>, now: DateTime<Utc>) -> Vec<String> {
        self.scan_tried.retain(|_, since| now - *since < SCAN_RETRY);
        let due: Vec<String> = wanted
            .into_iter()
            .filter(|identifier| !self.scan_tried.contains_key(identifier))
            .collect();
        for identifier in &due {
            self.scan_tried.insert(identifier.clone(), now);
        }
        due
    }

    /// Of `identifiers`, deduplicated, the ones to ask Linear for at `now`:
    /// not answered without in the last 10 minutes, and `due` by the cache.
    fn wanted(
        &mut self,
        identifiers: &[String],
        now: DateTime<Utc>,
        due: impl Fn(&LinearCache, &str) -> bool,
    ) -> Vec<String> {
        self.unknown.retain(|_, since| now - *since < UNKNOWN_TTL);
        let mut wanted: Vec<String> = Vec::new();
        for identifier in identifiers {
            if !wanted.contains(identifier)
                && !self.unknown.contains_key(identifier)
                && due(self.client.cache(), identifier)
            {
                wanted.push(identifier.clone());
            }
        }
        wanted
    }

    /// Ask Linear for `identifiers` at `now`, recording the ones a batch
    /// answered without and how the request ended; nothing is asked while
    /// the switch is off, with no usable key or with no identifier. Returns
    /// the issues and the identifiers that were not asked.
    async fn fetch(
        &mut self,
        identifiers: &[String],
        now: DateTime<Utc>,
    ) -> (Vec<LinearIssue>, Vec<String>) {
        if identifiers.is_empty() || !self.usable() {
            return (Vec::new(), identifiers.to_vec());
        }
        let outcome = self.client.fetch_issues(identifiers, now).await;
        self.record(outcome.failure.as_ref());
        for identifier in outcome.unknown {
            self.unknown.insert(identifier, now);
        }
        self.release_ids.extend(outcome.release_ids);
        (outcome.issues, outcome.unasked)
    }

    /// The ids of the releases the fetched issues of `identifiers` belong
    /// to, deduplicated, to ask counts for at `now`: every one when `every`,
    /// else only those with no counts that the scan did not ask for in the
    /// last 5 minutes, each of those recorded as asked.
    fn counts_due(
        &mut self,
        identifiers: &[String],
        every: bool,
        now: DateTime<Utc>,
    ) -> Vec<String> {
        self.counts_tried
            .retain(|_, since| now - *since < SCAN_RETRY);
        let ids: BTreeSet<String> = identifiers
            .iter()
            .filter_map(|identifier| self.release_ids.get(identifier))
            .flatten()
            .cloned()
            .collect();
        if every {
            return ids.into_iter().collect();
        }
        let due: Vec<String> = ids
            .into_iter()
            .filter(|id| {
                !self.release_counts.contains_key(id) && !self.counts_tried.contains_key(id)
            })
            .collect();
        for id in &due {
            self.counts_tried.insert(id.clone(), now);
        }
        due
    }
}

/// What another reader of Linear needs to know of the hub, kept current.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinearFeed {
    /// Raised each time the key in use changes.
    pub(crate) generation: u64,
    /// Whether the daemon is off Linear.
    pub(crate) offline: bool,
    pub(crate) enabled: bool,
    /// The key's state as clients are told it, so a refused key shows.
    pub(crate) key: LinearKeyState,
    /// The team keys from the client's context, whatever the switch says.
    pub(crate) team_keys: Vec<String>,
    /// Whether the team list was ever fetched with the key in use.
    pub(crate) teams_read: bool,
}

/// A key and the transport to use it with, for requests made without the hub's
/// lock.
pub(crate) struct LinearLoan {
    pub(crate) key: Secret,
    pub(crate) transport: Arc<dyn LinearTransport>,
    generation: u64,
}

impl LinearLoan {
    /// The generation the loan was made at.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
}

/// Why the hub lends no key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoanRefusal {
    /// The daemon is off Linear.
    Offline,
    /// The switch is off.
    Off,
    /// No key is in use.
    NoKey,
    /// Linear refused the key in use.
    KeyRejected,
    /// Linear's rate limit holds the key in use.
    Limited,
}

/// The feed `service` publishes for `offline`.
fn feed_of(service: &Service, offline: bool) -> LinearFeed {
    let context = service.client.context();
    LinearFeed {
        generation: service.generation,
        offline,
        enabled: service.enabled,
        key: service.key_state(),
        team_keys: context.map_or_default(|context| context.team_keys.clone()),
        teams_read: context.is_some(),
    }
}

/// The daemon's one Linear client, its cache and what the clients were last
/// sent. The Dashboard reuses it.
pub(crate) struct LinearHub {
    service: AsyncMutex<Service>,
    published: Mutex<Published>,
    /// The feed other readers follow, written under the service lock by
    /// [`Self::publish`].
    feed: watch::Sender<LinearFeed>,
    clock: Clock,
    /// Where the hub chooses its key after a key change, and where the
    /// 5-minute tick looks for one while none is in use.
    key_source: KeySource,
    /// Whether the daemon is off Linear: `RUSTLING_TULIP_LINEAR_OFFLINE` is
    /// `1`, or an `e2e-loopback-peers` build was given a wrong base URL.
    offline: bool,
    /// The identifiers the Dashboard's live sessions name, which the title
    /// scan and the 5-minute refresh ask for besides the sessions' titles
    /// and labels; the Dashboard alone writes it.
    dashboard: Mutex<BTreeSet<String>>,
    /// Linear's rate-limit wait, the service's, read and written without the
    /// service lock.
    rate: Arc<RateSlot>,
}

impl LinearHub {
    fn new(mut service: Service, clock: Clock, key_source: KeySource, offline: bool) -> Arc<Self> {
        let rate = Arc::clone(&service.rate);
        let meter = Arc::clone(&rate);
        service.client.meter(move |inner| {
            Arc::new(Meter {
                inner,
                rate: meter,
                clock,
                generation: None,
            })
        });
        let published = Published {
            context: WireContext::of(&service),
            status: WireStatus::of(&service),
            issues: HashMap::new(),
            releases: HashMap::new(),
            release_ids: HashMap::new(),
        };
        let (feed, _receiver) = watch::channel(feed_of(&service, offline));
        Arc::new(Self {
            service: AsyncMutex::new(service),
            published: Mutex::new(published),
            feed,
            clock,
            key_source,
            offline,
            dashboard: Mutex::new(BTreeSet::new()),
            rate,
        })
    }

    /// A receiver of the hub's feed, starting at its current value.
    pub(crate) fn feed(&self) -> watch::Receiver<LinearFeed> {
        self.feed.subscribe()
    }

    /// A receiver of Linear's rate-limit wait, starting at its current value.
    pub(crate) fn rate_changes(&self) -> watch::Receiver<RateState> {
        self.rate.subscribe()
    }

    /// Hold the wait `reply`, to a request made with the key of
    /// `generation`, asks for; a wait of a key no longer in use is dropped.
    pub(crate) fn report_rate(&self, generation: u64, reply: &LinearReply) {
        self.rate.report(generation, reply, epoch_ms(self.clock));
    }

    /// The daemon's hub: the key saved in the secret store, else the one
    /// `LINEAR_API_KEY` holds, posting over HTTPS, with the switch at
    /// `enabled`; off Linear ([`crate::linear::configured_endpoint`]), no key
    /// is ever read. Reads the store at once.
    pub(crate) fn live(enabled: bool) -> Arc<Self> {
        let endpoint = crate::linear::configured_endpoint();
        log_endpoint(endpoint.as_deref());
        Self::live_at(endpoint, enabled)
    }

    /// [`Self::live`] posting to `endpoint`; with none the hub is offline for
    /// its whole life: its key source reads neither the store nor the
    /// environment, at start, on a tick or after a key change.
    fn live_at(endpoint: Option<String>, enabled: bool) -> Arc<Self> {
        let offline = endpoint.is_none();
        let key_source: KeySource = if offline {
            no_key
        } else {
            crate::linear_key::current
        };
        // The empty URL of an offline hub is one no request can be sent to.
        match ReqwestTransport::new(endpoint.unwrap_or_default()) {
            Ok(transport) => {
                let (key, state) = key_source();
                let client = LinearClient::new(key, Box::new(transport));
                let service = Service::new(client, state, enabled);
                Self::new(service, Clock::System, key_source, offline)
            }
            Err(err) => {
                error!(
                    error = %format!("{err:#}"),
                    "linear: the HTTP client could not start; Linear stays off until the daemon restarts"
                );
                let client = LinearClient::new(None, Box::new(NoTransport));
                let service = Service::new(client, LinearKeyState::Missing, enabled);
                Self::new(service, Clock::System, no_key, offline)
            }
        }
    }

    /// A hub over `client`, switched on, that never looks for another key,
    /// on tokio's clock; a key it holds reads as saved.
    #[cfg(test)]
    pub(crate) fn with_client(client: LinearClient) -> Arc<Self> {
        let state = if client.key_configured() {
            LinearKeyState::Stored
        } else {
            LinearKeyState::Missing
        };
        Self::new(
            Service::new(client, state, true),
            Clock::tokio(),
            no_key,
            false,
        )
    }

    /// A hub over `client`, switched on, that never looks for another key,
    /// on tokio's clock, reading as offline (`RUSTLING_TULIP_LINEAR_OFFLINE`).
    #[cfg(test)]
    pub(crate) fn with_client_offline(client: LinearClient) -> Arc<Self> {
        let state = if client.key_configured() {
            LinearKeyState::Stored
        } else {
            LinearKeyState::Missing
        };
        Self::new(
            Service::new(client, state, true),
            Clock::tokio(),
            no_key,
            true,
        )
    }

    /// Use `key`, reading as saved, as after a key change, and publish it.
    #[cfg(test)]
    pub(crate) async fn swap_key(
        &self,
        key: Option<Secret>,
        events: &broadcast::Sender<StateEvent>,
    ) {
        let state = if key.is_some() {
            LinearKeyState::Stored
        } else {
            LinearKeyState::Missing
        };
        let mut service = self.service.lock().await;
        service.use_key((key, state));
        self.publish(&service, events);
    }

    /// A test hub's: no key, so nothing is ever posted.
    #[cfg(test)]
    pub(crate) fn without_key() -> Arc<Self> {
        Self::with_client(LinearClient::new(None, Box::new(NoTransport)))
    }

    /// Send `out_tx` the context, the status and every issue the clients
    /// were last sent (none when there is none), under the lock every
    /// broadcast is sent under.
    pub(crate) fn send_current(&self, out_tx: &mpsc::UnboundedSender<DaemonMessage>) {
        let published = crate::sync::lock(&self.published);
        let _ = out_tx.send(published.context.message());
        let _ = out_tx.send(published.status.message());
        if !published.issues.is_empty() {
            let _ = out_tx.send(DaemonMessage::LinearIssues {
                issues: published.issues.values().cloned().collect(),
            });
        }
    }

    /// The team keys the clients were last sent.
    pub(crate) fn team_keys(&self) -> Vec<String> {
        crate::sync::lock(&self.published).context.team_keys.clone()
    }

    /// Replace the identifiers the Dashboard's live sessions name with
    /// `identifiers`; an identifier left out is no longer asked for on their
    /// account.
    pub(crate) fn set_dashboard_identifiers(&self, identifiers: BTreeSet<String>) {
        *crate::sync::lock(&self.dashboard) = identifiers;
    }

    /// The identifiers the Dashboard's live sessions name.
    fn dashboard_identifiers(&self) -> Vec<String> {
        crate::sync::lock(&self.dashboard).iter().cloned().collect()
    }

    /// The copies of `identifiers` the clients were last sent, in the order
    /// asked; an identifier with no copy is left out.
    pub(crate) fn published_copies<'a>(
        &self,
        identifiers: impl IntoIterator<Item = &'a str>,
    ) -> Vec<protocol::LinearIssue> {
        let published = crate::sync::lock(&self.published);
        identifiers
            .into_iter()
            .filter_map(|identifier| published.issues.get(identifier).cloned())
            .collect()
    }

    /// The oldest fetch among the copies of `identifiers` the clients were
    /// last sent; `None` when none of them was sent, and while the switch is
    /// off, the daemon is off Linear or no key Linear accepts is in use, when
    /// no copy is refreshed.
    pub(crate) fn oldest_fetch<'a>(
        &self,
        identifiers: impl IntoIterator<Item = &'a str>,
    ) -> Option<DateTime<Utc>> {
        let published = crate::sync::lock(&self.published);
        if !self.refreshing(&published) {
            return None;
        }
        identifiers
            .into_iter()
            .filter_map(|identifier| published.issues.get(identifier))
            .map(|issue| issue.fetched_at)
            .min()
    }

    /// Whether copies are refreshed: the daemon is on Linear, the switch the
    /// clients were last sent is on and a key Linear accepts is in use.
    fn refreshing(&self, published: &Published) -> bool {
        !self.offline
            && published.status.enabled
            && matches!(
                published.status.key,
                LinearKeyState::Stored | LinearKeyState::Environment
            )
    }

    /// The done and total counts of each open release the copies of
    /// `identifiers` the clients were last sent belong to, by release id, and
    /// that has counts, sorted by name and then id; none while copies are not
    /// refreshed (see [`Self::oldest_fetch`]).
    pub(crate) fn release_progress<'a>(
        &self,
        identifiers: impl IntoIterator<Item = &'a str>,
    ) -> Vec<ReleaseProgress> {
        let published = crate::sync::lock(&self.published);
        if !self.refreshing(&published) {
            return Vec::new();
        }
        let ids: BTreeSet<&str> = identifiers
            .into_iter()
            .filter_map(|identifier| published.release_ids.get(identifier))
            .flatten()
            .map(String::as_str)
            .collect();
        let mut open: Vec<&ReleaseCounts> = ids
            .into_iter()
            .filter_map(|id| published.releases.get(id))
            .filter(|counts| counts.completed_at.is_none())
            .collect();
        open.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        open.into_iter()
            .map(|counts| ReleaseProgress {
                name: counts.name.clone(),
                done: counts.done,
                total: counts.total,
            })
            .collect()
    }

    /// Record `service`'s release counts and each issue's release ids as the
    /// ones the Dashboard reads. Called with the service lock held.
    fn publish_releases(&self, service: &Service) {
        let mut published = crate::sync::lock(&self.published);
        published.releases.clone_from(&service.release_counts);
        published.release_ids.clone_from(&service.release_ids);
    }

    /// Record `issues` as sent and broadcast them; nothing when there are
    /// none. Called with the service lock held.
    fn publish_issues(&self, issues: Vec<LinearIssue>, events: &broadcast::Sender<StateEvent>) {
        if issues.is_empty() {
            return;
        }
        let mut published = crate::sync::lock(&self.published);
        for issue in &issues {
            published
                .issues
                .insert(issue.identifier.clone(), issue.clone());
        }
        let _ = events.send(StateEvent::LinearIssues(issues));
    }

    /// Broadcast the context and the status, each when it differs from the
    /// one last sent, and update the feed, whether or not either changed;
    /// whether the context did. Called with the service lock held.
    fn publish(&self, service: &Service, events: &broadcast::Sender<StateEvent>) -> bool {
        let next = feed_of(service, self.offline);
        let _ = self.feed.send_if_modified(move |current| {
            let changed = *current != next;
            if changed {
                current.clone_from(&next);
            }
            changed
        });
        let context = WireContext::of(service);
        let status = WireStatus::of(service);
        let mut published = crate::sync::lock(&self.published);
        let context_changed = published.context != context;
        if context_changed {
            let _ = events.send(context.event());
            published.context = context;
        }
        if published.status != status {
            let _ = events.send(StateEvent::LinearStatus(Box::new(status.message())));
            published.status = status;
        }
        context_changed
    }

    /// Lend the key and its transport for a request made without the hub's
    /// lock.
    ///
    /// # Errors
    ///
    /// The reason the hub lends no key, checked in [`LoanRefusal`]'s order.
    pub(crate) async fn lend(&self) -> Result<LinearLoan, LoanRefusal> {
        let service = self.service.lock().await;
        if self.offline {
            return Err(LoanRefusal::Offline);
        }
        if !service.enabled {
            return Err(LoanRefusal::Off);
        }
        let Some(key) = service.client.key() else {
            return Err(LoanRefusal::NoKey);
        };
        if service.key_rejected() {
            return Err(LoanRefusal::KeyRejected);
        }
        if service.waiting() {
            return Err(LoanRefusal::Limited);
        }
        Ok(LinearLoan {
            key: copy(key),
            transport: service.client.transport(),
            generation: service.generation,
        })
    }

    /// Record how a request that used `loan` ended and publish it, only while
    /// the key in use is still the one the loan was made at; whether it did.
    pub(crate) async fn settle_loan(
        &self,
        loan: &LinearLoan,
        failure: Option<&Failure>,
        events: &broadcast::Sender<StateEvent>,
    ) -> bool {
        let mut service = self.service.lock().await;
        if service.generation != loan.generation {
            return false;
        }
        service.record(failure);
        self.publish(&service, events);
        true
    }

    /// Fetch the team keys when they are due (never fetched with the key in
    /// use, or more than four minutes old), then broadcast what changed.
    pub(crate) async fn read_teams(&self, events: &broadcast::Sender<StateEvent>) {
        let mut service = self.service.lock().await;
        self.refresh_context(&mut service, events, false).await;
    }

    /// Fetch the team keys when they are due, or at once when `force`,
    /// keeping the last ones when the fetch fails, and broadcast the context
    /// and status on change; whether the context changed. Nothing is asked
    /// while the switch is off or with no usable key.
    async fn refresh_context(
        &self,
        service: &mut Service,
        events: &broadcast::Sender<StateEvent>,
        force: bool,
    ) -> bool {
        let now = self.clock.now();
        if service.usable() && (force || service.client.context_due(now)) {
            match service.client.refresh_context(now).await {
                Ok(()) => service.record(None),
                Err(err) => {
                    warn!(error = %err, "linear: the team keys could not be fetched; the last ones stay");
                    service.record(Some(&Failure::of(&err)));
                }
            }
        }
        self.publish(service, events)
    }

    /// Save the switch at `enabled` in `state.json` and apply it, in one
    /// critical section under the service lock, then broadcast what changed.
    /// The caller refreshes the context and rescans when it turned on.
    ///
    /// # Errors
    ///
    /// `state.json` could not be written; the switch is left as it was, on
    /// disk and in memory.
    pub(crate) async fn set_enabled(
        &self,
        state: &AppState,
        enabled: bool,
        events: &broadcast::Sender<StateEvent>,
    ) -> anyhow::Result<()> {
        let mut service = self.service.lock().await;
        state.set_linear_enabled(enabled)?;
        service.enabled = enabled;
        self.publish(&service, events);
        Ok(())
    }

    /// Save `key`, or delete the saved key when `None`, on a blocking
    /// thread, choose the key again and use it, all in one critical section
    /// under the service lock, then broadcast what changed.
    ///
    /// # Errors
    ///
    /// The key is blank or too long, or the store refused the change or is
    /// out of reach; the key in use is left as it was. No message carries
    /// the key.
    async fn save_key(
        &self,
        key: Option<Secret>,
        events: &broadcast::Sender<StateEvent>,
    ) -> anyhow::Result<()> {
        let mut service = self.service.lock().await;
        let source = self.key_source;
        let chosen = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            match &key {
                Some(key) => crate::linear_key::set(key)?,
                None => crate::linear_key::delete()?,
            }
            Ok(source())
        })
        .await
        .context("the secret store task failed")??;
        service.use_key(chosen);
        self.publish(&service, events);
        Ok(())
    }

    /// Send `out_tx` the status the clients were last sent, under the lock
    /// every broadcast is sent under: the echo of a successful Set.
    fn send_status(&self, out_tx: &mpsc::UnboundedSender<DaemonMessage>) {
        let published = crate::sync::lock(&self.published);
        let _ = out_tx.send(published.status.message());
    }

    /// Check the key in use against Linear now, whatever the switch, the
    /// context cache and the rate-limit wait: the workspace it reaches, or the
    /// error to show. The request runs with no lock held; a rate limit it
    /// meets is held for its key, and its outcome is recorded only while the
    /// same key is still in use, and broadcast on change.
    pub(crate) async fn test(
        &self,
        events: &broadcast::Sender<StateEvent>,
    ) -> Result<LinearContextData, String> {
        if self.offline {
            return Err(OFFLINE_ERROR.to_owned());
        }
        let (key, metered) = {
            let service = self.service.lock().await;
            let metered = Meter {
                inner: service.client.transport(),
                rate: Arc::clone(&self.rate),
                clock: self.clock,
                generation: Some(service.generation),
            };
            (service.client.key().map(copy), metered)
        };
        let Some(key) = key else {
            return Err(NO_KEY_ERROR.to_owned());
        };
        let result = crate::linear::test_key(&metered, &key).await;
        let mut service = self.service.lock().await;
        if service.client.key().map(Secret::expose) == Some(key.expose()) {
            match &result {
                Ok(_) => {
                    if service.key_rejected() {
                        service.forget_tries();
                    }
                    service.rejections = Rejections::default();
                    service.record(None);
                }
                Err(err) => service.record(Some(&Failure::of(err))),
            }
            self.publish(&service, events);
        }
        result.map_err(|err| err.to_string())
    }

    /// Answer a request for `identifiers`: the copies missing or older than a
    /// minute are fetched, unless Linear's rate limit holds the key, when
    /// nothing is. `None` when the fetch broadcast something, which
    /// answers the requester too, and while the switch is off, when nothing
    /// is answered; else the cached copies it named, possibly none, for the
    /// requester alone.
    pub(crate) async fn request(
        &self,
        identifiers: &[String],
        events: &broadcast::Sender<StateEvent>,
    ) -> Option<Vec<LinearIssue>> {
        let mut service = self.service.lock().await;
        if !service.enabled {
            return None;
        }
        let now = self.clock.now();
        let wanted = service.wanted(identifiers, now, |cache, id| cache.needs_fetch(id, now));
        let (fetched, _) = service.fetch(&wanted, now).await;
        self.publish(&service, events);
        self.publish_releases(&service);
        if !fetched.is_empty() {
            self.publish_issues(fetched, events);
            return None;
        }
        let mut cached: Vec<LinearIssue> = Vec::new();
        for identifier in identifiers {
            if let Some(issue) = service.client.cache().get(identifier)
                && !cached.iter().any(|seen| &seen.identifier == identifier)
            {
                cached.push(issue.clone());
            }
        }
        Some(cached)
    }
}

/// Handle the Linear messages `dispatch` routes here, each on a task of its
/// own, so the connection never waits on Linear or on the hub's lock. No log
/// line or reply carries a key.
pub(super) fn handle(hub: &Hub, m: ClientMessage, ctx: &ConnCtx<'_>) {
    match m {
        ClientMessage::GetLinearIssues { identifiers, .. } => {
            spawn_request(hub, ctx.out_tx.clone(), identifiers);
        }
        ClientMessage::SetLinearKey { key, request_id } => {
            let key = key.map(|key| Secret::new(key.0));
            spawn_set(hub, ctx.out_tx.clone(), Change::Key(key), request_id);
        }
        ClientMessage::SetLinearEnabled {
            enabled,
            request_id,
        } => {
            spawn_set(
                hub,
                ctx.out_tx.clone(),
                Change::Enabled(enabled),
                request_id,
            );
        }
        ClientMessage::TestLinear { request_id } => {
            spawn_test(hub, ctx.out_tx.clone(), request_id);
        }
        _ => {
            warn!("linear::handle: a message that is not Linear's was routed here");
        }
    }
}

/// A Linear settings change a client asked for.
enum Change {
    /// Save the key, or delete the saved key when `None`.
    Key(Option<Secret>),
    /// Turn the switch.
    Enabled(bool),
}

/// Make `change` on a task of its own. A success is echoed to the requester
/// with the current status (whatever the broadcast sent everyone), then the
/// context is refreshed and every session rescanned when Linear may now be
/// asked; a refusal is answered to the requester alone.
fn spawn_set(
    hub: &Hub,
    out_tx: mpsc::UnboundedSender<DaemonMessage>,
    change: Change,
    request_id: Option<String>,
) {
    let state = Arc::clone(&hub.state);
    let wiring = Wiring::of(hub);
    tokio::spawn(async move {
        let linear = &wiring.linear;
        let outcome = match change {
            Change::Key(key) => linear.save_key(key, &wiring.events).await.map(|()| true),
            Change::Enabled(enabled) => linear
                .set_enabled(&state, enabled, &wiring.events)
                .await
                .map(|()| enabled),
        };
        match outcome {
            Ok(refresh) => {
                linear.send_status(&out_tx);
                if refresh {
                    wiring.refresh_all().await;
                }
            }
            Err(err) => answer_refusal(&out_tx, &err, request_id),
        }
    });
}

/// Answer [`ClientMessage::GetLinearIssues`] on a task of its own, so a slow
/// Linear never holds up the connection: a fetch is answered by the
/// `LinearIssues` broadcast, a request while the switch is off by nothing,
/// anything else by a `LinearIssues` to the requester alone.
fn spawn_request(
    hub: &Hub,
    out_tx: mpsc::UnboundedSender<DaemonMessage>,
    identifiers: Vec<String>,
) {
    let linear = Arc::clone(&hub.linear);
    let events = hub.state_events.clone();
    tokio::spawn(async move {
        if let Some(issues) = linear.request(&identifiers, &events).await {
            let _ = out_tx.send(DaemonMessage::LinearIssues { issues });
        }
    });
}

/// Answer a refused Set to its requester alone with an `Error` echoing its
/// `request_id` (`None` when it carried none) and code `linear_refused`.
fn answer_refusal(
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
    err: &anyhow::Error,
    request_id: Option<String>,
) {
    warn!(error = %format!("{err:#}"), request_id = request_id.as_deref().unwrap_or(""), "linear request refused");
    let _ = out_tx.send(DaemonMessage::Error {
        message: err.to_string(),
        request_id,
        code: Some(protocol::error_codes::LINEAR_REFUSED.to_owned()),
    });
}

/// Run the Test on its own task, so a slow Linear does not hold up the
/// connection, and answer the requester alone with its `LinearTest`. A
/// successful Test then fetches the team keys at once and scans every
/// session again, so a team added since the last fetch is picked up; a
/// failed one changes nothing more.
fn spawn_test(hub: &Hub, out_tx: mpsc::UnboundedSender<DaemonMessage>, request_id: Option<String>) {
    let wiring = Wiring::of(hub);
    tokio::spawn(async move {
        let result = wiring.linear.test(&wiring.events).await;
        let passed = result.is_ok();
        let reply = match result {
            Ok(data) => DaemonMessage::LinearTest {
                workspace_name: Some(data.workspace_name.or(data.workspace).unwrap_or_default()),
                team_keys: data.team_keys,
                error: None,
                request_id,
            },
            Err(error) => DaemonMessage::LinearTest {
                workspace_name: None,
                team_keys: Vec::new(),
                error: Some(error),
                request_id,
            },
        };
        let _ = out_tx.send(reply);
        if passed {
            // `test` has released the service lock; `refresh_all` takes it
            // afresh, never nested.
            wiring.refresh_all().await;
        }
    });
}

/// The identifiers in `snapshot`'s label, user label and terminal title.
pub(crate) fn session_identifiers(snapshot: &SessionSnapshot, team_keys: &[String]) -> Vec<String> {
    [
        Some(snapshot.label.as_str()),
        snapshot.user_label.as_deref(),
        snapshot.terminal_title.as_deref(),
    ]
    .into_iter()
    .flatten()
    .flat_map(|text| identifiers_in(text, team_keys))
    .collect()
}

/// Whether `snapshot`'s session has a live child.
pub(crate) fn is_live(snapshot: &SessionSnapshot) -> bool {
    !snapshot.is_abandoned
        && !matches!(
            snapshot.status,
            SessionStatus::Stopped | SessionStatus::Error
        )
}

/// What the title scan and the refresh work over.
#[derive(Clone)]
struct Wiring {
    linear: Arc<LinearHub>,
    sessions: Arc<SessionRegistry>,
    events: broadcast::Sender<StateEvent>,
}

impl Wiring {
    fn of(hub: &Hub) -> Self {
        Self {
            linear: Arc::clone(&hub.linear),
            sessions: Arc::clone(&hub.sessions),
            events: hub.state_events.clone(),
        }
    }

    /// Fetch the identifiers in `snapshots`' titles and labels, and the ones
    /// the Dashboard's live sessions name, that have no cached copy, that
    /// Linear did not lately answer without, and that the scan did not ask
    /// for in the last 5 minutes.
    async fn scan(&self, snapshots: &[SessionSnapshot]) {
        let team_keys = self.linear.team_keys();
        let identifiers: Vec<String> = snapshots
            .iter()
            .flat_map(|snapshot| session_identifiers(snapshot, &team_keys))
            .chain(self.linear.dashboard_identifiers())
            .collect();
        if identifiers.is_empty() {
            return;
        }
        let mut service = self.linear.service.lock().await;
        if !service.usable() {
            // Nothing is asked, so nothing is recorded as tried.
            return;
        }
        let now = self.linear.clock.now();
        let wanted = service.wanted(&identifiers, now, |cache, id| cache.get(id).is_none());
        let wanted = service.scan_due(wanted, now);
        let (fetched, unasked) = service.fetch(&wanted, now).await;
        for identifier in &unasked {
            service.scan_tried.remove(identifier);
        }
        self.linear.publish(&service, &self.events);
        self.linear.publish_releases(&service);
        self.linear.publish_issues(fetched, &self.events);
        self.refresh_release_counts(&mut service, false).await;
        // A failed counts request changes the status.
        self.linear.publish(&service, &self.events);
    }

    /// Ask the counts of the releases the Dashboard's issues belong to:
    /// every one when `every`, else only the ones with no counts the scan did
    /// not lately ask for (see [`Service::counts_due`]). A release the reply
    /// carries gets its new counts; any other keeps its last ones. Nothing is
    /// asked with no usable key. Called after the issues are published, with
    /// the service lock held.
    async fn refresh_release_counts(&self, service: &mut Service, every: bool) {
        if !service.usable() {
            return;
        }
        let identifiers = self.linear.dashboard_identifiers();
        let ids = service.counts_due(&identifiers, every, self.linear.clock.now());
        if ids.is_empty() {
            return;
        }
        let outcome = service.client.fetch_release_counts(&ids).await;
        if let Some(failure) = outcome.failure.as_ref() {
            service.record(Some(failure));
        }
        // With `every`, nothing was recorded here: a recorded id was posted
        // by an earlier scan.
        if !every {
            for id in &outcome.unasked {
                service.counts_tried.remove(id);
            }
        }
        for counts in outcome.counts {
            service.release_counts.insert(counts.id.clone(), counts);
        }
        self.linear.publish_releases(service);
    }

    /// After the key or the switch changed, or a Test passed: fetch the context at once and
    /// scan every session again; nothing while off or with no usable key.
    async fn refresh_all(&self) {
        {
            let mut service = self.linear.service.lock().await;
            self.linear
                .refresh_context(&mut service, &self.events, true)
                .await;
            if !service.usable() {
                return;
            }
        }
        self.scan(&self.sessions.snapshots()).await;
    }

    /// One 5-minute pass, nothing while the switch is off: choose the key
    /// again (the store, then the variable) while none is in use, refresh
    /// the team keys when due (scanning every session again when they
    /// changed), then fetch, in one call, every identifier a live session
    /// names, in its title, its labels or the Dashboard's facts, whose copy
    /// is missing or older than a minute.
    async fn tick(&self) {
        let changed = {
            let mut service = self.linear.service.lock().await;
            if !service.enabled {
                return;
            }
            if !service.client.key_configured()
                && let Some(chosen) = choose_key(self.linear.key_source).await
            {
                service.use_key(chosen);
            }
            // Forced, so every tick fetches the team keys even when a Test
            // or a key change fetched them less than a tick ago.
            self.linear
                .refresh_context(&mut service, &self.events, true)
                .await
        };
        if changed {
            self.scan(&self.sessions.snapshots()).await;
        }
        let team_keys = self.linear.team_keys();
        let identifiers: Vec<String> = self
            .sessions
            .snapshots()
            .iter()
            .filter(|snapshot| is_live(snapshot))
            .flat_map(|snapshot| session_identifiers(snapshot, &team_keys))
            .chain(self.linear.dashboard_identifiers())
            .collect();
        if identifiers.is_empty() {
            return;
        }
        let mut service = self.linear.service.lock().await;
        let now = self.linear.clock.now();
        let wanted = service.wanted(&identifiers, now, |cache, id| cache.needs_fetch(id, now));
        let (fetched, _) = service.fetch(&wanted, now).await;
        self.linear.publish(&service, &self.events);
        self.linear.publish_releases(&service);
        self.linear.publish_issues(fetched, &self.events);
        self.refresh_release_counts(&mut service, true).await;
        // A failed counts request changes the status.
        self.linear.publish(&service, &self.events);
    }
}

/// Run one title scan over every session of `hub` now, as the scan task
/// does on start.
#[cfg(test)]
pub(crate) async fn scan_once(hub: &Hub) {
    let wiring = Wiring::of(hub);
    wiring.scan(&wiring.sessions.snapshots()).await;
}

/// Start the title scan for the daemon's life: it fetches the team keys when
/// due, scans every session, then scans each session update; a stream that
/// lagged scans every session again. It subscribes before it returns, so no
/// update after this call is missed.
pub(crate) fn spawn_title_scan(hub: &Hub) -> tokio::task::JoinHandle<()> {
    let wiring = Wiring::of(hub);
    let mut updates = hub.sessions.subscribe();
    tokio::spawn(async move {
        let changed = {
            let mut service = wiring.linear.service.lock().await;
            wiring
                .linear
                .refresh_context(&mut service, &wiring.events, false)
                .await
        };
        debug!(changed, "linear: title scan started");
        wiring.scan(&wiring.sessions.snapshots()).await;
        loop {
            match updates.recv().await {
                Ok(SessionEvent::Updated(snapshot, _)) => {
                    wiring.scan(std::slice::from_ref(&*snapshot)).await;
                }
                Ok(_) => {}
                Err(RecvError::Lagged(skipped)) => {
                    debug!(
                        skipped,
                        "linear: the title scan lagged; scanning every session"
                    );
                    wiring.scan(&wiring.sessions.snapshots()).await;
                }
                Err(RecvError::Closed) => return,
            }
        }
    })
}

/// Start the 5-minute refresh for the daemon's life: it parks while no
/// client is connected, and passes every [`REFRESH_TICK`] while one is, the
/// first time one tick after the first client came.
pub(crate) fn spawn_refresh(
    hub: &Hub,
    mut clients: watch::Receiver<usize>,
) -> tokio::task::JoinHandle<()> {
    let wiring = Wiring::of(hub);
    tokio::spawn(async move {
        loop {
            if clients.wait_for(|count| *count > 0).await.is_err() {
                return;
            }
            let start = tokio::time::Instant::now() + REFRESH_TICK;
            let mut interval = tokio::time::interval_at(start, REFRESH_TICK);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = interval.tick() => wiring.tick().await,
                    changed = clients.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        if *clients.borrow_and_update() == 0 {
                            break;
                        }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use std::cell::Cell;

    use serde_json::json;

    use super::*;
    use crate::linear::test_support::{
        Fake, batch_reply, context_reply, counts_reply, keyed, release_counts_json,
        release_issue_json,
    };
    use crate::plan_hub::test_support::{spent, status};
    use crate::server::connection::AuthKind;
    use crate::server::test_support::{
        HANG_GUARD, ScratchDir, dispatch_on, hello, idle_record, mem_session, next_message,
        test_hub,
    };

    fn ids(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    /// A test hub whose Linear client posts to a fake with a key, the team
    /// keys (`RT`, at `acme`) already fetched; the fake, for more replies.
    async fn keyed_hub(tag: &str) -> (Hub, ScratchDir, Fake) {
        let (mut hub, scratch) = test_hub(tag);
        let fake = Fake::with(vec![Ok(context_reply(&["RT"], "acme"))]);
        let mut client = keyed(&fake);
        client
            .refresh_context(Utc::now())
            .await
            .expect("the context parses");
        hub.linear = LinearHub::with_client(client);
        (hub, scratch, fake)
    }

    /// The identifiers each issue request asked for, sorted, in request
    /// order; the context requests are left out.
    fn asked(fake: &Fake) -> Vec<Vec<String>> {
        fake.requests()
            .iter()
            .filter(|request| {
                !request["query"]
                    .as_str()
                    .is_some_and(|query| query.starts_with("query Context"))
            })
            .map(|request| {
                let mut asked: Vec<String> = request["variables"]
                    .as_object()
                    .expect("the request carries variables")
                    .values()
                    .map(|value| value.as_str().expect("a string").to_owned())
                    .collect();
                asked.sort();
                asked
            })
            .collect()
    }

    fn identifiers_of(issues: &[LinearIssue]) -> Vec<String> {
        let mut identifiers: Vec<String> = issues
            .iter()
            .map(|issue| issue.identifier.clone())
            .collect();
        identifiers.sort();
        identifiers
    }

    /// The next `LinearIssues` broadcast, skipping every other event.
    async fn next_broadcast(events: &mut broadcast::Receiver<StateEvent>) -> Vec<LinearIssue> {
        tokio::time::timeout(HANG_GUARD, async {
            loop {
                if let StateEvent::LinearIssues(issues) =
                    events.recv().await.expect("the state stream is open")
                {
                    return issues;
                }
            }
        })
        .await
        .expect("hung: no LinearIssues broadcast")
    }

    /// The issues of a `LinearIssues` reply, failing on anything else.
    fn issues_of(reply: DaemonMessage) -> Vec<LinearIssue> {
        assert!(
            matches!(reply, DaemonMessage::LinearIssues { .. }),
            "expected LinearIssues, got {reply:?}"
        );
        match reply {
            DaemonMessage::LinearIssues { issues } => issues,
            _ => Vec::new(),
        }
    }

    fn get(names: &[&str]) -> ClientMessage {
        ClientMessage::GetLinearIssues {
            identifiers: ids(names),
            request_id: Some("l1".to_owned()),
        }
    }

    /// The messages a connection is sent after its `Hello`, up to and
    /// including the first one `stop` picks.
    async fn after_hello(hub: &Hub, stop: fn(&DaemonMessage) -> bool) -> Vec<DaemonMessage> {
        let (mut client, _session) = mem_session(hub, AuthKind::Local);
        client.send(&hello(&hub.auth_token, None));
        tokio::time::timeout(HANG_GUARD, async {
            let mut seen = Vec::new();
            loop {
                let message = client.next(true).await.expect("the connection is open");
                let last = stop(&message);
                seen.push(message);
                if last {
                    return seen;
                }
            }
        })
        .await
        .expect("hung: the message never came")
    }

    #[tokio::test]
    async fn welcome_lists_linear_links() {
        let (hub, _scratch) = test_hub("linear-welcome");
        let seen = after_hello(&hub, |message| {
            matches!(message, DaemonMessage::Welcome { .. })
        })
        .await;
        assert!(
            matches!(
                &seen[0],
                DaemonMessage::Welcome { features, .. }
                    if features.iter().any(|f| f == protocol::FEATURE_LINEAR_LINKS)
            ),
            "{seen:?}"
        );
    }

    #[tokio::test]
    async fn linear_context_follows_welcome_with_no_key_configured() {
        let (hub, _scratch) = test_hub("linear-context-no-key");
        let seen = after_hello(&hub, |message| {
            matches!(message, DaemonMessage::LinearContext { .. })
        })
        .await;
        assert!(
            matches!(&seen[0], DaemonMessage::Welcome { .. }),
            "{seen:?}"
        );
        assert!(
            matches!(
                seen.last(),
                Some(DaemonMessage::LinearContext { team_keys, workspace: None, key_configured: false })
                    if team_keys.is_empty()
            ),
            "{seen:?}"
        );
    }

    #[tokio::test]
    async fn a_session_title_naming_an_issue_fetches_it_once_and_broadcasts_it() {
        let (hub, _scratch, fake) = keyed_hub("linear-title-scan").await;
        fake.push(Ok(batch_reply(&ids(&["RT-1"]))));
        let mut events = hub.state_events.subscribe();
        let scan = spawn_title_scan(&hub);

        let mut record = idle_record("s1");
        record.terminal_title = Some("RT-1 fix the thing".to_owned());
        hub.sessions.insert(record);
        let issues = next_broadcast(&mut events).await;
        assert_eq!(identifiers_of(&issues), ids(&["RT-1"]));

        // The same issue named again asks nothing; a new one is fetched.
        hub.sessions.update("s1", |record| {
            record.terminal_title = Some("RT-1 still".to_owned());
        });
        fake.push(Ok(batch_reply(&ids(&["RT-2"]))));
        let mut other = idle_record("s2");
        other.user_label = Some("RT-2".to_owned());
        hub.sessions.insert(other);
        let issues = next_broadcast(&mut events).await;
        assert_eq!(identifiers_of(&issues), ids(&["RT-2"]));
        assert_eq!(asked(&fake), [ids(&["RT-1"]), ids(&["RT-2"])]);
        scan.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_batch_is_not_retried_by_the_title_scan() {
        let (hub, _scratch, fake) = keyed_hub("linear-scan-failed").await;
        fake.push(Err(LinearError::Status(500)));
        let mut events = hub.state_events.subscribe();
        let scan = spawn_title_scan(&hub);
        // Let the scan make its start-up pass over the empty registry, so
        // every session below reaches it as an update, in order.
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }

        let mut record = idle_record("s1");
        record.terminal_title = Some("RT-200 working".to_owned());
        hub.sessions.insert(record);
        for frame in ["⠋", "⠙", "⠹", "⠸", "⠼"].iter().cycle().take(20) {
            hub.sessions.update("s1", |record| {
                record.terminal_title = Some(format!("{frame} RT-200 working"));
            });
        }
        // A sentinel in an exited session: once it is broadcast, the scan has
        // seen every update before it, and the refresh leaves it out.
        fake.push(Ok(batch_reply(&ids(&["RT-201"]))));
        let mut sentinel = idle_record("s2");
        sentinel.terminal_title = Some("RT-201".to_owned());
        sentinel.status = SessionStatus::Stopped;
        hub.sessions.insert(sentinel);
        let issues = next_broadcast(&mut events).await;
        assert_eq!(identifiers_of(&issues), ids(&["RT-201"]));
        assert_eq!(
            asked(&fake),
            [ids(&["RT-200"]), ids(&["RT-201"])],
            "the failed identifier is asked once, however often the title changes"
        );

        // The tick fetches the team keys first, then the issues.
        fake.push(Ok(context_reply(&["RT"], "acme")));
        fake.push(Ok(batch_reply(&ids(&["RT-200"]))));
        let (_clients_tx, clients_rx) = watch::channel(1usize);
        let refresh = spawn_refresh(&hub, clients_rx);
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(REFRESH_TICK).await;
        let issues = next_broadcast(&mut events).await;
        assert_eq!(identifiers_of(&issues), ids(&["RT-200"]));
        assert_eq!(
            asked(&fake),
            [ids(&["RT-200"]), ids(&["RT-201"]), ids(&["RT-200"])],
            "the refresh asks the failed identifier again, once"
        );
        scan.abort();
        refresh.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn a_hover_on_a_copy_younger_than_a_minute_fetches_nothing_and_answers_the_requester() {
        let (hub, _scratch, fake) = keyed_hub("linear-hover-young").await;
        fake.push(Ok(batch_reply(&ids(&["RT-1"]))));
        let mut events = hub.state_events.subscribe();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();

        dispatch_on(&hub, get(&["RT-1"]), 1, &out_tx).await;
        let fetched = next_broadcast(&mut events).await;
        assert_eq!(identifiers_of(&fetched), ids(&["RT-1"]));
        assert!(
            out_rx.try_recv().is_err(),
            "a fetch is answered by the broadcast alone"
        );

        tokio::time::advance(Duration::from_secs(59)).await;
        dispatch_on(&hub, get(&["RT-1"]), 1, &out_tx).await;
        let cached = issues_of(next_message(&mut out_rx).await);
        assert_eq!(cached, fetched, "the requester gets the cached copy");
        assert_eq!(asked(&fake), [ids(&["RT-1"])], "nothing is fetched again");
        assert!(events.try_recv().is_err(), "nothing is broadcast");
    }

    #[tokio::test(start_paused = true)]
    async fn a_hover_on_a_copy_older_than_a_minute_fetches_it_again() {
        let (hub, _scratch, fake) = keyed_hub("linear-hover-old").await;
        fake.push(Ok(batch_reply(&ids(&["RT-1"]))));
        fake.push(Ok(batch_reply(&ids(&["RT-1"]))));
        let mut events = hub.state_events.subscribe();
        let (out_tx, _out_rx) = mpsc::unbounded_channel();

        dispatch_on(&hub, get(&["RT-1"]), 1, &out_tx).await;
        let first = next_broadcast(&mut events).await;
        tokio::time::advance(Duration::from_secs(61)).await;
        dispatch_on(&hub, get(&["RT-1"]), 1, &out_tx).await;
        let second = next_broadcast(&mut events).await;

        assert_eq!(asked(&fake), [ids(&["RT-1"]), ids(&["RT-1"])]);
        assert!(
            second[0].fetched_at > first[0].fetched_at,
            "{first:?} {second:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_identifier_linear_answered_without_is_not_asked_again_for_ten_minutes() {
        let (hub, _scratch, fake) = keyed_hub("linear-unknown").await;
        fake.push(Ok(json!({ "data": { "i0": null } })));
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();

        dispatch_on(&hub, get(&["RT-404"]), 1, &out_tx).await;
        assert_eq!(issues_of(next_message(&mut out_rx).await), []);
        tokio::time::advance(Duration::from_mins(9)).await;
        dispatch_on(&hub, get(&["RT-404"]), 1, &out_tx).await;
        assert_eq!(issues_of(next_message(&mut out_rx).await), []);
        assert_eq!(
            asked(&fake),
            [ids(&["RT-404"])],
            "not asked within 10 minutes"
        );

        tokio::time::advance(Duration::from_mins(2)).await;
        fake.push(Ok(json!({ "data": { "i0": null } })));
        dispatch_on(&hub, get(&["RT-404"]), 1, &out_tx).await;
        assert_eq!(issues_of(next_message(&mut out_rx).await), []);
        assert_eq!(asked(&fake).len(), 2, "asked again after 10 minutes");
    }

    #[tokio::test(start_paused = true)]
    async fn an_identifier_in_a_failed_batch_is_asked_again_on_the_next_request() {
        let (hub, _scratch, fake) = keyed_hub("linear-failed").await;
        fake.push(Err(LinearError::Status(500)));
        let mut events = hub.state_events.subscribe();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();

        dispatch_on(&hub, get(&["RT-1"]), 1, &out_tx).await;
        assert_eq!(
            issues_of(next_message(&mut out_rx).await),
            [],
            "a failed fetch with no copy answers the requester with none"
        );

        fake.push(Ok(batch_reply(&ids(&["RT-1"]))));
        dispatch_on(&hub, get(&["RT-1"]), 1, &out_tx).await;
        let issues = next_broadcast(&mut events).await;
        assert_eq!(identifiers_of(&issues), ids(&["RT-1"]));
        assert_eq!(asked(&fake), [ids(&["RT-1"]), ids(&["RT-1"])]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_refresh_asks_every_live_sessions_identifiers_in_one_batch() {
        let (hub, _scratch, fake) = keyed_hub("linear-refresh").await;
        let mut first = idle_record("s1");
        first.terminal_title = Some("RT-1 fix".to_owned());
        hub.sessions.insert(first);
        let mut second = idle_record("s2");
        second.user_label = Some("RT-2 and https://linear.app/acme/issue/RT-1".to_owned());
        hub.sessions.insert(second);
        let mut exited = idle_record("s3");
        exited.terminal_title = Some("RT-3".to_owned());
        exited.status = SessionStatus::Stopped;
        hub.sessions.insert(exited);
        // The tick fetches the team keys first, then the issues.
        fake.push(Ok(context_reply(&["RT"], "acme")));
        fake.push(Ok(batch_reply(&ids(&["RT-1", "RT-2"]))));
        let mut events = hub.state_events.subscribe();
        let (_clients_tx, clients_rx) = watch::channel(1usize);

        let refresh = spawn_refresh(&hub, clients_rx);
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(Duration::from_secs(299)).await;
        assert_eq!(
            asked(&fake),
            Vec::<Vec<String>>::new(),
            "nothing before the tick"
        );
        tokio::time::advance(Duration::from_secs(1)).await;
        let issues = next_broadcast(&mut events).await;

        assert_eq!(identifiers_of(&issues), ids(&["RT-1", "RT-2"]));
        assert_eq!(
            asked(&fake),
            [ids(&["RT-1", "RT-2"])],
            "one batch, the exited session left out"
        );
        refresh.abort();
    }

    /// A keyed hub whose Dashboard names `RT-1`, an issue in the releases
    /// `vNext` and `v2`, after one scan fetched it and then the counts of
    /// both releases.
    async fn counted_hub(tag: &str) -> (Hub, ScratchDir, Fake) {
        let (hub, scratch, fake) = keyed_hub(tag).await;
        hub.linear
            .set_dashboard_identifiers(BTreeSet::from(["RT-1".to_owned()]));
        let issue = release_issue_json("RT-1", &[("rel-a", "vNext"), ("rel-b", "v2")]);
        fake.push(Ok(json!({ "data": { "i0": issue } })));
        fake.push(Ok(counts_reply(vec![
            release_counts_json("rel-a", "vNext", 11, 18, false),
            release_counts_json("rel-b", "v2", 1, 4, false),
        ])));
        scan_once(&hub).await;
        (hub, scratch, fake)
    }

    fn progress(name: &str, done: u32, total: u32) -> ReleaseProgress {
        ReleaseProgress {
            name: name.to_owned(),
            done,
            total,
        }
    }

    /// The query and the variables of the last request `fake` was sent.
    fn last_request(fake: &Fake) -> (String, Value) {
        let requests = fake.requests();
        let last = requests.last().expect("a request was sent");
        (
            last["query"].as_str().unwrap_or_default().to_owned(),
            last["variables"].clone(),
        )
    }

    #[tokio::test]
    async fn the_hub_asks_counts_for_a_new_release_id() {
        let (hub, _scratch, fake) = counted_hub("linear-release-new").await;

        let (query, variables) = last_request(&fake);
        assert!(query.starts_with("query ReleaseCounts("), "{query}");
        assert_eq!(variables, json!({ "r0": "rel-a", "r1": "rel-b" }));
        assert_eq!(
            hub.linear.release_progress(["RT-1"]),
            [progress("v2", 1, 4), progress("vNext", 11, 18)]
        );
        let before = fake.requests().len();
        scan_once(&hub).await;
        assert_eq!(
            fake.requests().len(),
            before,
            "the scan asks no counts for a release that has them"
        );
    }

    #[tokio::test]
    async fn a_missing_release_alias_keeps_its_last_counts() {
        let (hub, _scratch, fake) = counted_hub("linear-release-missing").await;
        fake.push(Ok(context_reply(&["RT"], "acme")));
        fake.push(Ok(counts_reply(vec![release_counts_json(
            "rel-a", "vNext", 12, 18, false,
        )])));

        Wiring::of(&hub).tick().await;

        let (query, variables) = last_request(&fake);
        assert!(query.starts_with("query ReleaseCounts("), "{query}");
        assert_eq!(
            variables,
            json!({ "r0": "rel-a", "r1": "rel-b" }),
            "the tick asks every release's counts"
        );
        assert_eq!(
            hub.linear.release_progress(["RT-1"]),
            [progress("v2", 1, 4), progress("vNext", 12, 18)],
            "v2, missing from the reply, keeps its last counts"
        );
    }

    #[tokio::test]
    async fn two_releases_with_one_name_both_get_bars() {
        for order in [["RT-5", "YAAT-308"], ["YAAT-308", "RT-5"]] {
            let (hub, _scratch, fake) = keyed_hub("linear-release-same-name").await;
            let releases = |identifier: &str| {
                if identifier == "RT-5" {
                    [("rel-a", "vNext")]
                } else {
                    [("rel-b", "vNext")]
                }
            };
            for identifier in order {
                let issue = release_issue_json(identifier, &releases(identifier));
                fake.push(Ok(json!({ "data": { "i0": issue } })));
                hub.linear
                    .request(&[identifier.to_owned()], &hub.state_events)
                    .await;
            }
            hub.linear.set_dashboard_identifiers(BTreeSet::from([
                "RT-5".to_owned(),
                "YAAT-308".to_owned(),
            ]));
            fake.push(Ok(counts_reply(vec![
                release_counts_json("rel-a", "vNext", 3, 5, false),
                release_counts_json("rel-b", "vNext", 7, 9, false),
            ])));
            scan_once(&hub).await;

            assert_eq!(
                hub.linear.release_progress(["RT-5", "YAAT-308"]),
                [progress("vNext", 3, 5), progress("vNext", 7, 9)],
                "fetched {order:?}"
            );
            fake.push(Ok(context_reply(&["RT"], "acme")));
            fake.push(Ok(counts_reply(vec![
                release_counts_json("rel-a", "vNext", 3, 5, false),
                release_counts_json("rel-b", "vNext", 7, 9, false),
            ])));
            Wiring::of(&hub).tick().await;
            let (_query, variables) = last_request(&fake);
            assert_eq!(
                variables,
                json!({ "r0": "rel-a", "r1": "rel-b" }),
                "the tick asks both ids, fetched {order:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_release_no_listed_issue_names_drops_its_bar() {
        let (hub, _scratch, fake) = counted_hub("linear-release-dropped").await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(120)).await;
        // RT-1 now sits in another release that is also named v2, with no
        // counts yet.
        let issue = release_issue_json("RT-1", &[("rel-a", "vNext"), ("rel-c", "v2")]);
        fake.push(Ok(json!({ "data": { "i0": issue } })));
        hub.linear
            .request(&["RT-1".to_owned()], &hub.state_events)
            .await;

        assert_eq!(
            hub.linear.release_progress(["RT-1"]),
            [progress("vNext", 11, 18)],
            "rel-b's bar goes; rel-c has no counts yet"
        );
    }

    #[tokio::test]
    async fn a_completed_release_has_no_bar() {
        let (hub, _scratch, fake) = keyed_hub("linear-release-completed").await;
        hub.linear
            .set_dashboard_identifiers(BTreeSet::from(["RT-1".to_owned()]));
        let issue = release_issue_json("RT-1", &[("rel-a", "vNext"), ("rel-b", "v1")]);
        fake.push(Ok(json!({ "data": { "i0": issue } })));
        let mut shipped = release_counts_json("rel-b", "v1", 4, 4, false);
        shipped["completedAt"] = json!("2026-11-20T10:00:00.000Z");
        fake.push(Ok(counts_reply(vec![
            release_counts_json("rel-a", "vNext", 11, 18, false),
            shipped,
        ])));
        scan_once(&hub).await;

        assert_eq!(
            hub.linear.release_progress(["RT-1"]),
            [progress("vNext", 11, 18)]
        );
    }

    /// Save and apply the switch at `enabled`.
    async fn switch(hub: &Hub, enabled: bool) {
        hub.linear
            .set_enabled(&hub.state, enabled, &hub.state_events)
            .await
            .expect("the switch saves");
    }

    /// The status the clients were last sent.
    fn published_status(hub: &Hub) -> WireStatus {
        crate::sync::lock(&hub.linear.published).status.clone()
    }

    /// The context the clients were last sent.
    fn published_context(hub: &Hub) -> WireContext {
        crate::sync::lock(&hub.linear.published).context.clone()
    }

    /// The hub's feed as it stands now.
    fn current_feed(hub: &Hub) -> LinearFeed {
        hub.linear.feed().borrow().clone()
    }

    /// Answer `message` from a local connection and wait for the reply.
    async fn reply_to(hub: &Hub, message: ClientMessage) -> DaemonMessage {
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        dispatch_on(hub, message, 1, &out_tx).await;
        next_message(&mut out_rx).await
    }

    fn test_linear() -> ClientMessage {
        ClientMessage::TestLinear {
            request_id: Some("t1".to_owned()),
        }
    }

    #[tokio::test]
    async fn welcome_lists_linear_settings_and_the_initial_state_carries_the_status() {
        let (hub, _scratch) = test_hub("linear-settings-welcome");
        let seen = after_hello(&hub, |message| {
            matches!(message, DaemonMessage::LinearStatus { .. })
        })
        .await;
        assert!(
            matches!(
                &seen[0],
                DaemonMessage::Welcome { features, .. }
                    if features.iter().any(|f| f == protocol::FEATURE_LINEAR_SETTINGS)
            ),
            "{seen:?}"
        );
        assert!(
            matches!(
                seen.last(),
                Some(DaemonMessage::LinearStatus {
                    enabled: true,
                    key: LinearKeyState::Missing,
                    workspace_name: None,
                    last_error: None,
                    ..
                })
            ),
            "{seen:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn while_off_no_path_makes_a_request_and_the_context_is_empty() {
        let (hub, _scratch, fake) = keyed_hub("linear-off").await;
        let mut record = idle_record("s1");
        record.terminal_title = Some("RT-1 fix".to_owned());
        hub.sessions.insert(record);
        switch(&hub, false).await;

        assert_eq!(
            hub.linear.request(&ids(&["RT-1"]), &hub.state_events).await,
            None,
            "a request while off is not answered"
        );
        let wiring = Wiring::of(&hub);
        wiring.scan(&hub.sessions.snapshots()).await;
        wiring.tick().await;
        {
            let mut service = hub.linear.service.lock().await;
            hub.linear
                .refresh_context(&mut service, &hub.state_events, true)
                .await;
        }
        wiring.refresh_all().await;

        assert_eq!(fake.requests().len(), 1, "only the setup's context fetch");
        assert_eq!(published_context(&hub), WireContext::default());
        assert!(!published_status(&hub).enabled);
    }

    #[tokio::test(start_paused = true)]
    async fn turning_linear_on_refreshes_the_context() {
        let (hub, _scratch, fake) = keyed_hub("linear-on-again").await;
        switch(&hub, false).await;
        fake.push(Ok(context_reply(&["RT", "OPS"], "acme")));

        switch(&hub, true).await;
        Wiring::of(&hub).refresh_all().await;

        assert_eq!(fake.requests().len(), 2, "the context is fetched again");
        let context = published_context(&hub);
        assert_eq!(context.team_keys, ids(&["RT", "OPS"]));
        assert!(context.key_configured);
        let status = published_status(&hub);
        assert!(status.enabled);
        assert_eq!(status.team_keys, ids(&["RT", "OPS"]));
        assert_eq!(
            status.workspace_name.as_deref(),
            Some(crate::linear::test_support::workspace_name("acme").as_str())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_rejected_key_makes_no_further_request_until_the_key_changes() {
        let (hub, _scratch, fake) = keyed_hub("linear-rejected").await;
        fake.push(Err(LinearError::Rejected));

        hub.linear.request(&ids(&["RT-1"]), &hub.state_events).await;
        let status = published_status(&hub);
        assert_eq!(status.key, LinearKeyState::Rejected);
        assert_eq!(
            status.last_error.as_deref(),
            Some("Linear refused the API key")
        );

        tokio::time::advance(Duration::from_secs(120)).await;
        hub.linear.request(&ids(&["RT-2"]), &hub.state_events).await;
        Wiring::of(&hub).tick().await;
        assert_eq!(asked(&fake), [ids(&["RT-1"])], "nothing more is asked");

        let changed = (
            Some(Secret::new("lin_api_other".to_owned())),
            LinearKeyState::Stored,
        );
        let mut service = hub.linear.service.lock().await;
        service.use_key(changed);
        assert!(service.usable(), "a different key may be used again");
        assert_eq!(service.key_state(), LinearKeyState::Stored);
    }

    /// A 429 whose requests are spent until `seconds` from now on `clock`.
    fn limited(clock: Clock, seconds: i64) -> LinearReply {
        let reset = clock.now().timestamp_millis() + seconds * 1000;
        LinearReply {
            status: 429,
            body: Value::Null,
            rate: crate::linear::RateHeaders {
                requests_remaining: Some(0),
                requests_reset_ms: u64::try_from(reset).ok(),
                ..crate::linear::RateHeaders::default()
            },
        }
    }

    /// Insert a live session whose title names `identifier`.
    fn titled(hub: &Hub, id: &str, identifier: &str) {
        let mut record = idle_record(id);
        record.terminal_title = Some(format!("{identifier} working"));
        hub.sessions.insert(record);
    }

    #[tokio::test(start_paused = true)]
    async fn a_rate_limited_tick_asks_nothing_until_the_reset() {
        let (hub, _scratch, fake) = keyed_hub("linear-tick-limited").await;
        titled(&hub, "s1", "RT-1");
        let wiring = Wiring::of(&hub);
        // The tick's team keys meet the limit.
        fake.push_reply(limited(hub.linear.clock, 120));
        wiring.tick().await;
        assert_eq!(
            fake.requests().len(),
            2,
            "the tick asks no issue after the limit"
        );
        assert_eq!(
            published_status(&hub).last_error.as_deref(),
            Some("Linear's rate limit is used up")
        );

        tokio::time::advance(Duration::from_secs(60)).await;
        wiring.tick().await;
        assert_eq!(
            fake.requests().len(),
            2,
            "a tick during the wait asks nothing"
        );

        tokio::time::advance(Duration::from_secs(70)).await;
        fake.push(Ok(context_reply(&["RT"], "acme")));
        fake.push(Ok(batch_reply(&ids(&["RT-1"]))));
        wiring.tick().await;
        assert_eq!(
            asked(&fake),
            [ids(&["RT-1"])],
            "the tick after the reset asks"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_rate_limited_title_scan_is_asked_again_after_the_reset() {
        let (hub, _scratch, fake) = keyed_hub("linear-scan-limited").await;
        fake.push_reply(limited(hub.linear.clock, 120));
        titled(&hub, "s1", "RT-1");
        scan_once(&hub).await;
        titled(&hub, "s2", "RT-2");
        scan_once(&hub).await;
        assert_eq!(
            asked(&fake),
            [ids(&["RT-1"])],
            "a scan during the wait asks nothing"
        );

        tokio::time::advance(Duration::from_secs(130)).await;
        fake.push(Ok(batch_reply(&ids(&["RT-2"]))));
        scan_once(&hub).await;
        assert_eq!(
            asked(&fake),
            [ids(&["RT-1"]), ids(&["RT-2"])],
            "the skipped scan recorded nothing as tried"
        );
    }

    /// A reply holding `body`, with no requests left for the next 120 s.
    fn spent_ok(hub: &Hub, body: Value) -> LinearReply {
        spent(status(200, body), hub.linear.clock, 120)
    }

    /// Name 51 issues in the Dashboard; the first 50 in asking order, and the
    /// last one.
    fn dashboard_of_two_batches(hub: &Hub) -> (Vec<String>, Vec<String>) {
        let named: BTreeSet<String> = (1..=51).map(|number| format!("RT-{number}")).collect();
        hub.linear.set_dashboard_identifiers(named.clone());
        let mut first: Vec<String> = named.into_iter().collect();
        let last = first.split_off(50);
        (first, last)
    }

    #[tokio::test(start_paused = true)]
    async fn a_batch_skipped_after_a_rate_limit_is_asked_after_the_reset() {
        let (hub, _scratch, fake) = keyed_hub("linear-scan-skipped").await;
        let (first, last) = dashboard_of_two_batches(&hub);
        fake.push_reply(limited(hub.linear.clock, 120));
        scan_once(&hub).await;

        tokio::time::advance(Duration::from_secs(130)).await;
        fake.push(Ok(batch_reply(&last)));
        scan_once(&hub).await;

        assert_eq!(asked(&fake), [first, last], "only the skipped id is asked");
    }

    #[tokio::test(start_paused = true)]
    async fn a_spent_reply_holds_the_next_batch_until_the_reset() {
        let (hub, _scratch, fake) = keyed_hub("linear-scan-spent").await;
        let (first, last) = dashboard_of_two_batches(&hub);
        fake.push_reply(spent_ok(&hub, batch_reply(&first)));
        scan_once(&hub).await;
        assert_eq!(
            asked(&fake),
            std::slice::from_ref(&first),
            "one request is posted"
        );

        tokio::time::advance(Duration::from_secs(130)).await;
        fake.push(Ok(batch_reply(&last)));
        scan_once(&hub).await;

        assert_eq!(asked(&fake), [first, last], "the held id is asked");
    }

    /// Name one issue in the Dashboard that belongs to 31 releases, and queue
    /// the reply for it; the first 30 release ids in asking order, and the
    /// last one.
    fn issue_of_two_counts_batches(hub: &Hub, fake: &Fake) -> (Vec<String>, Vec<String>) {
        hub.linear
            .set_dashboard_identifiers(BTreeSet::from(["RT-1".to_owned()]));
        let mut first: Vec<String> = (0..31).map(|index| format!("rel-{index:02}")).collect();
        let releases: Vec<(&str, &str)> = first.iter().map(|id| (id.as_str(), "R")).collect();
        fake.push(Ok(
            json!({ "data": { "i0": release_issue_json("RT-1", &releases) } }),
        ));
        let last = first.split_off(30);
        (first, last)
    }

    fn counts_of(ids: &[String]) -> Value {
        counts_reply(
            ids.iter()
                .map(|id| release_counts_json(id, "R", 0, 1, false))
                .collect(),
        )
    }

    #[tokio::test(start_paused = true)]
    async fn a_counts_batch_skipped_after_a_rate_limit_is_asked_after_the_reset() {
        let (hub, _scratch, fake) = keyed_hub("linear-counts-skipped").await;
        let (first, last) = issue_of_two_counts_batches(&hub, &fake);
        fake.push_reply(limited(hub.linear.clock, 120));
        scan_once(&hub).await;

        tokio::time::advance(Duration::from_secs(130)).await;
        fake.push(Ok(counts_of(&last)));
        scan_once(&hub).await;

        assert_eq!(asked(&fake), [ids(&["RT-1"]), first, last]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_spent_counts_reply_holds_the_next_batch_until_the_reset() {
        let (hub, _scratch, fake) = keyed_hub("linear-counts-spent").await;
        let (first, last) = issue_of_two_counts_batches(&hub, &fake);
        fake.push_reply(spent_ok(&hub, counts_of(&first)));
        scan_once(&hub).await;
        assert_eq!(
            asked(&fake),
            [ids(&["RT-1"]), first.clone()],
            "one counts request is posted"
        );

        tokio::time::advance(Duration::from_secs(130)).await;
        fake.push(Ok(counts_of(&last)));
        scan_once(&hub).await;

        assert_eq!(asked(&fake), [ids(&["RT-1"]), first, last]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_test_posts_during_the_wait() {
        let (hub, _scratch, fake) = keyed_hub("linear-test-waiting").await;
        fake.push_reply(limited(hub.linear.clock, 600));
        hub.linear.request(&ids(&["RT-1"]), &hub.state_events).await;
        let posted = fake.requests().len();

        fake.push(Ok(context_reply(&["RT"], "acme")));
        let tested = hub.linear.test(&hub.state_events).await;

        assert!(tested.is_ok(), "{tested:?}");
        assert_eq!(fake.requests().len(), posted + 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_hover_during_the_wait_fetches_nothing_and_answers_the_cached_copies() {
        let (hub, _scratch, fake) = keyed_hub("linear-hover-limited").await;
        fake.push(Ok(batch_reply(&ids(&["RT-1"]))));
        let first = hub.linear.request(&ids(&["RT-1"]), &hub.state_events).await;
        assert!(first.is_none(), "the fetch was broadcast");
        tokio::time::advance(Duration::from_secs(120)).await;
        fake.push_reply(limited(hub.linear.clock, 300));
        hub.linear.request(&ids(&["RT-2"]), &hub.state_events).await;

        let answer = hub
            .linear
            .request(&ids(&["RT-1"]), &hub.state_events)
            .await
            .expect("the cached copies answer the requester");

        assert_eq!(identifiers_of(&answer), ids(&["RT-1"]));
        assert_eq!(
            asked(&fake),
            [ids(&["RT-1"]), ids(&["RT-2"])],
            "nothing is asked during the wait"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_key_change_clears_the_hub_wait() {
        let (hub, _scratch, fake) = keyed_hub("linear-key-clears-wait").await;
        fake.accept("lin_api_other");
        fake.push_reply(limited(hub.linear.clock, 600));
        hub.linear.request(&ids(&["RT-1"]), &hub.state_events).await;
        hub.linear.request(&ids(&["RT-2"]), &hub.state_events).await;
        assert_eq!(
            asked(&fake),
            [ids(&["RT-1"])],
            "the wait holds the next request"
        );

        let other = Some(Secret::new("lin_api_other".to_owned()));
        hub.linear.swap_key(other, &hub.state_events).await;
        fake.push(Ok(batch_reply(&ids(&["RT-2"]))));
        hub.linear.request(&ids(&["RT-2"]), &hub.state_events).await;

        assert_eq!(
            asked(&fake),
            [ids(&["RT-1"]), ids(&["RT-2"])],
            "the new key asks at once"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_rejected_key_says_whether_it_is_saved() {
        for (chosen, saved) in [
            (LinearKeyState::Environment, false),
            (LinearKeyState::Stored, true),
        ] {
            let (hub, _scratch, fake) = keyed_hub("linear-rejected-source").await;
            hub.linear.service.lock().await.chosen = chosen;
            fake.push(Err(LinearError::Rejected));

            hub.linear.request(&ids(&["RT-1"]), &hub.state_events).await;
            let status = published_status(&hub);
            assert_eq!(status.key, LinearKeyState::Rejected, "{chosen:?}");
            assert_eq!(status.key_saved, saved, "{chosen:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_fetch_sets_the_last_error_and_the_next_success_clears_it() {
        let (hub, _scratch, fake) = keyed_hub("linear-last-error").await;
        fake.push(Err(LinearError::Status(500)));
        fake.push(Ok(batch_reply(&ids(&["RT-1"]))));

        hub.linear.request(&ids(&["RT-1"]), &hub.state_events).await;
        let status = published_status(&hub);
        assert_eq!(
            status.last_error.as_deref(),
            Some("Linear answered HTTP 500")
        );
        assert_eq!(status.key, LinearKeyState::Stored, "a 500 is not a refusal");

        hub.linear.request(&ids(&["RT-1"]), &hub.state_events).await;
        assert_eq!(published_status(&hub).last_error, None);
    }

    #[tokio::test(start_paused = true)]
    async fn get_linear_issues_while_off_gets_no_reply() {
        let (hub, _scratch, fake) = keyed_hub("linear-off-get").await;
        switch(&hub, false).await;
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();

        dispatch_on(&hub, get(&["RT-1"]), 1, &out_tx).await;
        tokio::time::sleep(Duration::from_secs(5)).await;

        assert!(out_rx.try_recv().is_err(), "nothing is answered while off");
        assert_eq!(fake.requests().len(), 1, "only the setup's context fetch");
    }

    #[tokio::test]
    async fn the_test_with_no_key_says_so() {
        let (hub, _scratch) = test_hub("linear-test-no-key");
        let reply = reply_to(&hub, test_linear()).await;
        assert!(
            matches!(
                &reply,
                DaemonMessage::LinearTest { workspace_name: None, error: Some(error), request_id: Some(id), .. }
                    if error == "No Linear API key is set." && id == "t1"
            ),
            "{reply:?}"
        );
    }

    #[tokio::test]
    async fn the_test_reports_the_workspace_and_team_keys() {
        let (hub, _scratch, fake) = keyed_hub("linear-test-ok").await;
        switch(&hub, false).await;
        fake.push(Ok(context_reply(&["RT", "OPS"], "acme")));

        let reply = reply_to(&hub, test_linear()).await;
        let expected = crate::linear::test_support::workspace_name("acme");
        assert!(
            matches!(
                &reply,
                DaemonMessage::LinearTest { workspace_name: Some(name), team_keys, error: None, request_id: Some(id) }
                    if *name == expected && *team_keys == ids(&["RT", "OPS"]) && id == "t1"
            ),
            "{reply:?}"
        );
        let requests = fake.requests();
        let query = requests[1]["query"].as_str().expect("a query string");
        assert_eq!(
            query, "query Test { teams { nodes { key } } organization { name urlKey } }",
            "the Test runs whatever the switch, bypassing the cached context"
        );
    }

    /// A session whose terminal title names `CITY-1`, a team the setup's
    /// context does not know.
    fn naming_a_new_team(hub: &Hub) {
        let mut record = idle_record("s1");
        record.terminal_title = Some("CITY-1 plan the route".to_owned());
        hub.sessions.insert(record);
    }

    #[tokio::test(start_paused = true)]
    async fn a_tick_picks_up_a_team_added_since_the_last_fetch() {
        let (hub, _scratch, fake) = keyed_hub("linear-tick-new-team").await;
        naming_a_new_team(&hub);
        fake.push(Ok(context_reply(&["RT", "CITY"], "acme")));
        fake.push(Ok(batch_reply(&ids(&["CITY-1"]))));
        let mut events = hub.state_events.subscribe();

        tokio::time::advance(REFRESH_TICK).await;
        Wiring::of(&hub).tick().await;

        let issues = next_broadcast(&mut events).await;
        assert_eq!(identifiers_of(&issues), ids(&["CITY-1"]));
        assert_eq!(hub.linear.team_keys(), ids(&["RT", "CITY"]));
        assert_eq!(published_status(&hub).team_keys, ids(&["RT", "CITY"]));
        assert_eq!(asked(&fake), [ids(&["CITY-1"])], "fetched once");
    }

    #[tokio::test(start_paused = true)]
    async fn a_successful_test_picks_up_a_team_added_since_the_last_fetch() {
        let (hub, _scratch, fake) = keyed_hub("linear-test-new-team").await;
        naming_a_new_team(&hub);
        tokio::time::advance(Duration::from_mins(1)).await;
        fake.push(Ok(context_reply(&["RT", "CITY"], "acme")));
        fake.push(Ok(context_reply(&["RT", "CITY"], "acme")));
        fake.push(Ok(batch_reply(&ids(&["CITY-1"]))));
        let mut events = hub.state_events.subscribe();

        let reply = reply_to(&hub, test_linear()).await;
        assert!(
            matches!(
                &reply,
                DaemonMessage::LinearTest { team_keys, error: None, request_id: Some(id), .. }
                    if *team_keys == ids(&["RT", "CITY"]) && id == "t1"
            ),
            "{reply:?}"
        );
        let issues = next_broadcast(&mut events).await;

        assert_eq!(identifiers_of(&issues), ids(&["CITY-1"]));
        assert_eq!(hub.linear.team_keys(), ids(&["RT", "CITY"]));
        let queries: Vec<String> = fake
            .requests()
            .iter()
            .map(|request| request["query"].as_str().unwrap_or_default().to_owned())
            .collect();
        assert!(queries[1].starts_with("query Test"), "{queries:?}");
        assert!(queries[2].starts_with("query Context"), "{queries:?}");
        assert_eq!(
            queries.len(),
            4,
            "setup, Test, refresh, CITY-1: {queries:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_test_refreshes_nothing() {
        let (hub, _scratch, fake) = keyed_hub("linear-test-failed-no-refresh").await;
        naming_a_new_team(&hub);
        fake.push(Err(LinearError::Status(500)));

        let reply = reply_to(&hub, test_linear()).await;
        assert!(
            matches!(&reply, DaemonMessage::LinearTest { error: Some(_), .. }),
            "{reply:?}"
        );
        tokio::time::sleep(Duration::from_secs(5)).await;

        assert_eq!(fake.requests().len(), 2, "only the setup and the Test");
        assert_eq!(hub.linear.team_keys(), ids(&["RT"]));
    }

    #[tokio::test]
    async fn a_refused_test_reports_the_error_and_the_key_reads_rejected() {
        let (hub, _scratch, fake) = keyed_hub("linear-test-rejected").await;
        fake.push(Err(LinearError::Rejected));
        let mut events = hub.state_events.subscribe();

        let reply = reply_to(&hub, test_linear()).await;
        assert!(
            matches!(
                &reply,
                DaemonMessage::LinearTest { workspace_name: None, error: Some(error), .. }
                    if error == "Linear refused the API key"
            ),
            "{reply:?}"
        );
        assert_eq!(published_status(&hub).key, LinearKeyState::Rejected);
        let broadcast = tokio::time::timeout(HANG_GUARD, async {
            loop {
                if let StateEvent::LinearStatus(message) =
                    events.recv().await.expect("the state stream is open")
                {
                    return message;
                }
            }
        })
        .await
        .expect("hung: no LinearStatus broadcast");
        assert!(
            matches!(
                *broadcast,
                DaemonMessage::LinearStatus {
                    key: LinearKeyState::Rejected,
                    ..
                }
            ),
            "{broadcast:?}"
        );
    }

    #[tokio::test]
    async fn a_blank_key_is_refused_with_the_request_id_and_linear_refused() {
        let (hub, _scratch) = test_hub("linear-blank-key");
        let reply = reply_to(
            &hub,
            ClientMessage::SetLinearKey {
                key: Some(protocol::Secret("   ".to_owned())),
                request_id: Some("k1".to_owned()),
            },
        )
        .await;
        assert!(
            matches!(
                &reply,
                DaemonMessage::Error { request_id: Some(id), code: Some(code), .. }
                    if id == "k1" && code == protocol::error_codes::LINEAR_REFUSED
            ),
            "{reply:?}"
        );
    }

    /// A key the fakes below accept besides [`crate::linear::test_support::KEY`].
    const NEW_KEY: &str = "lin_api_new";

    /// The key source of a hub that reads the (mock) secret store alone.
    fn stored_key() -> (Option<Secret>, LinearKeyState) {
        crate::linear_key::choose(false, crate::linear_key::read_stored(), None)
    }

    /// [`keyed_hub`], but choosing its key from the secret store after a
    /// key change, and accepting [`NEW_KEY`].
    async fn stored_hub(tag: &str) -> (Hub, ScratchDir, Fake) {
        let (mut hub, scratch) = test_hub(tag);
        let fake = Fake::with(vec![Ok(context_reply(&["RT"], "acme"))]);
        fake.accept(NEW_KEY);
        let mut client = keyed(&fake);
        client
            .refresh_context(Utc::now())
            .await
            .expect("the context parses");
        let service = Service::new(client, LinearKeyState::Stored, true);
        hub.linear = LinearHub::new(service, Clock::tokio(), stored_key, false);
        (hub, scratch, fake)
    }

    fn set_key(key: &str, request_id: &str) -> ClientMessage {
        ClientMessage::SetLinearKey {
            key: Some(protocol::Secret(key.to_owned())),
            request_id: Some(request_id.to_owned()),
        }
    }

    /// The next message on `out_rx` that is a `LinearStatus`.
    async fn next_status(out_rx: &mut mpsc::UnboundedReceiver<DaemonMessage>) -> DaemonMessage {
        loop {
            let message = next_message(out_rx).await;
            if matches!(message, DaemonMessage::LinearStatus { .. }) {
                return message;
            }
        }
    }

    #[tokio::test]
    async fn turning_linear_on_while_on_still_echoes_the_status_to_the_requester() {
        let (hub, _scratch) = test_hub("linear-echo-enabled");
        let reply = reply_to(
            &hub,
            ClientMessage::SetLinearEnabled {
                enabled: true,
                request_id: Some("e1".to_owned()),
            },
        )
        .await;
        assert!(
            matches!(reply, DaemonMessage::LinearStatus { enabled: true, .. }),
            "{reply:?}"
        );
    }

    #[tokio::test]
    async fn saving_a_key_while_off_echoes_the_status_to_the_requester() {
        let (_env, _store) =
            crate::env_secrets::test_support::scratch_async("linear-echo-key").await;
        let (hub, _scratch, fake) = stored_hub("linear-echo-key").await;
        crate::linear_key::set(&Secret::new(crate::linear::test_support::KEY.to_owned()))
            .expect("the first key saves");
        let off = reply_to(
            &hub,
            ClientMessage::SetLinearEnabled {
                enabled: false,
                request_id: Some("e1".to_owned()),
            },
        )
        .await;
        assert!(
            matches!(off, DaemonMessage::LinearStatus { enabled: false, .. }),
            "{off:?}"
        );

        let reply = reply_to(&hub, set_key(NEW_KEY, "k1")).await;
        assert!(
            matches!(
                reply,
                DaemonMessage::LinearStatus {
                    enabled: false,
                    key: LinearKeyState::Stored,
                    ..
                }
            ),
            "{reply:?}"
        );
        assert_eq!(fake.requests().len(), 1, "nothing is asked while off");
    }

    #[tokio::test]
    async fn a_new_key_rescans_what_the_refused_key_failed_on() {
        let (_env, _store) = crate::env_secrets::test_support::scratch_async("linear-rescan").await;
        let (hub, _scratch, fake) = stored_hub("linear-rescan").await;
        let mut record = idle_record("s1");
        record.terminal_title = Some("RT-5 fix".to_owned());
        hub.sessions.insert(record);
        fake.push(Err(LinearError::Rejected));
        Wiring::of(&hub).scan(&hub.sessions.snapshots()).await;
        assert_eq!(asked(&fake), [ids(&["RT-5"])]);
        assert_eq!(published_status(&hub).key, LinearKeyState::Rejected);

        fake.push(Ok(context_reply(&["RT"], "acme")));
        fake.push(Ok(batch_reply(&ids(&["RT-5"]))));
        let mut events = hub.state_events.subscribe();
        let (out_tx, _out_rx) = mpsc::unbounded_channel();
        dispatch_on(&hub, set_key(NEW_KEY, "k1"), 1, &out_tx).await;
        let issues = next_broadcast(&mut events).await;

        assert_eq!(identifiers_of(&issues), ids(&["RT-5"]));
        assert_eq!(asked(&fake), [ids(&["RT-5"]), ids(&["RT-5"])]);
        assert_eq!(fake.keys().last().map(String::as_str), Some(NEW_KEY));
    }

    #[tokio::test(start_paused = true)]
    async fn a_key_change_asks_again_for_an_identifier_linear_answered_without() {
        let (hub, _scratch, fake) = keyed_hub("linear-unknown-key-change").await;
        fake.accept(NEW_KEY);
        fake.push(Ok(json!({ "data": { "i0": null } })));
        hub.linear
            .request(&ids(&["RT-404"]), &hub.state_events)
            .await;
        assert_eq!(asked(&fake), [ids(&["RT-404"])]);

        hub.linear.service.lock().await.use_key((
            Some(Secret::new(NEW_KEY.to_owned())),
            LinearKeyState::Stored,
        ));
        fake.push(Ok(json!({ "data": { "i0": null } })));
        hub.linear
            .request(&ids(&["RT-404"]), &hub.state_events)
            .await;
        assert_eq!(
            asked(&fake),
            [ids(&["RT-404"]), ids(&["RT-404"])],
            "a new key asks again"
        );
    }

    #[tokio::test]
    async fn two_saved_keys_leave_the_store_and_the_key_in_use_agreeing() {
        let (_env, _store) =
            crate::env_secrets::test_support::scratch_async("linear-two-keys").await;
        let (hub, _scratch, fake) = stored_hub("linear-two-keys").await;
        fake.push(Ok(context_reply(&["RT"], "acme")));
        fake.push(Ok(context_reply(&["RT"], "acme")));
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        dispatch_on(
            &hub,
            set_key(crate::linear::test_support::KEY, "k1"),
            1,
            &out_tx,
        )
        .await;
        dispatch_on(&hub, set_key(NEW_KEY, "k2"), 1, &out_tx).await;
        let _ = next_status(&mut out_rx).await;
        let _ = next_status(&mut out_rx).await;

        let stored = crate::linear_key::read_stored()
            .expect("the store is within reach")
            .map(|key| key.expose().to_owned());
        let service = hub.linear.service.lock().await;
        let in_use = service.client.key().map(|key| key.expose().to_owned());
        assert!(stored.is_some(), "a key is saved");
        assert_eq!(stored, in_use, "the saved key is the key in use");
    }

    #[test]
    fn the_offline_switch_resolves_no_key() {
        let read = Cell::new(false);
        let key = crate::linear::resolve_key(Some("1"), || {
            read.set(true);
            Some(Secret::new("lin_api_owner".to_owned()))
        });
        assert!(key.is_none(), "offline resolves no key");
        assert!(!read.get(), "offline reads no environment at all");

        for value in [None, Some(""), Some("0"), Some("true"), Some(" 1")] {
            let key =
                crate::linear::resolve_key(value, || Some(Secret::new("lin_api_owner".to_owned())));
            assert!(key.is_some(), "{value:?} leaves the key as found");
        }
    }

    #[tokio::test]
    async fn a_changed_key_before_any_team_list_raises_the_generation_without_a_context_broadcast()
    {
        let (mut hub, _scratch) = test_hub("linear-feed-first-key");
        let fake = Fake::default();
        hub.linear = LinearHub::with_client(keyed(&fake));
        let mut feed = hub.linear.feed();
        assert_eq!(feed.borrow_and_update().generation, 0);
        let mut events = hub.state_events.subscribe();
        {
            let mut service = hub.linear.service.lock().await;
            service.use_key((
                Some(Secret::new(NEW_KEY.to_owned())),
                LinearKeyState::Stored,
            ));
            hub.linear.publish(&service, &hub.state_events);
        }
        assert!(feed.has_changed().expect("the feed is open"));
        let current = feed.borrow_and_update().clone();
        assert_eq!(current.generation, 1);
        assert_eq!(current.key, LinearKeyState::Stored);
        assert!(!current.teams_read);
        assert_eq!(current.team_keys, Vec::<String>::new());
        assert!(
            events.try_recv().is_err(),
            "an unchanged context is not broadcast"
        );
    }

    #[tokio::test]
    async fn choosing_the_same_key_again_does_not_change_the_feed() {
        let (hub, _scratch, _fake) = keyed_hub("linear-feed-same-key").await;
        let mut feed = hub.linear.feed();
        let before = feed.borrow_and_update().clone();
        {
            let mut service = hub.linear.service.lock().await;
            service.use_key((
                Some(Secret::new(crate::linear::test_support::KEY.to_owned())),
                LinearKeyState::Stored,
            ));
            hub.linear.publish(&service, &hub.state_events);
        }
        assert!(!feed.has_changed().expect("the feed is open"));
        assert_eq!(feed.borrow_and_update().clone(), before);
    }

    #[tokio::test]
    async fn deleting_the_key_raises_the_generation_and_reads_missing() {
        let (hub, _scratch, _fake) = keyed_hub("linear-feed-delete-key").await;
        let mut feed = hub.linear.feed();
        let before = feed.borrow_and_update().clone();
        {
            let mut service = hub.linear.service.lock().await;
            service.use_key((None, LinearKeyState::Missing));
            hub.linear.publish(&service, &hub.state_events);
        }
        let current = feed.borrow_and_update().clone();
        assert_eq!(current.generation, before.generation + 1);
        assert_eq!(current.key, LinearKeyState::Missing);
        assert!(!current.teams_read);
        assert_eq!(current.team_keys, Vec::<String>::new());
    }

    #[tokio::test]
    async fn turning_the_switch_off_keeps_the_team_keys_and_refuses_a_loan_off() {
        let (hub, _scratch, _fake) = keyed_hub("linear-feed-off").await;
        let mut feed = hub.linear.feed();
        let before = feed.borrow_and_update().clone();
        switch(&hub, false).await;
        let current = feed.borrow_and_update().clone();
        assert!(!current.enabled);
        assert_eq!(current.team_keys, ids(&["RT"]));
        assert!(current.teams_read);
        assert_eq!(current.key, LinearKeyState::Stored);
        assert_eq!(current.generation, before.generation);
        assert_eq!(hub.linear.lend().await.err(), Some(LoanRefusal::Off));
    }

    #[tokio::test]
    async fn a_hub_with_no_endpoint_is_offline_and_looks_for_no_key() {
        let (mut hub, _scratch) = test_hub("linear-no-endpoint");
        hub.linear = LinearHub::live_at(None, true);
        assert!(current_feed(&hub).offline);
        assert_eq!(hub.linear.lend().await.err(), Some(LoanRefusal::Offline));
        assert_eq!(
            hub.linear.test(&hub.state_events).await.err().as_deref(),
            Some(OFFLINE_ERROR)
        );
        let same_source = std::ptr::fn_addr_eq(hub.linear.key_source, no_key as KeySource);
        assert!(same_source, "a later tick or key change reads no key");
        Wiring::of(&hub).tick().await;
        assert_eq!(current_feed(&hub).key, LinearKeyState::Missing);
    }

    #[tokio::test]
    async fn an_offline_hub_refuses_a_loan_offline_even_while_off() {
        let (mut hub, _scratch) = test_hub("linear-feed-offline");
        let fake = Fake::default();
        let service = Service::new(keyed(&fake), LinearKeyState::Stored, true);
        hub.linear = LinearHub::new(service, Clock::tokio(), no_key, true);
        assert!(current_feed(&hub).offline);
        assert_eq!(hub.linear.lend().await.err(), Some(LoanRefusal::Offline));
        switch(&hub, false).await;
        let current = current_feed(&hub);
        assert!(current.offline);
        assert!(!current.enabled);
        assert_eq!(hub.linear.lend().await.err(), Some(LoanRefusal::Offline));
    }

    #[tokio::test]
    async fn a_failed_fetch_that_is_not_a_refusal_does_not_change_the_feed() {
        let (hub, _scratch, fake) = keyed_hub("linear-feed-failed-fetch").await;
        let mut feed = hub.linear.feed();
        let before = feed.borrow_and_update().clone();
        fake.push(Err(LinearError::Status(500)));
        hub.linear.request(&ids(&["RT-1"]), &hub.state_events).await;
        assert!(!feed.has_changed().expect("the feed is open"));
        assert_eq!(feed.borrow_and_update().clone(), before);
        assert_eq!(
            published_status(&hub).last_error.as_deref(),
            Some("Linear answered HTTP 500")
        );
    }

    #[tokio::test]
    async fn a_refused_key_reads_rejected_and_refuses_a_loan() {
        let (hub, _scratch, fake) = keyed_hub("linear-feed-rejected").await;
        fake.push(Err(LinearError::Rejected));
        hub.linear.request(&ids(&["RT-1"]), &hub.state_events).await;
        assert_eq!(current_feed(&hub).key, LinearKeyState::Rejected);
        assert_eq!(
            hub.linear.lend().await.err(),
            Some(LoanRefusal::KeyRejected)
        );
    }

    #[tokio::test]
    async fn a_successful_test_after_a_refusal_restores_the_key_state_at_the_same_generation() {
        let (hub, _scratch, fake) = keyed_hub("linear-feed-test-recovers").await;
        fake.push(Err(LinearError::Rejected));
        hub.linear.request(&ids(&["RT-1"]), &hub.state_events).await;
        let refused = current_feed(&hub);
        assert_eq!(refused.key, LinearKeyState::Rejected);
        fake.push(Ok(context_reply(&["RT"], "acme")));
        hub.linear
            .test(&hub.state_events)
            .await
            .expect("the Test passes");
        let current = current_feed(&hub);
        assert_eq!(current.key, LinearKeyState::Stored);
        assert_eq!(current.generation, refused.generation);
    }

    #[tokio::test]
    async fn settling_a_loan_with_a_refusal_records_it() {
        let (hub, _scratch, _fake) = keyed_hub("linear-feed-settle-refusal").await;
        let loan = hub.linear.lend().await.expect("the key is lent");
        let failure = Failure::of(&LinearError::Rejected);
        assert!(
            hub.linear
                .settle_loan(&loan, Some(&failure), &hub.state_events)
                .await
        );
        assert_eq!(current_feed(&hub).key, LinearKeyState::Rejected);
        let status = published_status(&hub);
        assert_eq!(status.key, LinearKeyState::Rejected);
        assert_eq!(
            status.last_error.as_deref(),
            Some("Linear refused the API key")
        );
    }

    #[tokio::test]
    async fn settling_a_loan_after_a_key_change_changes_nothing() {
        let (hub, _scratch, _fake) = keyed_hub("linear-feed-settle-stale").await;
        let loan = hub.linear.lend().await.expect("the key is lent");
        {
            let mut service = hub.linear.service.lock().await;
            service.use_key((
                Some(Secret::new(NEW_KEY.to_owned())),
                LinearKeyState::Stored,
            ));
            hub.linear.publish(&service, &hub.state_events);
        }
        let before = current_feed(&hub);
        let failure = Failure::of(&LinearError::Rejected);
        assert!(
            !hub.linear
                .settle_loan(&loan, Some(&failure), &hub.state_events)
                .await
        );
        assert_eq!(current_feed(&hub), before);
        let status = published_status(&hub);
        assert_eq!(
            status.key,
            LinearKeyState::Stored,
            "the new key is not marked refused"
        );
        assert_eq!(status.last_error, None, "last_error is unchanged");
        let service = hub.linear.service.lock().await;
        assert!(!service.key_rejected());
        assert_eq!(service.last_error, None);
    }

    #[tokio::test]
    async fn a_loan_held_while_a_hub_request_runs_blocks_neither() {
        let (hub, _scratch, fake) = keyed_hub("linear-feed-loan-parallel").await;
        let loan = hub.linear.lend().await.expect("the key is lent");
        assert_eq!(loan.key.expose(), crate::linear::test_support::KEY);
        fake.push(Ok(context_reply(&["RT"], "acme")));
        let reply = loan
            .transport
            .post(
                &loan.key,
                json!({ "query": "query Context loan", "variables": {} }),
            )
            .await;
        assert!(reply.is_ok(), "the loan's key and transport reach Linear");
        fake.push(Ok(batch_reply(&ids(&["RT-1"]))));
        let answer = tokio::time::timeout(
            HANG_GUARD,
            hub.linear.request(&ids(&["RT-1"]), &hub.state_events),
        )
        .await
        .expect("hung: a hub request waits on a loan held");
        assert!(answer.is_none(), "a fetch is answered by the broadcast");
        assert_eq!(asked(&fake), [ids(&["RT-1"])]);
        assert!(hub.linear.settle_loan(&loan, None, &hub.state_events).await);
        assert_eq!(loan.generation(), 0);
    }

    #[tokio::test]
    async fn reading_the_teams_fetches_an_absent_list_once_and_none_when_fresh() {
        let (mut hub, _scratch) = test_hub("linear-feed-read-teams");
        let fake = Fake::with(vec![Ok(context_reply(&["RT"], "acme"))]);
        hub.linear = LinearHub::with_client(keyed(&fake));
        assert!(!current_feed(&hub).teams_read);
        hub.linear.read_teams(&hub.state_events).await;
        let current = current_feed(&hub);
        assert!(current.teams_read);
        assert_eq!(current.team_keys, ids(&["RT"]));
        assert_eq!(fake.requests().len(), 1);
        hub.linear.read_teams(&hub.state_events).await;
        assert_eq!(fake.requests().len(), 1, "a fresh list is not asked again");
    }
}
