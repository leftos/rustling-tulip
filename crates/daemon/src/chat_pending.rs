//! The messages waiting for their transcript record, shown as pending user
//! entries after the chat's entries: the ones a chat send typed, and the ones
//! queued while the agent works.
//!
//! [`PendingSends`] is the one list of them. It is told of every chat send,
//! transcript line and screen reading, and keeps what the loaders are still
//! to be sent. It takes no lock and reads no clock: the mirror calls it under
//! its own lock and passes the time in.
//!
//! The command that compacts the conversation is held from when the screen
//! shows it running until its record lands, or a moment after the screen shows
//! it over: it waits in no queue then, though the screen may list it among the
//! queued messages.
//!
//! A plain message is known by the transcript's queue records, a slash command
//! by the screen alone, and a shell command by either: only the screen tells it
//! from a plain message, and some have no queue record. An entry leaves when
//! its record lands, when it leaves the queue, when the screen stops listing a
//! command, or when it shows that nothing waits. A reading that may lack the
//! queue's top adds entries and takes none away.
//!
//! What a line read while the first read catches up tells was queued may be
//! left from an earlier run: that entry is unconfirmed, shown to no loader,
//! until a reading lists it.
//!
//! The shown entries stand in the order the screen lists them: a reading
//! moves one already shown when it must, and has the loaders take it out and
//! add it again. One no row of the listing is keeps its place, as does a chat
//! send not yet queued.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use agent_api::{QueueChange, QueueReading, QueuedItem};
use chrono::{DateTime, Utc};
use protocol::ChatEntry;
use tokio::time::Instant;

use crate::chat_mirror::{Change, is_of_compaction, without_whitespace};

/// The number in the next pending entry's id, unique within the daemon's
/// run.
static NEXT_PENDING: AtomicU64 = AtomicU64::new(1);

/// How long the screen may go on not showing a queued entry before it is
/// dropped: a message leaves the screen a moment before its record is
/// written.
pub(crate) const GRACE: Duration = Duration::from_secs(2);

/// The mark a shell command's text opens with.
const BANG: &str = "! ";

/// A new pending entry's id.
pub(crate) fn next_id() -> String {
    format!("pending:{}", NEXT_PENDING.fetch_add(1, Ordering::Relaxed))
}

/// Whether a transcript line was read while the first read caught up, so it
/// tells of the past, or as it was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineAge {
    Old,
    New,
}

/// What told of a pending entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// A chat send typed it.
    Send,
    /// The transcript recorded it queued.
    Transcript,
    /// The screen shows it queued as a shell command.
    Bang,
    /// The screen shows it queued: a slash command.
    Screen,
}

/// Where a pending entry waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// A chat send typed it, and nothing has told yet that it is queued.
    Sent,
    /// It is known to wait in the agent's queue.
    Queued,
    /// It is the command of this compaction, running or just over, which only
    /// its record or [`PendingSends::release_compaction`] takes away.
    Held(CompactionStart),
}

/// Which compaction a command started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CompactionStart {
    /// The compaction's own number, unique within the daemon's run.
    pub(crate) run: u64,
    pub(crate) since: DateTime<Utc>,
}

/// One message waiting for its record.
struct Pending {
    id: String,
    text: String,
    origin: Origin,
    stage: Stage,
    /// Whether it is a shell command only the screen has told of, so the
    /// record that it was queued may still come.
    unrecorded: bool,
    /// Whether only an old line tells of it: no reply, append or count holds
    /// it until a reading lists it.
    unconfirmed: bool,
    /// Since when the screen's readings leave out an entry that is unconfirmed
    /// or of [`Origin::Screen`] or [`Origin::Bang`].
    missing_since: Option<Instant>,
}

impl Pending {
    fn entry(&self) -> ChatEntry {
        ChatEntry::User {
            id: self.id.clone(),
            text: self.text.clone(),
            pending: true,
        }
    }

    /// Whether a line of `age` may touch the entry: an old line touches only
    /// what old lines added.
    fn reached_by(&self, age: LineAge) -> bool {
        age == LineAge::New || matches!(self.origin, Origin::Transcript | Origin::Bang)
    }

    /// Whether it reads as a slash command: a chat send may also be a message
    /// that opens with a path.
    fn is_command(&self) -> bool {
        match self.origin {
            Origin::Screen => true,
            Origin::Send => self.text.trim_start().starts_with('/'),
            Origin::Transcript | Origin::Bang => false,
        }
    }

    /// Whether user message `text` is this entry's record.
    fn is_message(&self, text: &str) -> bool {
        settle_key(&self.text) == settle_key(text)
            || (self.is_command() && same_on_screen(&self.text, text))
    }

    /// The text as the transcript's queue records carry it, which leave out a
    /// shell command's mark.
    fn queued_text(&self) -> &str {
        match self.origin {
            Origin::Bang => self.text.strip_prefix(BANG).unwrap_or(&self.text),
            _ => &self.text,
        }
    }

    fn is_queued(&self) -> bool {
        self.stage == Stage::Queued
    }

    fn is_held(&self) -> bool {
        matches!(self.stage, Stage::Held(_))
    }

    /// Whether user message `text`, written at `written_at`, is the record of
    /// this held command. A record older than the compaction is one a forked
    /// conversation copied.
    fn is_landed_by(&self, text: &str, written_at: Option<DateTime<Utc>>) -> bool {
        matches!(self.stage, Stage::Held(started) if is_of_compaction(written_at, started.since))
            && self.is_message(text)
    }

    /// Whether it waits in the agent's queue as a plain message.
    fn is_queued_message(&self) -> bool {
        self.is_queued() && matches!(self.origin, Origin::Send | Origin::Transcript)
    }

    /// Whether `item` of a screen reading is this entry's text.
    fn is_listed_as(&self, item: &QueuedItem) -> bool {
        match item {
            QueuedItem::Command(command) => same_on_screen(&self.text, command),
            QueuedItem::Bang(command) => same_on_screen(&self.text, &format!("{BANG}{command}")),
            QueuedItem::Message(message) => {
                same_on_screen(&settle_key(&self.text), &settle_key(message))
            }
        }
    }

    /// Whether the transcript names this entry when it tells of queued message
    /// or shell command `text`.
    fn is_queued_as(&self, text: &str) -> bool {
        if self.origin == Origin::Bang {
            same_on_screen(self.queued_text(), text)
        } else {
            settle_key(&self.text) == settle_key(text)
        }
    }
}

/// A delivered command the screen may go on listing.
struct Delivered {
    text: String,
    /// Since when whole readings list it after it was delivered; kept for a
    /// shell command alone.
    listed_since: Option<Instant>,
}

impl Delivered {
    fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            listed_since: None,
        }
    }

    /// Whether a row of it that a whole reading lists at `now` is another
    /// message's. A shell command's record is written once it has ended, with
    /// its output drawn under its row, so its own row is soon gone; a slash
    /// command's may stay.
    fn is_outlived(&mut self, now: Instant) -> bool {
        self.text.starts_with(BANG)
            && now.duration_since(*self.listed_since.get_or_insert(now)) >= GRACE
    }
}

/// The messages waiting for their record, each where it came until a reading
/// lists it, and then the shown ones in the listing's order. A chat send and a
/// queued message are one entry. They start no stretch: the
/// summary reads only the transcript's entries.
#[derive(Default)]
pub(crate) struct PendingSends {
    entries: Vec<Pending>,
    /// The ids of the entries added, changed or moved since the last append,
    /// for the next one to carry.
    changed: Vec<String>,
    /// The ids of the entries dropped or moved since the last append, for the
    /// next one to remove; a moved one is in [`Self::changed`] too, so it
    /// comes back at the end.
    dropped: Vec<String>,
    /// The keys of the messages a record took out of the queue whose own
    /// record is still to land, which then lands no other entry.
    taken_out: Vec<String>,
    /// The commands the last reading listed, a shell command as `! c`; one
    /// that may lack the queue's top only adds to them.
    listed: Vec<String>,
    /// The delivered commands the screen still lists, which are not queued, a
    /// shell command as `! c`.
    delivered: Vec<Delivered>,
    /// The number of the last compaction whose command landed: a late frame
    /// that still shows it adds no entry again.
    landed_compaction: Option<u64>,
    /// Since when the readings show no queue while the agent works.
    empty_since: Option<Instant>,
    /// The screen's last reading, and whether its box was idle.
    reading: Option<(QueueReading, bool)>,
}

impl PendingSends {
    /// Add `text`, which a chat send is about to submit, as pending entry
    /// `id`; the entry.
    pub(crate) fn add(&mut self, id: &str, text: &str) -> ChatEntry {
        self.forget_taken_out(text);
        let pending = Pending {
            id: id.to_owned(),
            text: text.to_owned(),
            origin: Origin::Send,
            stage: Stage::Sent,
            unrecorded: false,
            unconfirmed: false,
            missing_since: None,
        };
        let entry = pending.entry();
        self.entries.push(pending);
        entry
    }

    /// How many entries [`Self::entries`] gives.
    pub(crate) fn len(&self) -> usize {
        self.shown().count()
    }

    /// Every pending entry but the unconfirmed ones, oldest first.
    pub(crate) fn entries(&self) -> Vec<ChatEntry> {
        self.shown().map(Pending::entry).collect()
    }

    fn shown(&self) -> impl Iterator<Item = &Pending> {
        self.entries.iter().filter(|pending| !pending.unconfirmed)
    }

    /// The place of the oldest entry `is` holds for, an unconfirmed one only
    /// when it holds for no other.
    fn oldest(&self, is: impl Fn(&Pending) -> bool) -> Option<usize> {
        let place = |unconfirmed: bool| {
            self.entries
                .iter()
                .position(|pending| pending.unconfirmed == unconfirmed && is(pending))
        };
        place(false).or_else(|| place(true))
    }

    /// Drop every pending entry and what the lines and readings so far told;
    /// the next append removes them.
    pub(crate) fn drop_all(&mut self) {
        self.drop_where(|_| true);
        self.taken_out.clear();
        self.listed.clear();
        self.delivered.clear();
        self.landed_compaction = None;
        self.empty_since = None;
    }

    /// The chat moved to another conversation: [`Self::drop_all`], and a queue
    /// the screen last showed was the old one's.
    pub(crate) fn start_over(&mut self) {
        self.drop_all();
        self.reading.take_if(|(queue, _)| queue.shown);
    }

    /// Drop every entry known to wait in the agent's queue.
    pub(crate) fn drop_queued(&mut self) {
        self.drop_where(Pending::is_queued);
    }

    /// The screen shows the compaction `command` started running, `started`
    /// saying which: hold the entry it is, or a new one when nothing told of it
    /// before.
    pub(crate) fn hold_compaction(&mut self, command: &str, started: CompactionStart) {
        let is_its = |pending: &Pending| matches!(pending.stage, Stage::Held(held) if held.run == started.run);
        if self.has_landed(started.run) || self.entries.iter().any(is_its) {
            return;
        }
        let at = self.waiting_command(command).unwrap_or_else(|| {
            self.push_queued(command, Origin::Screen, false);
            self.entries.len() - 1
        });
        let pending = &mut self.entries[at];
        pending.stage = Stage::Held(started);
        pending.missing_since = None;
    }

