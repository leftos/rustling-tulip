//! The events waiting to go to the daemon: one queue per session.
//!
//! A session's events leave in the order they were stamped, one at a time; at
//! most [`FORWARDING_LIMIT`] sessions forward at once, taking turns. Nothing
//! here reads a clock or does any I/O.

use crate::hook::{Event, Source};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// The most events one session may have waiting.
const SESSION_EVENT_LIMIT: usize = 256;
/// The most bytes one session may have waiting, counted by [`charge`].
const SESSION_BYTE_LIMIT: usize = 4 * 1024 * 1024;
/// The most sessions known at once.
const SESSION_LIMIT: usize = 256;
/// The most events that may wait over all sessions.
const TOTAL_EVENT_LIMIT: usize = 4096;
/// The most bytes that may wait over all sessions, counted by [`charge`].
const TOTAL_BYTE_LIMIT: usize = 32 * 1024 * 1024;
/// What an event costs beside its body and its session's id, so that empty
/// events are not free.
const EVENT_OVERHEAD: usize = 256;
/// How many sessions may have an event on its way to the daemon at once.
const FORWARDING_LIMIT: usize = 8;

/// What `event` counts for against the byte limits while it waits.
fn charge(event: &Event) -> usize {
    event.body.len() + event.session_id.len() + EVENT_OVERHEAD
}

/// An event as it came in, before it is stamped.
pub(super) struct Arrival {
    pub(super) session_id: String,
    pub(super) source: Source,
    pub(super) body: Vec<u8>,
}

/// Why an event was dropped from its queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reason {
    /// There was no room: it was the oldest event of the largest queue, or its
    /// session was one too many.
    Full,
    /// Its time ran out before it could be sent.
    Expired,
}

/// An event that will never be sent.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Dropped {
    pub(super) session_id: String,
    pub(super) stamp: u128,
    pub(super) reason: Reason,
}

/// An event to send now. Its session sends nothing else until
/// [`Queues::finish`] is called for it.
pub(super) struct Ready {
    pub(super) event: Event,
    /// When its budget is spent.
    pub(super) deadline: Instant,
}

struct Waiting {
    event: Event,
    arrived: Instant,
}

#[derive(Default)]
struct Session {
    waiting: VecDeque<Waiting>,
    bytes: usize,
    in_flight: bool,
}

impl Session {
    fn pop(&mut self) -> Option<Waiting> {
        let waiting = self.waiting.pop_front()?;
        self.bytes -= charge(&waiting.event);
        Some(waiting)
    }

    fn is_over_its_limits(&self) -> bool {
        self.waiting.len() > SESSION_EVENT_LIMIT || self.bytes > SESSION_BYTE_LIMIT
    }
}

/// Every session's queue. A session is known only while it has an event
/// waiting or in flight.
pub(super) struct Queues {
    sessions: HashMap<String, Session>,
    /// The sessions with an event waiting and none in flight, in turn order.
    turns: VecDeque<String>,
    /// The events waiting over all sessions, and what they are charged.
    waiting: usize,
    bytes: usize,
    in_flight: usize,
    last_stamp: u128,
    /// Whether stamps only count up from the last one, whatever the clock says.
    frozen: bool,
    /// When forwarding opened; `None` while it is closed.
    opened: Option<Instant>,
    budget: Duration,
}

impl Queues {
    /// Empty queues that forward from `opened` on, or hold everything until
    /// [`Queues::open`] when it is `None`. Each event has `budget` to be
    /// delivered, from the later of its arrival and the opening.
    pub(super) fn new(opened: Option<Instant>, budget: Duration) -> Self {
        Self {
            sessions: HashMap::new(),
            turns: VecDeque::new(),
            waiting: 0,
            bytes: 0,
            in_flight: 0,
            last_stamp: 0,
            frozen: false,
            opened,
            budget,
        }
    }

    /// Lets the events go from `now` on.
    pub(super) fn open(&mut self, now: Instant) {
        self.opened.get_or_insert(now);
    }

