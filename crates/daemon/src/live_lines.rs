//! Each session's live lines: the pieces of an answer its agent is still
//! writing, as its hooks report them before the transcript holds them.
//!
//! A line goes to the session's subscribers (the chat mirror's follower,
//! while a client has the session's chat loaded) and, when this run saw its
//! prompt's turn begin, into the session's kept buffer as well, so a mirror
//! made later seeds from it ([`LiveLines::kept`]). Each kept message has a
//! place: its arrival order within its prompt, counted from 0 when the turn
//! begins, which pairs it with the turn's transcript answer of the same
//! place.
//!
//! The buffer holds a session's [`MAX_KEPT_TURNS`] most recently active begun
//! turns (a turn's activity is its begin or its latest kept line), at most
//! [`LIVE_KEPT_MAX_BYTES`] of their text, and only in memory: a daemon
//! restart loses it, and a line of a turn this run did not see begin has no
//! place and is not kept. One lock covers keeping a line and sending it, so a
//! mirror that subscribes and then reads the buffer finds each line in one or
//! the other.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use agent_api::LiveLine;
use tokio::sync::broadcast;

use crate::sync::lock;

/// Live lines one session's channel keeps for a subscriber that has not read
/// them yet; past it the slowest subscriber lags and loses the oldest.
pub(crate) const LIVE_LINE_CAPACITY: usize = 256;

/// Begun turns kept per session; a turn begun past it drops the least
/// recently active.
pub(crate) const MAX_KEPT_TURNS: usize = 2;

/// Bytes of kept text per session; past it the oldest whole message of the
/// oldest kept turn is evicted, keeping its place.
pub(crate) const LIVE_KEPT_MAX_BYTES: usize = 512 * 1024;

/// Prompts per session remembered as seen in a line before their turn began,
/// so a later begin of one of them leaves it unkept.
const MAX_UNBEGUN_PROMPTS: usize = 8;

/// A live line and its message's place within its prompt's turn: `None` when
/// this run did not see that turn begin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlacedLine {
    /// The line as the hook reported it.
    pub line: LiveLine,
    /// The arrival order of the line's message within its prompt, from 0.
    pub place: Option<usize>,
}

/// Each session's live-line channel and kept buffer. Cheap to clone; clones
/// share one set.
#[derive(Clone, Default)]
pub struct LiveLines {
    sessions: Arc<Mutex<HashMap<String, SessionLines>>>,
}

/// One session's channel, kept turns, and the prompts seen before their
/// turn began.
#[derive(Default)]
struct SessionLines {
    sender: Option<broadcast::Sender<PlacedLine>>,
    turns: VecDeque<KeptTurn>,
    unbegun: VecDeque<String>,
    /// The kept text's bytes across `turns`.
    bytes: usize,
    /// The last activity tick given out: each begin and each kept line takes
    /// the next.
    tick: u64,
}

/// One begun turn's kept messages, in place order.
struct KeptTurn {
    prompt: String,
    /// The conversation the turn's submit named (its `session_id`).
    conversation: Option<String>,
    next_place: usize,
    messages: Vec<KeptMessage>,
    /// The tick of the turn's begin or of its latest kept line.
    last_activity: u64,
    /// Closed by the main agent's `Stop`: [`LiveLines::kept`] leaves its
    /// lines out, while a late line of it still takes its place.
    closed: bool,
    /// The hook time of the `Stop` that closed the turn.
    closed_at: Option<u128>,
    /// The latest hook time at which a message new to the turn arrived.
    newest_message_at: Option<u128>,
}

/// One message of a kept turn, keyed by its message key as the chat mirror's
/// live key is (`None` groups the prompt's keyless pieces).
struct KeptMessage {
    message_key: Option<String>,
    place: usize,
    pieces: BTreeMap<u64, String>,
    bytes: usize,
    /// Evicted over the byte cap: its place stays taken, its pieces go, and a
    /// later piece of it is not kept.
    evicted: bool,
}