    /// The place of the oldest entry that is `command` and not held for a
    /// compaction yet.
    fn waiting_command(&self, command: &str) -> Option<usize> {
        self.entries.iter().position(|pending| {
            !pending.is_held() && pending.is_command() && same_on_screen(&pending.text, command)
        })
    }

    /// Whether an entry is `command` and not held for a compaction yet.
    pub(crate) fn has_waiting(&self, command: &str) -> bool {
        self.waiting_command(command).is_some()
    }

    /// Whether the command of compaction `run` landed.
    pub(crate) fn has_landed(&self, run: u64) -> bool {
        self.landed_compaction == Some(run)
    }

    /// Whether an entry is held for a compaction.
    pub(crate) fn holds_compaction(&self) -> bool {
        self.entries.iter().any(Pending::is_held)
    }

    /// No compaction runs and no record is to be waited for any longer: drop
    /// every entry held.
    pub(crate) fn release_compaction(&mut self) {
        self.drop_where(Pending::is_held);
    }

    /// The transcript told the compaction's end while the screen may still
    /// show it: drop the entry held, and add none for the frames to come, nor
    /// for its row in a listing.
    pub(crate) fn end_compaction(&mut self) {
        while let Some(at) = self.entries.iter().position(Pending::is_held) {
            let text = self.land_held(at);
            self.delivered.push(Delivered::new(&text));
        }
    }

    /// The agent ended: drop the entry held and every chat send `compacts`
    /// says is a compaction's command, which nothing will run now.
    pub(crate) fn drop_compactions(&mut self, compacts: impl Fn(&str) -> bool) {
        self.release_compaction();
        self.drop_where(|pending| pending.origin == Origin::Send && compacts(&pending.text));
    }

    /// The entry held at `at` landed: it goes, and no entry is held for its
    /// compaction again. Its text.
    fn land_held(&mut self, at: usize) -> String {
        if let Stage::Held(started) = self.entries[at].stage {
            self.landed_compaction = Some(started.run);
        }
        let text = self.entries[at].text.clone();
        self.drop_at(at);
        text
    }

    /// The ids dropped since the last append.
    pub(crate) fn take_dropped(&mut self) -> Vec<String> {
        std::mem::take(&mut self.dropped)
    }

    /// The entries added or changed since the last append, and the ids it is
    /// to remove; `None` when there is nothing to send.
    pub(crate) fn take_unsent(&mut self) -> Option<(Vec<ChatEntry>, Vec<String>)> {
        let changed = std::mem::take(&mut self.changed);
        let removed = self.take_dropped();
        let entries: Vec<ChatEntry> = self
            .shown()
            .filter(|pending| changed.contains(&pending.id))
            .map(Pending::entry)
            .collect();
        (!entries.is_empty() || !removed.is_empty()).then_some((entries, removed))
    }

    /// For each message new in `change`, take away the oldest pending entry it
    /// is the record of, adding its id to the change's removals, as well as
    /// the ids dropped since the last append. `written_at` is the time the
    /// line carries.
    pub(crate) fn clear_landed(&mut self, change: &mut Change, written_at: Option<DateTime<Utc>>) {
        self.land(change, LineAge::New, written_at);
        change.removed.append(&mut self.dropped);
    }

    /// [`Self::clear_landed`] for a line read while the first read catches up;
    /// the ids wait for the read's end.
    pub(crate) fn clear_landed_old(&mut self, change: &Change) {
        self.land(change, LineAge::Old, None);
    }

    fn land(&mut self, change: &Change, age: LineAge, written_at: Option<DateTime<Utc>>) {
        for (entry, replaces) in change.entries.iter().zip(&change.replaces) {
            match entry {
                _ if replaces.is_some() => {}
                ChatEntry::User {
                    text,
                    pending: false,
                    ..
                } => {
                    if age == LineAge::Old || !self.land_compaction(text, written_at) {
                        self.land_message(text, age);
                    }
                }
                ChatEntry::System { text, .. } => {
                    if let Some(command) = text.strip_prefix(BANG) {
                        self.land_bang(command, age);
                    }
                }
                _ => {}
            }
        }
    }

    /// User message `text`, written at `written_at`, landed: the oldest held
    /// command it is the record of goes. False when there is none.
    fn land_compaction(&mut self, text: &str, written_at: Option<DateTime<Utc>>) -> bool {
        let held = self
            .entries
            .iter()
            .position(|pending| pending.is_landed_by(text, written_at));
        if let Some(at) = held {
            self.note_delivered(text);
            self.land_held(at);
        }
        held.is_some()
    }

    /// User message `text` landed: its oldest entry not held goes, unless the message
    /// already left the queue by its own record, when a queued entry of the
    /// same text is another message.
    fn land_message(&mut self, text: &str, age: LineAge) {
        let key = settle_key(text);
        let taken_out = self.taken_out.iter().position(|held| *held == key);
        if let Some(at) = taken_out {
            self.taken_out.remove(at);
        }
        if age == LineAge::New {
            let is_it =
                |pending: &Pending| pending.origin == Origin::Screen && pending.is_message(text);
            if self.land_missing(is_it) {
                return;
            }
            self.note_delivered(text);
        }
        let landed = self.oldest(|pending| {
            !pending.is_held() && pending.reached_by(age) && pending.is_message(text)
        });
        if let Some(at) = landed
            && !(taken_out.is_some() && self.entries[at].is_queued())
        {
            self.drop_at(at);
        }
    }

    /// Shell command `command` landed: its oldest entry goes, or, when no
    /// reading has told it from a plain message, the oldest queued one of its
    /// text.
    fn land_bang(&mut self, command: &str, age: LineAge) {
        if age == LineAge::New {
            let is_it =
                |pending: &Pending| pending.origin == Origin::Bang && pending.is_queued_as(command);
            if self.land_missing(is_it) {
                return;
            }
            self.note_delivered(&format!("{BANG}{command}"));
        }
        let oldest = |origin: Origin| {
            self.oldest(|pending| {
                pending.origin == origin && pending.reached_by(age) && pending.is_queued_as(command)
            })
        };
        if let Some(at) = oldest(Origin::Bang).or_else(|| oldest(Origin::Transcript)) {
            self.drop_at(at);
        }
    }

    /// A command landed whose row may already have left the listing: the oldest
    /// entry `is_it` holds for that the readings leave out goes, and with no
    /// row left there is nothing to remember. False when there is none.
    fn land_missing(&mut self, is_it: impl Fn(&Pending) -> bool) -> bool {
        let missing = self
            .entries
            .iter()
            .position(|pending| pending.missing_since.is_some() && is_it(pending));
        if let Some(at) = missing {
            self.drop_at(at);
        }
        missing.is_some()
    }

    /// Remember that command `text` was delivered while the last reading still
    /// listed it, so the next ones do not add it again.
    fn note_delivered(&mut self, text: &str) {
        let remembered = copies(self.delivered.iter().map(|held| held.text.as_str()), text);
        if copies(self.listed.iter().map(String::as_str), text) > remembered {
            self.delivered.push(Delivered::new(text));
        }
    }

    /// Take the change to the agent's queue a transcript line of `age` told.
    pub(crate) fn take_change(&mut self, change: &QueueChange, age: LineAge) {
        match change {
            QueueChange::Added(text) => self.queue_message(text, age),
            QueueChange::Removed(text) => {
                let oldest = self.oldest(|pending| {
                    pending.is_queued() && pending.reached_by(age) && pending.is_queued_as(text)
                });
                if let Some(at) = oldest {
                    self.drop_at(at);
                    self.taken_out.push(settle_key(text));
                }
            }
            QueueChange::Pulled => {
                self.drop_where(|pending| pending.reached_by(age) && pending.is_queued_message());
            }
        }
    }

    /// The transcript recorded `text` queued: the oldest chat send of it not
    /// yet known to be queued is that message, else the oldest shell command
    /// only the screen has told of, else it is a new entry. An old line's is
    /// always a new, unconfirmed one.
    fn queue_message(&mut self, text: &str, age: LineAge) {
        self.forget_taken_out(text);
        self.empty_since = None;
        if age == LineAge::Old {
            self.push_queued(text, Origin::Transcript, true);
        } else if let Some(at) = self.unqueued_send(text) {
            self.entries[at].stage = Stage::Queued;
        } else if !self.record_bang(text) {
            self.push_queued(text, Origin::Transcript, false);
        }
    }

    /// The place of the oldest chat send of `text` not yet known to be queued.
    fn unqueued_send(&self, text: &str) -> Option<usize> {
        self.entries.iter().position(|pending| {
            pending.origin == Origin::Send
                && pending.stage == Stage::Sent
                && pending.is_message(text)
        })
    }

    /// Take the record that `text` was queued for the oldest shell command of
    /// it still without one, whose cut text becomes the record's whole one;
    /// false when there is none.
    fn record_bang(&mut self, text: &str) -> bool {
        let bang = self
            .entries
            .iter_mut()
            .find(|pending| pending.unrecorded && pending.is_queued_as(text));
        let Some(bang) = bang else {
            return false;
        };
        bang.unrecorded = false;
        let whole = format!("{BANG}{text}");
        if bang.text.ends_with('…') && bang.text != whole {
            bang.text = whole;
            self.changed.push(bang.id.clone());
        }
        true
    }

    /// Keep `queue`, read while the first read catches up, for its end;
    /// `idle` when the frame's box waits for a prompt with no turn running.
    pub(crate) fn hold_reading(&mut self, queue: QueueReading, idle: bool) {
        self.reading = Some((queue, idle));
    }

    /// The first read ended: the last reading decides which of the messages
    /// the old lines queued still wait. `run` is as [`Self::take_reading`]
    /// takes it.
    pub(crate) fn finish_read(&mut self, run: &[&str], now: Instant) {
        self.taken_out.clear();
        if let Some((queue, idle)) = self.reading.take() {
            self.take_reading(queue, idle, run, now);
        }
    }

    /// Take what the screen shows of the agent's queue. `idle` says the
    /// frame's box waits for a prompt with no turn running, and `run` is the
    /// user messages the chat ends in, oldest first.
    pub(crate) fn take_reading(
        &mut self,
        queue: QueueReading,
        idle: bool,
        run: &[&str],
        now: Instant,
    ) {
        if queue.shown {
            self.take_listed(&queue, run, now);
        } else {
            self.take_empty(idle, now);
        }
        self.reading = Some((queue, idle));
    }

    /// Take a reading that shows no queue: the queued entries go at once from
    /// an idle box, else once such readings span [`GRACE`].
    fn take_empty(&mut self, idle: bool, now: Instant) {
        self.listed.clear();
        self.delivered.clear();
        let since = *self.empty_since.get_or_insert(now);
        if idle || now.duration_since(since) >= GRACE {
            self.drop_queued();
        }
    }

    /// Take a reading that shows a queue.
    fn take_listed(&mut self, queue: &QueueReading, run: &[&str], now: Instant) {
        let mut commands = Vec::new();
        let mut messages = Vec::new();
        for item in &queue.items {
            match item {
                QueuedItem::Command(command) => commands.push(command.clone()),
                QueuedItem::Bang(command) => commands.push(format!("{BANG}{command}")),
                QueuedItem::Message(message) => messages.push(message.clone()),
            }
        }
        let shown_before: Vec<String> = self.shown().map(|pending| pending.id.clone()).collect();
        let whole = !queue.partial;
        self.take_commands(&commands, run, whole, now);
        self.take_messages(&messages, whole, now);
        self.order_as_listed(&queue.items, &shown_before);
        if whole {
            self.empty_since = None;
            self.listed = commands;
        } else {
            self.list_more(commands);
        }
    }