    /// Stamps every later event above `last`, whatever the clock says.
    pub(super) fn stamp_above(&mut self, last: u128) {
        self.last_stamp = self.last_stamp.max(last);
    }

    /// Stops using the clock for stamps, which it last says is `nanos`: each
    /// later event is stamped one above the event before it. Returns the stamp
    /// they start above.
    pub(super) fn freeze(&mut self, nanos: u128) -> u128 {
        self.frozen = true;
        self.last_stamp = nanos.max(self.last_stamp);
        self.last_stamp
    }

    /// Uses the clock for stamps again.
    pub(super) fn thaw(&mut self) {
        self.frozen = false;
    }

    /// Whether nothing waits and nothing is in flight.
    pub(super) fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    /// Stamps `arrival` and queues it; returns what had to go to make room.
    ///
    /// The stamp is `nanos`, the wall clock, or one more than the last stamp
    /// when the clock has not moved past it or the stamps are frozen, so stamps
    /// always increase.
    pub(super) fn push(&mut self, arrival: Arrival, nanos: u128, now: Instant) -> Vec<Dropped> {
        let next = self.last_stamp + 1;
        self.last_stamp = if self.frozen { next } else { nanos.max(next) };
        let event = Event {
            session_id: arrival.session_id,
            source: arrival.source,
            body: arrival.body,
            stamp: self.last_stamp,
        };
        let id = event.session_id.clone();
        let session = self.sessions.entry(id.clone()).or_default();
        if session.waiting.is_empty() && !session.in_flight {
            self.turns.push_back(id.clone());
        }
        self.waiting += 1;
        self.bytes += charge(&event);
        session.bytes += charge(&event);
        session.waiting.push_back(Waiting {
            event,
            arrived: now,
        });
        self.make_room(&id)
    }

    /// Drops what the event just queued for `id` left no room for: that event
    /// itself when its session is one too many, the oldest events of `id` until
    /// it is within its own limits, then the oldest of whichever queue is
    /// largest until all of them are within theirs.
    fn make_room(&mut self, id: &str) -> Vec<Dropped> {
        let mut dropped = Vec::new();
        if self.sessions.len() > SESSION_LIMIT {
            dropped.extend(self.drop_oldest(id));
            return dropped;
        }
        while self
            .sessions
            .get(id)
            .is_some_and(Session::is_over_its_limits)
        {
            dropped.extend(self.drop_oldest(id));
        }
        while self.waiting > TOTAL_EVENT_LIMIT {
            let Some(id) = self.largest_by(|session| session.waiting.len()) else {
                break;
            };
            dropped.extend(self.drop_oldest(&id));
        }
        while self.bytes > TOTAL_BYTE_LIMIT {
            let Some(id) = self.largest_by(|session| session.bytes) else {
                break;
            };
            dropped.extend(self.drop_oldest(&id));
        }
        dropped
    }

    /// The session whose queue has the most of what `size` measures.
    fn largest_by(&self, size: impl Fn(&Session) -> usize) -> Option<String> {
        let largest = self
            .sessions
            .iter()
            .max_by_key(|(_, session)| size(session));
        largest.map(|(id, _)| id.clone())
    }

    fn drop_oldest(&mut self, id: &str) -> Option<Dropped> {
        let session = self.sessions.get_mut(id)?;
        let oldest = session.pop()?;
        self.waiting -= 1;
        self.bytes -= charge(&oldest.event);
        if session.waiting.is_empty() && !session.in_flight {
            self.sessions.remove(id);
            self.turns.retain(|turn| turn != id);
        }
        Some(Dropped {
            session_id: oldest.event.session_id,
            stamp: oldest.event.stamp,
            reason: Reason::Full,
        })
    }

