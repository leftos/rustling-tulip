//! The daemon's Linear client: the API key, the workspace's team keys and
//! `urlKey`, batched issue fetches and the shared issue cache.
//!
//! Everything here is a plain function over a [`LinearTransport`] and a
//! `now` the caller passes in, so tests drive it with a fake transport and
//! fixed times. With no `LINEAR_API_KEY` the client makes no request at all.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use futures::future::BoxFuture;
use protocol::{LinearIssue, LinearState, LinearStateKind};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tracing::{debug, warn};

use crate::user_env::{self, Secret};

pub(crate) mod rate;

/// Linear's GraphQL endpoint.
pub(crate) const ENDPOINT: &str = "https://api.linear.app/graphql";
/// The variable that points an `e2e-loopback-peers` build at a local Linear
/// server: a loopback origin with no path.
#[cfg(any(feature = "e2e-loopback-peers", test))]
const BASE_URL_VARIABLE: &str = "RUSTLING_TULIP_LINEAR_BASE_URL";
/// The path of the GraphQL endpoint under the origin [`BASE_URL_VARIABLE`]
/// names.
#[cfg(any(feature = "e2e-loopback-peers", test))]
const GRAPHQL_PATH: &str = "/graphql";
/// The variable the API key is read from.
const KEY_VARIABLE: &str = "LINEAR_API_KEY";
/// The variable that takes the daemon off Linear: exactly `1` resolves no
/// key at all, so no request is ever made.
pub(crate) const OFFLINE_VARIABLE: &str = "RUSTLING_TULIP_LINEAR_OFFLINE";
/// How long one request to Linear may take, end to end.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// The most identifiers one issue query asks for.
const BATCH_SIZE: usize = 50;
/// The most releases one counts query asks for: each costs about 277 of the
/// 10,000 complexity points Linear allows one query, with its done page.
const COUNTS_BATCH_SIZE: usize = 30;
/// How long the team keys and `urlKey` stay current: under the 5-minute
/// tick, so every tick fetches them again and a new team is seen within it.
const CONTEXT_MAX_AGE: TimeDelta = TimeDelta::minutes(4);
/// How long a cached issue stays current; an older copy is fetched again.
const ISSUE_MAX_AGE: TimeDelta = TimeDelta::minutes(1);
/// The workspace's team keys, its name and its `urlKey`.
const CONTEXT_QUERY: &str =
    "query Context { teams { nodes { key } } organization { name urlKey } }";
/// The Test button's query: what the context query asks, under its own name.
const TEST_QUERY: &str = "query Test { teams { nodes { key } } organization { name urlKey } }";
/// The GraphQL error code Linear answers a refused API key with.
const AUTHENTICATION_ERROR: &str = "AUTHENTICATION_ERROR";
/// The fields one issue query asks for, for each issue.
const ISSUE_FIELDS: &str = "identifier title url priority priorityLabel updatedAt completedAt \
     state { name type color } project { name } assignee { name } releases { nodes { id name } }";
/// The most done issues one release's counts query lists; a release with
/// more reads as this many done.
const DONE_PAGE: u32 = 250;
/// The fields the release counts query asks for, for each release: its
/// issue count, and a page of its issues in a completed state.
const RELEASE_FIELDS: &str = "id name completedAt issueCount \
     done: issues(filter: { state: { type: { eq: \"completed\" } } }, first: 250) \
     { nodes { id } pageInfo { hasNextPage } }";
/// The text before the workspace in a Linear issue URL.
const URL_HOST: &str = "linear.app/";
/// The text between the workspace and the identifier in a Linear issue URL.
const URL_ISSUE: &str = "/issue/";

/// What went wrong talking to Linear.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LinearError {
    /// Linear answered with a status outside 2xx.
    #[error("Linear answered HTTP {0}")]
    Status(u16),
    /// The request did not complete: no connection, a timeout, or a reply
    /// that is not JSON.
    #[error("the request to Linear failed")]
    Transport(#[source] reqwest::Error),
    /// The API key cannot be sent as a header value.
    #[error("the Linear API key is not a valid header value")]
    BadKey,
    /// The reply carried a GraphQL `errors` array.
    #[error("Linear reported an error: {0}")]
    GraphQl(String),
    /// The reply's `data` is missing or not the shape asked for.
    #[error("Linear's reply has an unexpected shape: {0}")]
    Shape(String),
    /// Linear refused the API key: HTTP 401 or 403, or a GraphQL error
    /// whose `extensions.code` is `AUTHENTICATION_ERROR`.
    #[error("Linear refused the API key")]
    Rejected,
    /// Linear refused the request for its rate limit, or reported a GraphQL
    /// error whose `extensions.code` is `RATELIMITED`.
    #[error("Linear's rate limit is used up")]
    RateLimited,
    /// The request was not posted: the rate limit an earlier reply set still
    /// holds.
    #[error("Linear's rate limit is used up")]
    Held,
}

impl LinearError {
    /// Whether Linear refused the key itself.
    pub(crate) fn is_rejected(&self) -> bool {
        matches!(self, Self::Rejected)
    }

    /// Whether no further request is to be made after it: Linear refused
    /// the key, or its rate limit is used up.
    pub(crate) fn stops_asking(&self) -> bool {
        matches!(self, Self::Rejected | Self::RateLimited | Self::Held)
    }
}

/// A failed request as the wiring keeps it: the error's display text and
/// whether Linear refused the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) text: String,
    pub(crate) rejected: bool,
}

impl Failure {
    pub(crate) fn of(err: &LinearError) -> Self {
        Self {
            text: err.to_string(),
            rejected: err.is_rejected(),
        }
    }
}

/// The error for an HTTP status outside 2xx: 401 and 403 are a refused key.
pub(crate) fn status_error(status: u16) -> LinearError {
    match status {
        401 | 403 => LinearError::Rejected,
        other => LinearError::Status(other),
    }
}

/// The cost and rate-limit headers of one reply; each is `None` when absent
/// or not a whole number.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RateHeaders {
    /// `x-complexity`: the points the request cost.
    pub(crate) complexity: Option<u64>,
    /// `x-ratelimit-requests-remaining`.
    pub(crate) requests_remaining: Option<u64>,
    /// `x-ratelimit-requests-reset`, epoch milliseconds.
    pub(crate) requests_reset_ms: Option<u64>,
    /// `x-ratelimit-complexity-remaining`.
    pub(crate) complexity_remaining: Option<u64>,
    /// `x-ratelimit-complexity-reset`, epoch milliseconds.
    pub(crate) complexity_reset_ms: Option<u64>,
}

impl RateHeaders {
    /// The cost and rate-limit headers of `headers`.
    fn from_headers(headers: &reqwest::header::HeaderMap) -> Self {
        let number = |name: &str| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse::<u64>().ok())
        };
        let reset = |name: &str| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .and_then(epoch_ms)
        };
        Self {
            complexity: number("x-complexity"),
            requests_remaining: number("x-ratelimit-requests-remaining"),
            requests_reset_ms: reset("x-ratelimit-requests-reset"),
            complexity_remaining: number("x-ratelimit-complexity-remaining"),
            complexity_reset_ms: reset("x-ratelimit-complexity-reset"),
        }
    }
}

/// Reads an epoch-milliseconds header, dropping any fraction; `None` when
/// negative or not a number.
fn epoch_ms(text: &str) -> Option<u64> {
    let text = text.trim();
    let whole = text.split_once('.').map_or(text, |(whole, _)| whole);
    if whole.is_empty() || !whole.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    whole.parse().ok()
}

/// One reply from Linear's GraphQL endpoint: the HTTP status, the JSON body
/// (or `Value::Null` when a failed status carried no JSON) and its rate
/// headers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LinearReply {
    pub(crate) status: u16,
    pub(crate) body: Value,
    pub(crate) rate: RateHeaders,
}

impl LinearReply {
    /// A 200 reply carrying `body` with no rate headers.
    #[cfg(test)]
    fn ok(body: Value) -> Self {
        Self {
            status: 200,
            body,
            rate: RateHeaders::default(),
        }
    }

    /// The body of a 2xx reply, or the error for any other status. A rate
    /// limit, an HTTP 429 or a `RATELIMITED` error whatever the status, is
    /// [`LinearError::RateLimited`].
    pub(crate) fn into_json(self) -> Result<Value, LinearError> {
        if !rate::is_refused(&self) && rate::is_rate_limited(&self) {
            return Err(LinearError::RateLimited);
        }
        if !(200..=299).contains(&self.status) {
            return Err(status_error(self.status));
        }
        Ok(self.body)
    }
}

/// How a request reaches Linear's GraphQL endpoint: posts `body` (a JSON
/// `{query, variables}` object) with `key` and hands back the reply.
pub(crate) trait LinearTransport: Send + Sync {
    fn post<'a>(
        &'a self,
        key: &'a Secret,
        body: Value,
    ) -> BoxFuture<'a, Result<LinearReply, LinearError>>;
}

/// The transport that posts to one endpoint: Linear's over HTTPS, or the
/// local server an `e2e-loopback-peers` build is pointed at.
pub(crate) struct ReqwestTransport {
    http: reqwest::Client,
    endpoint: String,
}

impl ReqwestTransport {
    /// A transport posting to `endpoint`, whose requests time out after 10 s.
    /// Any endpoint but [`ENDPOINT`] gets no proxy and no redirect, so the
    /// key reaches that address alone.
    ///
    /// # Errors
    ///
    /// The TLS setup failed, for one when the system's root certificates
    /// cannot be loaded.
    pub(crate) fn new(endpoint: String) -> Result<Self, reqwest::Error> {
        let mut http = reqwest::Client::builder().timeout(REQUEST_TIMEOUT);
        if endpoint != ENDPOINT {
            http = http.no_proxy().redirect(reqwest::redirect::Policy::none());
        }
        Ok(Self {
            http: http.build()?,
            endpoint,
        })
    }
}