    /// Stand the shown entries in the order `items` lists them. Those not
    /// among `before`, the ones shown before the reading, go behind all the
    /// others; then the entries the rows are fill, top to bottom, the places
    /// those entries hold, so one no row is keeps its place.
    fn order_as_listed(&mut self, items: &[QueuedItem], before: &[String]) {
        self.entries
            .sort_by_key(|pending| !pending.unconfirmed && !before.contains(&pending.id));
        let rows = self.listed_entries(items);
        let places: Vec<usize> = (0..self.entries.len())
            .filter(|&at| rows.contains(&self.entries[at].id))
            .collect();
        for (place, id) in places.into_iter().zip(&rows) {
            if let Some(from) = self.entries.iter().position(|pending| pending.id == *id) {
                self.entries.swap(place, from);
            }
        }
        self.send_moved_again(before);
    }

    /// The ids of the shown entries the rows of `items` are, top to bottom:
    /// from the bottom up each row is the newest queued one of its text no row
    /// below took. A row with none left is a delivered one's.
    fn listed_entries(&self, items: &[QueuedItem]) -> Vec<String> {
        let mut taken: Vec<String> = Vec::new();
        for item in items.iter().rev() {
            let newest = self.entries.iter().rev().find(|pending| {
                !pending.unconfirmed
                    && pending.is_queued()
                    && !taken.contains(&pending.id)
                    && pending.is_listed_as(item)
            });
            if let Some(pending) = newest {
                taken.push(pending.id.clone());
            }
        }
        taken.reverse();
        taken
    }

    /// A loader holds the entries of `before` in their old order and adds what
    /// an append carries at the end, so from the first place where the shown
    /// entries differ from that order, each one it holds is removed and sent
    /// again.
    fn send_moved_again(&mut self, before: &[String]) {
        let shown: Vec<String> = self.shown().map(|pending| pending.id.clone()).collect();
        let mut held = before.iter().filter(|id| shown.contains(id));
        let Some(from) = shown
            .iter()
            .position(|id| held.next().is_some_and(|old| old != id))
        else {
            return;
        };
        for id in shown
            .into_iter()
            .skip(from)
            .filter(|id| before.contains(id))
        {
            self.dropped.push(id.clone());
            self.changed.push(id);
        }
    }

    /// Add to [`Self::listed`] each of `commands` it lacks, by count.
    fn list_more(&mut self, commands: Vec<String>) {
        let mut held = self.listed.clone();
        for command in commands {
            match held.iter().position(|text| same_on_screen(text, &command)) {
                Some(at) => {
                    held.remove(at);
                }
                None => self.listed.push(command),
            }
        }
    }

    /// Match the `commands` listed, the shell commands as `! c` among them,
    /// against the entries the screen gave and the one held, one for one: a
    /// command with no entry gets one, and in a `whole` listing an entry with
    /// no command, but for the one held, goes once it has been missing for
    /// [`GRACE`].
    fn take_commands(&mut self, commands: &[String], run: &[&str], whole: bool, now: Instant) {
        let waiting = self.without_delivered(commands, run, whole, now);
        let mut unmatched: Vec<usize> = (0..self.entries.len())
            .filter(|&at| {
                let pending = &self.entries[at];
                pending.is_held() || matches!(pending.origin, Origin::Screen | Origin::Bang)
            })
            .collect();
        let mut added = Vec::new();
        // From the newest, so the entry left over is the oldest, the first
        // to be delivered.
        for command in waiting.into_iter().rev() {
            let held = unmatched
                .iter()
                .rposition(|&at| same_on_screen(&self.entries[at].text, command));
            match held {
                Some(place) => {
                    let at = unmatched.remove(place);
                    self.entries[at].missing_since = None;
                }
                None => added.push(command),
            }
        }
        if whole {
            unmatched.retain(|&at| !self.entries[at].is_held());
            self.drop_missing(unmatched, now);
        }
        for command in added.into_iter().rev() {
            self.add_listed(command);
        }
    }

    /// Drop each entry at `places`, which rise, that the readings have left
    /// out for [`GRACE`].
    fn drop_missing(&mut self, places: Vec<usize>, now: Instant) {
        for at in places.into_iter().rev() {
            let since = *self.entries[at].missing_since.get_or_insert(now);
            if now.duration_since(since) >= GRACE {
                self.drop_at(at);
            }
        }
    }

    /// Show `command`, listed with no entry of its own: a shell command turns
    /// the oldest queued message of its text into one, a slash command the
    /// oldest chat send of it not yet known to be queued, and anything else is
    /// a new entry.
    fn add_listed(&mut self, command: &str) {
        let Some(bang) = command.strip_prefix(BANG) else {
            if let Some(at) = self.unqueued_send(command) {
                self.entries[at].origin = Origin::Screen;
                self.entries[at].stage = Stage::Queued;
            } else {
                self.push_queued(command, Origin::Screen, false);
            }
            return;
        };
        let message = self.oldest(|pending| {
            pending.origin == Origin::Transcript && same_on_screen(&pending.text, bang)
        });
        if let Some(at) = message {
            let message = &mut self.entries[at];
            message.origin = Origin::Bang;
            message.text.insert_str(0, BANG);
            message.unconfirmed = false;
            message.missing_since = None;
            self.changed.push(message.id.clone());
        } else {
            self.push_queued(command, Origin::Bang, false);
        }
    }

    /// Match the `messages` listed against the queued entries that are no
    /// command, one for one, the unconfirmed ones last: one of those listed is
    /// confirmed, and in a `whole` listing one not listed goes once it has
    /// been missing for [`GRACE`].
    fn take_messages(&mut self, messages: &[String], whole: bool, now: Instant) {
        let mut free: Vec<usize> = (0..self.entries.len())
            .filter(|&at| self.entries[at].is_queued_message())
            .collect();
        free.sort_by_key(|&at| self.entries[at].unconfirmed);
        let mut listed = Vec::new();
        for message in messages {
            let key = settle_key(message);
            let place = free
                .iter()
                .position(|&at| same_on_screen(&settle_key(&self.entries[at].text), &key));
            if let Some(place) = place {
                listed.push(self.entries[free.remove(place)].id.clone());
            }
        }
        if whole {
            free.retain(|&at| self.entries[at].unconfirmed);
            self.drop_missing(free, now);
        }
        for id in listed {
            self.confirm(&id);
        }
    }

    /// A reading lists entry `id`: an unconfirmed one shows from now on, or,
    /// when a chat send of its text is not yet known to be queued, is that
    /// send.
    fn confirm(&mut self, id: &str) {
        let place = self
            .entries
            .iter()
            .position(|pending| pending.unconfirmed && pending.id == id);
        let Some(at) = place else {
            return;
        };
        if let Some(send) = self.unqueued_send(&self.entries[at].text) {
            self.entries[send].stage = Stage::Queued;
            self.drop_at(at);
        } else {
            self.entries[at].unconfirmed = false;
            self.entries[at].missing_since = None;
            self.changed.push(id.to_owned());
        }
    }

    /// The `commands` listed that are not delivered ones: the screen draws a
    /// delivered command as it draws a queued one, so those remembered are
    /// left out until a `whole` listing lacks them or they are outlived, and
    /// so are the first ones when they are the last commands of `run`, the
    /// messages the chat ends in.
    fn without_delivered<'a>(
        &mut self,
        commands: &'a [String],
        run: &[&str],
        whole: bool,
        now: Instant,
    ) -> Vec<&'a str> {
        if whole {
            self.forget_gone(commands);
        }
        let mut waiting: Vec<&str> = commands.iter().map(String::as_str).collect();
        self.delivered.retain_mut(|delivered| {
            let listed = waiting
                .iter()
                .position(|command| same_on_screen(command, &delivered.text));
            let Some(at) = listed else {
                return !whole;
            };
            if whole && delivered.is_outlived(now) {
                return false;
            }
            waiting.remove(at);
            true
        });
        let landed = self.unexplained(run, commands, &waiting);
        let delivered = (1..=landed.len().min(waiting.len()))
            .rev()
            .map(|count| &landed[landed.len() - count..])
            .find(|tail| {
                tail.iter()
                    .zip(&waiting)
                    .all(|(text, command)| same_on_screen(text, command))
            });
        if let Some(delivered) = delivered {
            waiting.drain(..delivered.len());
            self.delivered
                .extend(delivered.iter().map(|&text| Delivered::new(text)));
        }
        waiting
    }

    /// Forget a remembered copy of a text for each copy of it that `commands`,
    /// a whole listing, has fewer than the listing before: delivered rows stand
    /// above the queued ones and leave first.
    fn forget_gone(&mut self, commands: &[String]) {
        let texts: Vec<String> = self
            .delivered
            .iter()
            .map(|delivered| delivered.text.clone())
            .collect();
        for (at, text) in texts.iter().enumerate() {
            if copies(texts[..at].iter().map(String::as_str), text) > 0 {
                continue;
            }
            let before = copies(self.listed.iter().map(String::as_str), text);
            let left = copies(commands.iter().map(String::as_str), text);
            let mut gone = before.saturating_sub(left);
            self.delivered.retain(|delivered| {
                let goes = gone > 0 && same_on_screen(&delivered.text, text);
                gone -= usize::from(goes);
                !goes
            });
        }
    }

    /// The commands of `run` not yet remembered as delivered, to be matched
    /// against `waiting`, the rows of `commands` the memory leaves: of each
    /// text listed the newest ones, as many as it has rows there that no entry
    /// explains. One not listed at all stays, and matches no row.
    fn unexplained<'a>(
        &self,
        run: &[&'a str],
        commands: &[String],
        waiting: &[&str],
    ) -> Vec<&'a str> {
        let mut landed: Vec<&str> = Vec::new();
        for text in self.unremembered(run).into_iter().rev() {
            let entries = self
                .entries
                .iter()
                .filter(|pending| pending.is_held() || pending.origin == Origin::Screen)
                .map(|pending| pending.text.as_str());
            let rows = copies(waiting.iter().copied(), text);
            let free = rows.saturating_sub(copies(entries, text));
            let listed = copies(commands.iter().map(String::as_str), text) > 0;
            if !listed || copies(landed.iter().copied(), text) < free {
                landed.push(text);
            }
        }
        landed.reverse();
        landed
    }

    /// The commands of `run` not yet remembered as delivered, by count.
    fn unremembered<'a>(&self, run: &[&'a str]) -> Vec<&'a str> {
        let mut commands: Vec<&str> = run
            .iter()
            .copied()
            .filter(|text| text.starts_with('/'))
            .collect();
        for delivered in &self.delivered {
            let held = commands
                .iter()
                .position(|text| same_on_screen(text, &delivered.text));
            if let Some(at) = held {
                commands.remove(at);
            }
        }
        commands
    }

    fn push_queued(&mut self, text: &str, origin: Origin, unconfirmed: bool) {
        let id = next_id();
        if !unconfirmed {
            self.changed.push(id.clone());
        }
        self.entries.push(Pending {
            id,
            text: text.to_owned(),
            origin,
            stage: Stage::Queued,
            unrecorded: origin == Origin::Bang,
            unconfirmed,
            missing_since: None,
        });
    }

    fn forget_taken_out(&mut self, text: &str) {
        let key = settle_key(text);
        self.taken_out.retain(|held| *held != key);
    }

    /// Drop the entry at `at`; the loaders hear of it unless it was
    /// unconfirmed, which none of them holds.
    fn drop_at(&mut self, at: usize) {
        let gone = self.entries.remove(at);
        if !gone.unconfirmed {
            self.dropped.push(gone.id);
        }
    }

    /// [`Self::drop_at`] for every entry `drops` holds for.
    fn drop_where(&mut self, drops: impl Fn(&Pending) -> bool) {
        let gone = self.entries.extract_if(.., |pending| drops(pending));
        let told = gone.filter(|pending| !pending.unconfirmed);
        self.dropped.extend(told.map(|pending| pending.id));
    }
}