    /// The next event to send at `now`, if one may go, and the events whose
    /// time had run out before it.
    pub(super) fn take(&mut self, now: Instant) -> (Option<Ready>, Vec<Dropped>) {
        let mut expired = Vec::new();
        let Some(opened) = self.opened else {
            return (None, expired);
        };
        while self.in_flight < FORWARDING_LIMIT {
            let Some(id) = self.turns.pop_front() else {
                break;
            };
            let ready = self.take_from(&id, now.max(opened), opened, &mut expired);
            if ready.is_some() {
                return (ready, expired);
            }
            self.sessions.remove(&id);
        }
        (None, expired)
    }

    /// The first event of `id` that still has time at `now`, marked in flight.
    fn take_from(
        &mut self,
        id: &str,
        now: Instant,
        opened: Instant,
        expired: &mut Vec<Dropped>,
    ) -> Option<Ready> {
        let session = self.sessions.get_mut(id)?;
        while let Some(Waiting { event, arrived }) = session.pop() {
            self.waiting -= 1;
            self.bytes -= charge(&event);
            let deadline = arrived.max(opened) + self.budget;
            if now < deadline {
                session.in_flight = true;
                self.in_flight += 1;
                return Some(Ready { event, deadline });
            }
            expired.push(Dropped {
                session_id: event.session_id,
                stamp: event.stamp,
                reason: Reason::Expired,
            });
        }
        None
    }

    /// The event `id` had in flight is done with, delivered or not.
    pub(super) fn finish(&mut self, id: &str) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        if !std::mem::take(&mut session.in_flight) {
            return;
        }
        self.in_flight -= 1;
        if session.waiting.is_empty() {
            self.sessions.remove(id);
        } else {
            self.turns.push_back(id.to_owned());
        }
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]
mod tests {
    use super::*;

    const BUDGET: Duration = Duration::from_secs(2);
    const MIB: usize = 1024 * 1024;

    /// An event of `session_id` that is charged `bytes` in all.
    fn charged(session_id: &str, bytes: usize) -> Arrival {
        arrival(session_id, bytes - session_id.len() - 256)
    }

    fn arrival(session_id: &str, size: usize) -> Arrival {
        Arrival {
            session_id: session_id.to_owned(),
            source: Source::Injected,
            body: vec![b'x'; size],
        }
    }

    fn full(session_id: &str, stamp: u128) -> Dropped {
        Dropped {
            session_id: session_id.to_owned(),
            stamp,
            reason: Reason::Full,
        }
    }

    /// Takes the next event as its session and stamp; nothing may expire.
    fn next(queues: &mut Queues, now: Instant) -> Option<(String, u128)> {
        let (ready, expired) = queues.take(now);
        assert_eq!(expired, []);
        ready.map(|ready| (ready.event.session_id, ready.event.stamp))
    }

    fn event(session_id: &str, stamp: u128) -> (String, u128) {
        (session_id.to_owned(), stamp)
    }

    #[test]
    fn stamps_increase_across_a_clock_set_back() {
        let now = Instant::now();
        let mut queues = Queues::new(Some(now), BUDGET);
        for (id, nanos) in [("a", 100), ("b", 100), ("c", 40), ("d", 102), ("e", 500)] {
            assert_eq!(queues.push(arrival(id, 1), nanos, now), []);
        }

        for (id, stamp) in [("a", 100), ("b", 101), ("c", 102), ("d", 103), ("e", 500)] {
            assert_eq!(next(&mut queues, now), Some(event(id, stamp)));
        }
    }

    #[test]
    fn frozen_stamps_count_up_from_the_later_of_clock_and_last_stamp() {
        let now = Instant::now();
        let mut queues = Queues::new(Some(now), BUDGET);
        queues.push(arrival("a", 1), 100, now);
        assert_eq!(queues.freeze(150), 150);
        queues.push(arrival("b", 1), 900, now);
        queues.push(arrival("c", 1), 901, now);
        queues.thaw();
        queues.push(arrival("d", 1), 902, now);
        assert_eq!(queues.freeze(500), 902, "a clock set back");

        for (id, stamp) in [("a", 100), ("b", 151), ("c", 152), ("d", 902)] {
            assert_eq!(next(&mut queues, now), Some(event(id, stamp)));
        }
    }