impl LinearTransport for ReqwestTransport {
    fn post<'a>(
        &'a self,
        key: &'a Secret,
        body: Value,
    ) -> BoxFuture<'a, Result<LinearReply, LinearError>> {
        Box::pin(async move {
            let response = self
                .http
                .post(&self.endpoint)
                .header(AUTHORIZATION, header_value(key)?)
                .json(&body)
                .send()
                .await
                .map_err(LinearError::Transport)?;
            let status = response.status().as_u16();
            let rate = RateHeaders::from_headers(response.headers());
            if (200..=299).contains(&status) {
                let body = response.json().await.map_err(LinearError::Transport)?;
                return Ok(LinearReply { status, body, rate });
            }
            let body = response.json().await.unwrap_or(Value::Null);
            Ok(LinearReply { status, body, rate })
        })
    }
}

/// `key` as the `Authorization` header Linear takes: the key itself, with no
/// `Bearer`, marked sensitive so it never shows in a debug print.
fn header_value(key: &Secret) -> Result<HeaderValue, LinearError> {
    let mut value = HeaderValue::from_str(key.expose()).map_err(|_| LinearError::BadKey)?;
    value.set_sensitive(true);
    Ok(value)
}

/// The workspace's team keys, `urlKey` and name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct LinearContextData {
    pub(crate) team_keys: Vec<String>,
    pub(crate) workspace: Option<String>,
    pub(crate) workspace_name: Option<String>,
}

/// The context with the time it was fetched.
#[derive(Debug)]
struct FetchedContext {
    data: LinearContextData,
    fetched_at: DateTime<Utc>,
}

/// The issues fetched so far, keyed by identifier.
#[derive(Debug, Default)]
pub(crate) struct LinearCache {
    issues: HashMap<String, LinearIssue>,
}

impl LinearCache {
    /// Store `issues`, each replacing any copy with its identifier.
    pub(crate) fn apply(&mut self, issues: impl IntoIterator<Item = LinearIssue>) {
        for issue in issues {
            self.issues.insert(issue.identifier.clone(), issue);
        }
    }

    /// Mark the cached copies of `identifiers` stale, after their refresh
    /// failed, and hand those copies back. An identifier with no copy gets
    /// none.
    pub(crate) fn mark_stale(&mut self, identifiers: &[String]) -> Vec<LinearIssue> {
        let mut marked = Vec::new();
        for identifier in identifiers {
            if let Some(issue) = self.issues.get_mut(identifier) {
                issue.stale = true;
                marked.push(issue.clone());
            }
        }
        marked
    }

    /// Whether `identifier` should be fetched at `now`: it has no copy, or
    /// its copy is more than a minute old.
    pub(crate) fn needs_fetch(&self, identifier: &str, now: DateTime<Utc>) -> bool {
        self.issues
            .get(identifier)
            .is_none_or(|issue| now - issue.fetched_at > ISSUE_MAX_AGE)
    }

    /// The cached copy of `identifier`.
    pub(crate) fn get(&self, identifier: &str) -> Option<&LinearIssue> {
        self.issues.get(identifier)
    }
}

/// The Linear client: the key, the transport, the context and the cache.
pub(crate) struct LinearClient {
    key: Option<Secret>,
    /// What the client's own requests post through: [`Self::raw`], or what
    /// [`Self::meter`] wrapped it in.
    transport: Arc<dyn LinearTransport>,
    /// The transport as the client was made with it.
    raw: Arc<dyn LinearTransport>,
    context: Option<FetchedContext>,
    cache: LinearCache,
}

impl LinearClient {
    /// Replace the key, as when one was set after the daemon started. A
    /// different key drops the context the old one fetched.
    pub(crate) fn set_key(&mut self, key: Option<Secret>) {
        let same = match (&self.key, &key) {
            (Some(old), Some(new)) => old.expose() == new.expose(),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.context = None;
        }
        self.key = key;
    }

    /// A client posting through `transport`; with no `key` it makes no
    /// request.
    pub(crate) fn new(key: Option<Secret>, transport: Box<dyn LinearTransport>) -> Self {
        let raw: Arc<dyn LinearTransport> = Arc::from(transport);
        Self {
            key,
            transport: Arc::clone(&raw),
            raw,
            context: None,
            cache: LinearCache::default(),
        }
    }

    /// Whether the daemon has a Linear API key.
    pub(crate) fn key_configured(&self) -> bool {
        self.key.is_some()
    }

    /// The key in use, if any.
    pub(crate) fn key(&self) -> Option<&Secret> {
        self.key.as_ref()
    }

    /// The transport as the client was made with it, not the one
    /// [`Self::meter`] wrapped, for a request made without the client's lock
    /// held, which meters its own replies.
    pub(crate) fn transport(&self) -> Arc<dyn LinearTransport> {
        Arc::clone(&self.raw)
    }

    /// Post the client's own requests through what `wrap` makes of the
    /// transport the client was made with.
    pub(crate) fn meter(
        &mut self,
        wrap: impl FnOnce(Arc<dyn LinearTransport>) -> Arc<dyn LinearTransport>,
    ) {
        self.transport = wrap(Arc::clone(&self.raw));
    }

    /// The team keys and `urlKey`, once fetched.
    pub(crate) fn context(&self) -> Option<&LinearContextData> {
        self.context.as_ref().map(|context| &context.data)
    }

    /// Whether the context should be fetched at `now`: it never was, or the
    /// copy is more than four minutes old, so every 5-minute tick refreshes
    /// it.
    pub(crate) fn context_due(&self, now: DateTime<Utc>) -> bool {
        self.context
            .as_ref()
            .is_none_or(|context| now - context.fetched_at > CONTEXT_MAX_AGE)
    }

    /// Fetch the team keys and `urlKey`, stamped `now`. Without a key this
    /// does nothing.
    ///
    /// # Errors
    ///
    /// See [`LinearError`]; the previous context is kept.
    pub(crate) async fn refresh_context(&mut self, now: DateTime<Utc>) -> Result<(), LinearError> {
        let Some(key) = &self.key else {
            return Ok(());
        };
        let body = json!({ "query": CONTEXT_QUERY, "variables": {} });
        let reply = self.transport.post(key, body).await?.into_json()?;
        let data = parse_context(reply)?;
        self.context = Some(FetchedContext {
            data,
            fetched_at: now,
        });
        Ok(())
    }

    /// Fetch `identifiers` in batches of at most 50, stamped `now`, and
    /// cache them. A batch that fails marks its cached copies stale, and
    /// after a refused key or a rate limit no further batch is asked, its
    /// copies marked stale too. The outcome holds every issue fetched and
    /// every copy marked stale, and the identifiers a batch Linear answered
    /// came back without; an identifier in a failed batch is in none of
    /// them. Without a key this does nothing.
    pub(crate) async fn fetch_issues(
        &mut self,
        identifiers: &[String],
        now: DateTime<Utc>,
    ) -> FetchOutcome {
        let mut outcome = FetchOutcome::default();
        let Some(key) = &self.key else {
            return outcome;
        };
        let mut stopped = false;
        for batch in identifiers.chunks(BATCH_SIZE) {
            if stopped {
                // Linear refused the key or its rate limit is used up: no
                // further batch is asked.
                outcome.issues.extend(self.cache.mark_stale(batch));
                outcome.unasked.extend_from_slice(batch);
                continue;
            }
            match fetch_batch(self.transport.as_ref(), key, batch, now).await {
                Ok((issues, release_ids)) => {
                    outcome.release_ids.extend(release_ids);
                    outcome.unknown.extend(
                        batch
                            .iter()
                            .filter(|asked| !issues.iter().any(|issue| &issue.identifier == *asked))
                            .cloned(),
                    );
                    self.cache.apply(issues.iter().cloned());
                    outcome.issues.extend(issues);
                }
                Err(err) => {
                    stopped = err.stops_asking();
                    fail_batch(&mut self.cache, batch, &err, &mut outcome);
                }
            }
        }
        outcome
    }

    /// The issues fetched so far.
    pub(crate) fn cache(&self) -> &LinearCache {
        &self.cache
    }

    /// Fetch the issue counts of the releases `ids` names, in batches of at
    /// most 30. A release Linear answered without, or one in a failed batch,
    /// has no counts in the outcome; a refused key or a rate limit asks no
    /// further batch.
    /// Without a key this does nothing.
    pub(crate) async fn fetch_release_counts(&self, ids: &[String]) -> CountsOutcome {
        let mut outcome = CountsOutcome::default();
        let Some(key) = &self.key else {
            return outcome;
        };
        let mut batches = ids.chunks(COUNTS_BATCH_SIZE);
        for batch in batches.by_ref() {
            let found = ask_aliased(
                self.transport.as_ref(),
                key,
                batch,
                counts_body,
                parse_counts,
            );
            match found.await {
                Ok(counts) => outcome.counts.extend(counts),
                Err(err) => {
                    warn!(
                        error = %err,
                        releases = batch.len(),
                        "linear: a release counts batch failed; their last counts stay"
                    );
                    outcome.failure = Some(Failure::of(&err));
                    if matches!(err, LinearError::Held) {
                        outcome.unasked.extend_from_slice(batch);
                    }
                    if err.stops_asking() {
                        break;
                    }
                }
            }
        }
        outcome.unasked.extend(batches.flatten().cloned());
        outcome
    }
}

/// Add to `outcome` what a batch that failed with `err` leaves: its copies in
/// `cache` marked stale, the failure and, when it was never posted, its
/// identifiers as not asked.
fn fail_batch(
    cache: &mut LinearCache,
    batch: &[String],
    err: &LinearError,
    outcome: &mut FetchOutcome,
) {
    warn!(
        error = %err,
        identifiers = batch.len(),
        "linear: an issue batch failed; its cached copies are stale"
    );
    outcome.issues.extend(cache.mark_stale(batch));
    if matches!(err, LinearError::Held) {
        outcome.unasked.extend_from_slice(batch);
    }
    outcome.failure = Some(Failure::of(err));
}