/// How many of `texts` are `text` by [`same_on_screen`].
fn copies<'a>(texts: impl Iterator<Item = &'a str>, text: &str) -> usize {
    texts.filter(|held| same_on_screen(held, text)).count()
}

/// Whether two texts are one message, either as the screen shows it: spaces
/// aside, since the screen wraps a long word onto the next row, and by its
/// opening when the screen cut it with `…`.
fn same_on_screen(a: &str, b: &str) -> bool {
    let (a, b) = (without_whitespace(a), without_whitespace(b));
    let opens = |cut: &str, whole: &str| {
        cut.strip_suffix('…')
            .is_some_and(|opening| !opening.is_empty() && whole.starts_with(opening))
    };
    a == b || opens(&a, &b) || opens(&b, &a)
}

/// The form a pending send and a transcript user message are compared in:
/// the text trimmed, each uploaded file's path (a whitespace-delimited token
/// through an `rt-uploads` folder) as `[Image]`, and each `[Image #<n>]`
/// the agent records for an attachment as `[Image]` too. A pasted image's
/// path so settles against the message the agent recorded for it.
fn settle_key(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.trim();
    while !rest.is_empty() {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (token, tail) = rest.split_at(end);
        out.push_str(if is_upload_path(token) {
            "[Image]"
        } else {
            token
        });
        let gap_end = tail.len() - tail.trim_start().len();
        let (gap, next) = tail.split_at(gap_end);
        out.push_str(gap);
        rest = next;
    }
    without_gaps_by_images(&image_markers_as_image(&out))
}

/// `text` with the whitespace on either side of each `[Image]` taken out:
/// The agent keeps or drops the gap after an attachment's `[Image #n]` as
/// it pleases (a pasted `path\n\ntext` lands as `[Image #1]text`), so the
/// gaps beside an image never decide a settle.
fn without_gaps_by_images(text: &str) -> String {
    const IMAGE: &str = "[Image]";
    let pieces: Vec<&str> = text.split(IMAGE).collect();
    let last = pieces.len() - 1;
    pieces
        .iter()
        .enumerate()
        .map(|(index, piece)| {
            let piece = if index > 0 { piece.trim_start() } else { piece };
            if index < last {
                piece.trim_end()
            } else {
                piece
            }
        })
        .collect::<Vec<_>>()
        .join(IMAGE)
}

/// Whether `token` is a path to a file in an `rt-uploads` folder: the
/// folder name, a `\` or `/`, then a file name.
fn is_upload_path(token: &str) -> bool {
    const FOLDER: &str = "rt-uploads";
    token.match_indices(FOLDER).any(|(at, _)| {
        let after = &token[at + FOLDER.len()..];
        after
            .strip_prefix(['\\', '/'])
            .is_some_and(|name| !name.is_empty() && !name.ends_with(['\\', '/']))
    })
}