impl LiveLines {
    /// Receive `session_id`'s live lines from now on. Channels left with no
    /// subscriber are dropped here and on the next line sent to them.
    pub(crate) fn subscribe(&self, session_id: &str) -> broadcast::Receiver<PlacedLine> {
        let mut sessions = lock(&self.sessions);
        for lines in sessions.values_mut() {
            lines.drop_unheard_sender();
        }
        sessions.retain(|_, lines| !lines.is_empty());
        sessions
            .entry(session_id.to_owned())
            .or_default()
            .sender
            .get_or_insert_with(|| broadcast::channel(LIVE_LINE_CAPACITY).0)
            .subscribe()
    }

    /// Place `line`, keep it when its turn began here, and send it to
    /// `session_id`'s subscribers, if it has any, all under one lock.
    pub(crate) fn publish(&self, session_id: &str, line: LiveLine, time: Option<u128>) {
        let mut sessions = lock(&self.sessions);
        let lines = sessions.entry(session_id.to_owned()).or_default();
        let place = lines.keep(&line, time);
        if let Some(sender) = &lines.sender
            && sender.send(PlacedLine { line, place }).is_err()
        {
            lines.sender = None;
        }
        if lines.is_empty() {
            sessions.remove(session_id);
        }
    }

    /// Begin keeping the lines of `prompt`'s turn in `session_id`, tagged
    /// with `conversation`. Nothing for a prompt already kept or one a line
    /// named before this begin; a turn past [`MAX_KEPT_TURNS`] drops the
    /// least recently active.
    pub(crate) fn begin_turn(&self, session_id: &str, prompt: &str, conversation: Option<String>) {
        let mut sessions = lock(&self.sessions);
        let lines = sessions.entry(session_id.to_owned()).or_default();
        let known = lines.turns.iter().any(|turn| turn.prompt == prompt)
            || lines.unbegun.iter().any(|seen| seen == prompt);
        if known {
            return;
        }
        lines.tick += 1;
        let begun = KeptTurn::new(prompt, conversation, lines.tick);
        lines.turns.push_back(begun);
        lines.evict_turns();
    }

    /// `session_id`'s kept lines, one per piece, in place then index order,
    /// leaving out a closed turn and a turn tagged with a conversation other
    /// than `conversation`.
    pub(crate) fn kept(&self, session_id: &str, conversation: Option<&str>) -> Vec<PlacedLine> {
        let sessions = lock(&self.sessions);
        let Some(lines) = sessions.get(session_id) else {
            return Vec::new();
        };
        lines
            .turns
            .iter()
            .filter(|turn| {
                !turn.closed
                    && turn
                        .conversation
                        .as_deref()
                        .is_none_or(|tag| Some(tag) == conversation)
            })
            .flat_map(KeptTurn::placed_lines)
            .collect()
    }

    /// Close `session_id`'s most recently begun open turn, the one its main
    /// agent's `Stop` at hook time `time` ends; nothing when it has none. The
    /// turn keeps its lines and places, and other turns are untouched. A
    /// message new to the turn timed after the `Stop` keeps it open, or
    /// reopens it when it arrives later: the turn goes on under the same
    /// prompt (a blocked `Stop`, a background task's wake).
    pub(crate) fn close_newest_turn(&self, session_id: &str, time: Option<u128>) {
        let mut sessions = lock(&self.sessions);
        let Some(lines) = sessions.get_mut(session_id) else {
            return;
        };
        if let Some(turn) = lines.turns.iter_mut().rev().find(|turn| !turn.closed) {
            turn.close(time);
        }
    }

    /// Drop `session_id`'s kept lines and the prompts it saw; its channel
    /// stays for the subscribers it has.
    pub(crate) fn forget(&self, session_id: &str) {
        let mut sessions = lock(&self.sessions);
        let Some(lines) = sessions.get_mut(session_id) else {
            return;
        };
        lines.turns.clear();
        lines.unbegun.clear();
        lines.bytes = 0;
        lines.drop_unheard_sender();
        if lines.is_empty() {
            sessions.remove(session_id);
        }
    }
}