    #[test]
    fn stamps_start_above_the_last_one_of_another_relay() {
        let now = Instant::now();
        let mut queues = Queues::new(Some(now), BUDGET);
        queues.stamp_above(500);
        for (id, nanos) in [("a", 100), ("b", 101), ("c", 900)] {
            queues.push(arrival(id, 1), nanos, now);
        }

        for (id, stamp) in [("a", 501), ("b", 502), ("c", 900)] {
            assert_eq!(next(&mut queues, now), Some(event(id, stamp)));
        }
    }

    #[test]
    fn a_session_sends_one_event_at_a_time_and_holds_no_other_up() {
        let now = Instant::now();
        let mut queues = Queues::new(Some(now), BUDGET);
        for (id, nanos) in [("a", 1), ("a", 2), ("b", 3)] {
            queues.push(arrival(id, 1), nanos, now);
        }

        assert_eq!(next(&mut queues, now), Some(event("a", 1)));
        assert_eq!(next(&mut queues, now), Some(event("b", 3)));
        assert_eq!(next(&mut queues, now), None, "a has one in flight");
        queues.finish("a");
        assert_eq!(next(&mut queues, now), Some(event("a", 2)));
        queues.finish("a");
        assert!(!queues.is_empty(), "b has one in flight");
        queues.finish("b");
        assert!(queues.is_empty());
    }

    #[test]
    fn at_most_eight_sessions_send_at_once() {
        let now = Instant::now();
        let mut queues = Queues::new(Some(now), BUDGET);
        for nanos in 1..=9 {
            queues.push(arrival(&format!("s{nanos}"), 1), nanos, now);
        }

        for stamp in 1..=8 {
            assert_eq!(
                next(&mut queues, now),
                Some(event(&format!("s{stamp}"), stamp))
            );
        }
        assert_eq!(next(&mut queues, now), None);
        queues.finish("s3");
        assert_eq!(next(&mut queues, now), Some(event("s9", 9)));
    }

    #[test]
    fn the_257th_event_of_a_session_drops_its_oldest() {
        let now = Instant::now();
        let mut queues = Queues::new(None, BUDGET);
        for nanos in 1..=256 {
            assert_eq!(queues.push(arrival("a", 0), nanos, now), []);
        }

        assert_eq!(queues.push(arrival("b", 9), 257, now), []);
        assert_eq!(queues.push(arrival("a", 0), 258, now), [full("a", 1)]);
        queues.open(now);
        assert_eq!(next(&mut queues, now), Some(event("a", 2)));
    }

    #[test]
    fn a_session_over_4_mib_drops_its_oldest() {
        let now = Instant::now();
        let mut queues = Queues::new(None, BUDGET);
        for nanos in 1..=4 {
            assert_eq!(queues.push(charged("a", MIB), nanos, now), []);
        }

        assert_eq!(queues.push(arrival("a", 0), 5, now), [full("a", 1)]);
    }

    #[test]
    fn over_32_mib_the_largest_queue_drops_its_oldest() {
        let now = Instant::now();
        let mut queues = Queues::new(None, BUDGET);
        let mut nanos = 0;
        let mut push = |queues: &mut Queues, id: &str, bytes: usize| {
            nanos += 1;
            queues.push(charged(id, bytes), nanos, now)
        };
        assert_eq!(push(&mut queues, "big", MIB), []);
        for _ in 0..3 {
            assert_eq!(push(&mut queues, "big", MIB), []);
        }
        for session in 0..14 {
            for _ in 0..2 {
                assert_eq!(push(&mut queues, &format!("s{session}"), MIB), []);
            }
        }

        assert_eq!(push(&mut queues, "late", 300), [full("big", 1)]);
        assert_eq!(push(&mut queues, "late", MIB - 300), []);
        assert_eq!(push(&mut queues, "late", 300), [full("big", 2)]);
    }

