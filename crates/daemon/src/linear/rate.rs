//! Linear's rate limit: the wait a reply asks for, and the one wait every
//! Linear request of the daemon honours. Linear's limits are the key's, so
//! the issue links, the Plan board and every other reader share one wait,
//! held in a [`RateSlot`] that is set and read without an async lock.

use std::time::Duration;

use serde_json::Value;
use tokio::sync::watch;
use tokio::time::Instant;

use super::{LinearReply, RateHeaders, error_list, is_authentication_error};

/// The shortest wait after a rate limit, and the whole wait when the reply
/// names no reset.
const POLL_INTERVAL: Duration = Duration::from_secs(60);
/// The longest wait after a rate limit or an exhausted limit.
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(3600);
/// The GraphQL error code Linear answers a rate limit with.
const RATE_LIMITED_ERROR: &str = "RATELIMITED";

/// What one read used: the requests sent, what they cost together and what
/// the last reply said about the rate limit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    pub(crate) requests: u32,
    pub(crate) complexity: u64,
    pub(crate) last_rate: RateHeaders,
    pub(crate) rate_limited: bool,
}

/// Whether Linear refused the key.
pub(crate) fn is_refused(reply: &LinearReply) -> bool {
    reply.status == 401 || reply.status == 403 || is_authentication_error(error_list(&reply.body))
}

/// Whether Linear refused the request for its rate limit: HTTP 429, or a
/// GraphQL error whose `extensions.code` is `RATELIMITED`, whatever the
/// status.
pub(crate) fn is_rate_limited(reply: &LinearReply) -> bool {
    reply.status == 429 || is_rate_limited_error(error_list(&reply.body))
}

fn is_rate_limited_error(errors: &[Value]) -> bool {
    errors.iter().any(|error| {
        error.pointer("/extensions/code").and_then(Value::as_str) == Some(RATE_LIMITED_ERROR)
    })
}

/// The delay before the next request when `reply`, on its own, limits it;
/// see [`next_delay`].
pub(crate) fn reply_delay(reply: &LinearReply, now_ms: u64) -> Option<Duration> {
    let usage = Usage {
        last_rate: reply.rate,
        rate_limited: !is_refused(reply) && is_rate_limited(reply),
        ..Usage::default()
    };
    next_delay(&usage, now_ms)
}

/// The delay before the next request when the last reply limited it: until
/// the spent limit's reset, at least [`POLL_INTERVAL`] and at most
/// [`MAX_RATE_LIMIT_WAIT`]; `None` when the last reply was not limited.
pub(crate) fn next_delay(usage: &Usage, now_ms: u64) -> Option<Duration> {
    let rate = usage.last_rate;
    let requests_spent = rate.requests_remaining == Some(0);
    let complexity_spent = rate.complexity_remaining == Some(0);
    if !(requests_spent || complexity_spent || usage.rate_limited) {
        return None;
    }
    let mut reset_ms: Option<u64> = None;
    if requests_spent || (usage.rate_limited && !complexity_spent) {
        reset_ms = reset_ms.max(rate.requests_reset_ms);
    }
    if complexity_spent {
        reset_ms = reset_ms.max(rate.complexity_reset_ms);
    }
    let Some(reset_ms) = reset_ms else {
        return Some(POLL_INTERVAL);
    };
    Some(
        Duration::from_millis(reset_ms.saturating_sub(now_ms))
            .clamp(POLL_INTERVAL, MAX_RATE_LIMIT_WAIT),
    )
}

/// When Linear's rate limit allows the next request, as one reply said. It
/// holds for the key alone, so it counts even when the request that met it
/// was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RateWait {
    /// Which key the reply limited.
    pub(crate) generation: u64,
    pub(crate) not_before: Instant,
}

/// The one wait: the key generation it is kept for, and when that key's next
/// request may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RateState {
    pub(crate) generation: u64,
    pub(crate) not_before: Option<Instant>,
}

impl RateState {
    /// When the next request with the key of `generation` may go; `None`
    /// when nothing holds it, or the wait is another key's.
    pub(crate) fn of(&self, generation: u64) -> Option<Instant> {
        self.not_before.filter(|_| self.generation == generation)
    }
}

/// The daemon's one Linear rate-limit wait. Every reply's wait is held here
/// as it arrives, and every reader but the Settings Test looks here before
/// it asks. A watch, so a reply is held while its reader waits for a lock,
/// and a reader can wake when the wait changes.
pub(crate) struct RateSlot {
    state: watch::Sender<RateState>,
}

impl RateSlot {
    /// A slot holding no wait, for the key of `generation`.
    pub(crate) fn new(generation: u64) -> Self {
        let (state, _receiver) = watch::channel(RateState {
            generation,
            not_before: None,
        });
        Self { state }
    }

    /// A receiver of the wait, starting at its current value.
    pub(crate) fn subscribe(&self) -> watch::Receiver<RateState> {
        self.state.subscribe()
    }

    /// The key generation the slot holds waits for.
    pub(crate) fn generation(&self) -> u64 {
        self.state.borrow().generation
    }

    /// Hold every request until `wait` is over. A wait of another key than
    /// the slot's, or one that ends no later than the wait held, changes
    /// nothing: a wait only ever moves later.
    pub(crate) fn hold(&self, wait: RateWait) {
        self.state.send_if_modified(|state| {
            let later = state.not_before.is_none_or(|held| held < wait.not_before);
            let applies = state.generation == wait.generation && later;
            if applies {
                state.not_before = Some(wait.not_before);
            }
            applies
        });
    }

    /// Hold the waits of the key of `generation` from now on, dropping any
    /// wait another key met.
    pub(crate) fn renew(&self, generation: u64) {
        let next = RateState {
            generation,
            not_before: None,
        };
        self.state.send_if_modified(|state| {
            let changed = *state != next;
            *state = next;
            changed
        });
    }

    /// Whether the key of `generation` waits at `now`.
    pub(crate) fn waiting(&self, generation: u64, now: Instant) -> bool {
        self.state
            .borrow()
            .of(generation)
            .is_some_and(|not_before| now < not_before)
    }

    /// Hold the wait `reply` asks for, if any, for the key of
    /// `generation`; `now_ms` is the time in epoch milliseconds.
    pub(crate) fn report(&self, generation: u64, reply: &LinearReply, now_ms: u64) {
        if let Some(delay) = reply_delay(reply, now_ms) {
            self.hold(RateWait {
                generation,
                not_before: Instant::now() + delay,
            });
        }
    }
}