impl SessionLines {
    fn is_empty(&self) -> bool {
        self.sender.is_none() && self.turns.is_empty() && self.unbegun.is_empty()
    }

    fn drop_unheard_sender(&mut self) {
        if self
            .sender
            .as_ref()
            .is_some_and(|sender| sender.receiver_count() == 0)
        {
            self.sender = None;
        }
    }

    /// Keep `line` in its begun turn, evicting past the byte cap; its place,
    /// or `None` for a line of no prompt or of a turn not begun here.
    fn keep(&mut self, line: &LiveLine, time: Option<u128>) -> Option<usize> {
        let prompt = line.prompt_key.as_deref()?;
        let Some(turn) = self.turns.iter_mut().find(|turn| turn.prompt == prompt) else {
            self.note_unbegun(prompt);
            return None;
        };
        let (place, before, after) = turn.store(line, time)?;
        self.tick += 1;
        turn.last_activity = self.tick;
        self.bytes = self.bytes.saturating_sub(before) + after;
        self.evict_over_cap();
        Some(place)
    }

    fn note_unbegun(&mut self, prompt: &str) {
        if self.unbegun.iter().any(|seen| seen == prompt) {
            return;
        }
        self.unbegun.push_back(prompt.to_owned());
        if self.unbegun.len() > MAX_UNBEGUN_PROMPTS {
            self.unbegun.pop_front();
        }
    }

    /// Drop closed turns first, then the least recently active, the earliest
    /// begun of equals first, until at most [`MAX_KEPT_TURNS`] remain.
    fn evict_turns(&mut self) {
        while self.turns.len() > MAX_KEPT_TURNS {
            let Some(index) = self
                .turns
                .iter()
                .enumerate()
                .min_by_key(|(index, turn)| (!turn.closed, turn.last_activity, *index))
                .map(|(index, _)| index)
            else {
                return;
            };
            let Some(dropped) = self.turns.remove(index) else {
                return;
            };
            self.bytes = self.bytes.saturating_sub(dropped.bytes());
        }
    }

    /// Evict the oldest whole messages until the kept text fits the cap.
    fn evict_over_cap(&mut self) {
        while self.bytes > LIVE_KEPT_MAX_BYTES {
            let Some(message) = self
                .turns
                .iter_mut()
                .flat_map(|turn| turn.messages.iter_mut())
                .find(|message| !message.evicted)
            else {
                return;
            };
            self.bytes = self.bytes.saturating_sub(message.evict());
        }
    }
}

impl KeptTurn {
    fn new(prompt: &str, conversation: Option<String>, tick: u64) -> Self {
        Self {
            prompt: prompt.to_owned(),
            conversation,
            next_place: 0,
            messages: Vec::new(),
            last_activity: tick,
            closed: false,
            closed_at: None,
            newest_message_at: None,
        }
    }

    /// Store `line`'s piece, sent at hook time `time`, in its message, giving
    /// a new message the next place: the message's place and its bytes before
    /// and after. A new message timed after the `Stop` that closed the turn
    /// reopens it.
    fn store(&mut self, line: &LiveLine, time: Option<u128>) -> Option<(usize, usize, usize)> {
        if !self
            .messages
            .iter()
            .any(|message| message.message_key == line.message_key)
        {
            self.messages
                .push(KeptMessage::new(line.message_key.clone(), self.next_place));
            self.next_place += 1;
            self.newest_message_at = self.newest_message_at.max(time);
            if is_later(time, self.closed_at) {
                self.closed = false;
            }
        }
        let message = self
            .messages
            .iter_mut()
            .find(|message| message.message_key == line.message_key)?;
        let before = message.bytes;
        message.insert(line.index, &line.text);
        Some((message.place, before, message.bytes))
    }

