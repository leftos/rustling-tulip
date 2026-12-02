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
//! The buffer holds a session's last [`MAX_KEPT_TURNS`] begun turns, at most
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

/// Begun turns kept per session; a turn begun past it drops the oldest.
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
}

/// One begun turn's kept messages, in place order.
struct KeptTurn {
    prompt: String,
    /// The conversation the turn's submit named (its `session_id`).
    conversation: Option<String>,
    next_place: usize,
    messages: Vec<KeptMessage>,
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
    pub(crate) fn publish(&self, session_id: &str, line: LiveLine) {
        let mut sessions = lock(&self.sessions);
        let lines = sessions.entry(session_id.to_owned()).or_default();
        let place = lines.keep(&line);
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
    /// oldest.
    pub(crate) fn begin_turn(&self, session_id: &str, prompt: &str, conversation: Option<String>) {
        let mut sessions = lock(&self.sessions);
        let lines = sessions.entry(session_id.to_owned()).or_default();
        let known = lines.turns.iter().any(|turn| turn.prompt == prompt)
            || lines.unbegun.iter().any(|seen| seen == prompt);
        if known {
            return;
        }
        lines.turns.push_back(KeptTurn::new(prompt, conversation));
        while lines.turns.len() > MAX_KEPT_TURNS {
            let Some(dropped) = lines.turns.pop_front() else {
                break;
            };
            lines.bytes = lines.bytes.saturating_sub(dropped.bytes());
        }
    }

    /// `session_id`'s kept lines, one per piece, in place then index order,
    /// leaving out a turn tagged with a conversation other than
    /// `conversation`.
    pub(crate) fn kept(&self, session_id: &str, conversation: Option<&str>) -> Vec<PlacedLine> {
        let sessions = lock(&self.sessions);
        let Some(lines) = sessions.get(session_id) else {
            return Vec::new();
        };
        lines
            .turns
            .iter()
            .filter(|turn| {
                turn.conversation
                    .as_deref()
                    .is_none_or(|tag| Some(tag) == conversation)
            })
            .flat_map(KeptTurn::placed_lines)
            .collect()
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
    fn keep(&mut self, line: &LiveLine) -> Option<usize> {
        let prompt = line.prompt_key.as_deref()?;
        let Some(turn) = self.turns.iter_mut().find(|turn| turn.prompt == prompt) else {
            self.note_unbegun(prompt);
            return None;
        };
        let (place, before, after) = turn.store(line)?;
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
    fn new(prompt: &str, conversation: Option<String>) -> Self {
        Self {
            prompt: prompt.to_owned(),
            conversation,
            next_place: 0,
            messages: Vec::new(),
        }
    }

    /// Store `line`'s piece in its message, giving a new message the next
    /// place: the message's place and its bytes before and after.
    fn store(&mut self, line: &LiveLine) -> Option<(usize, usize, usize)> {
        if !self
            .messages
            .iter()
            .any(|message| message.message_key == line.message_key)
        {
            self.messages
                .push(KeptMessage::new(line.message_key.clone(), self.next_place));
            self.next_place += 1;
        }
        let message = self
            .messages
            .iter_mut()
            .find(|message| message.message_key == line.message_key)?;
        let before = message.bytes;
        message.insert(line.index, &line.text);
        Some((message.place, before, message.bytes))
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
        lines.publish("s1", line(Some("P"), Some("m0"), 1, "b"));
        lines.publish("s1", line(Some("P"), Some("m0"), 0, "a"));
        lines.publish("s1", line(Some("P"), None, 0, "keyless"));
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
            lines.publish("s1", line(Some("P"), Some(message), index, "x"));
        }
        lines.begin_turn("s1", "P2", None);
        lines.publish("s1", line(Some("P2"), Some("n0"), 0, "y"));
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
        lines.publish("s1", sent.clone());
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
        lines.publish("s1", line(Some("P"), Some("m0"), 0, "early"));
        lines.begin_turn("s1", "P", None);
        lines.publish("s1", line(Some("P"), Some("m1"), 0, "later"));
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
        lines.publish("s1", line(Some("P"), Some("m0"), 0, "old"));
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
        lines.publish("s1", line(Some("Q"), Some("n0"), 0, "untagged"));
        assert_eq!(
            kept_places(&lines, Some("c2")),
            [(Some("Q".to_owned()), Some(0))],
            "an untagged turn is no other conversation's"
        );
    }

    #[test]
    fn a_third_turn_drops_the_oldest_kept_turn() {
        let lines = LiveLines::default();
        let mut receiver = lines.subscribe("s1");
        for prompt in ["P1", "P2", "P3"] {
            lines.begin_turn("s1", prompt, None);
            lines.publish("s1", line(Some(prompt), Some(prompt), 0, "x"));
        }
        assert_eq!(
            kept_places(&lines, None),
            [
                (Some("P2".to_owned()), Some(0)),
                (Some("P3".to_owned()), Some(0))
            ]
        );
        received(&mut receiver);
        lines.publish("s1", line(Some("P1"), Some("late"), 0, "x"));
        assert_eq!(
            received(&mut receiver),
            [(Some("late".to_owned()), None)],
            "P1 is no longer kept"
        );
    }

    #[test]
    fn a_cap_overflow_evicts_the_oldest_whole_message_and_keeps_places() {
        let lines = LiveLines::default();
        let mut receiver = lines.subscribe("s1");
        lines.begin_turn("s1", "P", None);
        let half = "x".repeat(LIVE_KEPT_MAX_BYTES / 2);
        lines.publish("s1", line(Some("P"), Some("m0"), 0, &half));
        lines.publish("s1", line(Some("P"), Some("m1"), 0, &half));
        lines.publish("s1", line(Some("P"), Some("m2"), 0, "over"));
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
        lines.publish("s1", line(Some("P"), Some("m0"), 1, "late"));
        lines.publish("s1", line(Some("P"), Some("m3"), 0, "next"));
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
        lines.publish("s1", line(Some("P"), Some("m0"), 0, "x"));
        lines.forget("s1");
        assert_eq!(lines.kept("s1", None), Vec::<PlacedLine>::new());
        received(&mut receiver);
        lines.publish("s1", line(Some("P"), Some("m1"), 0, "y"));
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
        lines.publish("s1", line(None, Some("m0"), 0, "stray"));
        assert_eq!(received(&mut receiver), [(Some("m0".to_owned()), None)]);
        assert_eq!(lines.kept("s1", None), Vec::<PlacedLine>::new());
    }
}