/// One release's issue counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseCounts {
    /// The id the release was asked for by.
    pub(crate) id: String,
    pub(crate) name: String,
    /// Its issues in a completed state, at most 250.
    pub(crate) done: u32,
    /// Every issue associated with it.
    pub(crate) total: u32,
    /// When it was completed; `None` while it is open.
    pub(crate) completed_at: Option<DateTime<Utc>>,
}

/// What [`LinearClient::fetch_release_counts`] found.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct CountsOutcome {
    /// The counts of each release a reply carried.
    pub(crate) counts: Vec<ReleaseCounts>,
    /// The last batch failure; `None` when every batch succeeded.
    pub(crate) failure: Option<Failure>,
    /// The ids of the batches that were not posted.
    pub(crate) unasked: Vec<String>,
}

/// What [`LinearClient::fetch_issues`] found.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct FetchOutcome {
    /// Every issue fetched and every cached copy a failed batch marked stale.
    pub(crate) issues: Vec<LinearIssue>,
    /// The identifiers a batch Linear answered came back without: Linear
    /// does not know them, or they cannot be read with this key.
    pub(crate) unknown: Vec<String>,
    /// The ids of the releases each fetched issue belongs to, by the
    /// identifier it was asked for; an issue in none has an empty list.
    pub(crate) release_ids: HashMap<String, Vec<String>>,
    /// The last batch failure; `None` when every batch Linear was asked for
    /// succeeded.
    pub(crate) failure: Option<Failure>,
    /// The identifiers of the batches that were not posted.
    pub(crate) unasked: Vec<String>,
}

/// Ask Linear, through `transport` with `key`, for the team keys and the
/// workspace with the Test button's query, bypassing any cached context.
///
/// # Errors
///
/// See [`LinearError`].
pub(crate) async fn test_key(
    transport: &dyn LinearTransport,
    key: &Secret,
) -> Result<LinearContextData, LinearError> {
    let body = json!({ "query": TEST_QUERY, "variables": {} });
    parse_context(transport.post(key, body).await?.into_json()?)
}

/// Whether `offline`, the value of `RUSTLING_TULIP_LINEAR_OFFLINE`, takes the
/// daemon off Linear: exactly `1`.
pub(crate) fn is_offline(offline: Option<&str>) -> bool {
    offline == Some("1")
}

/// The endpoint every Linear request of this process goes to, or `None` when
/// the daemon is off Linear (see [`endpoint_for`]). A value that is not
/// Unicode is read with its bad parts replaced, so it never passes as unset.
pub(crate) fn configured_endpoint() -> Option<String> {
    endpoint_for(|name| std::env::var_os(name).map(|value| value.to_string_lossy().into_owned()))
}

/// The endpoint the variables `read` returns name: `None`, off Linear, while
/// `RUSTLING_TULIP_LINEAR_OFFLINE` is exactly `1`; else [`ENDPOINT`]. An
/// `e2e-loopback-peers` build alone asks for `RUSTLING_TULIP_LINEAR_BASE_URL`
/// too, see `overridden_endpoint`.
fn endpoint_for(read: impl Fn(&str) -> Option<String>) -> Option<String> {
    if is_offline(read(OFFLINE_VARIABLE).as_deref()) {
        return None;
    }
    #[cfg(feature = "e2e-loopback-peers")]
    let endpoint = overridden_endpoint(read(BASE_URL_VARIABLE).as_deref());
    #[cfg(not(feature = "e2e-loopback-peers"))]
    let endpoint = Some(ENDPOINT.to_owned());
    endpoint
}

/// The endpoint `value`, what `RUSTLING_TULIP_LINEAR_BASE_URL` holds, gives:
/// [`ENDPOINT`] while it is unset or empty, its `/graphql` when it is a
/// loopback origin, and `None`, off Linear, for anything else, so a mistyped
/// value sends the key nowhere.
#[cfg(any(feature = "e2e-loopback-peers", test))]
fn overridden_endpoint(value: Option<&str>) -> Option<String> {
    let Some(origin) = value.filter(|value| !value.is_empty()) else {
        return Some(ENDPOINT.to_owned());
    };
    crate::server::linear::is_loopback_origin(origin).then(|| format!("{origin}{GRAPHQL_PATH}"))
}

/// The API key: none while `offline` (the value of
/// `RUSTLING_TULIP_LINEAR_OFFLINE`) is exactly `1`, without calling
/// `resolve`; else what `resolve` finds.
pub(crate) fn resolve_key(
    offline: Option<&str>,
    resolve: impl FnOnce() -> Option<Secret>,
) -> Option<Secret> {
    if is_offline(offline) {
        return None;
    }
    resolve()
}

/// The key `LINEAR_API_KEY` holds (see [`user_env::resolve`]), unless the
/// daemon is off Linear ([`configured_endpoint`] is `None`), when the key's
/// variable is not read at all.
pub(crate) fn configured_key() -> Option<Secret> {
    configured_endpoint()?;
    resolve_key(std::env::var(OFFLINE_VARIABLE).ok().as_deref(), || {
        user_env::resolve(KEY_VARIABLE).map(|(key, _origin)| key)
    })
}

/// A connection's `nodes`.
#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Deserialize)]
struct Team {
    key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Organization {
    url_key: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct ContextReply {
    teams: Nodes<Team>,
    #[serde(default)]
    organization: Option<Organization>,
}

/// An object Linear names, such as a project or a user.
#[derive(Deserialize)]
struct Named {
    name: String,
}

/// A release as the issue query returns it.
#[derive(Deserialize)]
struct ReleaseNode {
    #[serde(default)]
    id: Option<String>,
    name: String,
}

/// One release as the counts query returns it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseCountNode {
    name: String,
    #[serde(default)]
    completed_at: Option<DateTime<Utc>>,
    issue_count: u32,
    done: DonePage,
}

/// A release's page of done issues.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DonePage {
    nodes: Vec<serde::de::IgnoredAny>,
    page_info: PageInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
}

impl ReleaseCountNode {
    /// The counts of the release asked for by `id`: the done page's length,
    /// 250 when Linear has more, and the issue count.
    fn into_counts(self, id: String) -> ReleaseCounts {
        if self.done.page_info.has_next_page {
            debug!(
                release = %self.name,
                "linear: a release has more done issues than one page; its done count is capped at 250"
            );
        }
        let done =
            u32::try_from(self.done.nodes.len()).map_or(DONE_PAGE, |done| done.min(DONE_PAGE));
        ReleaseCounts {
            id,
            name: self.name,
            done,
            total: self.issue_count,
            completed_at: self.completed_at,
        }
    }
}

#[derive(Deserialize)]
struct StateNode {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    color: String,
}

/// One issue as the issue query returns it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueNode {
    title: String,
    url: String,
    #[serde(default)]
    priority: f64,
    #[serde(default)]
    priority_label: String,
    #[serde(default)]
    updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    state: Option<StateNode>,
    #[serde(default)]
    project: Option<Named>,
    #[serde(default)]
    assignee: Option<Named>,
    #[serde(default)]
    releases: Option<Nodes<ReleaseNode>>,
}

impl IssueNode {
    /// The ids of the releases the issue belongs to that Linear gave an id
    /// for.
    fn release_ids(&self) -> Vec<String> {
        self.releases
            .iter()
            .flat_map(|releases| &releases.nodes)
            .filter_map(|release| release.id.clone())
            .collect()
    }

    /// The issue under `identifier`, the one it was asked for.
    fn into_issue(self, identifier: String, now: DateTime<Utc>) -> LinearIssue {
        LinearIssue {
            identifier,
            title: self.title,
            url: self.url,
            state: self.state.map(|state| LinearState {
                kind: state_kind(&state.kind),
                name: state.name,
                color: state.color,
            }),
            priority: priority_level(self.priority),
            priority_label: self.priority_label,
            project: self.project.map(|project| project.name),
            releases: self.releases.map_or_default(|releases| {
                releases
                    .nodes
                    .into_iter()
                    .map(|release| release.name)
                    .collect()
            }),
            assignee: self.assignee.map(|assignee| assignee.name),
            updated_at: self.updated_at,
            completed_at: self.completed_at,
            fetched_at: now,
            stale: false,
        }
    }
}

/// A state's `type` as a [`LinearStateKind`], by its `snake_case` name; a
/// type this build does not know is `Unknown`.
pub(crate) fn state_kind(kind: &str) -> LinearStateKind {
    serde_json::from_value(Value::String(kind.to_owned())).unwrap_or(LinearStateKind::Unknown)
}

/// Linear's priority (a float, 0 to 4) as a whole level; anything else is 0.
pub(crate) fn priority_level(priority: f64) -> u8 {
    (0u8..=4)
        .find(|level| (f64::from(*level) - priority).abs() < 0.5)
        .unwrap_or(0)
}