    /// Close the turn for a `Stop` at hook time `time`, unless a message new
    /// to it arrived after that.
    fn close(&mut self, time: Option<u128>) {
        if is_later(self.newest_message_at, time) {
            return;
        }
        self.closed = true;
        self.closed_at = time;
    }

    fn bytes(&self) -> usize {
        self.messages.iter().map(|message| message.bytes).sum()
    }

    /// The turn's kept pieces as lines, in place then index order.
    fn placed_lines(&self) -> impl Iterator<Item = PlacedLine> + '_ {
        self.messages
            .iter()
            .filter(|message| !message.evicted)
            .flat_map(move |message| {
                message.pieces.iter().map(move |(index, text)| PlacedLine {
                    line: LiveLine {
                        text: text.clone(),
                        index: *index,
                        message_key: message.message_key.clone(),
                        prompt_key: Some(self.prompt.clone()),
                    },
                    place: Some(message.place),
                })
            })
    }
}

/// Whether hook time `time` is known and later than the known `than`; an
/// unknown time is later than nothing.
fn is_later(time: Option<u128>, than: Option<u128>) -> bool {
    matches!((time, than), (Some(time), Some(than)) if time > than)
}

impl KeptMessage {
    fn new(message_key: Option<String>, place: usize) -> Self {
        Self {
            message_key,
            place,
            pieces: BTreeMap::new(),
            bytes: 0,
            evicted: false,
        }
    }

    /// Keep `text` at `index`, replacing a piece there; nothing once evicted.
    fn insert(&mut self, index: u64, text: &str) {
        if self.evicted {
            return;
        }
        if let Some(old) = self.pieces.insert(index, text.to_owned()) {
            self.bytes = self.bytes.saturating_sub(old.len());
        }
        self.bytes += text.len();
    }