    #[test]
    fn a_session_past_the_256th_is_not_let_in() {
        let now = Instant::now();
        let mut queues = Queues::new(None, BUDGET);
        for nanos in 1..=256 {
            let id = format!("s{nanos}");
            assert_eq!(queues.push(arrival(&id, 0), nanos, now), []);
        }

        assert_eq!(queues.push(arrival("new", 0), 257, now), [full("new", 257)]);
        assert_eq!(queues.push(arrival("s1", 0), 258, now), [], "a known one");
        queues.open(now);
        assert_eq!(next(&mut queues, now), Some(event("s1", 1)));
        for nanos in 2..=9 {
            queues.finish(&format!("s{}", nanos - 1));
            let id = format!("s{nanos}");
            assert_eq!(next(&mut queues, now), Some(event(&id, nanos)));
        }
    }

    #[test]
    fn past_4096_events_the_longest_queue_drops_its_oldest() {
        let now = Instant::now();
        let mut queues = Queues::new(None, BUDGET);
        let mut nanos = 0;
        let mut push = |queues: &mut Queues, id: &str| {
            nanos += 1;
            queues.push(arrival(id, 0), nanos, now)
        };
        for _ in 0..17 {
            assert_eq!(push(&mut queues, "long"), []);
        }
        for round in 0..4079 {
            assert_eq!(push(&mut queues, &format!("s{}", round % 255)), []);
        }

        assert_eq!(push(&mut queues, "s254"), [full("long", 1)]);
    }

    #[test]
    fn a_known_session_keeps_its_events_under_a_flood_of_new_ones() {
        let now = Instant::now();
        let mut queues = Queues::new(None, BUDGET);
        queues.push(arrival("known", MIB), 1, now);
        queues.push(arrival("known", 0), 2, now);
        let mut dropped = Vec::new();
        for nanos in 3..40_000 {
            let id = format!("s{}", nanos % 1000);
            dropped.extend(queues.push(arrival(&id, 0), nanos, now));
        }
        assert_ne!(dropped, []);
        assert!(dropped.iter().all(|event| event.session_id != "known"));

        queues.open(now);
        assert_eq!(next(&mut queues, now), Some(event("known", 1)));
        queues.finish("known");
        let mut sent = Vec::new();
        while let Some((id, stamp)) = next(&mut queues, now) {
            queues.finish(&id);
            sent.push((id, stamp));
        }
        assert!(sent.contains(&event("known", 2)));
        assert!(queues.is_empty());
        assert_eq!((queues.waiting, queues.bytes), (0, 0));
    }

    #[test]
    fn an_event_past_its_budget_is_dropped() {
        let start = Instant::now();
        let mut queues = Queues::new(Some(start), BUDGET);
        queues.push(arrival("a", 1), 1, start);
        queues.push(arrival("a", 1), 2, start + Duration::from_secs(1));

        let (ready, expired) = queues.take(start + BUDGET);

        let ready = ready.expect("the second event still has a second");
        assert_eq!(ready.event.stamp, 2);
        assert_eq!(ready.deadline, start + Duration::from_secs(3));
        let gone = Dropped {
            session_id: "a".to_owned(),
            stamp: 1,
            reason: Reason::Expired,
        };
        assert_eq!(expired, [gone]);
        queues.finish("a");
        assert!(queues.is_empty());
    }

    #[test]
    fn closed_queues_hold_events_and_their_budget_starts_at_the_opening() {
        let start = Instant::now();
        let opening = start + Duration::from_secs(60);
        let mut queues = Queues::new(None, BUDGET);
        queues.push(arrival("a", 1), 1, start);
        assert_eq!(next(&mut queues, start), None);

        queues.open(opening);

        let (ready, expired) = queues.take(opening);
        assert_eq!(expired, []);
        let ready = ready.expect("the held event goes");
        assert_eq!((ready.event.stamp, ready.deadline), (1, opening + BUDGET));
    }
}