/// `text` with each `[Image #<n>]` as `[Image]`.
fn image_markers_as_image(text: &str) -> String {
    const OPEN: &str = "[Image #";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(OPEN) {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let after = &from[OPEN.len()..];
        let number = after.trim_start_matches(|c: char| c.is_ascii_digit());
        match number.strip_prefix(']') {
            Some(next) if number.len() < after.len() => {
                out.push_str("[Image]");
                rest = next;
            }
            _ => {
                out.push_str(OPEN);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::chat_mirror::ChatState;
    use crate::chat_mirror::test_lines::prompt;
    use crate::chat_mirror::tests::apply;

    /// The list under test and the clock its readings carry.
    struct List {
        sends: PendingSends,
        now: Instant,
    }

    impl List {
        fn new() -> Self {
            Self {
                sends: PendingSends::default(),
                now: Instant::now(),
            }
        }

        fn wait(&mut self, millis: u64) {
            self.now += Duration::from_millis(millis);
        }

        fn added(&mut self, text: &str) {
            self.sends
                .take_change(&QueueChange::Added(text.to_owned()), LineAge::New);
        }

        fn removed(&mut self, text: &str) {
            self.sends
                .take_change(&QueueChange::Removed(text.to_owned()), LineAge::New);
        }

        /// The screen shows compaction `run`, which `command` started.
        fn hold(&mut self, command: &str, run: u64) {
            let since = DateTime::UNIX_EPOCH;
            self.sends
                .hold_compaction(command, CompactionStart { run, since });
        }

        /// A new user message `text` lands.
        fn lands(&mut self, text: &str) {
            self.sends.clear_landed(&mut message(text), None);
        }

        /// A reading of a frame with a queue of `commands` and `bangs`.
        fn shows(&mut self, commands: &[&str], bangs: &[&str]) {
            self.shows_under(commands, bangs, &[]);
        }

        /// [`Self::shows`] while the chat ends in the user messages `run`.
        fn shows_under(&mut self, commands: &[&str], bangs: &[&str], run: &[&str]) {
            self.sends
                .take_reading(queue(commands, bangs), false, run, self.now);
        }

        /// [`Self::shows`] of a frame whose top cuts the queue off.
        fn shows_partly(&mut self, commands: &[&str], bangs: &[&str]) {
            let partly = QueueReading {
                partial: true,
                ..queue(commands, bangs)
            };
            self.sends.take_reading(partly, false, &[], self.now);
        }

        /// A reading of a frame with no queue, its box `idle` or working.
        fn shows_none(&mut self, idle: bool) {
            self.sends
                .take_reading(QueueReading::default(), idle, &[], self.now);
        }

        fn texts(&self) -> Vec<String> {
            self.sends
                .entries()
                .into_iter()
                .filter_map(|entry| match entry {
                    ChatEntry::User {
                        text,
                        pending: true,
                        ..
                    } => Some(text),
                    _ => None,
                })
                .collect()
        }

        fn ids(&self) -> Vec<String> {
            self.sends
                .entries
                .iter()
                .map(|pending| pending.id.clone())
                .collect()
        }

        /// The record of shell command `command` lands.
        fn bang_lands(&mut self, command: &str) {
            self.sends
                .clear_landed(&mut system(&format!("! {command}")), None);
        }

        /// Readings that span 2 s list `commands` and `bangs` while the chat
        /// ends in `run`.
        fn shows_for_the_grace(&mut self, commands: &[&str], bangs: &[&str], run: &[&str]) {
            self.shows_under(commands, bangs, run);
            self.wait(2_000);
            self.shows_under(commands, bangs, run);
        }

        /// An old line tells that `text` was queued.
        fn added_old(&mut self, text: &str) {
            self.sends
                .take_change(&QueueChange::Added(text.to_owned()), LineAge::Old);
        }

        /// A reading of a frame whose queue lists `messages`, its top cut off
        /// when `partial`.
        fn lists(&mut self, messages: &[&str], partial: bool) {
            let items = messages
                .iter()
                .map(|&text| QueuedItem::Message(text.to_owned()));
            let reading = QueueReading {
                items: items.collect(),
                partial,
                ..queue(&[], &[])
            };
            self.sends.take_reading(reading, false, &[], self.now);
        }

        /// The texts of the entries kept but shown nowhere.
        fn hidden(&self) -> Vec<String> {
            let shown = self.sends.entries();
            self.sends
                .entries
                .iter()
                .filter(|pending| !shown.contains(&pending.entry()))
                .map(|pending| pending.text.clone())
                .collect()
        }
    }

    /// A list where an old line queued `old`.
    fn with_old(old: &str) -> List {
        let mut list = List::new();
        list.added_old(old);
        list
    }

    /// Nothing is hidden in `list` any more, and no loader is told.
    fn assert_gone_untold(list: &mut List) {
        assert_eq!(list.hidden(), NONE);
        assert_eq!(list.sends.take_unsent(), None, "no loader held it");
    }

    fn queue(commands: &[&str], bangs: &[&str]) -> QueueReading {
        let commands = commands
            .iter()
            .map(|&text| QueuedItem::Command(text.to_owned()));
        let bangs = bangs.iter().map(|&text| QueuedItem::Bang(text.to_owned()));
        QueueReading {
            items: commands.chain(bangs).collect(),
            shown: true,
            ..QueueReading::default()
        }
    }

    /// A reading of a queue that lists `rows` top to bottom: a row that opens
    /// with `/` is a command, one with `! ` a shell command, else a message.
    fn listing(rows: &[&str]) -> QueueReading {
        let item = |row: &&str| {
            if row.starts_with('/') {
                QueuedItem::Command((*row).to_owned())
            } else if let Some(command) = row.strip_prefix(BANG) {
                QueuedItem::Bang(command.to_owned())
            } else {
                QueuedItem::Message((*row).to_owned())
            }
        };
        QueueReading {
            items: rows.iter().map(item).collect(),
            shown: true,
            ..QueueReading::default()
        }
    }

    fn new_entry(entry: ChatEntry) -> Change {
        Change {
            entries: vec![entry],
            replaces: vec![None],
            removed: Vec::new(),
        }
    }

    fn message(text: &str) -> Change {
        new_entry(ChatEntry::User {
            id: "u-1".to_owned(),
            text: text.to_owned(),
            pending: false,
        })
    }

    fn system(text: &str) -> Change {
        new_entry(ChatEntry::System {
            id: "s-1".to_owned(),
            text: text.to_owned(),
        })
    }

    const NONE: [&str; 0] = [];

    #[test]
    fn a_send_waits_for_its_record_through_empty_readings() {
        let mut list = List::new();
        list.sends.add("pending:a", "hello");
        list.shows_none(true);
        list.wait(5_000);
        list.shows_none(false);
        assert_eq!(list.texts(), ["hello"], "a send that is not queued stays");
        list.lands("hello");
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn a_send_that_is_then_queued_shows_once() {
        let mut list = List::new();
        list.sends.add("pending:a", "also run clippy");
        list.added(" also run clippy");
        assert_eq!(list.ids(), ["pending:a"], "the send is the queued message");
        assert_eq!(list.sends.take_unsent(), None, "nothing new to send");
        list.shows_none(true);
        assert_eq!(list.texts(), NONE, "it now ends with the queue");
    }

    #[test]
    fn a_message_queued_in_the_terminal_shows_until_it_lands() {
        let mut list = List::new();
        list.added("also run clippy");
        let (entries, removed) = list.sends.take_unsent().expect("an entry to send");
        assert_eq!(entries, list.sends.entries());
        assert_eq!(removed, NONE);
        assert_eq!(list.texts(), ["also run clippy"]);
        let id = list.ids().remove(0);
        let mut change = message("also run clippy");
        list.sends.clear_landed(&mut change, None);
        assert_eq!(change.removed, [id], "the record's own append removes it");
        assert_eq!(list.sends.take_unsent(), None);
    }

    #[test]
    fn a_replacing_row_lands_nothing() {
        let mut list = List::new();
        list.added("same");
        let mut change = message("same");
        change.replaces = vec![Some(0)];
        list.sends.clear_landed(&mut change, None);
        assert_eq!(list.texts(), ["same"]);
    }

    #[test]
    fn a_removed_message_leaves_and_its_own_record_takes_no_other() {
        let mut list = List::new();
        list.added("same");
        list.added("same");
        let ids = list.ids();
        list.removed("same");
        assert_eq!(list.ids(), ids[1..], "the oldest leaves");
        list.lands("same");
        assert_eq!(list.ids(), ids[1..], "that record was the first one's");
        list.removed("same");
        list.lands("same");
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn a_removed_message_with_no_record_holds_back_no_later_send() {
        let mut list = List::new();
        list.added("same");
        list.removed("same");
        list.sends.add("pending:a", "same");
        list.lands("same");
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn two_identical_messages_land_one_by_one() {
        let mut list = List::new();
        list.sends.add("pending:a", "same");
        list.sends.add("pending:b", "same");
        list.added("same");
        list.added("same");
        list.added("same");
        assert_eq!(list.texts(), ["same"; 3], "two sends and one more");
        list.lands("same");
        assert_eq!(list.ids()[0], "pending:b", "the oldest goes first");
        list.lands("same");
        list.lands("same");
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn up_pulls_all_but_the_screens_commands_and_the_bangs() {
        let mut list = List::new();
        list.sends.add("pending:a", "sent and queued");
        list.added("sent and queued");
        list.sends.add("pending:b", "sent");
        list.added("typed");
        list.added("ls");
        let reading = listing(&["! ls", "/compact"]);
        list.sends.take_reading(reading, false, &[], list.now);
        list.sends.take_change(&QueueChange::Pulled, LineAge::New);
        assert_eq!(list.texts(), ["sent", "! ls", "/compact"]);
    }

    #[test]
    fn a_bang_keeps_its_id_and_lands_as_a_system_row() {
        let mut list = List::new();
        list.added("ls");
        list.added("ls");
        list.sends.take_unsent();
        let ids = list.ids();
        list.shows(&[], &["ls"]);
        assert_eq!(list.ids(), ids);
        assert_eq!(list.texts(), ["! ls", "ls"], "one of the two is a command");
        let (entries, removed) = list.sends.take_unsent().expect("the changed entry");
        assert_eq!(entries, list.sends.entries()[..1]);
        assert_eq!(removed, NONE);
        list.shows(&[], &["ls"]);
        assert_eq!(list.texts(), ["! ls", "ls"], "the same one reads again");
        assert_eq!(list.sends.take_unsent(), None);
        list.lands("ls");
        assert_eq!(list.texts(), ["! ls"], "a message is no command's record");
        list.sends.clear_landed(&mut system("! ls"), None);
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn a_bang_no_reading_told_apart_lands_too() {
        let mut list = List::new();
        list.added("ls");
        list.sends.clear_landed(&mut system("Interrupted"), None);
        assert_eq!(list.texts(), ["ls"]);
        list.sends.clear_landed(&mut system("! ls"), None);
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn a_bang_only_the_screen_told_of_shows_until_it_lands() {
        let mut list = List::new();
        list.shows(&[], &["/usr/bin/make"]);
        assert_eq!(list.texts(), ["! /usr/bin/make"]);
        let ids = list.ids();
        list.shows(&[], &["/usr/bin/make"]);
        assert_eq!(list.ids(), ids, "the next reading finds it");
        let mut change = system("! /usr/bin/make");
        list.sends.clear_landed(&mut change, None);
        assert_eq!(list.texts(), NONE);
        assert_eq!(change.removed, ids);
    }

    #[test]
    fn a_cut_bang_lands_by_its_opening() {
        let mut list = List::new();
        list.shows(&[], &["/bin/echo one two …"]);
        assert_eq!(list.texts(), ["! /bin/echo one two …"]);
        list.sends
            .clear_landed(&mut system("! /bin/echo one two three"), None);
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn a_bang_still_listed_as_it_lands_is_not_added_again() {
        let mut list = List::new();
        list.shows(&[], &["ls"]);
        list.sends.clear_landed(&mut system("! ls"), None);
        list.shows(&[], &["ls"]);
        list.wait(1_999);
        list.shows(&[], &["ls"]);
        assert_eq!(list.texts(), NONE);
        list.shows(&[], &[]);
        list.shows(&[], &["ls"]);
        assert_eq!(list.texts(), ["! ls"], "gone once, then queued anew");
    }

    #[test]
    fn a_listed_bang_then_its_record_is_one_entry() {
        let mut list = List::new();
        list.shows(&[], &["ls"]);
        list.sends.take_unsent();
        let ids = list.ids();
        list.added("ls");
        assert_eq!(list.ids(), ids);
        assert_eq!(list.texts(), ["! ls"]);
        assert_eq!(list.sends.take_unsent(), None, "nothing new to send");
        list.added("ls");
        assert_eq!(list.texts(), ["! ls", "ls"], "a second record is another");
    }

    #[test]
    fn a_cut_bang_takes_its_records_whole_text() {
        let mut list = List::new();
        list.shows(&[], &["echo one two …"]);
        list.sends.take_unsent();
        list.added("echo one two three");
        assert_eq!(list.texts(), ["! echo one two three"]);
        let (entries, removed) = list.sends.take_unsent().expect("the changed entry");
        assert_eq!(entries, list.sends.entries());
        assert_eq!(removed, NONE);
    }

    #[test]
    fn a_bang_gone_from_the_listing_goes_after_the_grace() {
        let mut list = List::new();
        list.added("ls");
        list.shows(&[], &["ls", "/usr/bin/make"]);
        list.shows(&[], &[]);
        list.wait(1_999);
        list.shows(&[], &[]);
        assert_eq!(list.texts(), ["! ls", "! /usr/bin/make"]);
        list.wait(1);
        list.shows(&[], &[]);
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn a_bang_up_dropped_comes_back_from_the_listing() {
        let mut list = List::new();
        list.added("ls");
        list.sends.take_change(&QueueChange::Pulled, LineAge::New);
        assert_eq!(list.texts(), NONE, "no frame told it from a message");
        list.shows(&[], &["ls"]);
        assert_eq!(list.texts(), ["! ls"]);
    }

    #[test]
    fn a_partial_reading_takes_nothing_away() {
        let mut list = List::new();
        list.shows(&["/a", "/b", "/c"], &["ls"]);
        list.lands("/a");
        list.shows_partly(&["/c"], &[]);
        list.wait(5_000);
        list.shows_partly(&["/c"], &[]);
        assert_eq!(list.texts(), ["/b", "/c", "! ls"]);
        list.shows(&["/a", "/b", "/c"], &["ls"]);
        assert_eq!(list.texts(), ["/b", "/c", "! ls"], "/a is still delivered");
    }

    #[test]
    fn a_command_landing_above_a_partial_reading_is_remembered() {
        let mut list = List::new();
        list.shows(&["/a", "/b"], &["ls"]);
        list.shows_partly(&["/b"], &[]);
        list.lands("/a");
        list.sends.clear_landed(&mut system("! ls"), None);
        list.shows(&["/a", "/b"], &["ls"]);
        assert_eq!(list.texts(), ["/b"]);
    }

    #[test]
    fn a_partial_reading_adds_what_it_lists() {
        let mut list = List::new();
        list.shows_partly(&["/a"], &["ls"]);
        assert_eq!(list.texts(), ["/a", "! ls"]);
        list.lands("/a");
        list.shows_partly(&["/a"], &["ls"]);
        assert_eq!(list.texts(), ["! ls"], "it was listed as it landed");
    }

    #[test]
    fn a_partial_reading_starts_and_ends_no_wait() {
        let mut list = List::new();
        list.shows(&["/a", "/b"], &[]);
        list.shows_partly(&[], &[]);
        list.wait(3_000);
        list.shows(&[], &[]);
        assert_eq!(list.texts(), ["/a", "/b"], "the wait starts here");
        list.wait(1_000);
        list.shows_partly(&["/b"], &[]);
        list.wait(1_000);
        list.shows(&[], &[]);
        assert_eq!(list.texts(), ["/b"], "only the listed one waits anew");
    }

    #[test]
    fn a_listed_command_shows_once_until_its_record_lands() {
        let mut list = List::new();
        list.shows(&["/prepare-release now"], &[]);
        list.shows(&["/prepare-release now"], &[]);
        assert_eq!(list.texts(), ["/prepare-release now"]);
        list.lands("/prepare-release now");
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn commands_reconcile_by_count() {
        let mut list = List::new();
        list.shows(&["/a", "/b", "/a"], &[]);
        assert_eq!(list.texts(), ["/a", "/b", "/a"]);
        let ids = list.ids();
        list.shows(&["/b", "/a"], &[]);
        list.wait(1_999);
        list.shows(&["/b", "/a"], &[]);
        assert_eq!(list.ids(), ids, "a command may go before its record");
        list.wait(1);
        list.shows(&["/b", "/a"], &[]);
        assert_eq!(list.ids(), ids[1..], "the oldest is the one that left");
    }

    #[test]
    fn a_command_listed_again_starts_its_grace_over() {
        let mut list = List::new();
        list.shows(&["/a"], &[]);
        list.shows(&[], &[]);
        list.wait(1_500);
        list.shows(&["/a"], &[]);
        list.wait(1_500);
        list.shows(&[], &[]);
        assert_eq!(list.texts(), ["/a"]);
    }

    #[test]
    fn a_cut_command_is_the_same_message_by_its_opening() {
        let mut list = List::new();
        list.shows(&["/fix one two …"], &[]);
        list.shows(&["/fix one two three …"], &[]);
        assert_eq!(list.texts(), ["/fix one two …"], "a resize adds no entry");
        list.lands("/fix one\n  two three four");
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn an_idle_box_with_no_queue_drops_every_queued_entry() {
        let mut list = List::new();
        list.sends.add("pending:a", "sent");
        list.added("typed");
        list.added("ls");
        list.shows(&["/a"], &["ls"]);
        list.shows_none(true);
        assert_eq!(list.texts(), ["sent"]);
    }

    #[test]
    fn a_working_box_with_no_queue_drops_them_after_the_grace() {
        let mut list = List::new();
        list.added("typed");
        list.shows_none(false);
        list.wait(1_999);
        list.shows_none(false);
        assert_eq!(list.texts(), ["typed"]);
        list.wait(1);
        list.shows_none(false);
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn a_message_queued_meanwhile_starts_the_grace_over() {
        let mut list = List::new();
        list.added("one");
        list.shows_none(false);
        list.wait(1_500);
        list.added("two");
        list.shows_none(false);
        list.wait(1_500);
        list.shows_none(false);
        assert_eq!(list.texts(), ["one", "two"]);
        list.shows(&[], &[]);
        list.wait(1_500);
        list.shows_none(false);
        assert_eq!(list.texts(), ["one", "two"], "a queue shown between too");
    }

    #[test]
    fn a_delivered_command_still_listed_is_not_added_again() {
        let mut list = List::new();
        list.shows(&["/a", "/b"], &[]);
        list.lands("/a");
        assert_eq!(list.texts(), ["/b"]);
        list.shows(&["/a", "/b"], &[]);
        list.wait(5_000);
        list.shows_under(&["/a", "/b"], &[], &["/a"]);
        assert_eq!(list.texts(), ["/b"], "its row is the delivered one");
        list.shows(&["/b"], &[]);
        list.shows(&["/b", "/a"], &[]);
        assert_eq!(list.texts(), ["/b", "/a"], "gone once, then queued anew");
    }

    #[test]
    fn a_command_right_under_its_own_record_is_the_delivered_one() {
        let mut list = List::new();
        list.shows_under(&["/a"], &[], &["/a"]);
        assert_eq!(list.texts(), NONE);
        list.shows_under(&["/a", "/a"], &[], &["/a"]);
        assert_eq!(list.texts(), ["/a"], "the second one is queued");
        list.shows_under(&["/a", "/a"], &[], &[]);
        assert_eq!(list.texts(), ["/a"], "the first stays the delivered one");
    }

    #[test]
    fn another_last_message_leaves_a_command_queued() {
        let mut list = List::new();
        list.shows_under(&["/a"], &[], &["start the work"]);
        assert_eq!(list.texts(), ["/a"]);
    }

    #[test]
    fn a_delivered_message_after_a_command_hides_no_delivery() {
        let mut list = List::new();
        list.shows_under(&["/a", "/b"], &[], &["/a", "more detail"]);
        assert_eq!(list.texts(), ["/b"]);
    }

    #[test]
    fn a_run_of_delivered_commands_matches_the_first_listed() {
        let mut list = List::new();
        list.shows_under(&["/a", "/a", "/a"], &[], &["/a", "/a"]);
        assert_eq!(list.texts(), ["/a"]);
        let mut list = List::new();
        list.shows_under(&["/b", "/c"], &[], &["/a", "/b"]);
        assert_eq!(list.texts(), ["/c"], "/a is off the screen");
        let mut list = List::new();
        list.shows_under(&["/a", "/c"], &[], &["/a", "/b"]);
        assert_eq!(list.texts(), ["/a", "/c"], "/b would stand between them");
    }

    #[test]
    fn a_remembered_command_of_the_run_takes_no_second_one() {
        let mut list = List::new();
        list.shows(&["/a", "/a"], &[]);
        list.lands("/a");
        list.shows_under(&["/a", "/a"], &[], &["/a"]);
        assert_eq!(list.texts(), ["/a"]);
    }

    #[test]
    fn a_second_copy_stays_once_the_delivered_row_is_gone() {
        let mut list = List::new();
        list.shows(&["/a", "/a"], &[]);
        let ids = list.ids();
        assert_eq!(ids.len(), 2);
        list.lands("/a");
        assert_eq!(list.ids(), ids[1..]);
        list.shows(&["/a", "/a"], &[]);
        assert_eq!(list.ids(), ids[1..]);
        list.shows(&["/a"], &[]);
        assert_eq!(list.ids(), ids[1..]);
        list.wait(2_000);
        list.shows(&["/a"], &[]);
        assert_eq!(list.ids(), ids[1..], "the row left is its own");
        list.lands("/a");
        assert_eq!(list.texts(), NONE);
        list.shows_for_the_grace(&["/a"], &[], &[]);
        assert_eq!(list.texts(), NONE, "the row left is the delivered one's");
    }

    #[test]
    fn a_record_after_its_row_left_takes_the_missing_entry() {
        let mut list = List::new();
        list.shows(&["/a", "/a"], &[]);
        let ids = list.ids();
        list.shows(&["/a"], &[]);
        assert_eq!(list.ids(), ids);
        list.wait(1_000);
        list.lands("/a");
        assert_eq!(list.ids(), ids[1..]);
        list.shows_under(&["/a"], &[], &["/a"]);
        assert_eq!(list.ids(), ids[1..]);
        list.wait(2_000);
        list.shows_under(&["/a"], &[], &["/a"]);
        assert_eq!(list.ids(), ids[1..]);
    }

    #[test]
    fn a_delivered_row_drawn_after_its_record_is_no_new_copy() {
        let mut list = List::new();
        list.shows(&["/a", "/a"], &[]);
        let ids = list.ids();
        list.shows(&["/a"], &[]);
        assert_eq!(list.ids(), ids);
        list.lands("/a");
        assert_eq!(list.ids(), ids[1..]);
        list.shows_under(&["/a", "/a"], &[], &["/a"]);
        assert_eq!(list.ids(), ids[1..], "the frame caught up");
        list.shows_under(&["/a"], &[], &["/a"]);
        assert_eq!(list.ids(), ids[1..]);
        list.wait(2_000);
        list.shows_under(&["/a"], &[], &["/a"]);
        assert_eq!(list.ids(), ids[1..]);
    }

    #[test]
    fn a_copy_queued_after_an_idle_delivery_stays() {
        let mut list = List::new();
        list.lands("/a");
        assert_eq!(list.texts(), NONE);
        list.shows_under(&["/a", "/a"], &[], &["/a"]);
        let ids = list.ids();
        assert_eq!(ids.len(), 1);
        list.shows_under(&["/a"], &[], &["/a"]);
        assert_eq!(list.ids(), ids);
        list.wait(2_000);
        list.shows_under(&["/a"], &[], &["/a"]);
        assert_eq!(list.ids(), ids, "still thinking");
    }

    #[test]
    fn a_third_copy_stays_once_two_delivered_rows_are_gone() {
        let mut list = List::new();
        list.shows(&["/a", "/a", "/a"], &[]);
        let ids = list.ids();
        assert_eq!(ids.len(), 3);
        list.lands("/a");
        list.lands("/a");
        assert_eq!(list.ids(), ids[2..]);
        list.shows(&["/a", "/a", "/a"], &[]);
        assert_eq!(list.ids(), ids[2..]);
        list.shows(&["/a"], &[]);
        assert_eq!(list.ids(), ids[2..]);
        list.wait(2_000);
        list.shows(&["/a"], &[]);
        assert_eq!(list.ids(), ids[2..]);
    }

    #[test]
    fn a_partial_reading_forgets_no_delivered_copy() {
        let mut list = List::new();
        list.shows(&["/a", "/a"], &[]);
        let ids = list.ids();
        list.lands("/a");
        assert_eq!(list.ids(), ids[1..]);
        list.shows_partly(&["/a"], &[]);
        assert_eq!(list.ids(), ids[1..]);
        list.shows(&["/a", "/a"], &[]);
        assert_eq!(list.ids(), ids[1..]);
        list.shows(&["/a"], &[]);
        assert_eq!(list.ids(), ids[1..]);
        list.wait(2_000);
        list.shows(&["/a"], &[]);
        assert_eq!(list.ids(), ids[1..]);
    }

    #[test]
    fn a_second_slow_bang_comes_back_after_the_grace() {
        let mut list = List::new();
        list.shows(&[], &["make", "make"]);
        let ids = list.ids();
        assert_eq!(ids.len(), 2);
        list.shows_for_the_grace(&[], &["make"], &[]);
        assert_eq!(list.ids(), ids[1..], "the first one runs");
        list.bang_lands("make");
        assert_eq!(list.texts(), NONE);
        list.shows(&[], &["make"]);
        assert_eq!(list.texts(), NONE);
        list.wait(2_000);
        list.shows(&[], &["make"]);
        assert_eq!(list.texts(), ["! make"], "a row still listed is another's");
        list.bang_lands("make");
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn a_quick_bang_does_not_come_back() {
        let mut list = List::new();
        list.shows(&[], &["ls"]);
        assert_eq!(list.texts(), ["! ls"]);
        list.bang_lands("ls");
        assert_eq!(list.texts(), NONE);
        list.shows(&[], &["ls"]);
        assert_eq!(list.texts(), NONE, "a late frame");
        list.shows_none(false);
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn a_slow_bang_lands_after_its_entry_went() {
        let mut list = List::new();
        list.shows(&[], &["make"]);
        assert_eq!(list.texts(), ["! make"]);
        list.shows_for_the_grace(&["/b"], &[], &[]);
        assert_eq!(list.texts(), ["/b"], "it runs");
        list.bang_lands("make");
        assert_eq!(list.texts(), ["/b"]);
    }

    #[test]
    fn a_second_copy_stays_among_other_commands() {
        let mut list = List::new();
        list.shows(&["/a", "/a", "/b"], &[]);
        let ids = list.ids();
        assert_eq!(list.texts(), ["/a", "/a", "/b"]);
        list.lands("/a");
        assert_eq!(list.ids(), ids[1..]);
        list.shows(&["/a", "/b"], &[]);
        assert_eq!(list.ids(), ids[1..]);
        list.wait(2_000);
        list.shows(&["/a", "/b"], &[]);
        assert_eq!(list.ids(), ids[1..]);
    }

    #[test]
    fn a_switch_drops_all_and_forgets_what_was_delivered() {
        let mut list = List::new();
        list.sends.add("pending:a", "sent");
        list.added("typed");
        list.shows(&["/a", "/b"], &[]);
        list.lands("/a");
        list.sends.take_unsent();
        let ids = list.ids();
        list.sends.start_over();
        assert_eq!(list.texts(), NONE);
        assert_eq!(list.sends.take_dropped(), ids, "the loaders hear of each");
        list.sends.finish_read(&[], list.now);
        assert_eq!(list.texts(), NONE, "the old conversation's queue is gone");
        list.shows(&["/a"], &[]);
        assert_eq!(list.texts(), ["/a"]);
    }

    #[test]
    fn a_restart_drops_all_and_takes_the_last_reading_again() {
        let mut list = List::new();
        list.added("typed");
        list.shows(&["/a"], &[]);
        list.sends.drop_all();
        assert_eq!(list.texts(), NONE);
        list.sends.finish_read(&[], list.now);
        assert_eq!(list.texts(), ["/a"]);
    }

    #[test]
    fn a_held_command_outlives_the_queue() {
        let mut list = List::new();
        list.hold("/compact", 1);
        let ids = list.ids();
        list.shows_none(true);
        list.wait(5_000);
        list.shows_none(false);
        list.shows(&["/a"], &[]);
        list.wait(5_000);
        list.shows(&["/a"], &[]);
        list.sends.drop_queued();
        assert_eq!(list.ids(), ids, "no reading takes it away");
        list.sends.release_compaction();
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn a_held_command_takes_the_entry_already_told() {
        let mut sent = List::new();
        sent.sends.add("pending:a", "/compact  keep the plan");
        sent.hold("/compact keep …", 1);
        assert_eq!(sent.texts(), ["/compact  keep the plan"]);
        sent.lands("/compact keep the plan");
        assert_eq!(sent.texts(), NONE, "spaces aside, that is its record");

        let mut queued = List::new();
        queued.shows(&["/compact"], &[]);
        let ids = queued.ids();
        queued.hold("/compact", 1);
        assert_eq!(queued.ids(), ids);
        queued.shows_none(true);
        assert_eq!(queued.ids(), ids, "it waits in no queue");
    }

    #[test]
    fn a_held_command_explains_one_row_of_a_listing() {
        let mut list = List::new();
        list.hold("/compact", 1);
        list.shows(&["/compact"], &[]);
        assert_eq!(list.texts(), ["/compact"]);
        list.shows(&["/compact", "/compact"], &[]);
        assert_eq!(list.texts(), ["/compact", "/compact"], "one more waits");
        let ids = list.ids();
        list.lands("/compact");
        assert_eq!(list.ids(), ids[1..], "the one held lands first");
        list.shows(&["/compact", "/compact"], &[]);
        list.shows(&["/compact"], &[]);
        assert_eq!(list.ids(), ids[1..], "the other still waits");
    }

    #[test]
    fn a_second_row_is_not_the_sent_command_that_is_held() {
        let mut list = List::new();
        list.sends.add("pending:a", "/compact");
        list.hold("/compact", 1);
        list.shows(&["/compact", "/compact"], &[]);
        assert_eq!(list.texts(), ["/compact", "/compact"]);
        list.shows_none(true);
        assert_eq!(list.ids(), ["pending:a"], "the one held stays");
    }

    #[test]
    fn a_sent_command_that_is_then_listed_shows_once() {
        let mut list = List::new();
        list.sends.add("pending:a", "/compact");
        list.shows(&["/compact"], &[]);
        list.shows(&["/compact"], &[]);
        assert_eq!(list.ids(), ["pending:a"]);
        list.shows_none(true);
        assert_eq!(list.texts(), NONE, "it now ends with the queue");
    }

    #[test]
    fn a_landed_command_is_not_held_again_for_its_compaction() {
        let mut list = List::new();
        list.hold("/compact", 1);
        list.lands("/compact");
        list.hold("/compact", 1);
        assert_eq!(list.texts(), NONE, "the screen still draws it");
        list.hold("/compact", 2);
        assert_eq!(list.texts(), ["/compact"], "the next one");
    }

    #[test]
    fn two_compactions_hold_an_entry_each_and_land_in_order() {
        let mut list = List::new();
        list.hold("/compact", 1);
        list.hold("/compact", 2);
        let ids = list.ids();
        assert_eq!(ids.len(), 2);
        list.lands("/compact");
        assert_eq!(list.ids(), ids[1..]);
        list.hold("/compact", 2);
        assert_eq!(list.ids(), ids[1..], "it is held already");
        list.lands("/compact");
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn an_ended_agent_drops_its_compactions_only() {
        let mut list = List::new();
        list.sends.add("pending:a", "sent");
        list.sends.add("pending:b", "/compact");
        list.sends.drop_compactions(|text| text == "/compact");
        assert_eq!(list.texts(), ["sent"]);
    }

    #[test]
    fn a_stop_drops_the_queued_entries_only() {
        let mut list = List::new();
        list.sends.add("pending:a", "sent");
        list.added("typed");
        list.shows(&["/a"], &[]);
        list.sends.drop_queued();
        assert_eq!(list.texts(), ["sent"]);
    }

    /// The list after old lines queued `same`, `typed` and `ls`, beside a chat
    /// send of `same`.
    fn caught_up() -> List {
        let mut list = List::new();
        list.sends.add("pending:a", "same");
        for text in ["same", "typed", "ls"] {
            list.added_old(text);
        }
        list
    }

    #[test]
    fn what_an_old_line_queued_is_told_to_nobody() {
        let mut list = with_old("old");
        assert_eq!(list.texts(), NONE);
        assert_eq!(list.sends.len(), 0);
        assert_eq!(list.hidden(), ["old"]);
        assert_eq!(list.sends.take_unsent(), None);
        list.sends.finish_read(&[], list.now);
        assert_eq!(list.hidden(), ["old"], "no frame says it waits");
    }

    #[test]
    fn a_send_and_a_new_record_leave_an_old_one_hidden() {
        let mut list = with_old("same");
        list.sends.add("pending:a", "same");
        list.added("same");
        assert_eq!(list.texts(), ["same"], "the record is the send's");
        assert_eq!(list.hidden(), ["same"]);
        list.added("same");
        assert_eq!(list.texts(), ["same", "same"]);
        assert_eq!(list.hidden(), ["same"]);
    }

    #[test]
    fn a_removed_record_takes_an_old_one_last() {
        let mut list = with_old("same");
        list.added("same");
        list.sends.take_unsent();
        let shown = list.ids().remove(1);
        list.removed("same");
        assert_eq!(list.sends.take_unsent(), Some((Vec::new(), vec![shown])));
        assert_eq!(list.hidden(), ["same"]);
        list.removed("same");
        assert_gone_untold(&mut list);
    }

    #[test]
    fn up_drops_an_old_one() {
        let mut list = with_old("old");
        list.sends.take_change(&QueueChange::Pulled, LineAge::New);
        assert_gone_untold(&mut list);
    }

    #[test]
    fn a_landing_message_takes_an_old_one_last() {
        let mut list = with_old("same");
        list.sends.add("pending:a", "same");
        let mut change = message("same");
        list.sends.clear_landed(&mut change, None);
        assert_eq!(change.removed, ["pending:a"], "the send lands first");
        assert_eq!(list.hidden(), ["same"]);
        let mut change = message("same");
        list.sends.clear_landed(&mut change, None);
        assert_eq!(change.removed, NONE);
        assert_gone_untold(&mut list);
    }

    #[test]
    fn a_landing_bang_takes_an_old_one_last() {
        let mut list = with_old("ls");
        list.added("ls");
        list.sends.take_unsent();
        list.sends.clear_landed(&mut system("! ls"), None);
        assert_eq!(list.texts(), NONE);
        assert_eq!(list.hidden(), ["ls"]);
        list.sends.clear_landed(&mut system("! ls"), None);
        assert_gone_untold(&mut list);
    }

    #[test]
    fn a_listed_old_message_shows() {
        for partial in [false, true] {
            let mut list = with_old("[Image #1] fix one two three");
            list.lists(&["[Image #2]fix one two …"], partial);
            assert_eq!(list.texts(), ["[Image #1] fix one two three"]);
            assert_eq!(list.hidden(), NONE);
            let (entries, removed) = list.sends.take_unsent().expect("an entry to send");
            assert_eq!(entries, list.sends.entries());
            assert_eq!(removed, NONE);
            list.lists(&[], false);
            list.wait(5_000);
            list.lists(&[], false);
            assert_eq!(list.texts().len(), 1, "only its record ends it now");
        }
    }

    #[test]
    fn a_listed_old_bang_shows() {
        let mut list = with_old("ls");
        list.shows(&[], &["ls"]);
        assert_eq!(list.texts(), ["! ls"]);
        assert_eq!(list.ids().len(), 1);
        assert!(list.sends.take_unsent().is_some());
    }

    #[test]
    fn an_old_message_not_listed_goes_after_the_grace() {
        let mut list = with_old("old");
        list.lists(&["another"], false);
        list.wait(1_999);
        list.lists(&["another"], false);
        assert_eq!(list.hidden(), ["old"]);
        list.wait(1);
        list.lists(&["another"], false);
        assert_gone_untold(&mut list);
    }

    #[test]
    fn a_partial_listing_without_it_keeps_an_old_message_hidden() {
        let mut list = with_old("old");
        list.lists(&[], true);
        list.wait(5_000);
        list.lists(&[], true);
        assert_eq!(list.texts(), NONE);
        assert_eq!(list.hidden(), ["old"]);
        list.lists(&[], false);
        assert_eq!(list.hidden(), ["old"], "its wait starts here");
    }

    #[test]
    fn a_listed_message_is_a_shown_entry_before_an_old_one() {
        let mut list = with_old("same");
        list.added("same");
        list.lists(&["same"], false);
        assert_eq!(list.texts(), ["same"]);
        assert_eq!(list.hidden(), ["same"]);
        list.lists(&["same", "same"], false);
        assert_eq!(list.texts(), ["same", "same"]);
    }

    #[test]
    fn a_screen_with_no_queue_drops_an_old_message() {
        let mut list = with_old("old");
        list.shows_none(true);
        assert_gone_untold(&mut list);
        let mut list = with_old("old");
        list.shows_none(false);
        list.wait(1_500);
        list.added("new");
        list.shows_none(false);
        list.wait(1_999);
        list.shows_none(false);
        assert_eq!(list.hidden(), ["old"], "the new record starts it over");
        list.wait(1);
        list.shows_none(false);
        assert_eq!(list.hidden(), NONE);
        assert_eq!(list.texts(), NONE);
    }

    #[test]
    fn a_switch_a_restart_and_a_stop_drop_an_old_message() {
        let ends: [fn(&mut PendingSends); 3] = [
            PendingSends::start_over,
            PendingSends::drop_all,
            PendingSends::drop_queued,
        ];
        for end in ends {
            let mut list = with_old("old");
            end(&mut list.sends);
            assert_gone_untold(&mut list);
        }
    }

    #[test]
    fn a_listed_old_message_that_was_sent_is_the_send() {
        let mut list = with_old("same");
        list.sends.add("pending:a", "same");
        list.lists(&["same"], false);
        assert_eq!(list.ids(), ["pending:a"], "one message, one entry");
        assert_eq!(list.sends.take_unsent(), None, "nothing new to send");
        list.lists(&["same"], false);
        assert_eq!(list.ids(), ["pending:a"]);
        list.lands("same");
        assert_eq!(list.ids(), NONE);
    }

    #[test]
    fn old_lines_touch_only_what_old_lines_queued() {
        let mut list = caught_up();
        assert_eq!(list.texts(), ["same"], "the send alone shows");
        assert_eq!(list.hidden(), ["same", "typed", "ls"]);
        list.sends.clear_landed_old(&message("same"));
        assert_eq!(list.ids()[0], "pending:a", "never the send");
        assert_eq!(list.hidden(), ["typed", "ls"]);
        list.sends.clear_landed_old(&message("same"));
        assert_eq!(list.texts(), ["same"]);
        list.sends.clear_landed_old(&system("! ls"));
        assert_eq!(list.hidden(), ["typed"]);
        list.sends.take_change(&QueueChange::Pulled, LineAge::Old);
        assert_eq!(list.hidden(), NONE);
        assert_eq!(list.texts(), ["same"]);
        list.sends
            .take_change(&QueueChange::Removed("same".to_owned()), LineAge::Old);
        assert_eq!(list.texts(), ["same"]);
    }

    #[test]
    fn messages_queued_in_an_earlier_run_never_show() {
        let mut list = caught_up();
        list.sends.hold_reading(QueueReading::default(), false);
        assert_eq!(list.hidden().len(), 3, "held until the read ends");
        list.sends.finish_read(&[], list.now);
        assert_eq!(list.texts(), ["same"]);
        assert_eq!(list.hidden().len(), 3, "a working box gives them the grace");
        list.wait(2_000);
        list.shows_none(false);
        assert_eq!(list.hidden(), NONE);
        assert_eq!(list.texts(), ["same"]);
        let mut list = caught_up();
        list.sends.hold_reading(QueueReading::default(), true);
        list.sends.finish_read(&[], list.now);
        assert_eq!(list.hidden(), NONE, "an idle box drops them at once");
    }

    #[test]
    fn messages_still_queued_at_the_reads_end_stay() {
        let mut list = caught_up();
        let reading = listing(&["same", "typed", "! ls", "/a"]);
        list.sends.hold_reading(reading, false);
        list.sends.finish_read(&[], list.now);
        assert_eq!(
            list.texts(),
            ["same", "typed", "! ls", "/a"],
            "the send and its queue record are one message"
        );
        assert_eq!(list.ids()[0], "pending:a");
    }

    #[test]
    fn a_command_delivered_before_the_load_is_not_queued() {
        let mut list = List::new();
        list.sends.hold_reading(queue(&["/a", "/b"], &[]), false);
        list.sends.finish_read(&["/a"], list.now);
        assert_eq!(list.texts(), ["/b"]);
    }

    /// What a reading leaves shown, and what the next append then carries.
    #[derive(Debug, PartialEq, Eq)]
    struct Told {
        shown: Vec<String>,
        sent: Vec<String>,
        removed: Vec<String>,
    }

    /// Read a queue of `rows` into `list`, its top cut off when `partial`.
    fn read_rows(list: &mut List, rows: &[&str], partial: bool) -> Told {
        let reading = QueueReading {
            partial,
            ..listing(rows)
        };
        list.sends.take_reading(reading, false, &[], list.now);
        let (entries, removed) = list.sends.take_unsent().unwrap_or_default();
        let text = |entry| match entry {
            ChatEntry::User { text, .. } => Some(text),
            _ => None,
        };
        Told {
            shown: list.texts(),
            sent: entries.into_iter().filter_map(text).collect(),
            removed,
        }
    }

    /// The id of the oldest entry of `list` whose text is `text`.
    fn id_of(list: &List, text: &str) -> String {
        let held = list.sends.entries.iter().find(|held| held.text == text);
        held.expect("an entry of the text").id.clone()
    }

    fn told(shown: &[&str], sent: &[&str], removed: &[String]) -> Told {
        let owned = |texts: &[&str]| texts.iter().map(|&text| text.to_owned()).collect();
        Told {
            shown: owned(shown),
            sent: owned(sent),
            removed: removed.to_vec(),
        }
    }

    /// A list where old lines queued each of `old`.
    fn with_olds(old: &[&str]) -> List {
        let mut list = List::new();
        for text in old {
            list.added_old(text);
        }
        list
    }

    /// A list whose loaders were sent each of `queued`.
    fn with_sent(queued: &[&str]) -> List {
        let mut list = List::new();
        for text in queued {
            list.added(text);
        }
        list.sends.take_unsent();
        list
    }

    #[test]
    fn commands_and_messages_show_in_the_listings_order() {
        let mut list = with_olds(&["m1", "m2"]);
        let rows = ["/a", "m1", "! c", "m2"];
        assert_eq!(read_rows(&mut list, &rows, false), told(&rows, &rows, &[]));
    }

    #[test]
    fn an_old_message_turned_shell_command_takes_its_listed_place() {
        let mut list = with_olds(&["m1", "ls"]);
        let rows = ["m1", "/a", "! ls"];
        assert_eq!(read_rows(&mut list, &rows, false), told(&rows, &rows, &[]));
    }

    #[test]
    fn a_new_command_goes_above_a_shown_message() {
        let mut list = with_sent(&["m1"]);
        let moved = id_of(&list, "m1");
        let rows = ["/a", "m1"];
        assert_eq!(
            read_rows(&mut list, &rows, false),
            told(&rows, &rows, &[moved])
        );
    }

    #[test]
    fn newly_shown_entries_follow_a_send_that_is_not_queued() {
        let mut list = with_olds(&["m1"]);
        list.sends.add("pending:s", "s");
        let read = read_rows(&mut list, &["/a", "m1"], false);
        assert_eq!(read, told(&["s", "/a", "m1"], &["/a", "m1"], &[]));
    }

    #[test]
    fn a_command_listed_twice_shows_at_both_places() {
        let mut list = List::new();
        let rows = ["/a", "/b", "/a"];
        assert_eq!(read_rows(&mut list, &rows, false), told(&rows, &rows, &[]));
    }

    #[test]
    fn newly_shown_entries_follow_a_shown_command() {
        let mut list = with_olds(&["m1"]);
        list.shows(&["/a"], &[]);
        list.sends.take_unsent();
        let rows = ["/a", "m1", "/b"];
        let read = read_rows(&mut list, &rows, false);
        assert_eq!(read, told(&rows, &["m1", "/b"], &[]));
    }

    #[test]
    fn a_second_copy_of_a_shown_command_goes_to_the_bottom_row() {
        let mut list = with_olds(&["m1"]);
        list.shows(&["/a"], &[]);
        list.sends.take_unsent();
        let rows = ["/a", "m1", "/a"];
        let read = read_rows(&mut list, &rows, false);
        assert_eq!(read, told(&rows, &["m1", "/a"], &[]));
    }

    #[test]
    fn a_message_queued_twice_shows_on_both_sides_of_a_command() {
        let mut list = with_olds(&["m1", "m1"]);
        let rows = ["m1", "/a", "m1"];
        assert_eq!(read_rows(&mut list, &rows, false), told(&rows, &rows, &[]));
    }

    #[test]
    fn a_delivered_row_takes_no_entry_from_one_below() {
        let mut list = with_olds(&["continue"]);
        let read = read_rows(&mut list, &["continue", "/a", "continue"], false);
        let shown = ["/a", "continue"];
        assert_eq!(read, told(&shown, &shown, &[]));
    }

    #[test]
    fn a_message_the_listing_lacks_stays_hidden_under_the_ordered_ones() {
        let mut list = with_olds(&["m1", "m2"]);
        let rows = ["/a", "m2"];
        assert_eq!(read_rows(&mut list, &rows, false), told(&rows, &rows, &[]));
        assert_eq!(list.hidden(), ["m1"]);
    }

    #[test]
    fn a_whole_listing_reorders_what_a_partial_one_showed() {
        let mut list = with_olds(&["m1", "m2", "m3"]);
        let read = read_rows(&mut list, &["m3"], true);
        assert_eq!(read, told(&["m3"], &["m3"], &[]));
        let moved = id_of(&list, "m3");
        let rows = ["m1", "m2", "m3"];
        assert_eq!(
            read_rows(&mut list, &rows, false),
            told(&rows, &rows, &[moved])
        );
    }

    #[test]
    fn a_listing_in_the_shown_order_sends_nothing() {
        let mut list = with_sent(&["m1", "m2"]);
        let rows = ["m1", "m2"];
        for _ in 0..2 {
            assert_eq!(read_rows(&mut list, &rows, false), told(&rows, &[], &[]));
        }
    }

    #[test]
    fn a_command_between_shown_messages_moves_the_one_below_it() {
        let mut list = with_sent(&["m1", "m2"]);
        let moved = id_of(&list, "m2");
        let rows = ["m1", "/a", "m2"];
        let read = read_rows(&mut list, &rows, false);
        assert_eq!(read, told(&rows, &["/a", "m2"], &[moved]));
        assert_eq!(read_rows(&mut list, &rows, false), told(&rows, &[], &[]));
    }

    #[test]
    fn a_send_not_yet_queued_takes_no_row_of_an_older_message() {
        let mut list = with_sent(&["continue", "m2"]);
        list.sends.add("pending:s", "continue");
        let shown = ["continue", "m2", "continue"];
        let read = read_rows(&mut list, &["continue", "m2"], false);
        assert_eq!(read, told(&shown, &[], &[]));
    }

    #[test]
    fn a_send_not_yet_queued_takes_no_delivered_row_of_its_text() {
        let mut list = with_sent(&["m1"]);
        list.sends.add("pending:s", "continue");
        let read = read_rows(&mut list, &["continue", "m1"], false);
        assert_eq!(read, told(&["m1", "continue"], &[], &[]));
    }

    #[test]
    fn a_send_once_queued_is_listed_below_an_older_message_of_its_text() {
        let mut list = with_sent(&["continue", "m2"]);
        list.sends.add("pending:s", "continue");
        list.added("continue");
        let rows = ["continue", "m2", "continue"];
        assert_eq!(read_rows(&mut list, &rows, false), told(&rows, &[], &[]));
    }

    #[test]
    fn a_send_not_yet_queued_keeps_its_place_while_a_message_moves() {
        let mut list = List::new();
        list.sends.add("pending:s", "s1");
        list.added("m1");
        list.sends.take_unsent();
        let moved = id_of(&list, "m1");
        let read = read_rows(&mut list, &["/a", "m1"], false);
        assert_eq!(read, told(&["s1", "/a", "m1"], &["/a", "m1"], &[moved]));
    }

    #[test]
    fn a_partial_listing_orders_what_it_shows() {
        let mut list = with_olds(&["m1"]);
        let rows = ["/a", "m1"];
        assert_eq!(read_rows(&mut list, &rows, true), told(&rows, &rows, &[]));
    }

    /// Whether a pending send of `pending` is settled by a prompt Claude
    /// recorded as `landed`.
    fn settles(pending: &str, landed: &str) -> bool {
        let mut chat = ChatState::starting_with(None, false);
        let mut change = apply(&mut chat, &prompt("u-1", 1, None, landed));
        let mut sends = PendingSends::default();
        sends.add("pending:1", pending);
        sends.clear_landed(&mut change, None);
        change.removed.iter().any(|id| id == "pending:1")
    }

    #[test]
    fn a_pasted_image_path_settles_against_its_image_message() {
        assert!(settles(
            r"X:\work\.tmp\rt-uploads\20261122-photo-1.jpg ",
            "[Image #1]"
        ));
    }

    #[test]
    fn a_path_inside_a_prompt_settles_against_its_image_message() {
        assert!(settles(
            r"look at X:\work\.tmp\rt-uploads\a.png now",
            "look at [Image #1] now"
        ));
    }

    #[test]
    fn a_unix_upload_path_settles_too() {
        assert!(settles(
            "/Users/me/work/.tmp/rt-uploads/b.jpg",
            "[Image #2]"
        ));
    }

    #[test]
    fn two_pasted_images_settle_against_one_message() {
        let pending = r"X:\work\.tmp\rt-uploads\a.png X:\work\.tmp\rt-uploads\b.jpg";
        assert!(settles(pending, "[Image #1] [Image #2]"));
    }

    #[test]
    fn images_then_text_settle_when_the_agent_drops_the_gap() {
        let pending =
            "X:\\w\\.tmp\\rt-uploads\\a.jpg X:\\w\\.tmp\\rt-uploads\\b.jpg\n\n\"Can't read \"";
        assert!(settles(pending, "[Image #1] [Image #2]\"Can't read \""));
        assert!(settles(
            r"X:\w\.tmp\rt-uploads\a.jpg look",
            "[Image #1]look"
        ));
    }

    #[test]
    fn text_beside_an_image_still_has_to_match() {
        assert!(!settles(
            r"X:\w\.tmp\rt-uploads\a.jpg look",
            "[Image #1]looked"
        ));
    }

    #[test]
    fn an_image_message_does_not_settle_plain_text() {
        assert!(!settles("hello", "[Image #1]"));
    }

    #[test]
    fn a_path_outside_rt_uploads_is_compared_as_text() {
        assert!(!settles(r"X:\work\notes\a.png", "[Image #1]"));
    }
}