    /// Drop the pieces, keeping the place; the bytes freed.
    fn evict(&mut self) -> usize {
        self.evicted = true;
        self.pieces.clear();
        std::mem::take(&mut self.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line of `prompt`'s message `message` at `index`.
    fn line(prompt: Option<&str>, message: Option<&str>, index: u64, text: &str) -> LiveLine {
        LiveLine {
            text: text.to_owned(),
            index,
            message_key: message.map(str::to_owned),
            prompt_key: prompt.map(str::to_owned),
        }
    }

    /// `line` at `place`.
    fn placed(line: LiveLine, place: Option<usize>) -> PlacedLine {
        PlacedLine { line, place }
    }

    /// Every line `receiver` holds, by message key and place.
    fn received(
        receiver: &mut broadcast::Receiver<PlacedLine>,
    ) -> Vec<(Option<String>, Option<usize>)> {
        std::iter::from_fn(|| receiver.try_recv().ok())
            .map(|placed| (placed.line.message_key, placed.place))
            .collect()
    }

    /// The prompts and places of `session_id`'s kept lines under no
    /// conversation filter beyond `conversation`.
    fn kept_places(
        lines: &LiveLines,
        conversation: Option<&str>,
    ) -> Vec<(Option<String>, Option<usize>)> {
        lines
            .kept("s1", conversation)
            .into_iter()
            .map(|placed| (placed.line.prompt_key, placed.place))
            .collect()
    }

    #[test]
    fn a_begun_turns_lines_are_kept_without_a_subscriber() {
        let lines = LiveLines::default();
        lines.begin_turn("s1", "P", None);
        lines.publish("s1", line(Some("P"), Some("m0"), 1, "b"), None);
        lines.publish("s1", line(Some("P"), Some("m0"), 0, "a"), None);
        lines.publish("s1", line(Some("P"), None, 0, "keyless"), None);
        assert_eq!(
            lines.kept("s1", None),
            [
                placed(line(Some("P"), Some("m0"), 0, "a"), Some(0)),
                placed(line(Some("P"), Some("m0"), 1, "b"), Some(0)),
                placed(line(Some("P"), None, 0, "keyless"), Some(1)),
            ]
        );
        assert!(
            lines.kept("s2", None).is_empty(),
            "another session keeps nothing"
        );
    }

    #[test]
    fn each_message_takes_its_place_in_arrival_order_within_its_prompt() {
        let lines = LiveLines::default();
        let mut receiver = lines.subscribe("s1");
        lines.begin_turn("s1", "P", None);
        for (message, index) in [("m0", 0), ("m1", 0), ("m0", 1), ("m2", 0)] {
            lines.publish("s1", line(Some("P"), Some(message), index, "x"), None);
        }
        lines.begin_turn("s1", "P2", None);
        lines.publish("s1", line(Some("P2"), Some("n0"), 0, "y"), None);
        let places: Vec<Option<usize>> = received(&mut receiver)
            .into_iter()
            .map(|(_, place)| place)
            .collect();
        assert_eq!(places, [Some(0), Some(1), Some(0), Some(2), Some(0)]);
    }

    #[test]
    fn a_line_published_after_subscribe_reaches_the_receiver_and_the_kept_copy() {
        let lines = LiveLines::default();
        lines.begin_turn("s1", "P", None);
        let mut receiver = lines.subscribe("s1");
        let sent = line(Some("P"), Some("m0"), 0, "Red");
        lines.publish("s1", sent.clone(), None);
        assert_eq!(
            receiver.try_recv().ok(),
            Some(placed(sent.clone(), Some(0)))
        );
        assert_eq!(lines.kept("s1", None), [placed(sent, Some(0))]);
    }

    #[test]
    fn a_turn_begun_after_its_first_line_is_not_kept() {
        let lines = LiveLines::default();
        let mut receiver = lines.subscribe("s1");
        lines.publish("s1", line(Some("P"), Some("m0"), 0, "early"), None);
        lines.begin_turn("s1", "P", None);
        lines.publish("s1", line(Some("P"), Some("m1"), 0, "later"), None);
        assert_eq!(
            received(&mut receiver),
            [(Some("m0".to_owned()), None), (Some("m1".to_owned()), None)],
            "today's rule places both"
        );
        assert_eq!(lines.kept("s1", None), Vec::<PlacedLine>::new());
    }

    #[test]
    fn kept_leaves_out_a_turn_of_another_conversation() {
        let lines = LiveLines::default();
        lines.begin_turn("s1", "P", Some("c1".to_owned()));
        lines.publish("s1", line(Some("P"), Some("m0"), 0, "old"), None);
        assert_eq!(
            kept_places(&lines, Some("c1")),
            [(Some("P".to_owned()), Some(0))]
        );
        assert!(
            kept_places(&lines, Some("c2")).is_empty(),
            "another conversation"
        );
        assert!(
            kept_places(&lines, None).is_empty(),
            "a mirror on no conversation"
        );
        lines.begin_turn("s1", "Q", None);
        lines.publish("s1", line(Some("Q"), Some("n0"), 0, "untagged"), None);
        assert_eq!(
            kept_places(&lines, Some("c2")),
            [(Some("Q".to_owned()), Some(0))],
            "an untagged turn is no other conversation's"
        );
    }

    /// Each turn's line is its latest activity, so P1, the least recently
    /// active, is the one dropped.
    #[test]
    fn a_third_turn_drops_the_least_recently_active_kept_turn() {
        let lines = LiveLines::default();
        let mut receiver = lines.subscribe("s1");
        for prompt in ["P1", "P2", "P3"] {
            lines.begin_turn("s1", prompt, None);
            lines.publish("s1", line(Some(prompt), Some(prompt), 0, "x"), None);
        }
        assert_eq!(
            kept_places(&lines, None),
            [
                (Some("P2".to_owned()), Some(0)),
                (Some("P3".to_owned()), Some(0))
            ]
        );
        received(&mut receiver);
        lines.publish("s1", line(Some("P1"), Some("late"), 0, "x"), None);
        assert_eq!(
            received(&mut receiver),
            [(Some("late".to_owned()), None)],
            "P1 is no longer kept"
        );
    }

    #[test]
    fn closing_closes_only_the_newest_open_turn() {
        let lines = LiveLines::default();
        lines.close_newest_turn("s1", None);
        let mut receiver = lines.subscribe("s1");
        for prompt in ["P1", "P2"] {
            lines.begin_turn("s1", prompt, None);
            lines.publish("s1", line(Some(prompt), Some(prompt), 0, "x"), None);
        }
        lines.close_newest_turn("s1", None);
        assert_eq!(
            kept_places(&lines, None),
            [(Some("P1".to_owned()), Some(0))],
            "the newest turn closes and the older one keeps its lines"
        );
        lines.close_newest_turn("s1", None);
        lines.close_newest_turn("s1", None);
        assert!(kept_places(&lines, None).is_empty(), "both closed");
        received(&mut receiver);
        lines.publish("s1", line(Some("P2"), Some("late"), 0, "y"), None);
        assert_eq!(
            received(&mut receiver),
            [(Some("late".to_owned()), Some(1))],
            "a late line of a closed turn still takes its place"
        );
        assert!(kept_places(&lines, None).is_empty(), "and is not kept");
    }

    #[test]
    fn a_line_keeps_an_older_turn_over_a_later_begun_idle_one() {
        let lines = LiveLines::default();
        lines.begin_turn("s1", "A", None);
        lines.begin_turn("s1", "B", None);
        lines.publish("s1", line(Some("A"), Some("a0"), 0, "x"), None);
        lines.begin_turn("s1", "C", None);
        lines.publish("s1", line(Some("C"), Some("c0"), 0, "y"), None);
        lines.publish("s1", line(Some("B"), Some("b0"), 0, "z"), None);
        assert_eq!(
            kept_places(&lines, None),
            [
                (Some("A".to_owned()), Some(0)),
                (Some("C".to_owned()), Some(0))
            ],
            "B, begun after A but idle since, is the one dropped"
        );
    }

    /// The message keys of `s1`'s kept lines.
    fn kept_keys(lines: &LiveLines) -> Vec<Option<String>> {
        lines
            .kept("s1", None)
            .into_iter()
            .map(|placed| placed.line.message_key)
            .collect()
    }

    /// `s1` with turn P begun, its message m1 kept at hook time 2 and a
    /// `Stop` at hook time 5 closing it.
    fn stopped_turn() -> LiveLines {
        let lines = LiveLines::default();
        lines.begin_turn("s1", "P", None);
        lines.publish("s1", line(Some("P"), Some("m1"), 0, "a"), Some(2));
        lines.close_newest_turn("s1", Some(5));
        lines
    }

    #[test]
    fn a_new_message_after_the_stop_reopens_its_turn() {
        let lines = stopped_turn();
        assert!(kept_keys(&lines).is_empty(), "closed");
        lines.publish("s1", line(Some("P"), Some("m2"), 0, "b"), Some(6));
        assert_eq!(
            kept_keys(&lines),
            [Some("m1".to_owned()), Some("m2".to_owned())],
            "the turn goes on after its Stop"
        );
        let raced = LiveLines::default();
        raced.begin_turn("s1", "P", None);
        raced.publish("s1", line(Some("P"), Some("m1"), 0, "a"), Some(2));
        raced.publish("s1", line(Some("P"), Some("m2"), 0, "b"), Some(6));
        raced.close_newest_turn("s1", Some(5));
        assert_eq!(
            kept_keys(&raced),
            [Some("m1".to_owned()), Some("m2".to_owned())],
            "a new message timed after the Stop keeps it open whichever lands first"
        );
    }

    #[test]
    fn a_later_piece_of_a_seen_message_leaves_the_turn_closed() {
        let lines = stopped_turn();
        lines.publish("s1", line(Some("P"), Some("m1"), 1, "b"), Some(6));
        assert!(kept_keys(&lines).is_empty(), "m1 was seen before the Stop");
    }

    #[test]
    fn a_new_message_timed_before_the_stop_leaves_the_turn_closed() {
        let lines = stopped_turn();
        lines.publish("s1", line(Some("P"), Some("m2"), 0, "b"), Some(4));
        assert!(kept_keys(&lines).is_empty(), "m2 was sent before the Stop");
    }

    #[test]
    fn eviction_drops_a_closed_turn_before_an_open_idle_one() {
        let lines = LiveLines::default();
        let mut receiver = lines.subscribe("s1");
        lines.begin_turn("s1", "P1", None);
        lines.publish("s1", line(Some("P1"), Some("m1"), 0, "a"), Some(2));
        lines.close_newest_turn("s1", Some(3));
        lines.begin_turn("s1", "P2", None);
        lines.publish("s1", line(Some("P1"), Some("m1"), 1, "late"), Some(4));
        lines.begin_turn("s1", "P3", None);
        received(&mut receiver);
        lines.publish("s1", line(Some("P2"), Some("n1"), 0, "b"), Some(5));
        lines.publish("s1", line(Some("P1"), Some("m1"), 2, "c"), Some(6));
        assert_eq!(
            received(&mut receiver),
            [
                (Some("n1".to_owned()), Some(0)),
                (Some("m1".to_owned()), None)
            ],
            "P2 is kept and closed P1, more recently active, is the one dropped"
        );
    }

    #[test]
    fn a_cap_overflow_evicts_the_oldest_whole_message_and_keeps_places() {
        let lines = LiveLines::default();
        let mut receiver = lines.subscribe("s1");
        lines.begin_turn("s1", "P", None);
        let half = "x".repeat(LIVE_KEPT_MAX_BYTES / 2);
        lines.publish("s1", line(Some("P"), Some("m0"), 0, &half), None);
        lines.publish("s1", line(Some("P"), Some("m1"), 0, &half), None);
        lines.publish("s1", line(Some("P"), Some("m2"), 0, "over"), None);
        let kept: Vec<(Option<String>, Option<usize>)> = lines
            .kept("s1", None)
            .into_iter()
            .map(|placed| (placed.line.message_key, placed.place))
            .collect();
        assert_eq!(
            kept,
            [
                (Some("m1".to_owned()), Some(1)),
                (Some("m2".to_owned()), Some(2))
            ]
        );
        received(&mut receiver);
        lines.publish("s1", line(Some("P"), Some("m0"), 1, "late"), None);
        lines.publish("s1", line(Some("P"), Some("m3"), 0, "next"), None);
        assert_eq!(
            received(&mut receiver),
            [
                (Some("m0".to_owned()), Some(0)),
                (Some("m3".to_owned()), Some(3))
            ],
            "the evicted message keeps its place, and the next one takes a new one"
        );
        assert_eq!(
            lines.kept("s1", None).len(),
            3,
            "m0's late piece is not kept"
        );
    }

    #[test]
    fn forget_drops_a_sessions_kept_lines() {
        let lines = LiveLines::default();
        let mut receiver = lines.subscribe("s1");
        lines.begin_turn("s1", "P", None);
        lines.publish("s1", line(Some("P"), Some("m0"), 0, "x"), None);
        lines.forget("s1");
        assert_eq!(lines.kept("s1", None), Vec::<PlacedLine>::new());
        received(&mut receiver);
        lines.publish("s1", line(Some("P"), Some("m1"), 0, "y"), None);
        assert_eq!(
            received(&mut receiver),
            [(Some("m1".to_owned()), None)],
            "the subscriber still hears the session, with no place"
        );
    }

    #[test]
    fn a_line_without_a_prompt_key_is_not_kept() {
        let lines = LiveLines::default();
        let mut receiver = lines.subscribe("s1");
        lines.begin_turn("s1", "P", None);
        lines.publish("s1", line(None, Some("m0"), 0, "stray"), None);
        assert_eq!(received(&mut receiver), [(Some("m0".to_owned()), None)]);
        assert_eq!(lines.kept("s1", None), Vec::<PlacedLine>::new());
    }
}