/// The reply's `errors` array, empty when it has none.
pub(crate) fn error_list(reply: &Value) -> &[Value] {
    reply
        .get("errors")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// The messages of `errors`, joined for a log line.
fn error_text(errors: &[Value]) -> String {
    errors
        .iter()
        .map(|error| {
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("an error with no message")
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn shape(err: &serde_json::Error) -> LinearError {
    LinearError::Shape(err.to_string())
}

/// The reply's `data`, taken out of it.
pub(crate) fn take_data(reply: &mut Value) -> Value {
    reply.get_mut("data").map_or(Value::Null, Value::take)
}

/// Whether any of `errors` carries `extensions.code` `AUTHENTICATION_ERROR`.
pub(crate) fn is_authentication_error(errors: &[Value]) -> bool {
    errors.iter().any(|error| {
        error.pointer("/extensions/code").and_then(Value::as_str) == Some(AUTHENTICATION_ERROR)
    })
}

/// The error a non-empty `errors` array stands for: a refused key when any
/// is an authentication error, else their messages.
pub(crate) fn graphql_error(errors: &[Value]) -> LinearError {
    if is_authentication_error(errors) {
        LinearError::Rejected
    } else {
        LinearError::GraphQl(error_text(errors))
    }
}

fn parse_context(mut reply: Value) -> Result<LinearContextData, LinearError> {
    let errors = error_list(&reply);
    if !errors.is_empty() {
        return Err(graphql_error(errors));
    }
    let parsed: ContextReply =
        serde_json::from_value(take_data(&mut reply)).map_err(|err| shape(&err))?;
    let (workspace, workspace_name) = parsed.organization.map_or((None, None), |organization| {
        (Some(organization.url_key), organization.name)
    });
    Ok(LinearContextData {
        team_keys: parsed
            .teams
            .nodes
            .into_iter()
            .map(|team| team.key)
            .collect(),
        workspace,
        workspace_name,
    })
}

/// What one aliased query's reply says.
enum BatchReply<T> {
    /// What it returned; aliases that came back null are left out.
    Found(T),
    /// The query failed only on these aliases' objects (Linear fails the
    /// whole query on one that does not exist or cannot be read).
    Unknown(Vec<usize>),
}

/// One aliased query for `batch`: `i0: issue(id: $i0) { … }` and so on, the
/// identifiers passed as variables so none is ever spliced into the query.
fn issues_body(batch: &[String]) -> Value {
    aliased_body(
        "Issues",
        'i',
        &format!("issue(id: $ID) {{ {ISSUE_FIELDS} }}"),
        batch,
    )
}

/// One aliased query for the releases `batch` names by id:
/// `r0: release(id: $r0) { … }` and so on.
fn counts_body(batch: &[String]) -> Value {
    aliased_body(
        "ReleaseCounts",
        'r',
        &format!("release(id: $ID) {{ {RELEASE_FIELDS} }}"),
        batch,
    )
}

/// The query `name` asking `field` (whose `$ID` is each alias's variable)
/// once per value of `batch`, under the aliases `{prefix}0`, `{prefix}1` and
/// so on, each value passed as the variable of its alias's name.
fn aliased_body(name: &str, prefix: char, field: &str, batch: &[String]) -> Value {
    let params: Vec<String> = (0..batch.len())
        .map(|index| format!("${prefix}{index}: String!"))
        .collect();
    let fields: Vec<String> = (0..batch.len())
        .map(|index| {
            let alias = format!("{prefix}{index}");
            format!("{alias}: {}", field.replace("$ID", &format!("${alias}")))
        })
        .collect();
    let variables: Map<String, Value> = batch
        .iter()
        .enumerate()
        .map(|(index, value)| (format!("{prefix}{index}"), Value::String(value.clone())))
        .collect();
    let query = format!(
        "query {name}({}) {{ {} }}",
        params.join(", "),
        fields.join(" ")
    );
    json!({ "query": query, "variables": variables })
}

/// The alias indexes `errors` name, when every error's path is exactly one
/// of the batch's `count` aliases `{prefix}0`, `{prefix}1` and so on;
/// `None` when any error is about something else.
fn alias_errors(errors: &[Value], count: usize, prefix: char) -> Option<Vec<usize>> {
    let mut indexes = Vec::new();
    for error in errors {
        let [alias] = error.get("path")?.as_array()?.as_slice() else {
            return None;
        };
        let index: usize = alias.as_str()?.strip_prefix(prefix)?.parse().ok()?;
        if index >= count {
            return None;
        }
        if !indexes.contains(&index) {
            indexes.push(index);
        }
    }
    Some(indexes)
}

/// The `data` object of the reply to an aliased query over `count` values
/// whose aliases start with `prefix`, or the aliases its errors name.
fn aliased_data(
    reply: &mut Value,
    count: usize,
    prefix: char,
) -> Result<BatchReply<Map<String, Value>>, LinearError> {
    let errors = error_list(reply);
    if is_authentication_error(errors) {
        return Err(LinearError::Rejected);
    }
    if !errors.is_empty() {
        return alias_errors(errors, count, prefix)
            .map(BatchReply::Unknown)
            .ok_or_else(|| LinearError::GraphQl(error_text(errors)));
    }
    let Value::Object(data) = take_data(reply) else {
        return Err(LinearError::Shape("the reply holds no data".to_owned()));
    };
    Ok(BatchReply::Found(data))
}

/// One issue batch's issues, and the ids of the releases each belongs to by
/// the identifier it was asked for.
type IssuesAndReleases = (Vec<LinearIssue>, Vec<(String, Vec<String>)>);

/// The reply to the issue query for `asked`, and the ids of the releases
/// each of its issues belongs to. Each issue carries the identifier it was asked for, which
/// differs from Linear's own when the issue has moved to another team.
fn parse_batch(
    mut reply: Value,
    asked: &[String],
    now: DateTime<Utc>,
) -> Result<BatchReply<IssuesAndReleases>, LinearError> {
    let mut data = match aliased_data(&mut reply, asked.len(), 'i')? {
        BatchReply::Found(data) => data,
        BatchReply::Unknown(unknown) => return Ok(BatchReply::Unknown(unknown)),
    };
    let mut issues = Vec::new();
    let mut releases = Vec::new();
    for (index, identifier) in asked.iter().enumerate() {
        match data.remove(&format!("i{index}")) {
            None | Some(Value::Null) => {}
            Some(node) => {
                let node: IssueNode = serde_json::from_value(node).map_err(|err| shape(&err))?;
                releases.push((identifier.clone(), node.release_ids()));
                issues.push(node.into_issue(identifier.clone(), now));
            }
        }
    }
    Ok(BatchReply::Found((issues, releases)))
}

/// The reply to the release counts query for the release ids `asked`; a
/// release whose alias came back null or missing has no counts.
fn parse_counts(
    mut reply: Value,
    asked: &[String],
) -> Result<BatchReply<Vec<ReleaseCounts>>, LinearError> {
    let mut data = match aliased_data(&mut reply, asked.len(), 'r')? {
        BatchReply::Found(data) => data,
        BatchReply::Unknown(unknown) => return Ok(BatchReply::Unknown(unknown)),
    };
    let mut counts = Vec::new();
    for (index, id) in asked.iter().enumerate() {
        match data.remove(&format!("r{index}")) {
            None | Some(Value::Null) => {}
            Some(node) => {
                let node: ReleaseCountNode =
                    serde_json::from_value(node).map_err(|err| shape(&err))?;
                counts.push(node.into_counts(id.clone()));
            }
        }
    }
    Ok(BatchReply::Found(counts))
}

/// Fetch one issue batch and the ids of the releases its issues belong to.
async fn fetch_batch(
    transport: &dyn LinearTransport,
    key: &Secret,
    batch: &[String],
    now: DateTime<Utc>,
) -> Result<IssuesAndReleases, LinearError> {
    ask_aliased(transport, key, batch, issues_body, |reply, asking| {
        parse_batch(reply, asking, now)
    })
    .await
}

/// Ask one aliased query, built by `body`, for `batch`. While Linear fails
/// the query only on some aliases' objects, those values are dropped and the
/// rest asked for again; each round drops at least one, so there are at most
/// as many rounds as values.
async fn ask_aliased<T: Default>(
    transport: &dyn LinearTransport,
    key: &Secret,
    batch: &[String],
    body: fn(&[String]) -> Value,
    parse: impl Fn(Value, &[String]) -> Result<BatchReply<T>, LinearError>,
) -> Result<T, LinearError> {
    let mut asking = batch.to_vec();
    while !asking.is_empty() {
        let reply = transport.post(key, body(&asking)).await?.into_json()?;
        let unknown = match parse(reply, &asking)? {
            BatchReply::Found(found) => return Ok(found),
            BatchReply::Unknown(unknown) => unknown,
        };
        let before = asking.len();
        asking = asking
            .into_iter()
            .enumerate()
            .filter(|(index, _)| !unknown.contains(index))
            .map(|(_, value)| value)
            .collect();
        if asking.len() == before {
            return Err(LinearError::GraphQl(
                "Linear refused the query without naming an alias asked for".to_owned(),
            ));
        }
    }
    Ok(T::default())
}

/// The issues of `team_keys`' teams that the commit `subjects` name, as
/// [`identifiers_in`] matches a prompt, de-duplicated in first-seen order;
/// none with no team keys.
pub(crate) fn commit_issues(subjects: &[&str], team_keys: &[String]) -> Vec<String> {
    if team_keys.is_empty() {
        return Vec::new();
    }
    let mut issues: Vec<String> = Vec::new();
    for issue in subjects
        .iter()
        .flat_map(|subject| identifiers_in(subject, team_keys))
    {
        if !issues.contains(&issue) {
            issues.push(issue);
        }
    }
    issues
}

/// The Linear issue identifiers in `text`, deduplicated, in first-seen
/// order: every `KEY-123` that stands as a word of its own and whose key is
/// one of `team_keys` (case-sensitive), and the identifier in every
/// `linear.app/{workspace}/issue/{ID}` URL, whatever its key.
pub(crate) fn identifiers_in(text: &str, team_keys: &[String]) -> Vec<String> {
    let mut found: Vec<(usize, &str)> = bare_identifiers(text)
        .filter(|(_, identifier)| {
            team_keys
                .iter()
                .any(|key| Some(key.as_str()) == team_key(identifier))
        })
        .chain(url_identifiers(text))
        .collect();
    found.sort_by_key(|(start, _)| *start);
    let mut identifiers: Vec<String> = Vec::new();
    for (_, identifier) in found {
        if !identifiers.iter().any(|seen| seen == identifier) {
            identifiers.push(identifier.to_owned());
        }
    }
    identifiers
}

/// The team key of `identifier`, the text before its `-`.
fn team_key(identifier: &str) -> Option<&str> {
    identifier.split_once('-').map(|(key, _)| key)
}

/// Every `KEY-123` in `text` with no word character on either side, with
/// where it starts.
fn bare_identifiers(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut next = 0;
    std::iter::from_fn(move || {
        while next < text.len() {
            let start = next;
            if !word_before(text, start)
                && let Some(end) = identifier_at(text, start)
            {
                next = end;
                return Some((start, &text[start..end]));
            }
            next += text[start..].chars().next().map_or(1, char::len_utf8);
        }
        None
    })
}

/// The identifier of every `linear.app/{workspace}/issue/{ID}` URL in
/// `text`, with where the identifier starts.
fn url_identifiers(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.match_indices(URL_HOST).filter_map(move |(at, _)| {
        let workspace_start = at + URL_HOST.len();
        let workspace = text[workspace_start..]
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'-' || *byte == b'_')
            .count();
        let path = workspace_start + workspace;
        if workspace == 0 || !text[path..].starts_with(URL_ISSUE) {
            return None;
        }
        let start = path + URL_ISSUE.len();
        identifier_at(text, start).map(|end| (start, &text[start..end]))
    })
}

/// Where a `KEY-123` that starts at `start` ends: an uppercase letter, then
/// uppercase letters and digits, a `-`, at least one digit, and no word
/// character after it.
fn identifier_at(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if !bytes.get(start)?.is_ascii_uppercase() {
        return None;
    }
    let key_end = start
        + bytes[start..]
            .iter()
            .take_while(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
            .count();
    if bytes.get(key_end) != Some(&b'-') {
        return None;
    }
    let digits = bytes[key_end + 1..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let end = key_end + 1 + digits;
    (digits > 0 && !word_at(text, end)).then_some(end)
}

/// Whether the character just before byte `at` is a word character.
fn word_before(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_some_and(is_word)
}

/// Whether the character at byte `at` is a word character.
fn word_at(text: &str, at: usize) -> bool {
    text[at..].chars().next().is_some_and(is_word)
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// The fake transport and the canned replies the client's tests and the
/// daemon's Linear wiring tests share.
#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "fakes assert preconditions with expect; panic messages aid debugging"
)]
pub(crate) mod test_support {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use futures::future::BoxFuture;
    use serde_json::{Value, json};

    use super::{LinearClient, LinearError, LinearReply, LinearTransport};
    use crate::user_env::Secret;

    /// The key [`keyed`] gives a client; the fake checks every request
    /// carries it, or a key [`Fake::accept`] added.
    pub(crate) const KEY: &str = "lin_api_test";

    /// Canned replies, handed out in order, every request body posted and
    /// the key each was posted with. A request with no reply left fails the
    /// test.
    #[derive(Clone, Default)]
    pub(crate) struct Fake {
        replies: Arc<Mutex<VecDeque<Result<LinearReply, LinearError>>>>,
        requests: Arc<Mutex<Vec<Value>>>,
        accepted: Arc<Mutex<Vec<String>>>,
        keys: Arc<Mutex<Vec<String>>>,
    }

    impl Fake {
        pub(crate) fn with(replies: Vec<Result<Value, LinearError>>) -> Self {
            let replies: Vec<Result<LinearReply, LinearError>> = replies
                .into_iter()
                .map(|reply| reply.map(LinearReply::ok))
                .collect();
            Self {
                replies: Arc::new(Mutex::new(VecDeque::from(replies))),
                ..Self::default()
            }
        }

        /// Accept requests posted with `key` too, besides [`KEY`].
        pub(crate) fn accept(&self, key: &str) {
            self.accepted
                .lock()
                .expect("accepted lock")
                .push(key.to_owned());
        }

        /// The key each request was posted with, in order.
        pub(crate) fn keys(&self) -> Vec<String> {
            self.keys.lock().expect("keys lock").clone()
        }

        /// Queue `reply` after the ones already queued.
        pub(crate) fn push(&self, reply: Result<Value, LinearError>) {
            self.replies
                .lock()
                .expect("replies lock")
                .push_back(reply.map(LinearReply::ok));
        }

        /// Queue `reply` after the ones already queued.
        pub(crate) fn push_reply(&self, reply: LinearReply) {
            self.replies
                .lock()
                .expect("replies lock")
                .push_back(Ok(reply));
        }

        pub(crate) fn requests(&self) -> Vec<Value> {
            self.requests.lock().expect("requests lock").clone()
        }
    }

    impl LinearTransport for Fake {
        fn post<'a>(
            &'a self,
            key: &'a Secret,
            body: Value,
        ) -> BoxFuture<'a, Result<LinearReply, LinearError>> {
            let accepted = key.expose() == KEY
                || self
                    .accepted
                    .lock()
                    .expect("accepted lock")
                    .iter()
                    .any(|other| other == key.expose());
            assert!(accepted, "the client posts with its key");
            self.keys
                .lock()
                .expect("keys lock")
                .push(key.expose().to_owned());
            self.requests.lock().expect("requests lock").push(body);
            let reply = self
                .replies
                .lock()
                .expect("replies lock")
                .pop_front()
                .expect("a canned reply for every request");
            Box::pin(async move { reply })
        }
    }

    /// A client with [`KEY`] posting through `fake`.
    pub(crate) fn keyed(fake: &Fake) -> LinearClient {
        LinearClient::new(Some(Secret::new(KEY.to_owned())), Box::new(fake.clone()))
    }

    pub(crate) fn issue_json(identifier: &str) -> Value {
        json!({
            "identifier": identifier,
            "title": format!("Title of {identifier}"),
            "url": format!("https://linear.app/acme/issue/{identifier}/title"),
            "priority": 2,
            "priorityLabel": "High",
            "updatedAt": "2026-11-17T10:30:00.000Z",
            "state": { "name": "In Progress", "type": "started", "color": "#f2c94c" },
            "project": { "name": "Linear links" },
            "assignee": { "name": "Owner" },
            "releases": { "nodes": [ { "name": "v0.9" }, { "name": "v1.0" } ] }
        })
    }

    /// [`issue_json`] for an issue Linear reports completed at `completed_at`.
    pub(crate) fn done_issue_json(
        identifier: &str,
        completed_at: chrono::DateTime<chrono::Utc>,
    ) -> Value {
        let mut issue = issue_json(identifier);
        issue["state"] = json!({ "name": "Done", "type": "completed", "color": "#5e6ad2" });
        issue["completedAt"] = json!(completed_at.to_rfc3339());
        issue
    }

    /// [`issue_json`] for an issue in `releases`, each an `(id, name)`.
    pub(crate) fn release_issue_json(identifier: &str, releases: &[(&str, &str)]) -> Value {
        let mut issue = issue_json(identifier);
        let nodes: Vec<Value> = releases
            .iter()
            .map(|(id, name)| json!({ "id": id, "name": name }))
            .collect();
        issue["releases"] = json!({ "nodes": nodes });
        issue
    }

    /// A release as the counts query returns it: `done` completed issues on
    /// its page, more on a next page when `more`, of `total`.
    pub(crate) fn release_counts_json(
        id: &str,
        name: &str,
        done: usize,
        total: u32,
        more: bool,
    ) -> Value {
        let nodes: Vec<Value> = (0..done)
            .map(|index| json!({ "id": format!("{id}-done-{index}") }))
            .collect();
        json!({
            "id": id,
            "name": name,
            "issueCount": total,
            "done": { "nodes": nodes, "pageInfo": { "hasNextPage": more } }
        })
    }

    /// A counts reply holding each of `releases` under its alias, in order.
    pub(crate) fn counts_reply(releases: Vec<Value>) -> Value {
        let data: serde_json::Map<String, Value> = releases
            .into_iter()
            .enumerate()
            .map(|(index, release)| (format!("r{index}"), release))
            .collect();
        json!({ "data": data })
    }

    /// A reply holding each identifier under its alias, in order.
    pub(crate) fn batch_reply(identifiers: &[String]) -> Value {
        let data: serde_json::Map<String, Value> = identifiers
            .iter()
            .enumerate()
            .map(|(index, id)| (format!("i{index}"), issue_json(id)))
            .collect();
        json!({ "data": data })
    }

    /// The context query's reply: `team_keys` and the workspace `url_key`,
    /// whose name is [`workspace_name`] of it.
    pub(crate) fn context_reply(team_keys: &[&str], url_key: &str) -> Value {
        let nodes: Vec<Value> = team_keys.iter().map(|key| json!({ "key": key })).collect();
        json!({
            "data": {
                "teams": { "nodes": nodes },
                "organization": { "name": workspace_name(url_key), "urlKey": url_key }
            }
        })
    }

    /// The workspace name [`context_reply`] gives the workspace `url_key`.
    pub(crate) fn workspace_name(url_key: &str) -> String {
        format!("{url_key} workspace")
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; panic messages aid debugging"
)]
mod tests {
    use chrono::{TimeDelta, TimeZone};
    use protocol::{LinearState, LinearStateKind};
    use reqwest::header::HeaderMap;
    use serde_json::json;

    use super::test_support::{
        Fake, batch_reply, counts_reply, done_issue_json, issue_json, keyed, release_counts_json,
        release_issue_json,
    };
    use super::*;

    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 18, 12, 0, 0)
            .single()
            .expect("a valid time")
    }

    fn ids(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn variables(request: &Value) -> serde_json::Map<String, Value> {
        request["variables"]
            .as_object()
            .expect("the request carries variables")
            .clone()
    }

    /// A reader of the process environment holding these two variables.
    fn holding(offline: Option<&str>, base_url: Option<&str>) -> impl Fn(&str) -> Option<String> {
        move |name| match name {
            OFFLINE_VARIABLE => offline.map(str::to_owned),
            BASE_URL_VARIABLE => base_url.map(str::to_owned),
            _ => None,
        }
    }

    #[test]
    fn offline_has_no_endpoint_whatever_the_base_url() {
        for base_url in [None, Some("http://127.0.0.1:5000"), Some("https://x.test")] {
            assert_eq!(endpoint_for(holding(Some("1"), base_url)), None);
        }
    }

    #[test]
    fn no_base_url_leaves_the_real_endpoint() {
        for offline in [None, Some("0"), Some("")] {
            for base_url in [None, Some("")] {
                assert_eq!(
                    endpoint_for(holding(offline, base_url)).as_deref(),
                    Some(ENDPOINT)
                );
            }
        }
    }

    #[cfg(not(feature = "e2e-loopback-peers"))]
    #[test]
    fn a_build_without_loopback_peers_never_reads_the_base_url() {
        let asked = std::cell::RefCell::new(Vec::new());
        let endpoint = endpoint_for(|name| {
            asked.borrow_mut().push(name.to_owned());
            (name == BASE_URL_VARIABLE).then(|| "http://127.0.0.1:5000".to_owned())
        });
        assert_eq!(endpoint.as_deref(), Some(ENDPOINT));
        assert_eq!(asked.into_inner(), [OFFLINE_VARIABLE]);
    }

    #[cfg(feature = "e2e-loopback-peers")]
    #[test]
    fn a_build_with_loopback_peers_applies_the_base_url() {
        assert_eq!(
            endpoint_for(holding(Some("0"), Some("http://127.0.0.1:5000"))).as_deref(),
            Some("http://127.0.0.1:5000/graphql")
        );
        assert_eq!(
            endpoint_for(holding(None, Some("https://example.test"))),
            None,
            "a wrong value takes the daemon off Linear"
        );
    }

    #[test]
    fn a_loopback_base_url_gives_its_graphql_path() {
        for origin in [
            "http://127.0.0.1:5000",
            "https://[::1]:8443",
            "http://localhost",
        ] {
            assert_eq!(
                overridden_endpoint(Some(origin)),
                Some(format!("{origin}/graphql"))
            );
        }
    }

    #[test]
    fn any_other_base_url_gives_no_endpoint() {
        for value in [
            "https://example.test",
            "http://10.0.0.1:9",
            "http://127.0.0.1:5000/graphql",
            "http://127.0.0.1:5000/",
            "http://127.0.0.1@example.test",
            "127.0.0.1:5000",
            "ftp://127.0.0.1",
            " ",
        ] {
            assert_eq!(overridden_endpoint(Some(value)), None, "{value:?}");
        }
    }

    fn cached(identifier: &str, fetched_at: DateTime<Utc>) -> LinearIssue {
        LinearIssue {
            identifier: identifier.to_owned(),
            title: "A title".to_owned(),
            url: format!("https://linear.app/acme/issue/{identifier}"),
            state: None,
            priority: 0,
            priority_label: "No priority".to_owned(),
            project: None,
            releases: Vec::new(),
            assignee: None,
            updated_at: None,
            completed_at: None,
            fetched_at,
            stale: false,
        }
    }

    #[tokio::test]
    async fn a_missing_key_makes_no_request() {
        let fake = Fake::default();
        let mut client = LinearClient::new(None, Box::new(fake.clone()));
        assert!(!client.key_configured());
        client
            .refresh_context(t0())
            .await
            .expect("no key is not an error");
        let issues = client.fetch_issues(&ids(&["RT-1"]), t0()).await.issues;
        assert_eq!(issues, Vec::<LinearIssue>::new());
        assert!(client.context().is_none());
        assert!(fake.requests().is_empty(), "no request without a key");
    }

    #[tokio::test]
    async fn the_context_query_parses_team_keys_and_the_workspace() {
        let fake = Fake::with(vec![Ok(json!({
            "data": {
                "teams": { "nodes": [ { "key": "RT" }, { "key": "OPS" } ] },
                "organization": { "name": "Acme Inc", "urlKey": "acme" }
            }
        }))]);
        let mut client = keyed(&fake);
        client
            .refresh_context(t0())
            .await
            .expect("the context parses");
        assert_eq!(
            client.context(),
            Some(&LinearContextData {
                team_keys: ids(&["RT", "OPS"]),
                workspace: Some("acme".to_owned()),
                workspace_name: Some("Acme Inc".to_owned()),
            })
        );
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        let query = requests[0]["query"].as_str().expect("a query string");
        assert!(query.contains("teams { nodes { key } }"), "{query}");
        assert!(query.contains("organization { name urlKey }"), "{query}");
    }

    #[test]
    fn http_401_and_403_are_a_rejected_key_and_500_is_not() {
        assert!(status_error(401).is_rejected());
        assert!(status_error(403).is_rejected());
        let server = status_error(500);
        assert!(!server.is_rejected());
        assert!(matches!(server, LinearError::Status(500)), "{server:?}");
        assert_eq!(
            LinearError::Rejected.to_string(),
            "Linear refused the API key"
        );
    }

    #[test]
    fn into_json_maps_each_status_and_keeps_a_2xx_body() {
        let body = json!({ "data": { "ok": true } });
        let ok = LinearReply {
            status: 200,
            body: body.clone(),
            rate: RateHeaders::default(),
        };
        assert_eq!(ok.into_json().expect("200 is a reply"), body);

        for status in [401, 403] {
            let reply = LinearReply {
                status,
                body: Value::Null,
                rate: RateHeaders::default(),
            };
            let err = reply.into_json().expect_err("a refused key errors");
            assert!(matches!(err, LinearError::Rejected), "{status}: {err:?}");
        }
        let err = limited_reply()
            .into_json()
            .expect_err("a rate limit errors");
        assert!(matches!(err, LinearError::RateLimited), "429: {err:?}");
        let reply = LinearReply {
            status: 500,
            body: Value::Null,
            rate: RateHeaders::default(),
        };
        let err = reply.into_json().expect_err("a failed status errors");
        assert!(matches!(err, LinearError::Status(500)), "500: {err:?}");
    }

    /// A bare 429 reply.
    fn limited_reply() -> LinearReply {
        LinearReply {
            status: 429,
            body: Value::Null,
            rate: RateHeaders::default(),
        }
    }

    #[test]
    fn a_ratelimited_graphql_error_is_a_rate_limit() {
        let body = json!({
            "data": null,
            "errors": [ { "message": "Rate limit exceeded", "extensions": { "code": "RATELIMITED" } } ]
        });
        for status in [200, 400] {
            let reply = LinearReply {
                status,
                body: body.clone(),
                rate: RateHeaders::default(),
            };
            let err = reply.into_json().expect_err("a rate limit errors");
            assert!(matches!(err, LinearError::RateLimited), "{status}: {err:?}");
        }
    }

    #[tokio::test]
    async fn a_rate_limited_batch_asks_no_further_batch() {
        let asked: Vec<String> = (1..=51).map(|number| format!("RT-{number}")).collect();
        let fake = Fake::with(Vec::new());
        fake.push_reply(limited_reply());
        let mut client = keyed(&fake);

        let outcome = client.fetch_issues(&asked, t0()).await;

        assert_eq!(fake.requests().len(), 1, "the second batch is not asked");
        assert_eq!(
            outcome.failure.map(|failure| failure.text).as_deref(),
            Some("Linear's rate limit is used up")
        );
    }

    #[tokio::test]
    async fn a_rate_limited_counts_batch_asks_no_further_batch() {
        let asked: Vec<String> = (0..31).map(|index| format!("rel-{index}")).collect();
        let fake = Fake::with(Vec::new());
        fake.push_reply(limited_reply());
        let client = keyed(&fake);

        let outcome = client.fetch_release_counts(&asked).await;

        assert_eq!(fake.requests().len(), 1, "the second batch is not asked");
        assert_eq!(
            outcome.failure.map(|failure| failure.text).as_deref(),
            Some("Linear's rate limit is used up")
        );
    }

    #[test]
    fn rate_headers_read_whole_fractional_negative_text_and_missing() {
        let mut headers = HeaderMap::new();
        headers.insert("x-complexity", HeaderValue::from_static("58"));
        headers.insert(
            "x-ratelimit-requests-remaining",
            HeaderValue::from_static("0"),
        );
        headers.insert(
            "x-ratelimit-requests-reset",
            HeaderValue::from_static("1797381919275.5"),
        );
        headers.insert(
            "x-ratelimit-complexity-remaining",
            HeaderValue::from_static("42"),
        );
        headers.insert(
            "x-ratelimit-complexity-reset",
            HeaderValue::from_static("1759312345678"),
        );
        let rate = RateHeaders::from_headers(&headers);
        assert_eq!(
            rate,
            RateHeaders {
                complexity: Some(58),
                requests_remaining: Some(0),
                requests_reset_ms: Some(1_797_381_919_275),
                complexity_remaining: Some(42),
                complexity_reset_ms: Some(1_759_312_345_678),
            }
        );

        for bad in ["-1", "-0.5", "not a number", "NaN"] {
            let mut headers = HeaderMap::new();
            headers.insert("x-ratelimit-requests-reset", HeaderValue::from_static(bad));
            headers.insert(
                "x-ratelimit-complexity-reset",
                HeaderValue::from_static(bad),
            );
            assert_eq!(
                RateHeaders::from_headers(&headers).requests_reset_ms,
                None,
                "{bad:?}"
            );
            assert_eq!(
                RateHeaders::from_headers(&headers).complexity_reset_ms,
                None,
                "{bad:?}"
            );
        }

        let mut headers = HeaderMap::new();
        headers.insert(
            "x-ratelimit-requests-remaining",
            HeaderValue::from_static("2.5"),
        );
        headers.insert("x-complexity", HeaderValue::from_static("1.5"));
        let rate = RateHeaders::from_headers(&headers);
        assert_eq!(rate.requests_remaining, None);
        assert_eq!(rate.complexity, None);

        assert_eq!(
            RateHeaders::from_headers(&HeaderMap::new()),
            RateHeaders::default()
        );
    }

    /// Linear's reply to a request with a revoked or invalid key.
    fn authentication_error() -> Value {
        json!({
            "data": null,
            "errors": [ {
                "message": "Authentication required, not authenticated",
                "extensions": { "code": "AUTHENTICATION_ERROR" }
            } ]
        })
    }

    #[tokio::test]
    async fn a_graphql_authentication_error_is_a_rejected_key() {
        let fake = Fake::with(vec![Ok(authentication_error()), Ok(authentication_error())]);
        let mut client = keyed(&fake);
        let err = client
            .refresh_context(t0())
            .await
            .expect_err("the context fetch fails");
        assert!(err.is_rejected(), "{err:?}");

        let all: Vec<String> = (1..=60).map(|n| format!("RT-{n}")).collect();
        let outcome = client.fetch_issues(&all, t0()).await;
        let failure = outcome.failure.expect("the fetch failed");
        assert!(failure.rejected, "{failure:?}");
        assert_eq!(failure.text, "Linear refused the API key");
        assert_eq!(
            fake.requests().len(),
            2,
            "no second batch is asked with a refused key"
        );

        let fake = Fake::with(vec![Ok(json!({
            "data": null,
            "errors": [ { "message": "Internal error", "extensions": { "code": "INTERNAL" } } ]
        }))]);
        let mut client = keyed(&fake);
        let err = client
            .refresh_context(t0())
            .await
            .expect_err("the context fetch fails");
        assert!(!err.is_rejected(), "{err:?}");
    }

    #[tokio::test]
    async fn the_context_is_due_after_four_minutes() {
        let reply = json!({
            "data": { "teams": { "nodes": [ { "key": "RT" } ] }, "organization": { "urlKey": "acme" } }
        });
        let fake = Fake::with(vec![Ok(reply)]);
        let mut client = keyed(&fake);
        assert!(client.context_due(t0()), "due before the first fetch");
        client
            .refresh_context(t0())
            .await
            .expect("the context parses");
        assert!(!client.context_due(t0() + TimeDelta::minutes(3) + TimeDelta::seconds(59)));
        assert!(!client.context_due(t0() + TimeDelta::minutes(4)));
        assert!(client.context_due(t0() + TimeDelta::minutes(4) + TimeDelta::seconds(1)));
        assert!(
            client.context_due(t0() + TimeDelta::minutes(5)),
            "every 5-minute tick refreshes it"
        );
    }

    #[tokio::test]
    async fn issues_are_fetched_in_batches_of_fifty() {
        let all: Vec<String> = (1..=120).map(|n| format!("RT-{n}")).collect();
        let fake = Fake::with(vec![
            Ok(batch_reply(&all[0..50])),
            Ok(batch_reply(&all[50..100])),
            Ok(batch_reply(&all[100..120])),
        ]);
        let mut client = keyed(&fake);
        let issues = client.fetch_issues(&all, t0()).await.issues;
        assert_eq!(issues.len(), 120);
        let requests = fake.requests();
        assert_eq!(requests.len(), 3);
        let sizes: Vec<usize> = requests.iter().map(|r| variables(r).len()).collect();
        assert_eq!(sizes, vec![50, 50, 20]);
        assert_eq!(variables(&requests[1])["i0"], json!("RT-51"));
        let query = requests[0]["query"].as_str().expect("a query string");
        assert!(query.contains("i49: issue(id: $i49)"), "{query}");
        assert!(!query.contains("i50:"), "{query}");
        assert!(client.cache().get("RT-120").is_some());
    }

    #[tokio::test]
    async fn an_issue_parses_every_field_and_an_unknown_state_type() {
        let mut odd = issue_json("RT-2");
        odd["state"]["type"] = json!("paused");
        odd["project"] = Value::Null;
        odd["assignee"] = Value::Null;
        odd["updatedAt"] = Value::Null;
        odd["releases"] = json!({ "nodes": [] });
        let fake = Fake::with(vec![Ok(
            json!({ "data": { "i0": issue_json("RT-1"), "i1": odd } }),
        )]);
        let mut client = keyed(&fake);
        let issues = client
            .fetch_issues(&ids(&["RT-1", "RT-2"]), t0())
            .await
            .issues;
        let full = LinearIssue {
            identifier: "RT-1".to_owned(),
            title: "Title of RT-1".to_owned(),
            url: "https://linear.app/acme/issue/RT-1/title".to_owned(),
            state: Some(LinearState {
                name: "In Progress".to_owned(),
                kind: LinearStateKind::Started,
                color: "#f2c94c".to_owned(),
            }),
            priority: 2,
            priority_label: "High".to_owned(),
            project: Some("Linear links".to_owned()),
            releases: ids(&["v0.9", "v1.0"]),
            assignee: Some("Owner".to_owned()),
            updated_at: Some(
                Utc.with_ymd_and_hms(2026, 11, 17, 10, 30, 0)
                    .single()
                    .expect("a valid time"),
            ),
            completed_at: None,
            fetched_at: t0(),
            stale: false,
        };
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0], full);
        let second = &issues[1];
        assert_eq!(
            second.state.as_ref().map(|state| &state.kind),
            Some(&LinearStateKind::Unknown)
        );
        assert_eq!(second.project, None);
        assert_eq!(second.assignee, None);
        assert_eq!(second.updated_at, None);
        assert_eq!(second.releases, Vec::<String>::new());
        assert_eq!(client.cache().get("RT-1"), Some(&full));
    }

    #[tokio::test]
    async fn an_issue_parses_completed_at() {
        let completed_at = Utc
            .with_ymd_and_hms(2026, 11, 17, 11, 0, 0)
            .single()
            .expect("a valid time");
        let fake = Fake::with(vec![Ok(
            json!({ "data": { "i0": done_issue_json("RT-1", completed_at) } }),
        )]);
        let mut client = keyed(&fake);

        let issues = client.fetch_issues(&ids(&["RT-1"]), t0()).await.issues;

        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].completed_at, Some(completed_at));
        assert_eq!(
            issues[0].state.as_ref().map(|state| &state.kind),
            Some(&LinearStateKind::Completed)
        );
        let query = fake.requests()[0]["query"]
            .as_str()
            .expect("the request carries a query")
            .to_owned();
        assert!(query.contains("completedAt"), "{query}");
    }

    #[tokio::test]
    async fn an_issue_without_completed_at_reads_none() {
        let mut cleared = issue_json("RT-2");
        cleared["completedAt"] = Value::Null;
        let fake = Fake::with(vec![Ok(
            json!({ "data": { "i0": issue_json("RT-1"), "i1": cleared } }),
        )]);
        let mut client = keyed(&fake);

        let issues = client
            .fetch_issues(&ids(&["RT-1", "RT-2"]), t0())
            .await
            .issues;

        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].completed_at, None, "a reply without the field");
        assert_eq!(issues[1].completed_at, None, "a null field");
    }

    #[tokio::test]
    async fn an_unknown_identifier_is_skipped() {
        // An alias that comes back null.
        let fake = Fake::with(vec![Ok(
            json!({ "data": { "i0": issue_json("RT-1"), "i1": null } }),
        )]);
        let mut client = keyed(&fake);
        let issues = client
            .fetch_issues(&ids(&["RT-1", "RT-404"]), t0())
            .await
            .issues;
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].identifier, "RT-1");
        assert_eq!(fake.requests().len(), 1);

        // Linear's own answer: the unknown issue fails the query with an
        // error at its alias, so the batch is asked again without it.
        let fake = Fake::with(vec![
            Ok(json!({
                "data": null,
                "errors": [ { "message": "Entity not found: Issue", "path": ["i1"] } ]
            })),
            Ok(batch_reply(&ids(&["RT-3"]))),
        ]);
        let mut client = keyed(&fake);
        let issues = client
            .fetch_issues(&ids(&["RT-3", "RT-404"]), t0())
            .await
            .issues;
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].identifier, "RT-3");
        assert!(!issues[0].stale);
        let requests = fake.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            variables(&requests[1]),
            json!({ "i0": "RT-3" })
                .as_object()
                .expect("an object")
                .clone()
        );
        assert!(client.cache().get("RT-404").is_none());
    }

    #[tokio::test]
    async fn an_http_error_marks_the_batch_stale() {
        let fake = Fake::with(vec![
            Ok(batch_reply(&ids(&["RT-1"]))),
            Err(LinearError::Status(500)),
        ]);
        let mut client = keyed(&fake);
        client.fetch_issues(&ids(&["RT-1"]), t0()).await;
        let later = t0() + TimeDelta::minutes(2);
        let issues = client
            .fetch_issues(&ids(&["RT-1", "RT-9"]), later)
            .await
            .issues;
        assert_eq!(issues.len(), 1, "only the cached copy comes back");
        assert!(issues[0].stale);
        assert_eq!(issues[0].fetched_at, t0(), "the copy keeps its fetch time");
        let copy = client.cache().get("RT-1").expect("the copy stays cached");
        assert!(copy.stale);
        assert!(
            client.cache().get("RT-9").is_none(),
            "a failed batch creates no entry"
        );
    }

    #[tokio::test]
    async fn a_graphql_error_marks_the_batch_stale() {
        let fake = Fake::with(vec![
            Ok(batch_reply(&ids(&["RT-1"]))),
            Ok(json!({ "data": null, "errors": [ { "message": "Internal error" } ] })),
        ]);
        let mut client = keyed(&fake);
        client.fetch_issues(&ids(&["RT-1"]), t0()).await;
        let issues = client
            .fetch_issues(&ids(&["RT-1"]), t0() + TimeDelta::minutes(2))
            .await
            .issues;
        assert_eq!(issues.len(), 1);
        assert!(issues[0].stale);
        assert!(client.cache().get("RT-1").expect("cached").stale);
        assert_eq!(
            fake.requests().len(),
            2,
            "an error without an alias path is not retried"
        );
    }

    /// Linear's error naming the issue at `alias` as not found.
    fn not_found(alias: &str) -> Value {
        json!({
            "data": null,
            "errors": [ { "message": "Entity not found: Issue", "path": [alias] } ]
        })
    }

    #[tokio::test]
    async fn two_unknown_identifiers_named_one_per_reply_still_fetch_the_rest() {
        let fake = Fake::with(vec![
            Ok(not_found("i1")),
            Ok(not_found("i1")),
            Ok(batch_reply(&ids(&["RT-1", "RT-2"]))),
        ]);
        let mut client = keyed(&fake);
        let asked = ids(&["RT-1", "RT-404", "RT-405", "RT-2"]);
        let issues = client.fetch_issues(&asked, t0()).await.issues;
        let fetched: Vec<&str> = issues
            .iter()
            .map(|issue| issue.identifier.as_str())
            .collect();
        assert_eq!(fetched, ["RT-1", "RT-2"]);
        assert!(issues.iter().all(|issue| !issue.stale));
        let requests = fake.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(
            variables(&requests[1]),
            json!({ "i0": "RT-1", "i1": "RT-405", "i2": "RT-2" })
                .as_object()
                .expect("an object")
                .clone()
        );
        assert_eq!(
            variables(&requests[2]),
            json!({ "i0": "RT-1", "i1": "RT-2" })
                .as_object()
                .expect("an object")
                .clone()
        );
        assert!(client.cache().get("RT-404").is_none());
        assert!(client.cache().get("RT-405").is_none());
    }

    #[tokio::test]
    async fn a_reply_naming_an_alias_no_longer_asked_for_fails_the_batch() {
        let fake = Fake::with(vec![
            Ok(batch_reply(&ids(&["RT-1"]))),
            Ok(not_found("i1")),
            Ok(not_found("i1")),
        ]);
        let mut client = keyed(&fake);
        client.fetch_issues(&ids(&["RT-1"]), t0()).await;
        let later = t0() + TimeDelta::minutes(2);
        let issues = client
            .fetch_issues(&ids(&["RT-1", "RT-404"]), later)
            .await
            .issues;
        assert_eq!(issues.len(), 1, "only the cached copy comes back");
        assert!(issues[0].stale, "no progress fails the batch");
        assert_eq!(fake.requests().len(), 3);
    }

    #[tokio::test]
    async fn a_moved_issue_is_cached_under_the_identifier_asked_for() {
        let fake = Fake::with(vec![Ok(json!({ "data": { "i0": issue_json("RT-9") } }))]);
        let mut client = keyed(&fake);
        let issues = client.fetch_issues(&ids(&["ABC-5"]), t0()).await.issues;
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].identifier, "ABC-5");
        assert_eq!(issues[0].url, "https://linear.app/acme/issue/RT-9/title");
        let copy = client.cache().get("ABC-5").expect("cached under ABC-5");
        assert_eq!(copy.title, "Title of RT-9");
        assert!(
            !client
                .cache()
                .needs_fetch("ABC-5", t0() + TimeDelta::seconds(30))
        );
        assert!(client.cache().get("RT-9").is_none());
    }

    #[tokio::test]
    async fn release_ids_parse_from_an_issues_releases() {
        let issue = release_issue_json("RT-1", &[("rel-a", "vNext"), ("rel-b", "v2")]);
        let fake = Fake::with(vec![Ok(json!({ "data": { "i0": issue } }))]);
        let mut client = keyed(&fake);

        let outcome = client.fetch_issues(&ids(&["RT-1"]), t0()).await;

        assert_eq!(
            outcome.release_ids,
            HashMap::from([("RT-1".to_owned(), ids(&["rel-a", "rel-b"]))])
        );
        assert_eq!(
            outcome.issues[0].releases,
            ids(&["vNext", "v2"]),
            "the copy keeps the names only"
        );
        let query = fake.requests()[0]["query"]
            .as_str()
            .expect("a query")
            .to_owned();
        assert!(query.contains("releases { nodes { id name } }"), "{query}");
    }

    #[tokio::test]
    async fn release_counts_parse_done_and_total() {
        let fake = Fake::with(vec![Ok(counts_reply(vec![release_counts_json(
            "rel-a", "vNext", 11, 18, false,
        )]))]);
        let client = keyed(&fake);

        let outcome = client.fetch_release_counts(&ids(&["rel-a"])).await;

        assert_eq!(
            outcome,
            CountsOutcome {
                counts: vec![ReleaseCounts {
                    id: "rel-a".to_owned(),
                    name: "vNext".to_owned(),
                    done: 11,
                    total: 18,
                    completed_at: None,
                }],
                failure: None,
                unasked: Vec::new(),
            }
        );
        let request = &fake.requests()[0];
        assert_eq!(
            variables(request),
            json!({ "r0": "rel-a" })
                .as_object()
                .expect("an object")
                .clone()
        );
        let query = request["query"].as_str().expect("a query");
        assert!(
            query.starts_with("query ReleaseCounts($r0: String!) { r0: release(id: $r0) { id name completedAt issueCount done: issues("),
            "{query}"
        );
        assert!(
            query.contains(
                "issues(filter: { state: { type: { eq: \"completed\" } } }, first: 250) \
                 { nodes { id } pageInfo { hasNextPage } }"
            ),
            "{query}"
        );
    }

    #[tokio::test]
    async fn release_counts_go_out_in_batches_of_30() {
        let asked: Vec<String> = (0..31).map(|index| format!("rel-{index}")).collect();
        let first: Vec<Value> = asked[..30]
            .iter()
            .map(|id| release_counts_json(id, id, 1, 2, false))
            .collect();
        let fake = Fake::with(vec![
            Ok(counts_reply(first)),
            Ok(counts_reply(vec![release_counts_json(
                "rel-30", "rel-30", 1, 2, false,
            )])),
        ]);
        let client = keyed(&fake);

        let counts = client.fetch_release_counts(&asked).await.counts;

        let sizes: Vec<usize> = fake
            .requests()
            .iter()
            .map(|request| variables(request).len())
            .collect();
        assert_eq!(sizes, [30, 1]);
        assert_eq!(counts.len(), 31);
    }

    #[tokio::test]
    async fn a_capped_done_page_counts_250() {
        let fake = Fake::with(vec![Ok(counts_reply(vec![release_counts_json(
            "rel-a", "vNext", 250, 400, true,
        )]))]);
        let client = keyed(&fake);

        let counts = client.fetch_release_counts(&ids(&["rel-a"])).await.counts;

        assert_eq!(
            counts
                .iter()
                .map(|counts| (counts.done, counts.total))
                .collect::<Vec<_>>(),
            [(250, 400)]
        );
    }

    #[test]
    fn a_copy_older_than_a_minute_needs_a_fetch() {
        let mut cache = LinearCache::default();
        assert!(
            cache.needs_fetch("RT-1", t0()),
            "an absent issue needs a fetch"
        );
        cache.apply([cached("RT-1", t0())]);
        assert!(!cache.needs_fetch("RT-1", t0() + TimeDelta::seconds(30)));
        assert!(!cache.needs_fetch("RT-1", t0() + TimeDelta::minutes(1)));
        assert!(cache.needs_fetch("RT-1", t0() + TimeDelta::seconds(61)));
        assert_eq!(cache.get("RT-1").map(|issue| issue.fetched_at), Some(t0()));
    }

    #[test]
    fn identifiers_match_only_known_team_keys() {
        let keys = ids(&["RT", "OPS"]);
        assert_eq!(identifiers_in("RT-123", &keys), ids(&["RT-123"]));
        assert_eq!(
            identifiers_in("see RT-1, RT-22.", &keys),
            ids(&["RT-1", "RT-22"])
        );
        assert_eq!(
            identifiers_in("OPS-7 then RT-1 and RT-1 again", &keys),
            ids(&["OPS-7", "RT-1"])
        );
        for text in [
            "UTF-8", "SHA-256", "ISO-8601", "ABC-1", "XRT-1", "RT-1X", "rt-1", "RT-", "_RT-1",
        ] {
            assert!(
                identifiers_in(text, &keys).is_empty(),
                "{text} must not match"
            );
        }
        assert!(
            identifiers_in("RT-1", &[]).is_empty(),
            "no team keys, no bare identifiers"
        );
    }

    #[test]
    fn commit_subjects_name_issues_of_known_teams() {
        let keys = ids(&["RT", "OPS"]);
        assert_eq!(
            commit_issues(&["RT-5 fix", "merge OPS-1 and RT-6"], &keys),
            ids(&["RT-5", "OPS-1", "RT-6"])
        );
        assert_eq!(
            commit_issues(&["RT-5 wip, RT-5 again", "rework RT-5"], &keys),
            ids(&["RT-5"]),
            "a repeated key is named once, in first-seen order"
        );
    }

    #[test]
    fn no_team_keys_finds_nothing_in_commit_subjects() {
        let subjects = ["RT-443 the work", "https://linear.app/acme/issue/RT-1"];
        assert_eq!(commit_issues(&subjects, &[]), Vec::<String>::new());
    }

    #[test]
    fn a_linear_issue_url_yields_its_identifier() {
        let url = "https://linear.app/leftos/issue/RT-134/linear-protocol";
        assert_eq!(identifiers_in(url, &[]), ids(&["RT-134"]));
        assert_eq!(
            identifiers_in(url, &ids(&["RT"])),
            ids(&["RT-134"]),
            "deduplicated"
        );
        assert_eq!(
            identifiers_in(
                "RT-5 and https://linear.app/acme/issue/ABC-1/title",
                &ids(&["RT"])
            ),
            ids(&["RT-5", "ABC-1"]),
            "a URL counts whatever its key, in first-seen order"
        );
        assert_eq!(
            identifiers_in("(https://linear.app/acme/issue/ABC-12)", &[]),
            ids(&["ABC-12"])
        );
        assert_eq!(
            identifiers_in("https://linear.app/acme/project/ABC-1", &[]),
            Vec::<String>::new()
        );
    }
}
