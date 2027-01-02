//! A session's chat as the connections that loaded it (its loaders) see it:
//! the entries read off the agent's transcript, the answers still arriving as
//! live lines, and the composer and dialog read off the screen. A loader
//! loads the chat, the summary (the chat's stretch lines,
//! [`crate::summary_lines`]), or both, and hears only of what it loaded.
//!
//! A session is mirrored while at least one connection has its chat or
//! summary loaded: its transcript is tailed from the start, its live lines
//! are followed, and its status watcher hands over each screen it reads
//! ([`ChatTap`]). The last unload, the last loader's connection ending, or
//! the session's removal drops the mirror; a session that ended stays
//! mirrored, read-only.
//!
//! A session's live lines are kept ([`crate::live_lines`]) from the moment
//! its owner types a prompt, mirrored or not. A mirror seeds its chat from
//! them when it is made, switches conversation, restarts its read or lags,
//! under the lock its follower merges under and after the follower
//! subscribed, so a reply hooked before any load shows live until its answer
//! lands. A kept line carries its place in its prompt's turn, which pairs it
//! with the turn's transcript answer of that place; one whose answer already
//! landed is not shown, and merging a line again changes nothing.
//!
//! One lock orders everything a loader is sent. A loader is registered and
//! sent its `Chat` or `Summary` reply under it, and every append, live merge,
//! screen change and conversation switch is applied and sent under it, so a
//! reply holds exactly what was applied before it and each later message is
//! new to the loader. The lock is taken inside a screen's grid lock, never
//! the reverse, and is never held across an await.

use std::any::Any;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};
use std::time::Duration;

use agent_api::{
    ActivityRow, AgentPlugin, CompactionRow, LiveLine, QueueReading, ScreenWork,
    TranscriptLineFacts,
};
use chrono::{DateTime, TimeDelta, Utc};
use protocol::{
    AgentId, ChatEntry, ChatPrompt, ChatPromptKind, ChatScreen, ComposerState, DaemonMessage,
    PendingInput, PendingQuestion, SessionStatus, StretchLine, SummarySource, ToolKind,
};
use regex::Regex;
use sha2::{Digest as _, Sha256};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::time::Instant;
use tracing::{debug, warn};

use crate::activity_hold::ActivityHold;
use crate::background_work::BackgroundWork;
use crate::chat_pending::{self, CompactionStart, LineAge, PendingSends};
use crate::chat_work::{ScreenSays, chat_work};
use crate::live_lines::{LiveLines, PlacedLine};
use crate::screen::{Screen, SharedScreen, dialogs};
use crate::session::{SessionEvent, SessionRecord, SessionRegistry};
use crate::summarizer::prompt::Trigger;
use crate::summarizer::service::{Outcome, Request, Summarizer};
use crate::summary_lines::{self, TimedEntry};
use crate::sync::lock;
use crate::transcript_tail::{self, TailEvent, TailHandle};

/// The most entries a `Chat` message carries: the newest ones, with its
/// `hidden` counting the older ones left out.
pub const CHAT_REPLY_CAP: usize = 500;

/// How long the open stretch's text must stay the same before the
/// summarizer is asked for its line.
const OPEN_QUIET: Duration = Duration::from_secs(30);

/// How many of the closed stretches, newest first, a whole summary sent at
/// the end of a read asks the summarizer for; older ones keep their
/// template.
const FIRST_READ_LIMIT: usize = 20;

/// How long after its words last showed a compaction is still taken to run
/// while the spinner says something else, as it does in a compaction's last
/// seconds.
const COMPACTING_WORDS_GAP: TimeDelta = TimeDelta::seconds(10);

/// How much older than a compaction's start its ending record may be: the
/// start is worked out from a count of whole seconds.
const COMPACTING_COUNT_SLACK: TimeDelta = TimeDelta::seconds(2);

/// Whether a record written at `written_at` may tell of the compaction that
/// began at `since`: an older one is one a forked conversation copied. One
/// with no time is of the compaction running.
pub(crate) fn is_of_compaction(written_at: Option<DateTime<Utc>>, since: DateTime<Utc>) -> bool {
    written_at.is_none_or(|at| at >= since - COMPACTING_COUNT_SLACK)
}

/// The shortest gap between two sends of the live answers still growing.
const LIVE_FLUSH_GAP: Duration = Duration::from_millis(100);

/// The row a chat starts with after the session moved to a new conversation.
const CLEARED_TEXT: &str = "Conversation cleared";

/// The next prompt id to mint, unique within the daemon's run.
static NEXT_PROMPT: AtomicU64 = AtomicU64::new(1);

/// The next epoch a chat switch starts, unique within the daemon's run, so
/// no two tails ever carry the same one.
static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

/// The next number of a compaction, or of a wait for one's record, unique
/// within the daemon's run.
static NEXT_COMPACTION: AtomicU64 = AtomicU64::new(1);

type Outbox = mpsc::UnboundedSender<DaemonMessage>;

/// Every session's chat mirror. Cheap to clone; clones share one mirror.
#[derive(Clone)]
pub struct ChatMirror {
    inner: Arc<Inner>,
}

struct Inner {
    /// Held from before a session's record is read to after what it said is
    /// applied, so reads are applied in the order they were made. The outermost
    /// lock: it is taken before the record's, the screen's and [`Self::sessions`],
    /// so nothing that holds one of those may take it, and nothing that holds
    /// it awaits.
    reads: Mutex<()>,
    /// The mirrored sessions, by session id: the one lock that orders every
    /// send to a loader.
    sessions: Mutex<HashMap<String, SessionMirror>>,
    registry: Arc<SessionRegistry>,
    live_lines: LiveLines,
    /// The count of connected clients a tail parks on while it is zero.
    client_count: Arc<watch::Sender<usize>>,
    /// Whether the task following the registry's conversation ids and
    /// removals has started.
    following: AtomicBool,
    /// What writes the summary loaders' lines once set; until then they get
    /// the template lines only.
    summarizer: Mutex<Option<Arc<Summarizer>>>,
    /// How many live-line followers are running.
    #[cfg(test)]
    live_tasks: Arc<std::sync::atomic::AtomicUsize>,
    /// How many summary requests are queued or running.
    #[cfg(test)]
    summary_jobs: Arc<std::sync::atomic::AtomicUsize>,
    /// Run once by the next load, between its read of the record and its
    /// locks.
    #[cfg(test)]
    load_gap: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Run once by the next read of a record that finds another one being
    /// applied, before it waits for that one.
    #[cfg(test)]
    read_wait: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// Counts one running live-line follower until it is dropped.
#[cfg(test)]
struct Running(Arc<std::sync::atomic::AtomicUsize>);

#[cfg(test)]
impl Running {
    fn enter(count: &Arc<std::sync::atomic::AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(count))
    }
}

#[cfg(test)]
impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What a connection loads of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoadKind {
    Chat,
    Summary,
}

/// Why a session's chat cannot be loaded, as the `Error` that answers it.
#[derive(Debug)]
pub struct LoadError {
    pub message: String,
    pub code: &'static str,
}

/// The conversation a session's chat reads: the record's own id and, when
/// the agent keeps one for it, the transcript file the chat tails. That file
/// is the id's own, or, while the id's own does not exist yet, the existing
/// transcript of a conversation the id forked from, and `on_fallback` says so.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Conversation {
    id: String,
    path: Option<PathBuf>,
    on_fallback: bool,
}

/// A compaction the screen showed running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Compacting {
    /// When it began: see [`SessionMirror::note_compaction`].
    since: DateTime<Utc>,
    /// When the row last said the conversation is being compacted.
    words_seen_at: DateTime<Utc>,
}

/// The last compaction the screen showed, kept past its end for as long as its
/// late frames or its record may still come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CompactionRun {
    number: u64,
    /// The highest count of seconds its row has shown since it last fell.
    seconds: Option<u64>,
    /// Whether the count fell while the compaction was held as running: the
    /// next one may have started before the first one's end was read.
    fell: bool,
}

impl CompactionRun {
    fn new(seconds: Option<u64>) -> Self {
        Self {
            number: NEXT_COMPACTION.fetch_add(1, Ordering::Relaxed),
            seconds,
            fell: false,
        }
    }

    /// The compaction a row that counts `seconds` is of, after `last`. A
    /// row's count only rises while one compaction runs, so once `last` is no
    /// longer `running` a lower count is the next one's, and any other a late
    /// frame of the same one.
    fn after(last: Option<Self>, seconds: Option<u64>, running: bool) -> Self {
        let Some(last) = last else {
            return Self::new(seconds);
        };
        let fell = matches!((seconds, last.seconds), (Some(now), Some(before)) if now < before);
        if fell && !running {
            return Self::new(seconds);
        }
        Self {
            seconds: seconds.or(last.seconds),
            fell: last.fell || fell,
            ..last
        }
    }
}

/// The time `seconds` before `now`, or `now` when no time is that early.
fn seconds_before(now: DateTime<Utc>, seconds: u64) -> DateTime<Utc> {
    i64::try_from(seconds)
        .ok()
        .and_then(TimeDelta::try_seconds)
        .and_then(|age| now.checked_sub_signed(age))
        .unwrap_or(now)
}

impl ChatMirror {
    /// A mirror of `registry`'s sessions, merging the lines of `live_lines`;
    /// its tails park while `client_count` is zero.
    pub fn new(
        registry: Arc<SessionRegistry>,
        live_lines: LiveLines,
        client_count: Arc<watch::Sender<usize>>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                reads: Mutex::new(()),
                sessions: Mutex::new(HashMap::new()),
                registry,
                live_lines,
                client_count,
                following: AtomicBool::new(false),
                summarizer: Mutex::new(None),
                #[cfg(test)]
                live_tasks: Arc::default(),
                #[cfg(test)]
                summary_jobs: Arc::default(),
                #[cfg(test)]
                load_gap: Mutex::new(None),
                #[cfg(test)]
                read_wait: Mutex::new(None),
            }),
        }
    }

    fn upgrade(weak: &Weak<Inner>) -> Option<Self> {
        weak.upgrade().map(|inner| Self { inner })
    }

    /// Have `summarizer` write the summary loaders' lines: each session
    /// mirrored from the next summary load on asks it for its stretches'
    /// lines.
    pub fn set_summarizer(&self, summarizer: Arc<Summarizer>) {
        *lock(&self.inner.summarizer) = Some(summarizer);
    }

    /// The hand-off for `session_id`'s status watcher, whose screen `agent`'s
    /// plugin reads.
    #[must_use]
    pub fn tap(&self, session_id: &str, agent: &AgentId) -> ChatTap {
        ChatTap {
            mirror: self.clone(),
            session_id: session_id.to_owned(),
            agent: agent.clone(),
        }
    }

    /// A guard that unloads every chat `connection` loaded when it drops.
    #[must_use]
    pub fn guard(&self, connection: u64) -> ChatLoadGuard {
        ChatLoadGuard {
            mirror: self.clone(),
            connection,
        }
    }

    /// Make `connection`, whose messages go to `out_tx`, a loader of
    /// `session_id`'s chat and send it the chat as it stands, carrying
    /// `request_id`. A session already mirrored keeps its tail; a new one
    /// starts reading its transcript from the start, so its first reply is
    /// sent before that read and the read's end sends every chat loader the
    /// whole chat as one unsolicited `Chat`.
    ///
    /// # Errors
    ///
    /// The session is unknown, or its agent has no registered plugin; nothing
    /// is registered then.
    pub fn load(
        &self,
        session_id: &str,
        request_id: Option<String>,
        connection: u64,
        out_tx: &Outbox,
    ) -> Result<(), LoadError> {
        self.load_as(LoadKind::Chat, session_id, request_id, connection, out_tx)
    }

    /// Make `connection`, whose messages go to `out_tx`, a summary loader of
    /// `session_id` and send it every stretch line as it stands, carrying
    /// `request_id`, the way [`Self::load`] does the chat; the first read's
    /// end sends every summary loader the lines as one unsolicited `Summary`.
    ///
    /// # Errors
    ///
    /// The session is unknown, or its agent has no registered plugin; nothing
    /// is registered then.
    pub fn load_summary(
        &self,
        session_id: &str,
        request_id: Option<String>,
        connection: u64,
        out_tx: &Outbox,
    ) -> Result<(), LoadError> {
        self.load_as(
            LoadKind::Summary,
            session_id,
            request_id,
            connection,
            out_tx,
        )
    }

    fn load_as(
        &self,
        kind: LoadKind,
        session_id: &str,
        request_id: Option<String>,
        connection: u64,
        out_tx: &Outbox,
    ) -> Result<(), LoadError> {
        self.follow_registry();
        let reads = self.lock_reads();
        let found = Found::read(&self.inner.registry, session_id).ok_or_else(|| LoadError {
            message: format!("unknown session: {session_id}"),
            code: protocol::error_codes::NOT_FOUND,
        })?;
        let plugin = agent_registry::plugin(&found.agent).ok_or_else(|| LoadError {
            message: format!("chat is not offered for agent `{}`", found.agent.0),
            code: protocol::error_codes::UNSUPPORTED_MESSAGE,
        })?;
        let conversation = found.conversation(plugin);
        #[cfg(test)]
        self.run_load_gap();
        // The grid before the mirror, the tap's order: no check of this
        // screen lands between the reading below and the reply.
        let grid = found.screen.as_ref().map(|screen| lock(screen));
        {
            let mut sessions = lock(&self.inner.sessions);
            let mirror = self.mirror_on(
                &mut sessions,
                session_id,
                plugin,
                conversation,
                &found.earlier,
            );
            mirror.take_hook(session_id, found.plan.clone(), found.questions.clone());
            mirror.take_stopped(session_id, found.stopped);
            if let Some(screen) = grid.as_deref() {
                let wait = mirror.take_first_screen(session_id, &found.agent, screen, Utc::now());
                self.start_record_wait(session_id, wait);
            }
            mirror.work.clone_from(&found.work);
            mirror.update_work(session_id);
            if kind == LoadKind::Summary {
                self.start_writer(session_id, &mut mirror.writer);
            }
            let reply = mirror.register(kind, session_id, request_id, connection, out_tx);
            // A closed outbox is a connection already ending; its guard
            // unloads. The strip follows the reply, to this loader only.
            let _ = out_tx.send(reply);
            let _ = out_tx.send(mirror.work_shown.clone());
            if let Some(model) = mirror.model_on_load(kind, session_id) {
                let _ = out_tx.send(model);
            }
        }
        drop(grid);
        drop(reads);
        // The record was read before the lock: a conversation change or a
        // removal handled since found no mirror to act on.
        self.refresh(session_id);
        Ok(())
    }

    /// `session_id`'s mirror in `sessions`, made when there is none (its
    /// follower subscribing first), on `conversation`, whose id forked from
    /// `earlier`: a mirror on another conversation takes it
    /// ([`Self::take_conversation`]), and a new one that needs no switch seeds
    /// its kept live lines.
    fn mirror_on<'a>(
        &self,
        sessions: &'a mut HashMap<String, SessionMirror>,
        session_id: &str,
        plugin: &'static dyn AgentPlugin,
        conversation: Option<Conversation>,
        earlier: &[String],
    ) -> &'a mut SessionMirror {
        let (mirror, created) = match sessions.entry(session_id.to_owned()) {
            Entry::Occupied(held) => (held.into_mut(), false),
            Entry::Vacant(slot) => {
                let live_task = self.start_live(session_id);
                (
                    slot.insert(SessionMirror::new(session_id, plugin, live_task)),
                    true,
                )
            }
        };
        if !self.take_conversation(session_id, mirror, conversation, earlier) && created {
            self.seed_live(session_id, mirror);
        }
        mirror
    }

    /// Put `session_id`'s `mirror` on `conversation`, whose id forked from
    /// `earlier`: a new id on the transcript file the chat already tails is
    /// taken in place, and any other change switches. Returns whether it
    /// switched. The caller read `conversation` under [`Inner::reads`], so it
    /// is never older than the one held.
    fn take_conversation(
        &self,
        session_id: &str,
        mirror: &mut SessionMirror,
        conversation: Option<Conversation>,
        earlier: &[String],
    ) -> bool {
        if mirror.conversation == conversation {
            return false;
        }
        if let (Some(held), Some(next)) = (mirror.conversation.as_mut(), conversation.as_ref())
            && held.path.is_some()
            && held.path == next.path
        {
            held.clone_from(next);
            return false;
        }
        let forked = mirror
            .conversation
            .as_ref()
            .is_some_and(|held| earlier.contains(&held.id));
        self.switch(session_id, mirror, conversation, forked);
        true
    }

    /// Show `text`, which a chat send is about to submit in `session_id`'s
    /// terminal, as a pending user entry after the chat's entries until the
    /// transcript's record of it arrives, and send it to the chat loaders.
    /// Returns its id; `None`, adding nothing, when no connection has the
    /// chat loaded.
    #[must_use]
    pub fn note_sent(&self, session_id: &str, text: &str) -> Option<String> {
        let mut sessions = lock(&self.inner.sessions);
        let mirror = sessions.get_mut(session_id)?;
        if !mirror.loaders.values().any(|loader| loader.chat) {
            return None;
        }
        if mirror.compaction_is_over() && mirror.plugin.is_compaction_command(text) {
            mirror.compaction_run = None;
        }
        let id = chat_pending::next_id();
        let entry = mirror.pending.add(&id, text);
        let removed = mirror.pending.take_dropped();
        mirror.tell(&DaemonMessage::ChatAppend {
            session_id: session_id.to_owned(),
            entries: vec![entry],
            removed,
        });
        Some(id)
    }

    /// The id and identity ([`dialogs::prompt_identity`]) of the prompt
    /// `session_id`'s chat shows; `None` when no prompt is up, or when no
    /// connection loads the chat, so no prompt has an id.
    #[must_use]
    pub fn current_prompt(&self, session_id: &str) -> Option<(String, u64)> {
        let sessions = lock(&self.inner.sessions);
        let screen = &sessions.get(session_id)?.screen;
        screen
            .identity
            .map(|identity| (screen.prompt_id.clone(), identity))
    }

    /// Record that the chat answered Rewind's Restore for `session_id`, going
    /// back to before `message` was sent: once the transcript records the
    /// rewind, the chat drops the turns after that one. Nothing when the
    /// session has no mirror.
    pub(crate) fn note_restore(&self, session_id: &str, message: &str, age: Option<RestoreAge>) {
        let mut sessions = lock(&self.inner.sessions);
        if let Some(mirror) = sessions.get_mut(session_id) {
            mirror.pending_rewind.note(message.to_owned(), age);
        }
    }

    /// `connection` no longer loads `session_id`'s chat; the last loader
    /// leaving drops the session's mirror and stops its tail.
    pub fn unload(&self, session_id: &str, connection: u64) {
        self.unload_as(LoadKind::Chat, session_id, connection);
    }

    /// `connection` no longer loads `session_id`'s summary; the last loader
    /// leaving drops the session's mirror and stops its tail.
    pub fn unload_summary(&self, session_id: &str, connection: u64) {
        self.unload_as(LoadKind::Summary, session_id, connection);
    }

    fn unload_as(&self, kind: LoadKind, session_id: &str, connection: u64) {
        let mut sessions = lock(&self.inner.sessions);
        let Entry::Occupied(mut held) = sessions.entry(session_id.to_owned()) else {
            return;
        };
        let loaders = &mut held.get_mut().loaders;
        if let Entry::Occupied(mut loader) = loaders.entry(connection) {
            match kind {
                LoadKind::Chat => loader.get_mut().chat = false,
                LoadKind::Summary => loader.get_mut().summary = false,
            }
            if !loader.get().loads_any() {
                loader.remove();
            }
        }
        if held.get().loaders.is_empty() {
            held.remove();
        } else {
            held.get_mut().stop_writer_unless_loaded();
        }
    }

    /// `connection` ended: it loads no chat any more.
    fn connection_closed(&self, connection: u64) {
        lock(&self.inner.sessions).retain(|_, mirror| {
            mirror.loaders.remove(&connection);
            mirror.stop_writer_unless_loaded();
            !mirror.loaders.is_empty()
        });
    }

    /// How many sessions have their transcript tailed.
    #[cfg(test)]
    pub fn tail_count(&self) -> usize {
        lock(&self.inner.sessions)
            .values()
            .filter(|mirror| mirror.tail.is_some())
            .count()
    }

    /// The Restore pending on `session_id`'s mirror: its message and the
    /// age its choice screen showed.
    #[cfg(test)]
    pub fn pending_restore(&self, session_id: &str) -> Option<(String, Option<Duration>)> {
        let sessions = lock(&self.inner.sessions);
        let pending = &sessions.get(session_id)?.pending_rewind;
        Some((pending.message.clone()?, pending.age.map(|age| age.age)))
    }

    /// How many sessions are mirrored.
    #[cfg(test)]
    pub fn mirror_count(&self) -> usize {
        lock(&self.inner.sessions).len()
    }

    /// How many live-line followers are running.
    #[cfg(test)]
    pub fn live_task_count(&self) -> usize {
        self.inner.live_tasks.load(Ordering::SeqCst)
    }

    /// How many summary requests are queued or running.
    #[cfg(test)]
    pub fn summary_jobs_pending(&self) -> usize {
        self.inner.summary_jobs.load(Ordering::SeqCst)
    }

    /// The epoch `session_id`'s tail events must carry, while it is mirrored.
    #[cfg(test)]
    pub fn epoch(&self, session_id: &str) -> Option<u64> {
        lock(&self.inner.sessions)
            .get(session_id)
            .map(|mirror| mirror.epoch)
    }

    /// Deliver `line` as a tail of `session_id` started on `epoch` would,
    /// while the session is mirrored.
    #[cfg(test)]
    pub fn tail_line(&self, session_id: &str, epoch: u64, line: &str) {
        let plugin = lock(&self.inner.sessions)
            .get(session_id)
            .map(|mirror| mirror.plugin);
        if let Some(plugin) = plugin {
            self.tail_event(session_id, epoch, plugin, TailEvent::Line(line.to_owned()));
        }
    }

    /// Run `hook` in the next load, after it read the session's record and
    /// before it takes any lock.
    #[cfg(test)]
    pub fn before_load_locks(&self, hook: impl FnOnce() + Send + 'static) {
        *lock(&self.inner.load_gap) = Some(Box::new(hook));
    }

    #[cfg(test)]
    fn run_load_gap(&self) {
        let hook = lock(&self.inner.load_gap).take();
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Run `hook` when the next read of a record has to wait for another.
    #[cfg(test)]
    pub fn before_read_waits(&self, hook: impl FnOnce() + Send + 'static) {
        *lock(&self.inner.read_wait) = Some(Box::new(hook));
    }

    /// Take the turn to read a session's record and apply what it says
    /// ([`Inner::reads`]).
    fn lock_reads(&self) -> MutexGuard<'_, ()> {
        #[cfg(test)]
        if self.inner.reads.try_lock().is_err() {
            let hook = lock(&self.inner.read_wait).take();
            if let Some(hook) = hook {
                hook();
            }
        }
        lock(&self.inner.reads)
    }

    /// Start `session_id`'s chat over on `conversation`: the old tail stops,
    /// the entries and live answers go, and the new transcript is read from
    /// its start; a move from one conversation to another starts with the
    /// row "Conversation cleared", unless the new one is `forked` from the
    /// one held. The loaders are sent the fresh chat when the new
    /// transcript's first read ends, or at once when there is none.
    fn switch(
        &self,
        session_id: &str,
        mirror: &mut SessionMirror,
        conversation: Option<Conversation>,
        forked: bool,
    ) {
        if let Some(tail) = mirror.tail.take() {
            tail.stop();
        }
        mirror.epoch = NEXT_EPOCH.fetch_add(1, Ordering::Relaxed);
        let head = match (&mirror.conversation, &conversation) {
            (Some(held), Some(next)) if held.id != next.id && !forked => Some(ChatEntry::System {
                id: format!("cleared:{}", next.id),
                text: CLEARED_TEXT.to_owned(),
            }),
            _ => None,
        };
        let path = conversation.as_ref().and_then(|c| c.path.clone());
        mirror.conversation = conversation;
        mirror.chat = ChatState::starting_with(head, path.is_some());
        mirror.pending.start_over();
        mirror.pending_rewind.clear();
        mirror.summary_sent.clear();
        // The new conversation names its model and effort at its first reply.
        mirror.model = None;
        mirror.effort = None;
        mirror.switched = None;
        mirror.forget_spinner();
        mirror.update_model(session_id);
        if let Some(writer) = mirror.writer.as_mut() {
            writer.clear();
        }
        // Task ids are unique across conversations, so the ended ones stay.
        if let Some(path) = path {
            mirror.tail = Some(self.start_tail(session_id, path, mirror.epoch, mirror.plugin));
            // The loaders show the old chat until the first read ends.
            mirror.chat.stale = !mirror.loaders.is_empty();
        } else {
            mirror.reset(session_id);
            mirror.update_work(session_id);
        }
        self.seed_live(session_id, mirror);
        if !mirror.chat.catching_up {
            mirror.flush_live(session_id);
        }
    }

    /// Tail `path` for `session_id` from its start; each event is applied
    /// only while the session's chat is still on `epoch`.
    fn start_tail(
        &self,
        session_id: &str,
        path: PathBuf,
        epoch: u64,
        plugin: &'static dyn AgentPlugin,
    ) -> TailHandle {
        debug!(session_id, path = %path.display(), epoch, "chat mirror: tailing the transcript");
        let weak = Arc::downgrade(&self.inner);
        let session_id = session_id.to_owned();
        transcript_tail::spawn(path, 0, self.inner.client_count.subscribe(), move |event| {
            if let Some(mirror) = Self::upgrade(&weak) {
                mirror.tail_event(&session_id, epoch, plugin, event);
            }
        })
    }

    fn tail_event(
        &self,
        session_id: &str,
        epoch: u64,
        plugin: &'static dyn AgentPlugin,
        event: TailEvent,
    ) {
        let facts = match &event {
            TailEvent::Line(line) => plugin.chat_line_facts(line),
            TailEvent::Restarted | TailEvent::CaughtUp => TranscriptLineFacts::default(),
        };
        let mut sessions = lock(&self.inner.sessions);
        let Some(mirror) = sessions
            .get_mut(session_id)
            .filter(|mirror| mirror.epoch == epoch)
        else {
            return;
        };
        match event {
            TailEvent::Line(line) => mirror.apply_line(session_id, plugin, &line, &facts),
            TailEvent::Restarted => {
                mirror.chat.restart();
                self.seed_live(session_id, mirror);
                mirror.pending.drop_all();
                mirror.pending_rewind.clear();
                mirror.forget_spinner();
            }
            TailEvent::CaughtUp => {
                mirror.finish_read(session_id);
                mirror.update_work(session_id);
                mirror.update_model(session_id);
            }
        }
    }

    /// Follow `session_id`'s live lines on a task of their own. Called under
    /// the `sessions` lock, before the new mirror seeds its kept lines.
    fn start_live(&self, session_id: &str) -> tokio::task::AbortHandle {
        let receiver = self.inner.live_lines.subscribe(session_id);
        let follower = LiveFollower {
            mirror: Arc::downgrade(&self.inner),
            session_id: session_id.to_owned(),
            last_sent: None,
            flush_at: None,
            #[cfg(test)]
            _running: Running::enter(&self.inner.live_tasks),
        };
        tokio::spawn(follower.run(receiver)).abort_handle()
    }

    /// Merge `line` into `session_id`'s live answers, sending the changed
    /// ones now when `flush`.
    fn merge_live(&self, session_id: &str, line: PlacedLine, flush: bool) {
        let mut sessions = lock(&self.inner.sessions);
        if let Some(mirror) = sessions.get_mut(session_id) {
            mirror.chat.merge_live(line);
            if flush {
                mirror.flush_live(session_id);
            }
        }
    }

    /// Have `wait`, when a screen began one, end [`chat_pending::GRACE`] from
    /// now: the held command whose record has not landed by then goes, though
    /// no frame or line may come any more. Called under the `sessions` lock.
    fn start_record_wait(&self, session_id: &str, wait: Option<u64>) {
        let Some(wait) = wait else {
            return;
        };
        let ends_at = Instant::now() + chat_pending::GRACE;
        let weak = Arc::downgrade(&self.inner);
        let session_id = session_id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep_until(ends_at).await;
            let Some(mirror) = Self::upgrade(&weak) else {
                return;
            };
            if let Some(mirror) = lock(&mirror.inner.sessions).get_mut(&session_id) {
                mirror.end_record_wait(&session_id, wait);
            }
        });
    }

    /// Send `session_id`'s changed live answers, or, when `all` (after its
    /// live lines lagged), reseed its kept lines and send every live answer.
    fn flush_live(&self, session_id: &str, all: bool) {
        let mut sessions = lock(&self.inner.sessions);
        if let Some(mirror) = sessions.get_mut(session_id) {
            if all {
                self.seed_live(session_id, mirror);
                mirror.chat.mark_live_changed();
            }
            mirror.flush_live(session_id);
        }
    }

    /// Merge `session_id`'s kept live lines of `mirror`'s conversation into
    /// its chat, held while its read catches up. Called under the `sessions`
    /// lock after the mirror's follower subscribed, so each line is in the
    /// seed, the follower's receiver, or both; a line merged twice changes
    /// nothing.
    fn seed_live(&self, session_id: &str, mirror: &mut SessionMirror) {
        let conversation = mirror.conversation.as_ref().map(|held| held.id.as_str());
        for line in self.inner.live_lines.kept(session_id, conversation) {
            mirror.chat.merge_live(line);
        }
    }

    /// Start the task that asks the summarizer for `session_id`'s stretch
    /// lines into `writer`, when a summarizer is set and none runs; a
    /// stopped writer keeps the lines it stored.
    fn start_writer(&self, session_id: &str, writer: &mut Option<SummaryWriter>) {
        if writer.as_ref().is_some_and(|writer| writer.jobs.is_some()) {
            return;
        }
        let Some(summarizer) = lock(&self.inner.summarizer).clone() else {
            return;
        };
        let (jobs, receiver) = mpsc::unbounded_channel();
        tokio::spawn(write_summaries(
            Arc::downgrade(&self.inner),
            session_id.to_owned(),
            summarizer,
            receiver,
        ));
        let writer = writer.get_or_insert_with(|| SummaryWriter {
            jobs: None,
            memo: HashMap::new(),
            queued: HashMap::new(),
            watched: None,
            run: 0,
            #[cfg(test)]
            pending: Arc::clone(&self.inner.summary_jobs),
        });
        writer.jobs = Some(jobs);
        writer.run += 1;
    }

    /// Whether `job` is still worth a request: `session_id`'s chat is on its
    /// epoch, its stretch's text is still the one it carries, and no line
    /// was stored for that text since it was queued.
    fn summary_due(&self, session_id: &str, job: &SummaryJob) -> bool {
        let mut sessions = lock(&self.inner.sessions);
        let Some(mirror) = sessions
            .get_mut(session_id)
            .filter(|mirror| mirror.epoch == job.epoch)
        else {
            return false;
        };
        let current = mirror.chat.stretch_digest(&job.stretch);
        let Some(writer) = mirror.writer.as_mut() else {
            return false;
        };
        let due = job.run == writer.run
            && writer.jobs.is_some()
            && current.as_deref() == Some(job.digest.as_str())
            && !writer.holds(&job.stretch, &job.digest);
        if !due {
            writer.dequeue(job);
        }
        due
    }

    /// Store `text` (`None` for a miss) as the line of `job`'s stretch and
    /// send the summary loaders the line if it changed.
    fn store_summary(&self, session_id: &str, job: &SummaryJob, text: Option<String>) {
        let mut sessions = lock(&self.inner.sessions);
        let Some(mirror) = sessions
            .get_mut(session_id)
            .filter(|mirror| mirror.epoch == job.epoch)
        else {
            return;
        };
        let Some(writer) = mirror.writer.as_mut() else {
            return;
        };
        writer.dequeue(job);
        writer
            .memo
            .insert(job.stretch.clone(), (job.digest.clone(), text));
        mirror.send_summary_change(session_id);
    }

    /// Start the one task that follows the registry for the mirrored
    /// sessions' conversation ids and removals, if it has not started. It
    /// subscribes before returning, so a change after this call is seen.
    fn follow_registry(&self) {
        if self.inner.following.swap(true, Ordering::SeqCst) {
            return;
        }
        let receiver = self.inner.registry.subscribe();
        tokio::spawn(follow_registry(Arc::downgrade(&self.inner), receiver));
    }

    /// `session_id`'s record now names `conversation_id`: a mirrored session
    /// whose chat reads another conversation, or tails a fallback's transcript
    /// while the id's own may since have appeared, reads its record again.
    fn follow_conversation(&self, session_id: &str, conversation_id: Option<&str>) {
        let follows = lock(&self.inner.sessions)
            .get(session_id)
            .is_some_and(|mirror| {
                let held = mirror.conversation.as_ref();
                held.map(|held| held.id.as_str()) != conversation_id
                    || held.is_some_and(|held| held.on_fallback)
            });
        if follows {
            self.refresh(session_id);
        }
    }

    /// `session_id`'s record changed: a mirrored session takes the work, the
    /// hook's plan or question text and the agent's end the record now holds,
    /// and its loaders hear of a changed strip, card or queue.
    fn follow_work(&self, session_id: &str) {
        if !lock(&self.inner.sessions).contains_key(session_id) {
            return;
        }
        let _reads = self.lock_reads();
        let Some(record) = self.inner.registry.get(session_id) else {
            return;
        };
        let (work, plan, questions, stopped) = {
            let record = lock(&record);
            (
                record.work.clone(),
                pending_plan(&record),
                pending_questions(&record),
                agent_stopped(&record),
            )
        };
        let mut sessions = lock(&self.inner.sessions);
        if let Some(mirror) = sessions.get_mut(session_id) {
            mirror.take_work(session_id, work);
            mirror.take_hook(session_id, plan, questions);
            mirror.take_stopped(session_id, stopped);
        }
    }

    /// Read `session_id`'s record again and put its chat on the conversation
    /// the record names ([`Self::take_conversation`]), taking the work it
    /// holds; a record that is gone drops its mirror.
    fn refresh(&self, session_id: &str) {
        let _reads = self.lock_reads();
        let Some(found) = Found::read(&self.inner.registry, session_id) else {
            self.drop_session(session_id);
            return;
        };
        let Some(plugin) = agent_registry::plugin(&found.agent) else {
            return;
        };
        let conversation = found.conversation(plugin);
        let mut sessions = lock(&self.inner.sessions);
        if let Some(mirror) = sessions.get_mut(session_id) {
            self.take_conversation(session_id, mirror, conversation, &found.earlier);
            mirror.take_work(session_id, found.work);
            mirror.take_hook(session_id, found.plan, found.questions);
            mirror.take_stopped(session_id, found.stopped);
        }
    }

    /// Read every mirrored session's record again, after events were lost.
    fn refresh_all(&self) {
        let session_ids: Vec<String> = lock(&self.inner.sessions).keys().cloned().collect();
        for session_id in session_ids {
            self.refresh(&session_id);
        }
    }

    fn drop_session(&self, session_id: &str) {
        lock(&self.inner.sessions).remove(session_id);
    }
}

/// Follow the registry for the mirror behind `weak` until the mirror is gone:
/// a conversation id change switches a mirrored chat, a removal drops it, and
/// lost events re-read every mirrored record.
async fn follow_registry(weak: Weak<Inner>, mut receiver: broadcast::Receiver<SessionEvent>) {
    loop {
        let received = receiver.recv().await;
        let Some(mirror) = ChatMirror::upgrade(&weak) else {
            return;
        };
        match received {
            Ok(SessionEvent::Updated(snapshot, _)) => {
                mirror.follow_conversation(&snapshot.id, snapshot.conversation_id.as_deref());
                mirror.follow_work(&snapshot.id);
            }
            Ok(SessionEvent::Removed(session_id)) => mirror.drop_session(&session_id),
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                warn!(
                    skipped,
                    "chat mirror: session events lagged; re-reading the mirrored sessions"
                );
                // Subscribe before reading: every event after the re-read
                // applies on top of it.
                receiver = mirror.inner.registry.subscribe();
                mirror.refresh_all();
            }
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

/// One session's live lines, merged into its chat: the first piece after a
/// quiet gap is sent at once, and the pieces after it at most every
/// [`LIVE_FLUSH_GAP`].
struct LiveFollower {
    mirror: Weak<Inner>,
    session_id: String,
    last_sent: Option<Instant>,
    flush_at: Option<Instant>,
    #[cfg(test)]
    _running: Running,
}

impl LiveFollower {
    async fn run(mut self, mut receiver: broadcast::Receiver<PlacedLine>) {
        loop {
            let received = match self.flush_at {
                Some(at) => tokio::select! {
                    received = receiver.recv() => received,
                    () = tokio::time::sleep_until(at) => {
                        if !self.flush(false) {
                            return;
                        }
                        continue;
                    }
                },
                None => receiver.recv().await,
            };
            let followed = match received {
                Ok(line) => self.merge(line),
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    warn!(
                        session_id = %self.session_id,
                        skipped,
                        "chat mirror: live lines lagged; resending the live answers"
                    );
                    // The receiver goes on from the oldest line the channel
                    // still holds.
                    self.flush(true)
                }
                Err(broadcast::error::RecvError::Closed) => false,
            };
            if !followed {
                return;
            }
        }
    }

    /// Merge `line`, sending it now unless a send went out within the gap;
    /// false once the mirror is gone.
    fn merge(&mut self, line: PlacedLine) -> bool {
        let Some(mirror) = ChatMirror::upgrade(&self.mirror) else {
            return false;
        };
        let now = Instant::now();
        let due = self.last_sent.is_none_or(|at| now >= at + LIVE_FLUSH_GAP);
        mirror.merge_live(&self.session_id, line, due);
        if due {
            self.last_sent = Some(now);
            self.flush_at = None;
        } else if let Some(at) = self.last_sent {
            self.flush_at.get_or_insert(at + LIVE_FLUSH_GAP);
        }
        true
    }

    /// Send the changed live answers, or all of them when `all`; false once
    /// the mirror is gone.
    fn flush(&mut self, all: bool) -> bool {
        let Some(mirror) = ChatMirror::upgrade(&self.mirror) else {
            return false;
        };
        mirror.flush_live(&self.session_id, all);
        self.last_sent = Some(Instant::now());
        self.flush_at = None;
        true
    }
}

/// One request for a stretch's line: the chat epoch and the stretch text it
/// was made for, and that text.
struct SummaryJob {
    epoch: u64,
    /// The worker run it was sent to.
    run: u64,
    stretch: String,
    digest: String,
    input: String,
}

/// What a session's summary writer is sent.
enum WriterMsg {
    /// Request this line now.
    Now(SummaryJob),
    /// The open stretch's text changed to this at this time: request it
    /// once it has stayed so for [`OPEN_QUIET`]. It replaces the open
    /// stretch sent before it.
    Quiet(SummaryJob, Instant),
}

/// A session's requests for its stretch lines and the lines that came back.
struct SummaryWriter {
    /// The worker's queue while a summary loader holds the mirror; the
    /// worker ends when it is dropped.
    jobs: Option<mpsc::UnboundedSender<WriterMsg>>,
    /// By stretch id, the digest of the text last requested and the line the
    /// summarizer wrote for it, `None` for a miss.
    memo: HashMap<String, (String, Option<String>)>,
    /// By stretch id, the digest of a request sent and not yet answered.
    queued: HashMap<String, String>,
    /// The open stretch and digest last sent to wait for quiet.
    watched: Option<(String, String)>,
    /// Which run of the worker `jobs` feeds: each start counts one, and a
    /// job of an earlier run is never requested.
    run: u64,
    #[cfg(test)]
    pending: Arc<std::sync::atomic::AtomicUsize>,
}

impl SummaryWriter {
    /// Forget every line and request, for a chat that starts over.
    fn clear(&mut self) {
        self.memo.clear();
        self.queued.clear();
        self.watched = None;
    }

    /// Stop the worker: its queue closes, and the requests waiting in it and
    /// the open stretch's timer go with it. The lines stored stay.
    fn stop(&mut self) {
        self.jobs = None;
        self.queued.clear();
        self.watched = None;
    }

    /// Whether `stretch`'s text with `digest` was requested and answered.
    fn holds(&self, stretch: &str, digest: &str) -> bool {
        self.memo
            .get(stretch)
            .is_some_and(|(held, _)| held == digest)
    }

    /// `job` is no longer waiting for its answer; a job of an earlier run
    /// was forgotten when that run stopped.
    fn dequeue(&mut self, job: &SummaryJob) {
        if job.run == self.run && self.queued.get(&job.stretch) == Some(&job.digest) {
            self.queued.remove(&job.stretch);
        }
    }

    /// Queue the requests `lines` call for, by `stretches` (id to digest and
    /// input) on chat epoch `epoch`: each closed stretch whose text has no
    /// answer yet at once, the open (last) one at once when `turn_ended` and
    /// after [`OPEN_QUIET`] otherwise. A `snapshot` asks only for the newest
    /// [`FIRST_READ_LIMIT`] closed stretches and marks older unanswered ones
    /// a miss.
    fn schedule(
        &mut self,
        epoch: u64,
        lines: &[StretchLine],
        stretches: &HashMap<String, (String, String)>,
        turn_ended: bool,
        snapshot: bool,
    ) {
        let Some((open, closed)) = lines.split_last() else {
            return;
        };
        for (newer, line) in closed.iter().rev().enumerate() {
            let Some((digest, input)) = stretches.get(&line.id) else {
                continue;
            };
            if snapshot && newer >= FIRST_READ_LIMIT {
                // A stretch already answered or queued keeps its entry.
                if !self.memo.contains_key(&line.id) && !self.queued.contains_key(&line.id) {
                    self.memo.insert(line.id.clone(), (digest.clone(), None));
                }
                continue;
            }
            self.request(epoch, &line.id, digest, input);
        }
        if let Some((digest, input)) = stretches.get(&open.id) {
            if turn_ended {
                self.request(epoch, &open.id, digest, input);
            } else {
                self.watch(epoch, &open.id, digest, input);
            }
        }
    }

    /// Send a request for `stretch`'s text unless it was answered, is
    /// waiting, or is empty, or the worker is stopped.
    fn request(&mut self, epoch: u64, stretch: &str, digest: &str, input: &str) {
        let Some(jobs) = &self.jobs else {
            return;
        };
        if input.is_empty()
            || self.holds(stretch, digest)
            || self.queued.get(stretch).is_some_and(|held| held == digest)
        {
            return;
        }
        let job = SummaryJob {
            epoch,
            run: self.run,
            stretch: stretch.to_owned(),
            digest: digest.to_owned(),
            input: input.to_owned(),
        };
        // The worker ends only once this sender is dropped.
        if jobs.send(WriterMsg::Now(job)).is_ok() {
            self.queued.insert(stretch.to_owned(), digest.to_owned());
            #[cfg(test)]
            self.pending.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Have the worker request the open `stretch` once its text has stayed
    /// the same for [`OPEN_QUIET`], unless that text was answered, is
    /// already watched, or is empty, or the worker is stopped.
    fn watch(&mut self, epoch: u64, stretch: &str, digest: &str, input: &str) {
        let Some(jobs) = &self.jobs else {
            return;
        };
        let watched = self
            .watched
            .as_ref()
            .is_some_and(|(id, held)| id == stretch && held == digest);
        if input.is_empty() || watched || self.holds(stretch, digest) {
            return;
        }
        let job = SummaryJob {
            epoch,
            run: self.run,
            stretch: stretch.to_owned(),
            digest: digest.to_owned(),
            input: input.to_owned(),
        };
        // The worker ends only once this sender is dropped.
        let _ = jobs.send(WriterMsg::Quiet(job, Instant::now()));
        self.watched = Some((stretch.to_owned(), digest.to_owned()));
    }

    /// Give `lines` the summarizer's text where it wrote one for the
    /// stretch's text as it stands, by `stretches` (id to digest and input).
    fn overlay(&self, lines: &mut [StretchLine], stretches: &HashMap<String, (String, String)>) {
        for line in lines {
            let Some((digest, _)) = stretches.get(&line.id) else {
                continue;
            };
            if let Some((held, Some(text))) = self.memo.get(&line.id)
                && held == digest
            {
                line.text.clone_from(text);
                line.source = SummarySource::Model;
            }
        }
    }
}

/// Ask `summarizer` for the lines `jobs` brings for `session_id`, one at a
/// time, until the mirror drops the queue; the open stretch's request waits
/// on this task's timer.
async fn write_summaries(
    weak: Weak<Inner>,
    session_id: String,
    summarizer: Arc<Summarizer>,
    mut jobs: mpsc::UnboundedReceiver<WriterMsg>,
) {
    let mut quiet: Option<(SummaryJob, Instant)> = None;
    loop {
        let received = match quiet.as_ref().map(|(_, at)| *at) {
            Some(at) => tokio::select! {
                received = jobs.recv() => received,
                () = tokio::time::sleep_until(at) => {
                    if let Some((job, _)) = quiet.take() {
                        #[cfg(test)]
                        count_job(&weak);
                        write_one(&weak, &session_id, &summarizer, job).await;
                    }
                    continue;
                }
            },
            None => jobs.recv().await,
        };
        match received {
            None => return,
            Some(WriterMsg::Now(job)) => write_one(&weak, &session_id, &summarizer, job).await,
            Some(WriterMsg::Quiet(job, changed_at)) => quiet = Some((job, changed_at + OPEN_QUIET)),
        }
    }
}

/// A fired quiet request is pending until written.
#[cfg(test)]
fn count_job(weak: &Weak<Inner>) {
    if let Some(inner) = weak.upgrade() {
        inner.summary_jobs.fetch_add(1, Ordering::SeqCst);
    }
}

/// Request `job`'s line if it is still due and store what came back: the
/// model's notification, or a miss for any other outcome.
async fn write_one(
    weak: &Weak<Inner>,
    session_id: &str,
    summarizer: &Summarizer,
    mut job: SummaryJob,
) {
    let due = ChatMirror::upgrade(weak).is_some_and(|mirror| mirror.summary_due(session_id, &job));
    if due {
        let request = Request {
            session_id: format!("{session_id}#summary"),
            trigger: Trigger::Stop,
            input: std::mem::take(&mut job.input),
        };
        let text = match summarizer.submit(request).await {
            Outcome::Line { line, .. } if line.source == SummarySource::Model => {
                Some(line.notification)
            }
            outcome => {
                debug!(session_id, stretch = %job.stretch, ?outcome, "chat mirror: no model line for the stretch; its template stays");
                None
            }
        };
        if let Some(mirror) = ChatMirror::upgrade(weak) {
            mirror.store_summary(session_id, &job, text);
        }
    }
    #[cfg(test)]
    if let Some(inner) = weak.upgrade() {
        inner.summary_jobs.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The SHA-256 of a stretch's input, in hex.
fn input_digest(input: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(input.as_bytes()) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The plan `record` is waiting for approval on, as its hook's plan text, while
/// the session waits for an answer; `None` while it waits on anything else.
fn pending_plan(record: &SessionRecord) -> Option<String> {
    match (&record.status, &record.pending_input) {
        (SessionStatus::AwaitingInput, Some(PendingInput::PlanApproval { plan: Some(text) })) => {
            Some(text.clone())
        }
        _ => None,
    }
}

/// The questions `record` is waiting for answers to, as its hook carried them,
/// while the session waits; empty while it waits on anything else.
fn pending_questions(record: &SessionRecord) -> Vec<PendingQuestion> {
    match (&record.status, &record.pending_input) {
        (SessionStatus::AwaitingInput, Some(PendingInput::Question { questions })) => {
            questions.clone()
        }
        _ => Vec::new(),
    }
}

/// What a session's record says about its chat, read under the record's lock
/// and used after it is released.
struct Found {
    agent: AgentId,
    conversation_id: Option<String>,
    /// The conversations `conversation_id` forked from, newest first, while
    /// the record's fork origin is keyed to it.
    earlier: Vec<String>,
    folder: Option<String>,
    extra_env: Vec<(String, String)>,
    screen: Option<SharedScreen>,
    work: BackgroundWork,
    plan: Option<String>,
    questions: Vec<PendingQuestion>,
    /// Whether the session's agent has ended ([`agent_stopped`]).
    stopped: bool,
}

impl Found {
    fn read(registry: &SessionRegistry, session_id: &str) -> Option<Self> {
        let record = registry.get(session_id)?;
        let record = lock(&record);
        Some(Self {
            agent: record.agent.clone(),
            conversation_id: record.conversation_id.clone(),
            earlier: record
                .conversation_candidates()
                .into_iter()
                .skip(1)
                .collect(),
            folder: crate::history::agent_folder(&record),
            // A session spawned with no config set no environment rows.
            extra_env: record
                .spawn_config
                .as_ref()
                .map_or_default(|config| config.extra_env.clone()),
            screen: record.screen.clone(),
            work: record.work.clone(),
            plan: pending_plan(&record),
            questions: pending_questions(&record),
            stopped: agent_stopped(&record),
        })
    }

    /// The conversation the record names, with the transcript `plugin` keeps
    /// it in; while that file does not exist, the existing transcript of the
    /// newest conversation it forked from, if any. Only a record with such
    /// conversations checks a file's existence; called off the record's lock.
    fn conversation(&self, plugin: &dyn AgentPlugin) -> Option<Conversation> {
        let id = self.conversation_id.clone()?;
        let Some(folder) = self.folder.as_deref() else {
            return Some(Conversation {
                id,
                path: None,
                on_fallback: false,
            });
        };
        let rows = crate::conversations::lookup_rows(&self.extra_env);
        let path_of = |id: &str| plugin.transcript_path(Path::new(folder), id, &rows);
        let path = path_of(&id);
        let fallback = if self.earlier.is_empty() || path.as_deref().is_some_and(Path::is_file) {
            None
        } else {
            self.earlier
                .iter()
                .filter_map(|earlier| path_of(earlier))
                .find(|earlier| earlier.is_file())
        };
        Some(match fallback {
            Some(earlier) => Conversation {
                id,
                path: Some(earlier),
                on_fallback: true,
            },
            None => Conversation {
                id,
                path,
                on_fallback: false,
            },
        })
    }
}

/// Whether `record` says its agent no longer runs, so nothing it had queued
/// is delivered any more.
fn agent_stopped(record: &SessionRecord) -> bool {
    matches!(record.status, SessionStatus::Stopped | SessionStatus::Error)
        || crate::inject::ended_refusal(record).is_some()
}

/// One connection that loaded a session's chat, its summary, or both.
struct Loader {
    out: Outbox,
    /// The place in the chat's entries of the oldest entry the loader holds:
    /// the first one its last `Chat` carried. A replacement of an entry
    /// before it is not sent to the loader.
    floor: usize,
    /// Whether the loader is sent the chat's messages.
    chat: bool,
    /// Whether the loader is sent the summary's messages.
    summary: bool,
}

impl Loader {
    fn loads_any(&self) -> bool {
        self.chat || self.summary
    }
}

/// How much later than its age row's span a copy may have been sent and
/// still lie inside it: the row is read a moment after the screen drew it.
const AGE_SLACK: Duration = Duration::from_secs(2);

/// How long before `at` the message a Restore goes back to was sent, as the
/// choice screen's age row read it: the row rounds down to its unit, so the
/// message was sent between `age` and `age + unit` before `at`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RestoreAge {
    /// The time the row names.
    pub(crate) age: Duration,
    /// The width of the row's unit: a second, a minute, an hour or a day.
    pub(crate) unit: Duration,
    /// When the row was read.
    pub(crate) at: DateTime<Utc>,
}

/// A Restore the chat answered and the transcript has not confirmed yet: the
/// message the restore goes back to before, its age when the choice screen
/// showed one, and whether a user prompt arrived since it was set.
#[derive(Default)]
struct PendingRewind {
    /// The message text the restore's choice screen named.
    message: Option<String>,
    /// The message's age the choice screen showed, and when it was noted.
    age: Option<RestoreAge>,
    /// Whether a user prompt arrived since: the restore's own turn is the
    /// first, and a second one means the turn between them passed without
    /// the rewind's record, so the restore never happened.
    prompted: bool,
}

impl PendingRewind {
    /// Record that a Restore the chat answered goes back to before `message`,
    /// sent `age` ago when the choice screen showed it.
    fn note(&mut self, message: String, age: Option<RestoreAge>) {
        self.message = Some(message);
        self.age = age;
        self.prompted = false;
    }

    /// The pending message and its age, cleared.
    fn take(&mut self) -> Option<(String, Option<RestoreAge>)> {
        self.prompted = false;
        let age = self.age.take();
        Some((self.message.take()?, age))
    }

    /// A user prompt arrived: the first since the pending was set is the
    /// restore's own turn. The second means that turn ended with no rewind's
    /// record, so the restore never happened and the pending is dropped.
    /// Returns whether one was dropped.
    fn saw_prompt(&mut self) -> bool {
        if self.message.is_none() {
            return false;
        }
        if self.prompted {
            self.clear();
            return true;
        }
        self.prompted = true;
        false
    }

    /// Forget the pending restore.
    fn clear(&mut self) {
        self.message = None;
        self.age = None;
        self.prompted = false;
    }
}

/// One mirrored session.
struct SessionMirror {
    plugin: &'static dyn AgentPlugin,
    /// Each loader, by connection.
    loaders: HashMap<u64, Loader>,
    /// The stretch lines as the summary loaders were last sent them, by id.
    summary_sent: HashMap<String, StretchLine>,
    conversation: Option<Conversation>,
    /// Set anew from the daemon-wide count by each switch; a tail event of
    /// any other epoch is dropped. Zero, which no tail carries, until the
    /// first switch.
    epoch: u64,
    tail: Option<TailHandle>,
    chat: ChatState,
    /// The messages waiting for their transcript record: the ones chat sends
    /// typed, and the ones queued while the agent works.
    pending: PendingSends,
    /// Whether the session's agent has ended, so its screen's queue is no
    /// longer one.
    stopped: bool,
    /// A Restore the chat answered and the transcript has not confirmed yet.
    pending_rewind: PendingRewind,
    screen: ScreenState,
    live_task: tokio::task::AbortHandle,
    /// The work the session's record holds, as its agent's last `Stop`
    /// listed it.
    work: BackgroundWork,
    /// The plan the session's record waits for approval on, from its hook.
    pending_plan: Option<String>,
    /// The questions the session's record waits for answers to, from its
    /// hook.
    pending_questions: Vec<PendingQuestion>,
    /// The ids of the tasks whose task notification the session's
    /// transcripts hold, kept across a conversation switch since task ids
    /// are unique across conversations.
    ended_tasks: HashSet<String>,
    /// The running work the screen counted at its last reading that showed
    /// a count.
    screen_work: Option<ScreenWork>,
    /// The words of what the agent says it is doing.
    activity: ActivityHold,
    /// The compaction now running; none while none runs.
    compacting: Option<Compacting>,
    /// What the screen's spinner row said of a compaction at its last
    /// reading; none before the first.
    compaction_row: Option<CompactionRow>,
    /// The compaction the screen last showed, which its command's pending
    /// entry is held for.
    compaction_run: Option<CompactionRun>,
    /// The number of the wait for the record of a held command whose
    /// compaction the screen shows over; none while one runs.
    record_wait: Option<u64>,
    /// The `ChatWork` the loaders were last sent.
    work_shown: DaemonMessage,
    /// The model the transcript's newest main-thread reply names; none
    /// since the last conversation switch until a reply names one.
    model: Option<String>,
    /// The model the chat loaders were last sent in a `ChatModel`.
    model_shown: Option<String>,
    /// The effort the transcript's newest main-thread reply answers with;
    /// none since the last conversation switch until a reply names one.
    effort: Option<String>,
    /// The effort the chat loaders were last sent in a `ChatModel`.
    effort_shown: Option<String>,
    /// The label of the model switch the transcript's newest main-thread
    /// command names, which no reply has replaced yet; the switch names no
    /// model id, so the pill draws the label until a reply names one.
    switched: Option<String>,
    /// The switched label the chat loaders were last sent in a `ChatModel`.
    switched_shown: Option<String>,
    /// The requests for the stretch lines and their answers, from the first
    /// summary load with a summarizer set.
    writer: Option<SummaryWriter>,
}

impl Drop for SessionMirror {
    fn drop(&mut self) {
        self.live_task.abort();
    }
}

impl SessionMirror {
    fn new(
        session_id: &str,
        plugin: &'static dyn AgentPlugin,
        live_task: tokio::task::AbortHandle,
    ) -> Self {
        Self {
            plugin,
            loaders: HashMap::new(),
            summary_sent: HashMap::new(),
            conversation: None,
            epoch: 0,
            tail: None,
            chat: ChatState::default(),
            pending: PendingSends::default(),
            stopped: false,
            pending_rewind: PendingRewind::default(),
            screen: ScreenState::default(),
            live_task,
            work: BackgroundWork::default(),
            pending_plan: None,
            pending_questions: Vec::new(),
            ended_tasks: HashSet::new(),
            screen_work: None,
            activity: ActivityHold::default(),
            compacting: None,
            compaction_row: None,
            compaction_run: None,
            record_wait: None,
            work_shown: DaemonMessage::ChatWork {
                session_id: session_id.to_owned(),
                subagents: Vec::new(),
                shells: Vec::new(),
                wakeup_at: None,
                compacting_since: None,
                activity: None,
            },
            model: None,
            model_shown: None,
            effort: None,
            effort_shown: None,
            switched: None,
            switched_shown: None,
            writer: None,
        }
    }

    /// Apply one transcript line: send each loader what it changed once the
    /// first read is over, and the strip when the line ended a task or the
    /// compaction.
    fn apply_line(
        &mut self,
        session_id: &str,
        plugin: &dyn AgentPlugin,
        line: &str,
        facts: &TranscriptLineFacts,
    ) {
        self.ended_tasks.extend(facts.ended_tasks.iter().cloned());
        let work_moved = self.end_compaction(facts) || !facts.ended_tasks.is_empty();
        // Kept while the first read catches up too; sent once it ends.
        let model_moved = self.take_model_facts(facts);
        let mut change = self.chat.apply_line(plugin, line, facts);
        if facts.rewound {
            self.apply_rewind(session_id);
        } else if facts.is_user_prompt && self.pending_rewind.saw_prompt() {
            debug!(
                session_id,
                "chat mirror: no rewind's record came; the pending restore is dropped"
            );
        }
        self.settle_pending(&mut change, facts);
        let changed = !(change.entries.is_empty() && change.removed.is_empty());
        if self.chat.catching_up {
            // Sent whole when the read ends, the strip with it.
            self.chat.stale |= changed;
            return;
        }
        if changed {
            self.send_change(session_id, &change);
        }
        self.send_started(session_id, facts);
        if work_moved {
            self.update_work(session_id);
        }
        if model_moved {
            self.update_model(session_id);
        }
        self.send_pending(session_id);
    }

    /// Send the card of the call one transcript line says has started, after
    /// the live answers still to be sent. A line read after the agent ended is
    /// an old one: its call runs no more, and its card is not shown.
    fn send_started(&mut self, session_id: &str, facts: &TranscriptLineFacts) {
        if facts.started_call.is_none() {
            return;
        }
        if self.stopped {
            self.chat.end_calls();
        } else {
            self.flush_live(session_id);
        }
    }

    /// The agent ended, and with it the calls it had open: their cards leave
    /// the loaders' chat. A read still catching up sends the chat whole at its
    /// end.
    fn end_open_calls(&mut self, session_id: &str) {
        let removed = self.chat.end_calls();
        if removed.is_empty() || self.chat.catching_up {
            return;
        }
        let change = Change {
            removed,
            ..Change::default()
        };
        self.send_change(session_id, &change);
    }

    /// Settle the pending entries one transcript line lands, adding the ids
    /// that leave to its `change`, and take the change to the queue it
    /// records. A line applied while the first read catches up is an old one,
    /// which touches no entry a chat send typed. A message recorded queued
    /// once the agent has ended waits for nothing, so none stays.
    fn settle_pending(&mut self, change: &mut Change, facts: &TranscriptLineFacts) {
        let age = if self.chat.catching_up {
            self.pending.clear_landed_old(change);
            LineAge::Old
        } else {
            self.pending.clear_landed(change, facts.timestamp);
            LineAge::New
        };
        if let Some(queue) = &facts.queue {
            self.pending.take_change(queue, age);
            if self.stopped {
                self.pending.drop_queued();
            }
        }
        self.forget_settled_run();
    }

    /// Send the chat loaders the pending entries that came, changed or left
    /// since they were last sent; nothing while the first read catches up,
    /// whose end sends them.
    fn send_pending(&mut self, session_id: &str) {
        if self.chat.catching_up {
            return;
        }
        if let Some((entries, removed)) = self.pending.take_unsent() {
            self.tell(&DaemonMessage::ChatAppend {
                session_id: session_id.to_owned(),
                entries,
                removed,
            });
        }
    }

    /// The transcript's first read, or the read after a restart, ended: the
    /// queue the screen last showed decides which of the messages the old
    /// lines queued still wait, then the loaders are sent the chat. A
    /// compaction the screen showed that is over by now ended in what was
    /// read, whose old lines land no entry the screen gave. A call still open
    /// in a session whose agent has ended runs no more.
    fn finish_read(&mut self, session_id: &str) {
        let whole = self.chat.catch_up();
        if self.stopped {
            self.chat.end_calls();
        }
        if self.compacting.is_none() {
            self.pending.end_compaction();
        }
        self.pending
            .finish_read(&self.chat.last_prompts(), Instant::now());
        if self.stopped {
            self.pending.drop_queued();
        }
        if whole {
            self.reset(session_id);
        } else {
            self.send_pending(session_id);
        }
    }

    /// Take the queue the screen shows, read off the same frame as the
    /// screen's last reading, telling the loaders what changed; held while the
    /// first read catches up, and nothing once the agent has ended.
    fn take_queue(&mut self, session_id: &str, queue: QueueReading) {
        if self.stopped {
            return;
        }
        let idle = matches!(
            self.screen.reading.composer,
            ComposerState::Ready | ComposerState::Suggestion { .. }
        );
        if self.chat.catching_up {
            self.pending.hold_reading(queue, idle);
            return;
        }
        self.pending
            .take_reading(queue, idle, &self.chat.last_prompts(), Instant::now());
        self.send_pending(session_id);
    }

    /// Take whether the session's agent has ended, which ends its queue, its
    /// compaction and the calls it had open.
    fn take_stopped(&mut self, session_id: &str, stopped: bool) {
        self.stopped = stopped;
        if stopped {
            let shown = self.compacting.is_some() || self.activity.text().is_some();
            self.forget_spinner();
            if shown {
                self.update_work(session_id);
            }
            self.end_open_calls(session_id);
            self.pending.drop_queued();
            let plugin = self.plugin;
            self.pending
                .drop_compactions(|text| plugin.is_compaction_command(text));
            self.send_pending(session_id);
        }
    }

    /// Take what `agent`'s `screen` shows at `now` as a loader registers,
    /// before its reply; the wait it began, if any
    /// ([`Self::take_compaction`]).
    fn take_first_screen(
        &mut self,
        session_id: &str,
        agent: &AgentId,
        screen: &Screen,
        now: DateTime<Utc>,
    ) -> Option<u64> {
        if let Some(reading) = dialogs::read(agent, screen) {
            self.observe(session_id, reading);
        }
        if let Some(counted) = dialogs::read_work(agent, screen) {
            self.screen_work = Some(counted);
        }
        let wait = self.take_screen_compaction(session_id, agent, screen, now);
        self.take_screen_activity(session_id, agent, screen, now);
        if let Some(queue) = dialogs::read_queue(agent, screen) {
            self.take_queue(session_id, queue);
        }
        wait
    }

    /// The transcript recorded a rewind: drop the turns it went back past, and send the loaders the chat whole, since
    /// it is no longer the one they hold. A read still catching up sends it at
    /// its end, as a restart does.
    fn apply_rewind(&mut self, session_id: &str) {
        if !self.rewind_chat(session_id) {
            return;
        }
        // The loaders are sent the kept stretch lines again with the whole
        // chat; the writer keeps the lines it already wrote for them, so only
        // the stretches a dropped turn touched are asked for again.
        self.summary_sent.clear();
        if self.chat.catching_up {
            return;
        }
        self.chat.stale = false;
        self.reset(session_id);
    }

    /// Drop the turns a rewind's record threw away: by the fork the
    /// transcript records when it names one, which also settles any pending
    /// Restore, and else by the pending Restore's message. Whether anything
    /// went.
    fn rewind_chat(&mut self, session_id: &str) -> bool {
        if self.chat.rewind_at_fork() {
            self.pending_rewind.clear();
            debug!(
                session_id,
                "chat mirror: the chat goes back to the rewind's fork"
            );
            return true;
        }
        let Some((message, age)) = self.pending_rewind.take() else {
            return false;
        };
        if !self.chat.rewind(&message, age) {
            return false;
        }
        debug!(
            session_id,
            message, "chat mirror: the chat goes back to the restored turn"
        );
        true
    }

    /// Take the model facts `facts` carries: a main-thread reply names its
    /// model, the effort it answered with, and replaces any switched label; a
    /// switch names its label and the effort it moved to, with the model id to
    /// come at the next reply. Whether the line moved the model.
    fn take_model_facts(&mut self, facts: &TranscriptLineFacts) -> bool {
        if let Some(model) = &facts.model {
            self.model = Some(model.clone());
            self.effort.clone_from(&facts.effort);
            // The reply's own model replaces a switched label and its effort.
            self.switched = None;
        } else if let Some(switch) = &facts.model_switch {
            // The switch names only a label; the reply after it brings the
            // model id and the effort it answers with.
            self.model = None;
            self.switched = Some(switch.label.clone());
            self.effort.clone_from(&switch.effort);
        }
        facts.model.is_some() || facts.model_switch.is_some()
    }

    /// Send the model, its label and its effort to every chat loader when any
    /// of them changed since they were last sent it.
    fn update_model(&mut self, session_id: &str) {
        if self.model != self.model_shown
            || self.effort != self.effort_shown
            || self.switched != self.switched_shown
        {
            self.model_shown.clone_from(&self.model);
            self.effort_shown.clone_from(&self.effort);
            self.switched_shown.clone_from(&self.switched);
            self.tell(&self.model_message(session_id));
        }
    }

    /// The `ChatModel` a new loader of `kind` is sent after its reply and
    /// the strip: a chat loader's only, once a model or a switch was shown.
    fn model_on_load(&self, kind: LoadKind, session_id: &str) -> Option<DaemonMessage> {
        let shown = self.model_shown.is_some() || self.switched_shown.is_some();
        (kind == LoadKind::Chat && shown).then(|| self.model_message(session_id))
    }

    /// The `ChatModel` of the model, label and effort the chat loaders were
    /// last sent: a switched label as the agent printed it, else the model's
    /// label as the session's agent formats it.
    fn model_message(&self, session_id: &str) -> DaemonMessage {
        let label = match &self.switched_shown {
            Some(label) => Some(label.clone()),
            None => self
                .model_shown
                .as_deref()
                .map(|model| self.plugin.model_label(model)),
        };
        DaemonMessage::ChatModel {
            session_id: session_id.to_owned(),
            model: self.model_shown.clone(),
            label,
            effort: self.effort_shown.clone(),
            switch_command: self.plugin.model_switch_command().map(str::to_owned),
        }
    }

    /// Take `work` as what the record holds, telling the loaders of a
    /// changed strip.
    fn take_work(&mut self, session_id: &str, work: BackgroundWork) {
        if self.work != work {
            self.work = work;
            self.update_work(session_id);
        }
    }

    /// Take `plan` and `questions` as what the record's hook holds, filling a
    /// plan prompt with no body of its own or a question prompt's text, and
    /// telling the loaders of a changed card.
    fn take_hook(
        &mut self,
        session_id: &str,
        plan: Option<String>,
        questions: Vec<PendingQuestion>,
    ) {
        if self.pending_plan == plan && self.pending_questions == questions {
            return;
        }
        self.pending_plan = plan;
        self.pending_questions = questions;
        if self
            .screen
            .refill(self.pending_plan.as_deref(), &self.pending_questions)
        {
            self.tell(&DaemonMessage::ChatScreenChanged {
                session_id: session_id.to_owned(),
                screen: self.screen.shown.clone(),
            });
        }
    }

    /// Take `counted` as the screen's count, telling the loaders of a changed
    /// strip.
    fn take_screen_work(&mut self, session_id: &str, counted: ScreenWork) {
        if self.screen_work != Some(counted) {
            self.screen_work = Some(counted);
            self.update_work(session_id);
        }
    }

    /// Take what `agent`'s `screen` says at `now` the agent is doing, after
    /// the screen's prompt: a dialog covers the spinner row, and the agent
    /// waits on its user.
    fn take_screen_activity(
        &mut self,
        session_id: &str,
        agent: &AgentId,
        screen: &Screen,
        now: DateTime<Utc>,
    ) {
        let asks = || {
            let prompt = self.screen.shown.prompt.as_ref();
            prompt.map(|_| ActivityRow::NoSpinner)
        };
        if let Some(row) = dialogs::read_activity(agent, screen).or_else(asks) {
            self.take_activity(session_id, row, now);
        }
    }

    /// Take what the spinner `row` says at `now` the agent is doing, telling
    /// the loaders of changed words. A session whose agent has ended takes
    /// none.
    fn take_activity(&mut self, session_id: &str, row: ActivityRow, now: DateTime<Utc>) {
        if !self.stopped && self.activity.take(row, now) {
            self.update_work(session_id);
        }
    }

    /// Take what `agent`'s `screen` says at `now` of a compaction and of the
    /// command that started it; the wait it began, if any
    /// ([`Self::take_compaction`]). Called before the frame's queue is taken,
    /// which may list the command too.
    fn take_screen_compaction(
        &mut self,
        session_id: &str,
        agent: &AgentId,
        screen: &Screen,
        now: DateTime<Utc>,
    ) -> Option<u64> {
        let row = dialogs::read_compaction(agent, screen)?;
        let wait = self.take_compaction(session_id, row, now);
        if matches!(row, CompactionRow::Running { .. })
            && let Some(command) = dialogs::read_compaction_command(agent, screen)
        {
            self.hold_compaction_command(session_id, &command);
        }
        wait
    }

    /// Take what the screen's spinner `row` says at `now` of a compaction,
    /// telling the loaders of a changed strip. A row that shows none, while
    /// an entry is held for one, begins a wait for its record, which may be
    /// written a moment after the spinner goes: the number of the wait, for
    /// [`ChatMirror::start_record_wait`]. A row that shows one ends the wait.
    fn take_compaction(
        &mut self,
        session_id: &str,
        row: CompactionRow,
        now: DateTime<Utc>,
    ) -> Option<u64> {
        let before = self.compacting_since();
        self.note_compaction(row, now);
        if self.compacting_since() != before {
            self.update_work(session_id);
        }
        self.forget_settled_run();
        if self.compacting.is_some() {
            self.record_wait = None;
            return None;
        }
        if self.record_wait.is_some() || !self.pending.holds_compaction() {
            return None;
        }
        self.record_wait = Some(NEXT_COMPACTION.fetch_add(1, Ordering::Relaxed));
        self.record_wait
    }

    /// Hold the pending entry of `command`, which the screen shows started the
    /// compaction now running; the loaders hear of a new one.
    ///
    /// A count that fell while the last compaction was held as running tells
    /// the next one only once the last one's command has landed and the same
    /// command still waits; with none waiting it may be the same compaction
    /// counting anew.
    fn hold_compaction_command(&mut self, session_id: &str, command: &str) {
        let (Some(held), Some(mut run)) = (self.compacting, self.compaction_run) else {
            return;
        };
        if run.fell && self.pending.has_landed(run.number) && self.pending.has_waiting(command) {
            run = CompactionRun::new(run.seconds);
            self.compaction_run = Some(run);
        }
        let started = CompactionStart {
            run: run.number,
            since: held.since,
        };
        self.pending.hold_compaction(command, started);
        self.send_pending(session_id);
    }

    /// Wait `wait` is over: the entries held go, unless a compaction ran, or
    /// the chat started over, since it began.
    fn end_record_wait(&mut self, session_id: &str, wait: u64) {
        if self.record_wait != Some(wait) || self.compacting.is_some() {
            return;
        }
        self.pending.release_compaction();
        self.forget_settled_run();
        self.send_pending(session_id);
    }

    /// Whether the screen's last reading shows no compaction and none is held
    /// as running: the next row that shows one is another's.
    fn compaction_is_over(&self) -> bool {
        self.compacting.is_none()
            && !matches!(self.compaction_row, Some(CompactionRow::Running { .. }))
    }

    /// Forget the last compaction and the wait for its record once it is over
    /// and nothing is held for it.
    fn forget_settled_run(&mut self) {
        if self.compaction_is_over() && !self.pending.holds_compaction() {
            self.compaction_run = None;
            self.record_wait = None;
        }
    }

    /// Hold the compaction `row` says runs at `now`: its start stays where
    /// it was first seen, so its age never restarts. It ends with the
    /// spinner, or once the spinner has said something else for
    /// [`COMPACTING_WORDS_GAP`]. None runs in a session whose agent has
    /// ended.
    ///
    /// The row counts from the start of the turn, so a compaction that
    /// follows another spinner, one inside a turn, starts at `now`; any other
    /// one starts where its count says. A chat opened in the middle of a
    /// compaction inside a turn cannot tell, and shows the turn's age.
    fn note_compaction(&mut self, row: CompactionRow, now: DateTime<Utc>) {
        if self.stopped {
            self.forget_spinner();
            return;
        }
        let before = self.compaction_row.replace(row);
        if let CompactionRow::Running { seconds } = row {
            let running = self.compacting.is_some();
            self.compaction_run = Some(CompactionRun::after(self.compaction_run, seconds, running));
        }
        match (row, &mut self.compacting) {
            (CompactionRow::Running { .. }, Some(held)) => held.words_seen_at = now,
            (CompactionRow::Running { seconds }, held) => {
                let counted = match before {
                    Some(CompactionRow::OtherSpinner) => 0,
                    _ => seconds.unwrap_or(0),
                };
                *held = Some(Compacting {
                    since: seconds_before(now, counted),
                    words_seen_at: now,
                });
            }
            (CompactionRow::OtherSpinner, Some(held))
                if now - held.words_seen_at < COMPACTING_WORDS_GAP => {}
            (CompactionRow::OtherSpinner | CompactionRow::NoSpinner, held) => *held = None,
        }
    }

    /// Forget the compaction held, what the screen last said of one and the
    /// words of what the agent is doing: what follows is another
    /// conversation, transcript or run of the agent.
    fn forget_spinner(&mut self) {
        self.activity = ActivityHold::default();
        self.compacting = None;
        self.compaction_row = None;
        self.compaction_run = None;
        self.record_wait = None;
    }

    /// End the compaction held when a line's `facts` say one ended, and
    /// return whether they did. A record older than the compaction is one a
    /// forked conversation copied, which ends nothing.
    fn end_compaction(&mut self, facts: &TranscriptLineFacts) -> bool {
        let Some(held) = self.compacting else {
            return false;
        };
        let ended = facts.ends_compaction && is_of_compaction(facts.timestamp, held.since);
        if ended {
            self.compacting = None;
        }
        ended
    }

    /// When the compaction now running began.
    fn compacting_since(&self) -> Option<DateTime<Utc>> {
        self.compacting.map(|held| held.since)
    }

    /// Work out the strip again and send it to every loader when it changed.
    fn update_work(&mut self, session_id: &str) {
        let says = ScreenSays {
            counts: self.screen_work,
            compacting_since: self.compacting_since(),
            activity: self.activity.text().map(str::to_owned),
        };
        let work = chat_work(session_id, &self.work, &self.ended_tasks, says);
        if !same_work(&work, &self.work_shown) {
            self.tell_all(&work);
            self.work_shown = work;
        }
    }

    /// Send `msg` once to every loader, whatever it loaded.
    fn tell_all(&self, msg: &DaemonMessage) {
        for loader in self.loaders.values().filter(|loader| loader.loads_any()) {
            // A closed outbox is a connection already ending; its guard
            // unloads it.
            let _ = loader.out.send(msg.clone());
        }
    }

    /// Register `connection`, whose messages go to `out_tx`, as a loader of
    /// what `kind` names, and return its reply carrying `request_id`.
    fn register(
        &mut self,
        kind: LoadKind,
        session_id: &str,
        request_id: Option<String>,
        connection: u64,
        out_tx: &Outbox,
    ) -> DaemonMessage {
        let floor = self.chat.reply_floor(self.pending.len());
        let reply = match kind {
            LoadKind::Chat => self.chat_message(session_id, request_id),
            LoadKind::Summary => self.summary_message(session_id, request_id),
        };
        // A reply that is not yet the whole chat promises the whole chat
        // when the read ends, even a read that changes no row.
        if matches!(
            reply,
            DaemonMessage::Chat {
                catching_up: true,
                ..
            }
        ) {
            self.chat.stale = true;
        }
        let loader = self.loaders.entry(connection).or_insert_with(|| Loader {
            out: out_tx.clone(),
            floor,
            chat: false,
            summary: false,
        });
        match kind {
            LoadKind::Chat => {
                loader.chat = true;
                loader.floor = floor;
            }
            LoadKind::Summary => loader.summary = true,
        }
        reply
    }

    /// Send `msg` to every chat loader.
    fn tell(&self, msg: &DaemonMessage) {
        for loader in self.loaders.values().filter(|loader| loader.chat) {
            // A closed outbox is a connection already ending; its guard
            // unloads it.
            let _ = loader.out.send(msg.clone());
        }
    }

    /// Send `msg` to every summary loader.
    fn tell_summary(&self, msg: &DaemonMessage) {
        for loader in self.loaders.values().filter(|loader| loader.summary) {
            // A closed outbox is a connection already ending; its guard
            // unloads it.
            let _ = loader.out.send(msg.clone());
        }
    }

    fn has_summary_loader(&self) -> bool {
        self.loaders.values().any(|loader| loader.summary)
    }

    /// With no summary loader left, stop asking the summarizer for lines;
    /// the next summary load starts again.
    fn stop_writer_unless_loaded(&mut self) {
        if !self.has_summary_loader()
            && let Some(writer) = self.writer.as_mut()
        {
            writer.stop();
        }
    }

    /// Send every chat loader the whole chat and every summary loader every
    /// stretch line as a fresh start, which moves each chat loader's floor
    /// to the reply's first entry.
    fn reset(&mut self, session_id: &str) {
        let msg = self.chat_message(session_id, None);
        // The fresh start carries the pending entries as they stand.
        self.pending.take_unsent();
        let floor = self.chat.reply_floor(self.pending.len());
        for loader in self.loaders.values_mut().filter(|loader| loader.chat) {
            loader.floor = floor;
        }
        self.tell(&msg);
        if self.has_summary_loader() {
            let summary = self.summary_message(session_id, None);
            self.tell_summary(&summary);
        }
    }

    /// Send each chat loader what one transcript line changed: its new
    /// entries, its replacements of entries the loader holds, and the live
    /// ids that left; a loader with nothing to hear of it is sent nothing.
    /// Then send the summary loaders the stretch lines it changed.
    fn send_change(&mut self, session_id: &str, change: &Change) {
        self.send_chat_change(session_id, change);
        self.send_summary_change(session_id);
    }

    fn send_chat_change(&self, session_id: &str, change: &Change) {
        for loader in self.loaders.values().filter(|loader| loader.chat) {
            let entries: Vec<ChatEntry> = change
                .entries
                .iter()
                .zip(&change.replaces)
                .filter(|(_, at)| at.is_none_or(|at| at >= loader.floor))
                .map(|(entry, _)| entry.clone())
                .collect();
            if entries.is_empty() && change.removed.is_empty() {
                continue;
            }
            // A closed outbox is a connection already ending; its guard
            // unloads it.
            let _ = loader.out.send(DaemonMessage::ChatAppend {
                session_id: session_id.to_owned(),
                entries,
                removed: change.removed.clone(),
            });
        }
    }

    /// Send the summary loaders the stretch lines whose content changed since
    /// they were last sent, in one `SummaryAppend`; nothing when none did.
    fn send_summary_change(&mut self, session_id: &str) {
        if !self.has_summary_loader() {
            return;
        }
        let changed: Vec<StretchLine> = self
            .shown_lines(false)
            .into_iter()
            .filter(|line| self.summary_sent.get(&line.id) != Some(line))
            .collect();
        if changed.is_empty() {
            return;
        }
        for line in &changed {
            self.summary_sent.insert(line.id.clone(), line.clone());
        }
        self.tell_summary(&DaemonMessage::SummaryAppend {
            session_id: session_id.to_owned(),
            lines: changed,
        });
    }

    /// Every stretch line as one `Summary` message, which the summary
    /// loaders then hold: a reply when `request_id` is set, a fresh start
    /// for the summary loaders when it is not.
    fn summary_message(&mut self, session_id: &str, request_id: Option<String>) -> DaemonMessage {
        let lines = self.shown_lines(true);
        self.summary_sent = lines
            .iter()
            .map(|line| (line.id.clone(), line.clone()))
            .collect();
        DaemonMessage::Summary {
            session_id: session_id.to_owned(),
            lines,
            request_id,
        }
    }

    /// The stretch lines as the summary loaders are shown them, each with
    /// the summarizer's text where it wrote one for the stretch's text as it
    /// stands, after queuing the requests the lines call for (none while a
    /// read is being caught up with). `snapshot` marks a whole summary,
    /// whose requests keep to the newest closed stretches.
    fn shown_lines(&mut self, snapshot: bool) -> Vec<StretchLine> {
        let mut lines = self.chat.stretch_lines();
        let Some(writer) = self.writer.as_mut() else {
            return lines;
        };
        let stretches: HashMap<String, (String, String)> = self
            .chat
            .stretch_inputs()
            .into_iter()
            .map(|(id, input)| (id, (input_digest(&input), input)))
            .collect();
        if !self.chat.catching_up {
            let turn_ended = lines.last().is_some_and(|line| {
                matches!(
                    self.chat.get(&line.to_entry),
                    Some(ChatEntry::TurnEnd { .. })
                )
            });
            writer.schedule(self.epoch, &lines, &stretches, turn_ended, snapshot);
        }
        writer.overlay(&mut lines, &stretches);
        lines
    }

    /// The whole chat as one `Chat` message: a reply when `request_id` is
    /// set, a fresh start for the loaders when it is not.
    fn chat_message(&self, session_id: &str, request_id: Option<String>) -> DaemonMessage {
        let (entries, hidden) = self.chat.reply_with(&self.pending.entries());
        DaemonMessage::Chat {
            session_id: session_id.to_owned(),
            entries,
            hidden,
            screen: self.screen.shown.clone(),
            catching_up: request_id.is_some() && self.chat.catching_up,
            request_id,
        }
    }

    /// Take `reading` as the screen, telling the loaders when it changed
    /// more than its cursor.
    fn observe(&mut self, session_id: &str, reading: ChatScreen) {
        if self.screen.observe(
            reading,
            self.pending_plan.as_deref(),
            &self.pending_questions,
        ) {
            self.tell(&DaemonMessage::ChatScreenChanged {
                session_id: session_id.to_owned(),
                screen: self.screen.shown.clone(),
            });
        }
    }

    /// Merge the live cards the screen shows, sending them when any
    /// changed.
    fn take_live_cards(&mut self, session_id: &str, cards: Vec<ChatEntry>) {
        if self.chat.merge_cards(cards) {
            self.flush_live(session_id);
        }
    }

    /// Show the narrated reply `text` the screen shows over the open calls,
    /// whose cards a new one sends again below it.
    fn take_narrated_reply(&mut self, session_id: &str, text: String) {
        if self.chat.merge_reply(text) {
            self.flush_live(session_id);
        }
    }

    /// Send the live entries changed since they were last sent, in one append
    /// that also removes the cards among them that go to the end.
    fn flush_live(&mut self, session_id: &str) {
        let entries = self.chat.take_changed_live();
        let moved = self.chat.take_moved();
        if !entries.is_empty() {
            let mut removed = moved;
            removed.extend(self.pending.take_dropped());
            self.tell(&DaemonMessage::ChatAppend {
                session_id: session_id.to_owned(),
                entries,
                removed,
            });
        }
    }
}

/// The status watcher's hand-off of each screen it reads to the chat mirror.
#[derive(Clone)]
pub struct ChatTap {
    mirror: ChatMirror,
    session_id: String,
    agent: AgentId,
}

impl ChatTap {
    /// Give the mirror `screen`, read under its grid lock: a session nobody
    /// loaded costs a lookup and nothing is parsed; a loaded one's loaders
    /// hear of a change.
    pub fn observe(&self, screen: &Screen) {
        let mut sessions = lock(&self.mirror.inner.sessions);
        let Some(mirror) = sessions.get_mut(&self.session_id) else {
            return;
        };
        if let Some(reading) = dialogs::read(&self.agent, screen) {
            mirror.observe(&self.session_id, reading);
        }
        // A frame that shows no count (a dialog is up) keeps the last one.
        if let Some(counted) = dialogs::read_work(&self.agent, screen) {
            mirror.take_screen_work(&self.session_id, counted);
        }
        let now = Utc::now();
        let wait = mirror.take_screen_compaction(&self.session_id, &self.agent, screen, now);
        self.mirror.start_record_wait(&self.session_id, wait);
        mirror.take_screen_activity(&self.session_id, &self.agent, screen, now);
        if let Some(queue) = dialogs::read_queue(&self.agent, screen) {
            mirror.take_queue(&self.session_id, queue);
        }
        self.observe_reply(mirror, screen);
        let cards = dialogs::read_live_cards(&self.agent, screen);
        // Reading the view costs a parse: only cards the chat would take
        // are worth it.
        if !mirror.chat.would_take(&cards) {
            return;
        }
        if !self.subagent_in_view(screen) {
            mirror.take_live_cards(&self.session_id, cards);
        }
    }

    /// Give `mirror` the narrated reply `screen` shows over the calls the chat
    /// holds open. With none open nothing is parsed, and a screen that shows no
    /// such reply changes nothing: one that scrolled off stays in the chat.
    fn observe_reply(&self, mirror: &mut SessionMirror, screen: &Screen) {
        if mirror.chat.first_open_call().is_none() {
            return;
        }
        let Some(text) = dialogs::read_narrated_reply(&self.agent, screen) else {
            return;
        };
        if mirror.chat.wants_reply(&text) && !self.subagent_in_view(screen) {
            mirror.take_narrated_reply(&self.session_id, text);
        }
    }

    /// Whether `screen` shows a subagent's view: its own work, not the main
    /// conversation's.
    fn subagent_in_view(&self, screen: &Screen) -> bool {
        dialogs::read_view(&self.agent, screen).is_some_and(|view| view.agent_in_view.is_some())
    }
}

/// Whether two `ChatWork` messages show the same strip.
fn same_work(a: &DaemonMessage, b: &DaemonMessage) -> bool {
    match (a, b) {
        (
            DaemonMessage::ChatWork {
                subagents,
                shells,
                wakeup_at,
                compacting_since,
                activity,
                ..
            },
            DaemonMessage::ChatWork {
                subagents: other_subagents,
                shells: other_shells,
                wakeup_at: other_wakeup,
                compacting_since: other_compacting,
                activity: other_activity,
                ..
            },
        ) => {
            subagents == other_subagents
                && shells == other_shells
                && wakeup_at == other_wakeup
                && compacting_since == other_compacting
                && activity == other_activity
        }
        _ => false,
    }
}

/// Unloads every chat its connection loaded when dropped, on every way out
/// of the connection.
pub struct ChatLoadGuard {
    mirror: ChatMirror,
    connection: u64,
}

impl Drop for ChatLoadGuard {
    fn drop(&mut self) {
        self.mirror.connection_closed(self.connection);
    }
}

/// The screen a session's chat shows, and the id of the prompt on it.
struct ScreenState {
    /// The last reading as the agent's plugin read it, before the plan fill.
    reading: ChatScreen,
    shown: ChatScreen,
    /// What makes the prompt on screen the same prompt, while one is.
    identity: Option<u64>,
    prompt_id: String,
}

impl Default for ScreenState {
    fn default() -> Self {
        Self {
            reading: ChatScreen {
                composer: ComposerState::Unknown,
                prompt: None,
            },
            shown: ChatScreen {
                composer: ComposerState::Unknown,
                prompt: None,
            },
            identity: None,
            prompt_id: String::new(),
        }
    }
}

impl ScreenState {
    /// Take `reading` as the screen, giving its prompt the id the same prompt
    /// had (a new one for a new prompt), and show it with the hook's `plan` and
    /// `questions` filled in; whether what the loaders see changed more than the
    /// prompt's cursor.
    fn observe(
        &mut self,
        mut reading: ChatScreen,
        plan: Option<&str>,
        questions: &[PendingQuestion],
    ) -> bool {
        match reading.prompt.as_mut() {
            Some(prompt) => {
                let identity = dialogs::prompt_identity(prompt);
                if self.identity != Some(identity) {
                    self.identity = Some(identity);
                    self.prompt_id = format!("p{}", NEXT_PROMPT.fetch_add(1, Ordering::Relaxed));
                }
                prompt.id.clone_from(&self.prompt_id);
            }
            None => self.identity = None,
        }
        let changed = self.show_filled(&reading, plan, questions);
        self.reading = reading;
        changed
    }

    /// Show the last reading again with the hook's `plan` and `questions`
    /// filled in; whether what the loaders see changed more than the prompt's
    /// cursor.
    fn refill(&mut self, plan: Option<&str>, questions: &[PendingQuestion]) -> bool {
        let reading = self.reading.clone();
        self.show_filled(&reading, plan, questions)
    }

    /// Show `reading` with the hook's `plan` and `questions` filled in;
    /// whether what the loaders see changed more than the prompt's cursor.
    fn show_filled(
        &mut self,
        reading: &ChatScreen,
        plan: Option<&str>,
        questions: &[PendingQuestion],
    ) -> bool {
        let shown = filled(reading, plan, questions);
        let changed = !same_but_cursor(&shown, &self.shown);
        self.shown = shown;
        changed
    }
}

/// `reading` with the hook's text drawn in: a plan prompt whose own body is
/// empty takes the plan text as its body and, with no subject of its own, the
/// plan's first non-blank line, without a Markdown heading's marks, as its
/// subject; a question prompt takes the hook question it asks ([`card_asks`])
/// whole as its subject, and that question's descriptions
/// ([`fill_descriptions`]). Every other reading is shown as it is.
fn filled(reading: &ChatScreen, plan: Option<&str>, questions: &[PendingQuestion]) -> ChatScreen {
    let mut screen = reading.clone();
    let Some(prompt) = screen.prompt.as_mut() else {
        return screen;
    };
    if prompt.kind == ChatPromptKind::Plan
        && prompt.body.is_empty()
        && let Some(plan) = plan
    {
        plan.clone_into(&mut prompt.body);
        if prompt.subject.trim().is_empty()
            && let Some(line) = plan
                .lines()
                .map(|line| heading_text(line).trim())
                .find(|line| !line.is_empty())
        {
            line.clone_into(&mut prompt.subject);
        }
    }
    if prompt.kind == ChatPromptKind::Question
        && let Some(asked) = questions
            .iter()
            .find(|asked| card_asks(prompt, &asked.question))
    {
        asked.question.clone_into(&mut prompt.subject);
        fill_descriptions(prompt, asked);
    }
    screen
}

/// `line` without the Markdown heading it opens with: a run of `#`s, up to
/// three spaces in (a tab is not one of those spaces), followed by whitespace
/// or by nothing else. A line whose marks begin a word ("#hashtag") or that is
/// indented like code keeps them.
fn heading_text(line: &str) -> &str {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return line;
    }
    let rest = &line[indent..];
    let after = rest.trim_start_matches('#');
    if after.len() == rest.len() {
        return line;
    }
    if after.is_empty() {
        return "";
    }
    if after.starts_with([' ', '\t']) {
        return after.trim_start_matches([' ', '\t']);
    }
    line
}

/// Whether the question card `prompt` asks `asked`, whitespace aside: a card
/// read with its tab bar shows the whole question, one read without it the
/// rows the grid still shows, which are the question's end. The screen joins
/// a token hard-wrapped over two rows with a space, which this ignores.
fn card_asks(prompt: &ChatPrompt, asked: &str) -> bool {
    if prompt.questions.is_empty() {
        return shows_the_end_of(&prompt.subject, asked);
    }
    let shown = without_whitespace(&prompt.subject);
    !shown.is_empty() && shown == without_whitespace(asked)
}

/// Give each of `prompt`'s options that shows a description the description
/// `asked` holds for the option with the same label, when the two match
/// whitespace aside: the hook's is the text unwrapped.
fn fill_descriptions(prompt: &mut ChatPrompt, asked: &PendingQuestion) {
    for option in &mut prompt.options {
        let Some(shown) = option.description.as_mut() else {
            continue;
        };
        let label = without_whitespace(&option.label);
        let hook = asked
            .options
            .iter()
            .zip(&asked.option_descriptions)
            .find(|(asked_label, _)| without_whitespace(asked_label) == label)
            .map(|(_, description)| description);
        if let Some(description) = hook
            && !description.is_empty()
            && without_whitespace(description) == without_whitespace(shown)
        {
            description.clone_into(shown);
        }
    }
}

/// Whether `shown` is the end of `asked` once whitespace is dropped from both:
/// the rows a dialog read without its tab bar still shows are the tail of the
/// question it asks, hard-wrapped mid-token where a token outgrew a row.
pub(crate) fn shows_the_end_of(shown: &str, asked: &str) -> bool {
    let shown = without_whitespace(shown);
    !shown.is_empty() && without_whitespace(asked).ends_with(shown.as_str())
}

/// `text` with all whitespace removed: a token longer than a row is hard-wrapped
/// on screen, so joining the rows puts a space inside it.
pub(crate) fn without_whitespace(text: &str) -> String {
    text.split_whitespace().collect()
}

fn same_but_cursor(a: &ChatScreen, b: &ChatScreen) -> bool {
    // Outside a multi-select question an option is selected where the
    // cursor is, so its mark moves with the cursor. A model picker keeps
    // both: its card fills the highlighted row. So does a question whose
    // options carry previews: its card shows the cursor's option's preview.
    // So does an overlay offering options: its card fills the cursor's row.
    let without_cursor = |prompt: &ChatPrompt| {
        let fills_row = prompt.kind == ChatPromptKind::ModelPicker
            || prompt.preview.is_some()
            || (prompt.kind == ChatPromptKind::Overlay && prompt.options.len() > 1);
        if fills_row {
            return prompt.clone();
        }
        let mut prompt = prompt.clone();
        prompt.cursor = None;
        if !prompt.multi {
            for option in &mut prompt.options {
                option.selected = false;
            }
        }
        prompt
    };
    a.composer == b.composer
        && a.prompt.as_ref().map(without_cursor) == b.prompt.as_ref().map(without_cursor)
}

/// A chat's entries in transcript order, and its answers still arriving.
/// The default is a chat with nothing left to read.
#[derive(Default)]
pub(crate) struct ChatState {
    /// The row the chat starts with, kept when the transcript restarts.
    head: Option<ChatEntry>,
    entries: Vec<ChatEntry>,
    /// Each entry's place in `entries`, by id.
    index: HashMap<String, usize>,
    /// Each entry's time, by id: the time of the transcript line that first
    /// wrote it, kept through its replacements.
    times: HashMap<String, Option<DateTime<Utc>>>,
    /// The ids of the entries that began a turn: each prompt line's first
    /// entry, a user message or a row such as a `!` command's.
    turn_starts: HashSet<String>,
    /// The ids of the turn starts written since the transcript's last rewind
    /// record, oldest first: the next one drops what each of them forks off.
    marker_starts: Vec<String>,
    /// The ids of the answers the agent never sent as live lines (narrated
    /// replies), which no live piece is compared with.
    unstreamed: HashSet<String>,
    /// How many transcript lines this read has applied: the place of the
    /// newest one in file order.
    lines_read: usize,
    /// The place in file order of each record this read has seen whose line
    /// carried a record id, by that id: the fork a rewind goes back to is
    /// found here.
    record_at: HashMap<String, usize>,
    /// The record that first wrote each entry, by entry id, for the entries
    /// a line with a record id wrote; the others have no place and a rewind's
    /// fork never drops them.
    produced: HashMap<String, Producer>,
    /// The id of the prompt whose turn the transcript is in.
    turn_prompt: Option<String>,
    /// How many answers the transcript wrote in each prompt's turn.
    answered: HashMap<String, usize>,
    /// Whether the transcript's first read (or the read after a restart) is
    /// still being applied: its lines are not sent one by one, and live
    /// lines wait in `held`, since their place in the turn is known only
    /// once that read's answers are counted.
    catching_up: bool,
    /// The live lines that arrived while catching up, a seed's among them,
    /// with their places, in arrival order.
    held: Vec<PlacedLine>,
    /// Whether the loaders show a chat this one no longer extends, so the
    /// end of the read sends it whole.
    stale: bool,
    /// The answers still arriving and the cards of work running before the
    /// transcript holds it, in the order each first came.
    live: Vec<LiveItem>,
    /// Whether the transcript has named a call as it started. Its cards come
    /// from there from then on, and the screen's are not taken.
    names_calls: bool,
    /// The place the next live message of each prompt's turn takes when its
    /// line has none (a turn the live lines did not see begin): the turn's
    /// answers already written when its first such message came, then one
    /// more per message, and never below the answers written by the time the
    /// message comes. A placed line takes its own place and moves this past
    /// it, so a later unplaced message never reuses a held place.
    live_next: HashMap<String, usize>,
    /// The keys of live messages whose transcript answer has landed.
    finished: HashSet<String>,
    /// The prompts whose turn a later prompt ended; their live pieces are
    /// dropped. A rewind's pruning keeps them, so a kept line of an ended
    /// prompt never comes back; a restart or a switch clears them with the
    /// rest of the chat.
    ended_prompts: HashSet<String>,
    /// The keys of live messages and cards changed since they were last
    /// sent.
    changed: HashSet<String>,
    /// The cards of open calls that a new live answer or narrated reply went
    /// above since the last send, which the next append names in `removed`
    /// so that a client draws them after it. In the order they are drawn.
    moved: Vec<String>,
    /// The eval number and description of each script the transcript has
    /// carried; the screen's card of one is not taken. Both, since a new
    /// agent process numbers its scripts anew.
    landed_scripts: HashSet<(u32, String)>,
    /// The eval number and description of each live card that left; the
    /// screen's card of one is not taken again.
    ended_cards: HashSet<(u32, String)>,
    /// The letters of the narrated reply last refused or last to leave, which
    /// the screen may go on showing: it is not taken again. Empty for none.
    refused_reply: String,
    /// What the plugin keeps between the transcript's lines (such as which
    /// script a later call belongs to); made by the plugin on the first line
    /// read, and gone with the rest of the chat when the transcript restarts
    /// or the session switches conversation.
    context: Option<Box<dyn Any + Send>>,
}

/// What a new live message's piece with no place is to the answers its turn
/// has landed.
enum Unplaced {
    /// The first piece of a late copy of one of them.
    LandedCopy,
    /// Text one of them may hold, blank or a later piece's: a later piece of
    /// its message decides.
    Untold,
    /// None of them.
    NewMessage,
}

/// One answer still arriving, or one card of work running, in its prompt's
/// turn.
struct LiveItem {
    key: String,
    prompt: String,
    body: LiveBody,
}

/// What a live item holds.
enum LiveBody {
    /// An answer's pieces by their place in the message, and its place among
    /// the messages of its prompt's turn.
    Answer {
        ordinal: usize,
        pieces: BTreeMap<u64, String>,
    },
    /// A card the screen shows running, and its script's eval number.
    Card { eval: u32, entry: Box<ChatEntry> },
    /// The card of a call the transcript says has started, shown until the
    /// call's own record lands under the same id.
    Call { entry: Box<ChatEntry> },
    /// A reply the agent sends no live line for, as the screen shows it over
    /// the calls of its message. At most one, before the cards of those calls.
    Reply { text: String },
}

impl LiveItem {
    /// The id the item is sent under: `live:` and its key for an answer or a
    /// narrated reply, the card's own id for a card.
    fn id(&self) -> String {
        match &self.body {
            LiveBody::Answer { .. } | LiveBody::Reply { .. } => format!("live:{}", self.key),
            LiveBody::Card { .. } | LiveBody::Call { .. } => self.key.clone(),
        }
    }

    /// The item as it stands: an answer's pieces in index order with nothing
    /// between them, since each piece carries its own line breaks; a card as
    /// the screen showed it last, or as the transcript started it.
    fn entry(&self) -> ChatEntry {
        match &self.body {
            LiveBody::Answer { pieces, .. } => ChatEntry::Answer {
                id: self.id(),
                text: pieces.values().map(String::as_str).collect(),
                live: true,
            },
            LiveBody::Reply { text } => ChatEntry::Answer {
                id: self.id(),
                text: text.clone(),
                live: true,
            },
            LiveBody::Card { entry, .. } | LiveBody::Call { entry } => entry.as_ref().clone(),
        }
    }

    /// Whether it is an answer with no text yet.
    fn is_blank_answer(&self) -> bool {
        match &self.body {
            LiveBody::Answer { pieces, .. } => pieces.values().all(|piece| piece.trim().is_empty()),
            LiveBody::Card { .. } | LiveBody::Call { .. } | LiveBody::Reply { .. } => false,
        }
    }

    /// Whether it is the card of a call the transcript says has started.
    fn is_open_call(&self) -> bool {
        matches!(self.body, LiveBody::Call { .. })
    }

    /// The text of a narrated reply; `None` for any other item.
    fn narrated_text(&self) -> Option<&str> {
        match &self.body {
            LiveBody::Reply { text } => Some(text),
            LiveBody::Answer { .. } | LiveBody::Card { .. } | LiveBody::Call { .. } => None,
        }
    }

    /// The eval number of a screen card's script; `None` for an answer, a
    /// narrated reply and a started call.
    fn card_eval(&self) -> Option<u32> {
        match self.body {
            LiveBody::Card { eval, .. } => Some(eval),
            LiveBody::Answer { .. } | LiveBody::Call { .. } | LiveBody::Reply { .. } => None,
        }
    }

    /// The eval number and description of a screen card's script; `None` for
    /// an answer, a narrated reply and a started call.
    fn card_script(&self) -> Option<(u32, String)> {
        match &self.body {
            LiveBody::Card { entry, .. } => card_script(entry),
            LiveBody::Answer { .. } | LiveBody::Call { .. } | LiveBody::Reply { .. } => None,
        }
    }
}

/// The transcript record that first wrote an entry: its place in file order,
/// and the record it follows.
#[derive(Debug, Clone)]
struct Producer {
    at: usize,
    parent: Option<String>,
}

/// What one transcript line changed: the entries to send, new or replacing,
/// and the live entries that left.
#[derive(Default)]
pub(crate) struct Change {
    pub(crate) entries: Vec<ChatEntry>,
    /// For each of `entries`, the place of the entry it replaces; `None` for
    /// a new one.
    pub(crate) replaces: Vec<Option<usize>>,
    pub(crate) removed: Vec<String>,
}

impl ChatState {
    /// A chat opening with `head`, `catching_up` while a transcript's first
    /// read is still to be applied.
    pub(crate) fn starting_with(head: Option<ChatEntry>, catching_up: bool) -> Self {
        let mut chat = Self {
            catching_up,
            ..Self::default()
        };
        if let Some(head) = &head {
            chat.push(head.clone());
        }
        chat.head = head;
        chat
    }

    /// The file started over: everything read from it goes, and the read
    /// that restarted it ends by sending the chat whole.
    fn restart(&mut self) {
        *self = Self::starting_with(self.head.take(), true);
        self.stale = true;
    }

    /// The transcript's record says the conversation was rewound to before
    /// `message` was sent: the last turn that message began and every entry
    /// after it go, except the newest turn's own first entry, which the
    /// transcript wrote before the record. The state of the dropped turns is
    /// pruned, and the chat is stale, so its loaders are sent it whole.
    /// Whether anything went; a chat with no turn start, or a message no turn
    /// before the newest one began with, changes nothing.
    fn rewind(&mut self, message: &str, age: Option<RestoreAge>) -> bool {
        let Some(keep) = self.newest_turn() else {
            debug!(message, "chat mirror: the chat began no turn to keep");
            return false;
        };
        let Some(target) = self.last_turn_of(message, keep, age) else {
            debug!(
                message,
                "chat mirror: no turn before the newest one names the message"
            );
            return false;
        };
        self.entries.drain(target..keep);
        self.prune_turns();
        self.context = None;
        self.stale = true;
        true
    }

    /// The transcript's record says the conversation was rewound: each turn
    /// written since the last such record whose record follows an earlier
    /// record, the fork, drops every entry a record after the fork and before
    /// that turn wrote, as [`ChatState::rewind`] drops them. The spans are all
    /// found before anything goes, so a later prompt continuing from the
    /// re-sent turn still lets the re-sent turn's fork apply. Entries with no
    /// place stay. Whether anything went; turns with no parent, a parent this
    /// read has not seen, or nothing between change nothing.
    fn rewind_at_fork(&mut self) -> bool {
        let starts = std::mem::take(&mut self.marker_starts);
        let spans: Vec<(usize, usize)> =
            starts.iter().filter_map(|id| self.fork_span(id)).collect();
        if spans.is_empty() {
            return false;
        }
        let before = self.entries.len();
        let produced = &self.produced;
        self.entries.retain(|entry| {
            !entry_id(entry)
                .and_then(|id| produced.get(id))
                .is_some_and(|producer| {
                    spans
                        .iter()
                        .any(|&(fork, start)| fork < producer.at && producer.at < start)
                })
        });
        if self.entries.len() == before {
            debug!(
                ?spans,
                "chat mirror: nothing lies between a fork and the turn that follows it"
            );
            return false;
        }
        self.prune_turns();
        self.context = None;
        self.stale = true;
        true
    }

    /// The places in file order of the fork the record that wrote turn start
    /// `id` follows and of that record, when both are known.
    fn fork_span(&self, id: &str) -> Option<(usize, usize)> {
        let producer = self.produced.get(id)?;
        let fork = *self.record_at.get(producer.parent.as_deref()?)?;
        Some((fork, producer.at))
    }

    /// The place of the newest entry that began a turn: the turn the rewind
    /// keeps. The user usually re-sends the restored message, so the newest
    /// turn holds the target's own words too.
    fn newest_turn(&self) -> Option<usize> {
        (0..self.entries.len())
            .rev()
            .find(|&at| entry_id(&self.entries[at]).is_some_and(|id| self.turn_starts.contains(id)))
    }

    /// The place of the entry before `keep` that began a turn the restored
    /// `message` names: the same words, or — when the choice screen cut the
    /// message with `…` — the same opening, with whitespace counted as one
    /// space either way. Among several such turns, the one whose time lies
    /// closest to the restore's `age`; the newest with no age, on a tie, or
    /// when a turn has no time.
    fn last_turn_of(&self, message: &str, keep: usize, age: Option<RestoreAge>) -> Option<usize> {
        let target = message.trim();
        let cut = target.strip_suffix('…');
        let copies: Vec<usize> = self.entries[..keep]
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(at, entry)| {
                let id = entry_id(entry)?;
                let ChatEntry::User { text, .. } = entry else {
                    return None;
                };
                (self.turn_starts.contains(id) && user_turn_matches(text, target, cut))
                    .then_some(at)
            })
            .collect();
        let newest = *copies.first()?;
        if copies.len() == 1 {
            return Some(newest);
        }
        let closest = age.and_then(|age| self.closest_to(&copies, age));
        if closest.is_none() {
            debug!(
                message,
                "chat mirror: the restore's age names no one copy; the newest goes"
            );
        }
        Some(closest.unwrap_or(newest))
    }

    /// The one place among `copies` whose turn was sent nearest the span
    /// the restore's age row names, from `age` to `age + unit` (with
    /// [`AGE_SLACK`]) before the row was read; `None` on a tie or when a copy
    /// has no time.
    fn closest_to(&self, copies: &[usize], age: RestoreAge) -> Option<usize> {
        let low = i64::try_from(age.age.as_millis()).ok()?;
        let high = low.checked_add(i64::try_from((age.unit + AGE_SLACK).as_millis()).ok()?)?;
        let mut gaps = Vec::with_capacity(copies.len());
        for &at in copies {
            let sent = (*self.times.get(entry_id(&self.entries[at])?)?)?;
            let elapsed = age.at.signed_duration_since(sent).num_milliseconds();
            let gap = if elapsed < low {
                low.abs_diff(elapsed)
            } else if elapsed >= high {
                elapsed.abs_diff(high)
            } else {
                0
            };
            gaps.push((gap, at));
        }
        let best = gaps.iter().map(|&(gap, _)| gap).min()?;
        let mut winners = gaps.iter().filter(|&&(gap, _)| gap == best);
        let (_, first) = winners.next()?;
        winners.next().is_none().then_some(*first)
    }

    /// Rebuild `index` from the entries left, and keep only what still names
    /// them or the turn the chat is in: a dropped turn's answers, live
    /// answers and times go with it. The ended prompts stay, so a kept live
    /// line of one never comes back.
    fn prune_turns(&mut self) {
        self.index = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(at, entry)| Some((entry_id(entry)?.to_owned(), at)))
            .collect();
        self.times.retain(|id, _| self.index.contains_key(id));
        self.turn_starts.retain(|id| self.index.contains_key(id));
        self.unstreamed.retain(|id| self.index.contains_key(id));
        self.forget_dropped_producers();
        let turn = self.turn_prompt.clone();
        self.answered
            .retain(|prompt, _| Some(prompt) == turn.as_ref());
        let (kept, dropped): (Vec<LiveItem>, Vec<LiveItem>) = std::mem::take(&mut self.live)
            .into_iter()
            .partition(|live| Some(&live.prompt) == turn.as_ref());
        self.live = kept;
        self.ended_cards
            .extend(dropped.iter().filter_map(LiveItem::card_script));
        self.live_next
            .retain(|prompt, _| Some(prompt) == turn.as_ref());
        self.finished.clear();
        self.changed.clear();
        self.moved.clear();
        self.refused_reply.clear();
    }

    /// Forget the producers of entries that went. The places of records stay
    /// until the transcript restarts or the session switches conversation: a
    /// rewind's fork is often a record that wrote no entry, placed before
    /// every entry.
    fn forget_dropped_producers(&mut self) {
        self.produced.retain(|id, _| self.index.contains_key(id));
    }

    /// Note the place of one transcript line in file order, and of its
    /// record when it carries an id; the line's place when it does.
    fn note_record(&mut self, facts: &TranscriptLineFacts) -> Option<usize> {
        self.lines_read += 1;
        let uuid = facts.uuid.clone()?;
        self.record_at.entry(uuid).or_insert(self.lines_read);
        Some(self.lines_read)
    }

    /// Note that the record at `at` in file order wrote entry `id`, unless a
    /// record wrote it before; nothing for a line with no record id.
    fn note_producer(&mut self, id: &str, at: Option<usize>, facts: &TranscriptLineFacts) {
        let Some(at) = at else {
            return;
        };
        self.produced
            .entry(id.to_owned())
            .or_insert_with(|| Producer {
                at,
                parent: facts.parent_uuid.clone(),
            });
    }

    /// The read being caught up with ended: the held live lines take their
    /// places, before the cards of the calls it left open. Returns whether the
    /// loaders must be sent the chat whole, which then carries every live
    /// answer and card.
    fn catch_up(&mut self) -> bool {
        self.catching_up = false;
        let calls = std::mem::take(&mut self.live);
        for line in std::mem::take(&mut self.held) {
            self.merge_live(line);
        }
        self.live.extend(calls);
        let stale = std::mem::take(&mut self.stale);
        if stale {
            self.changed.clear();
            self.moved.clear();
        }
        stale
    }

    /// The user messages the chat ends in, oldest first, with no answer or
    /// work among or after them: thinking and a live answer with no text yet
    /// are neither.
    fn last_prompts(&self) -> Vec<&str> {
        let mut run = Vec::new();
        if !self.live.iter().all(LiveItem::is_blank_answer) {
            return run;
        }
        for entry in self.entries.iter().rev() {
            match entry {
                ChatEntry::User { text, .. } => run.push(text.as_str()),
                ChatEntry::Thinking { .. } => {}
                _ => break,
            }
        }
        run.reverse();
        run
    }

    fn get(&self, id: &str) -> Option<ChatEntry> {
        let at = *self.index.get(id)?;
        self.entries.get(at).cloned()
    }

    /// Apply one transcript line: each entry it yields replaces the one with
    /// its id or goes at the end, and a new answer takes the place of the
    /// live message it is the transcript's copy of. A new prompt or an
    /// interrupt notice ends the turn before it and the live answers of the
    /// prompts before it, and a prompt's first entry begins a turn. A new turn
    /// end ends the live answers of its prompt. A call the line says has
    /// started is shown live until its own record lands.
    fn apply_line(
        &mut self,
        plugin: &dyn AgentPlugin,
        line: &str,
        facts: &TranscriptLineFacts,
    ) -> Change {
        let mut change = Change::default();
        let at = self.note_record(facts);
        if facts.is_user_prompt || facts.is_interrupt {
            if let Some(previous) = self.turn_prompt.take()
                && facts.prompt_id.as_ref() != Some(&previous)
            {
                self.ended_prompts.insert(previous);
            }
            self.turn_prompt.clone_from(&facts.prompt_id);
            change.removed = self.end_live_before(facts.prompt_id.as_deref());
        }
        self.take_call_facts(facts, &mut change.removed);
        let mut starts_turn = facts.is_user_prompt;
        let mut context = self
            .context
            .take()
            .unwrap_or_else(|| plugin.new_chat_context());
        let produced = plugin.chat_entries(line, &|id| self.get(id), context.as_mut());
        self.context = Some(context);
        for mut entry in produced {
            let Some(id) = entry_id(&entry).map(str::to_owned) else {
                continue;
            };
            self.time_script(&id, &mut entry, facts.timestamp);
            self.note_producer(&id, at, facts);
            if starts_turn {
                starts_turn = false;
                self.turn_starts.insert(id.clone());
                self.marker_starts.push(id.clone());
            }
            let had_result = self.has_result(&id);
            let replaces = self.upsert(id, &entry, facts, &mut change.removed);
            change
                .removed
                .extend(self.script_landed(&entry, had_result));
            if replaces.is_none()
                && matches!(entry, ChatEntry::TurnEnd { .. })
                && let Some(prompt) = self.turn_prompt.clone()
            {
                change.removed.extend(self.end_turn_live(&prompt));
            }
            change.entries.push(entry);
            change.replaces.push(replaces);
        }
        change
    }

    /// Take what a line says of the calls still open: an interrupt ends them,
    /// also one that names the prompt whose turn it ended, and a call that
    /// started gets its card. From the first such call on the transcript names
    /// them all, so the screen's cards leave. The ids that left go to
    /// `removed`.
    fn take_call_facts(&mut self, facts: &TranscriptLineFacts, removed: &mut Vec<String>) {
        if facts.is_interrupt {
            removed.extend(self.end_calls());
        }
        let Some(entry) = &facts.started_call else {
            return;
        };
        self.names_calls = true;
        removed.extend(self.end_live_where(|live| live.card_eval().is_some()));
        self.merge_call(entry);
    }

    /// Show the card of a call that started in the current turn, unless the
    /// chat holds the call already: its record is sometimes written first.
    fn merge_call(&mut self, entry: &ChatEntry) {
        let Some(id) = entry_id(entry) else {
            return;
        };
        let Some(prompt) = self.open_turn().cloned() else {
            return;
        };
        if self.index.contains_key(id) || self.live.iter().any(|live| live.key == id) {
            return;
        }
        self.changed.insert(id.to_owned());
        self.live.push(LiveItem {
            key: id.to_owned(),
            prompt,
            body: LiveBody::Call {
                entry: Box::new(entry.clone()),
            },
        });
        self.stale |= self.catching_up;
    }

    /// The cards of the calls still open leave, finished, and the narrated
    /// reply over them with them; their ids.
    fn end_calls(&mut self) -> Vec<String> {
        self.end_live_where(|live| live.is_open_call() || live.narrated_text().is_some())
    }

    /// The card of the first call still open, once the chat is caught up: the
    /// screen is read for a narrated reply only while there is one.
    fn first_open_call(&self) -> Option<&LiveItem> {
        if self.catching_up {
            return None;
        }
        self.live.iter().find(|live| live.is_open_call())
    }

    /// Whether `text`, a narrated reply the screen shows, is to be shown over
    /// the first open call: it is not shown already, no answer of the chat
    /// is its copy (the screen still draws an earlier message's) and the answer
    /// of that call's message has not landed. A text refused for an answer is
    /// kept, so that an unchanged screen is told by one comparison.
    fn wants_reply(&mut self, text: &str) -> bool {
        let Some(key) = self.first_open_call().map(|call| reply_key(&call.key)) else {
            return false;
        };
        let words = letters(text);
        if words.is_empty() || words == self.refused_reply || self.finished.contains(&key) {
            return false;
        }
        let mut shown = self.live.iter().filter_map(LiveItem::narrated_text);
        if shown.any(|shown| letters(shown) == words) {
            return false;
        }
        let held = self.entries.iter().any(|entry| match entry {
            ChatEntry::Answer { text, .. } => same_reply(&drawn_letters(text), &words),
            _ => false,
        });
        if held {
            self.refused_reply = words;
        }
        !held
    }

    /// Show the narrated reply `text` before the cards of the open calls, in
    /// place of the one shown there, whose drawing it goes on with. False
    /// with no open call, which shows nothing.
    fn merge_reply(&mut self, text: String) -> bool {
        let Some(call) = self.first_open_call() else {
            return false;
        };
        let (key, prompt) = (reply_key(&call.key), call.prompt.clone());
        let body = LiveBody::Reply { text };
        let mut shown = self.live.iter_mut();
        if let Some(live) = shown.find(|live| live.narrated_text().is_some()) {
            live.body = body;
            self.changed.insert(live.key.clone());
            return true;
        }
        self.insert_above_calls(LiveItem { key, prompt, body });
        true
    }

    /// Put the new live answer `item` above the cards of the open calls, as the
    /// answer of their message. Below them when one stands there already: it
    /// is a later message's then, and the records of the calls are still to be
    /// read.
    fn insert_answer(&mut self, item: LiveItem) {
        let mut above = self.live.iter().take_while(|live| !live.is_open_call());
        let answered = above
            .any(|live| matches!(live.body, LiveBody::Answer { .. }) && !live.is_blank_answer());
        if answered {
            self.changed.insert(item.key.clone());
            self.live.push(item);
        } else {
            self.insert_above_calls(item);
        }
    }

    /// Put the new `item` after everything live but the cards of the open
    /// calls, which go below it.
    fn insert_above_calls(&mut self, item: LiveItem) {
        let (calls, mut live): (Vec<LiveItem>, Vec<LiveItem>) = std::mem::take(&mut self.live)
            .into_iter()
            .partition(LiveItem::is_open_call);
        for call in &calls {
            let id = call.id();
            self.changed.insert(call.key.clone());
            if !self.moved.contains(&id) {
                self.moved.push(id);
            }
        }
        self.changed.insert(item.key.clone());
        live.push(item);
        live.extend(calls);
        self.live = live;
    }

    /// The moved cards the next append names, leaving out each one whose call
    /// is no longer open: what ended it has named it already, and naming it
    /// again would remove its record's row.
    fn take_moved(&mut self) -> Vec<String> {
        let mut moved = std::mem::take(&mut self.moved);
        moved.retain(|id| {
            self.live
                .iter()
                .any(|live| live.is_open_call() && live.key == *id)
        });
        moved
    }

    /// New entry `id` landed: the narrated reply leaves, finished, when the
    /// entry is an answer the agent sent no live line for, which is the
    /// transcript's copy of it, or the record of the call it was shown over.
    /// Its id.
    fn reply_landed(
        &mut self,
        id: &str,
        entry: &ChatEntry,
        facts: &TranscriptLineFacts,
    ) -> Vec<String> {
        let answer = matches!(entry, ChatEntry::Answer { .. }) && facts.unstreamed_answer;
        if answer && let Some(key) = self.first_open_call().map(|call| reply_key(&call.key)) {
            self.finished.insert(key);
        }
        let key = reply_key(id);
        self.end_live_where(|live| live.narrated_text().is_some() && (answer || live.key == key))
    }

    /// The record of call `id` landed: its live card leaves, and the id is
    /// returned, so that the append carrying the record names it in both lists
    /// and a client draws it at the end. A card that left earlier (the agent
    /// stopped before its last lines were read) is named too, since a client
    /// refuses an id that left otherwise.
    fn call_landed(&mut self, id: &str) -> Option<String> {
        let open = self
            .live
            .iter()
            .position(|live| live.key == id && matches!(live.body, LiveBody::Call { .. }));
        if let Some(at) = open {
            let live = self.live.remove(at);
            return Some(self.finish_live(live));
        }
        self.finished.contains(id).then(|| id.to_owned())
    }

    /// A script that ran at once, its result written at `at`: one with an
    /// outcome but no eval number and no time yet takes the milliseconds
    /// from its call's time to `at` when both are known. A background
    /// script's time comes from the event that settles it.
    fn time_script(&self, id: &str, entry: &mut ChatEntry, at: Option<DateTime<Utc>>) {
        let ChatEntry::Tool {
            kind: ToolKind::Script,
            result: Some(_),
            script: Some(facts),
            ..
        } = entry
        else {
            return;
        };
        if facts.eval.is_some() || facts.ms.is_some() {
            return;
        }
        let called = self.times.get(id).copied().flatten();
        facts.ms = called
            .zip(at)
            .and_then(|(called, at)| u64::try_from((at - called).num_milliseconds()).ok());
    }

    /// Put `entry` in place of the entry with `id`, returning that one's
    /// place, or at the end with the line's time; a new answer takes the
    /// place of its live message, whose id goes to `removed`, unless the
    /// line is an answer the agent never sent as live lines, which takes the
    /// place of the narrated reply, and a new call the place of its live card.
    fn upsert(
        &mut self,
        id: String,
        entry: &ChatEntry,
        facts: &TranscriptLineFacts,
        removed: &mut Vec<String>,
    ) -> Option<usize> {
        let replaces = self.index.get(&id).copied();
        if matches!(entry, ChatEntry::Answer { .. }) && facts.unstreamed_answer {
            self.unstreamed.insert(id.clone());
        }
        if let Some(kept) = replaces.and_then(|place| self.entries.get_mut(place)) {
            kept.clone_from(entry);
        } else {
            if matches!(entry, ChatEntry::Answer { .. }) && !facts.unstreamed_answer {
                removed.extend(self.answer_landed());
            }
            removed.extend(self.reply_landed(&id, entry, facts));
            removed.extend(self.call_landed(&id));
            self.times.entry(id).or_insert(facts.timestamp);
            self.push(entry.clone());
        }
        replaces
    }

    /// The chat's stretch lines: its turns and their windows of activity.
    fn stretch_lines(&self) -> Vec<StretchLine> {
        summary_lines::stretch_lines(&self.timed())
    }

    /// Each stretch's id and the text the summarizer is sent for it.
    fn stretch_inputs(&self) -> Vec<(String, String)> {
        summary_lines::stretch_inputs(&self.timed())
    }

    /// The digest of `stretch`'s text as it stands; `None` when the chat has
    /// no such stretch.
    fn stretch_digest(&self, stretch: &str) -> Option<String> {
        self.stretch_inputs()
            .into_iter()
            .find(|(id, _)| id == stretch)
            .map(|(_, input)| input_digest(&input))
    }

    /// The entries with their times and turn starts.
    fn timed(&self) -> Vec<TimedEntry<'_>> {
        self.entries
            .iter()
            .map(|entry| {
                let id = entry_id(entry);
                TimedEntry {
                    entry,
                    at: id.and_then(|id| self.times.get(id).copied().flatten()),
                    starts_turn: id.is_some_and(|id| self.turn_starts.contains(id)),
                }
            })
            .collect()
    }

    /// The transcript wrote the next streamed answer of the current turn:
    /// the live message that arrived in the same place of that turn leaves,
    /// and its id is returned. An answer the agent never sent as live lines
    /// is not counted, so it never takes a live message's place.
    fn answer_landed(&mut self) -> Option<String> {
        let prompt = self.turn_prompt.clone()?;
        let count = self.answered.entry(prompt.clone()).or_default();
        let ordinal = *count;
        *count += 1;
        let at = self.live.iter().position(|live| {
            live.prompt == prompt
                && matches!(live.body, LiveBody::Answer { ordinal: at, .. } if at == ordinal)
        })?;
        let live = self.live.remove(at);
        Some(self.finish_live(live))
    }

    /// A prompt other than `prompt` was typed: the live answers of every
    /// other prompt leave, their turns over, and their ids are returned. A
    /// later piece of one of them is dropped.
    fn end_live_before(&mut self, prompt: Option<&str>) -> Vec<String> {
        self.end_live_where(|live| Some(live.prompt.as_str()) != prompt)
    }

    /// `prompt`'s turn ended: its live answers leave, whether or not their
    /// transcript copies matched them, and their ids are returned. A later
    /// piece of one of them is dropped; a piece of a new message under
    /// `prompt` starts a new live answer.
    fn end_turn_live(&mut self, prompt: &str) -> Vec<String> {
        self.end_live_where(|live| live.prompt == prompt)
    }

    /// The live answers `ends` picks leave, finished; their ids.
    fn end_live_where(&mut self, ends: impl Fn(&LiveItem) -> bool) -> Vec<String> {
        let (ended, kept): (Vec<LiveItem>, Vec<LiveItem>) =
            std::mem::take(&mut self.live).into_iter().partition(ends);
        self.live = kept;
        ended
            .into_iter()
            .map(|live| self.finish_live(live))
            .collect()
    }

    /// `live` left: it is no longer sent, a later piece of it is dropped;
    /// its id.
    fn finish_live(&mut self, live: LiveItem) -> String {
        self.changed.remove(&live.key);
        if let Some(script) = live.card_script() {
            self.ended_cards.insert(script);
        }
        if let Some(text) = live.narrated_text() {
            self.refused_reply = letters(text);
        }
        let id = live.id();
        self.finished.insert(live.key);
        id
    }

    /// The place in `entries` of the first entry a reply carries, `pending`
    /// pending entries after the live answers; with those filling the whole
    /// reply, the place the next entry takes.
    fn reply_floor(&self, pending: usize) -> usize {
        let hidden =
            (self.entries.len() + self.live.len() + pending).saturating_sub(CHAT_REPLY_CAP);
        hidden.min(self.entries.len())
    }

    /// Put `entry` at the end.
    fn push(&mut self, entry: ChatEntry) {
        if let Some(id) = entry_id(&entry) {
            self.index.insert(id.to_owned(), self.entries.len());
        }
        self.entries.push(entry);
    }

    /// Merge one live piece. A piece with no prompt key has no turn to be
    /// replaced in, so it is not shown, nor is one of a prompt whose turn
    /// ended; one arriving while catching up is held; one of a message whose
    /// transcript answer landed is dropped, a late copy with no place known by
    /// its text. A new message's ordinal comes from [`Self::ordinal_for`].
    /// Merging a piece again changes nothing.
    fn merge_live(&mut self, placed: PlacedLine) {
        let PlacedLine { line, place } = placed;
        let Some(prompt) = line.prompt_key.clone() else {
            return;
        };
        if self.ended_prompts.contains(&prompt) {
            return;
        }
        if self.catching_up {
            self.held.push(PlacedLine { line, place });
            self.stale = true;
            return;
        }
        let key = live_key(line.message_key.as_deref(), &prompt);
        if self.finished.contains(&key) {
            return;
        }
        if let Some(live) = self.live.iter_mut().find(|live| live.key == key) {
            if let LiveBody::Answer { pieces, .. } = &mut live.body {
                pieces.insert(line.index, line.text);
            }
            self.changed.insert(key);
        } else {
            let Some(ordinal) = self.ordinal_for(&prompt, &key, &line, place) else {
                return;
            };
            self.insert_answer(LiveItem {
                key,
                prompt,
                body: LiveBody::Answer {
                    ordinal,
                    pieces: BTreeMap::from([(line.index, line.text)]),
                },
            });
        }
    }

    /// The ordinal the new live message `key` of `prompt`'s turn takes, opened
    /// by `line`. With a `place`: that place, or `None`, finishing the message,
    /// when the turn's answer there has landed. With none:
    /// [`Self::unplaced_ordinal`].
    fn ordinal_for(
        &mut self,
        prompt: &str,
        key: &str,
        line: &LiveLine,
        place: Option<usize>,
    ) -> Option<usize> {
        let Some(place) = place else {
            return self.unplaced_ordinal(prompt, key, line);
        };
        let answered = self.answered.get(prompt).copied().unwrap_or(0);
        if place < answered {
            self.finished.insert(key.to_owned());
            return None;
        }
        let next = self.live_next.entry(prompt.to_owned()).or_insert(answered);
        *next = (*next).max(place + 1);
        Some(place)
    }

    /// The ordinal of a new live message whose line has no place: the next of
    /// the turn's places, never below its answers landed. `None` when `line`
    /// is a late copy of one of them, finishing the message, or cannot yet be
    /// told from one, leaving a later piece to decide.
    fn unplaced_ordinal(&mut self, prompt: &str, key: &str, line: &LiveLine) -> Option<usize> {
        match self.match_landed(prompt, line) {
            Unplaced::LandedCopy => {
                self.finished.insert(key.to_owned());
                return None;
            }
            Unplaced::Untold => return None,
            Unplaced::NewMessage => {}
        }
        let answered = self.answered.get(prompt).copied().unwrap_or(0);
        let next = self.live_next.entry(prompt.to_owned()).or_insert(answered);
        let ordinal = (*next).max(answered);
        *next = ordinal + 1;
        Some(ordinal)
    }

    /// Compare a new message's piece `line` with the answers of the current
    /// turn, when that is `prompt`'s turn, whitespace collapsed. Only a first
    /// piece makes a late copy, of an answer that starts with it; a later
    /// piece that an answer contains cannot be told from one.
    fn match_landed(&self, prompt: &str, line: &LiveLine) -> Unplaced {
        if self.turn_prompt.as_deref() != Some(prompt) {
            return Unplaced::NewMessage;
        }
        let mut answers = self.turn_answers(prompt).peekable();
        if answers.peek().is_none() {
            return Unplaced::NewMessage;
        }
        let piece = collapse_whitespace(&line.text);
        if piece.is_empty() {
            return Unplaced::Untold;
        }
        let first = line.index == 0;
        let held = answers.map(collapse_whitespace).any(|answer| {
            if first {
                answer.starts_with(&piece)
            } else {
                answer.contains(&piece)
            }
        });
        match (held, first) {
            (true, true) => Unplaced::LandedCopy,
            (true, false) => Unplaced::Untold,
            (false, _) => Unplaced::NewMessage,
        }
    }

    /// The texts of the streamed answers of `prompt`'s turn, newest first: as
    /// many of the chat's newest streamed answers as the transcript wrote in
    /// that turn.
    fn turn_answers(&self, prompt: &str) -> impl Iterator<Item = &str> {
        let answered = self.answered.get(prompt).copied().unwrap_or(0);
        self.entries
            .iter()
            .rev()
            .filter_map(|entry| match entry {
                ChatEntry::Answer { id, text, .. } if !self.unstreamed.contains(id) => {
                    Some(text.as_str())
                }
                _ => None,
            })
            .take(answered)
    }

    /// Mark every live answer changed, so the next send carries them all.
    fn mark_live_changed(&mut self) {
        self.changed = self.live.iter().map(|live| live.key.clone()).collect();
    }

    /// The live answers changed since they were last sent.
    fn take_changed_live(&mut self) -> Vec<ChatEntry> {
        let changed = std::mem::take(&mut self.changed);
        self.live
            .iter()
            .filter(|live| changed.contains(&live.key))
            .map(LiveItem::entry)
            .collect()
    }

    /// Merge the cards the screen shows running, returning whether any is
    /// new or changed. With no turn, or while catching up, none is taken:
    /// the next screen read offers them again.
    fn merge_cards(&mut self, cards: Vec<ChatEntry>) -> bool {
        let Some(prompt) = self.card_turn().cloned() else {
            return false;
        };
        let mut changed = false;
        for card in cards {
            changed |= self.merge_card(&prompt, card);
        }
        changed
    }

    /// Whether merging `cards` would take any: a turn takes cards, and one
    /// of them is new or changed.
    fn would_take(&self, cards: &[ChatEntry]) -> bool {
        self.card_turn().is_some() && cards.iter().any(|card| self.card_wanted(card).is_some())
    }

    /// The prompt whose turn takes the screen's cards: the open one, once the
    /// chat is caught up and while the transcript has named no call itself.
    fn card_turn(&self) -> Option<&String> {
        if self.catching_up || self.names_calls {
            return None;
        }
        self.open_turn()
    }

    /// The prompt of the current turn, while that turn has not ended.
    fn open_turn(&self) -> Option<&String> {
        self.turn_prompt
            .as_ref()
            .filter(|prompt| !self.ended_prompts.contains(*prompt))
    }

    /// The key and eval number of `card` when merging it would push or
    /// change a live card; `None` for a card with no id or script number,
    /// one whose script the transcript carried or whose card left, and one
    /// the live list holds as it is.
    fn card_wanted(&self, card: &ChatEntry) -> Option<(String, u32)> {
        let key = entry_id(card)?;
        let script = card_script(card)?;
        if self.landed_scripts.contains(&script) || self.ended_cards.contains(&script) {
            return None;
        }
        let wanted = (key.to_owned(), script.0);
        match self
            .live
            .iter()
            .find(|live| live.key == key)
            .map(|live| &live.body)
        {
            None => Some(wanted),
            Some(LiveBody::Card { entry, .. }) if **entry != *card => Some(wanted),
            Some(_) => None,
        }
    }

    /// Merge one card into `prompt`'s turn, returning whether it is new or
    /// changed. A card with no id or eval number, one that left, and one
    /// whose script the transcript carried are not taken.
    fn merge_card(&mut self, prompt: &str, card: ChatEntry) -> bool {
        let Some((key, eval)) = self.card_wanted(&card) else {
            return false;
        };
        if let Some(live) = self.live.iter_mut().find(|live| live.key == key) {
            live.body = LiveBody::Card {
                eval,
                entry: Box::new(card),
            };
        } else {
            self.live.push(LiveItem {
                key: key.clone(),
                prompt: prompt.to_owned(),
                body: LiveBody::Card {
                    eval,
                    entry: Box::new(card),
                },
            });
        }
        self.changed.insert(key);
        true
    }

    /// The transcript carried script `entry`, whose earlier copy `had_result`
    /// or not; the ids of the live cards that leave, finished. A dispatched
    /// script's eval number ends every live card of that eval, and a later
    /// card of its eval and description is not taken. A script that ran at
    /// once (an outcome with no eval number, landing for the first time)
    /// ends one live card of the turn.
    fn script_landed(&mut self, entry: &ChatEntry, had_result: bool) -> Vec<String> {
        let ChatEntry::Tool {
            script: Some(facts),
            result,
            ..
        } = entry
        else {
            return Vec::new();
        };
        match facts.eval {
            Some(eval) => {
                self.landed_scripts
                    .insert((eval, facts.description.clone()));
                self.end_live_where(|live| live.card_eval() == Some(eval))
            }
            None if result.is_some() && !had_result => {
                self.ran_at_once(&facts.description).into_iter().collect()
            }
            None => Vec::new(),
        }
    }

    /// A script running `description` ran at once: the oldest live card of
    /// the turn showing that description leaves, else the turn's oldest
    /// card; its id. `None` when the turn has no live card.
    fn ran_at_once(&mut self, description: &str) -> Option<String> {
        let prompt = self.turn_prompt.clone()?;
        let in_turn = |live: &LiveItem| live.prompt == prompt && live.card_eval().is_some();
        let at = self
            .live
            .iter()
            .position(|live| {
                in_turn(live)
                    && live
                        .card_script()
                        .is_some_and(|(_, shown)| shown == description)
            })
            .or_else(|| self.live.iter().position(in_turn))?;
        let live = self.live.remove(at);
        Some(self.finish_live(live))
    }

    /// Whether the entry with `id` already carries an outcome.
    fn has_result(&self, id: &str) -> bool {
        matches!(
            self.get(id),
            Some(ChatEntry::Tool {
                result: Some(_),
                ..
            })
        )
    }

    /// [`Self::reply_with`] no pending entries.
    #[cfg(test)]
    fn reply(&self) -> (Vec<ChatEntry>, u32) {
        self.reply_with(&[])
    }

    /// The newest [`CHAT_REPLY_CAP`] entries, then the live answers, then
    /// `pending`, and how many older ones are left out.
    fn reply_with(&self, pending: &[ChatEntry]) -> (Vec<ChatEntry>, u32) {
        let total = self.entries.len() + self.live.len() + pending.len();
        let hidden = total.saturating_sub(CHAT_REPLY_CAP);
        let entries = self
            .entries
            .iter()
            .cloned()
            .chain(self.live.iter().map(LiveItem::entry))
            .chain(pending.iter().cloned())
            .skip(hidden)
            .collect();
        (entries, u32::try_from(hidden).unwrap_or(u32::MAX))
    }
}

/// Whether the turn `text` is the one the restored `message` names: the same
/// words when the screen had room for it all, else the same opening, since the
/// screen cuts a long message with `…`. Whitespace runs count as one space in
/// both arms, since the recorded message is the screen's wrapped text while
/// the turn's is the prompt as typed.
fn user_turn_matches(text: &str, message: &str, cut: Option<&str>) -> bool {
    match cut {
        None => {
            let whole = collapse_whitespace(message);
            !whole.is_empty() && collapse_whitespace(text) == whole
        }
        Some(opening) => {
            let opening = collapse_whitespace(opening);
            !opening.is_empty() && collapse_whitespace(text).starts_with(opening.as_str())
        }
    }
}

/// `text` with each run of whitespace one space, its ends trimmed.
fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The eval number and description of script card `entry`; `None` for
/// any other entry and a script with no number yet.
fn card_script(entry: &ChatEntry) -> Option<(u32, String)> {
    let ChatEntry::Tool {
        script: Some(facts),
        ..
    } = entry
    else {
        return None;
    };
    Some((facts.eval?, facts.description.clone()))
}

/// The key of the narrated reply shown over open call `call`.
fn reply_key(call: &str) -> String {
    format!("reply:{call}")
}

/// The letters and digits of `text` in order: what a reply's copy on the
/// screen and its copy in the transcript share, whatever the wrapping and the
/// Markdown marks.
fn letters(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// How many letters at one end two long texts share when they are copies of
/// one reply.
const SHARED_END: usize = 60;

/// Whether the letters of an answer and of a reply on the screen are copies
/// of one text: equal, or alike for [`SHARED_END`] letters at either end, since
/// the terminal draws some Markdown in between otherwise (a code block's
/// language, a list's numbers).
fn same_reply(answer: &str, reply: &str) -> bool {
    answer == reply
        || open_alike(answer.chars(), reply.chars())
        || open_alike(answer.chars().rev(), reply.chars().rev())
}

/// Whether both texts have [`SHARED_END`] letters and open with the same ones.
fn open_alike(one: impl Iterator<Item = char>, other: impl Iterator<Item = char>) -> bool {
    let opening: Vec<char> = one.take(SHARED_END).collect();
    opening.len() == SHARED_END && other.take(SHARED_END).eq(opening)
}

/// A Markdown link's target, with the bracket that closes the link's text.
static LINK_TARGET: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\]\([^)]*\)").ok());

/// The [`letters`] of transcript answer `text` that the terminal draws: no
/// link's target and no stretch's long half.
fn drawn_letters(text: &str) -> String {
    let linked = match LINK_TARGET.as_ref() {
        Some(target) => target.replace_all(text, "]"),
        None => text.into(),
    };
    letters(&short_forms(&linked))
}

/// `text` with each `{{short|long}}` stretch as its short half.
fn short_forms(text: &str) -> String {
    let mut shorts = String::new();
    let mut rest = text;
    while let Some((before, inner)) = rest.split_once("{{") {
        shorts.push_str(before);
        rest = inner;
        if let Some((short, after)) = stretch(inner) {
            shorts.push_str(short);
            rest = after;
        }
    }
    shorts.push_str(rest);
    shorts
}

/// The short half of the stretch whose text after its `{{` opens `inner`, and
/// what follows its `}}`; stretches nest in the long half. `None` when it is
/// no whole stretch.
fn stretch(inner: &str) -> Option<(&str, &str)> {
    let (short, mut rest) = inner.split_once('|')?;
    if short.contains("}}") {
        return None;
    }
    let mut depth = 1_usize;
    while depth > 0 {
        let (long, after) = rest.split_once("}}")?;
        depth = depth + long.matches("{{").count() - 1;
        rest = after;
    }
    Some((short, rest))
}

/// What groups a live line's pieces: its message, else its prompt.
fn live_key(message_key: Option<&str>, prompt_key: &str) -> String {
    message_key.map_or_else(|| format!("prompt:{prompt_key}"), str::to_owned)
}

/// The id of `entry`; `None` for a kind this build does not know.
pub(crate) fn entry_id(entry: &ChatEntry) -> Option<&str> {
    match entry {
        ChatEntry::User { id, .. }
        | ChatEntry::Answer { id, .. }
        | ChatEntry::Thinking { id, .. }
        | ChatEntry::Tool { id, .. }
        | ChatEntry::System { id, .. }
        | ChatEntry::Agent { id, .. }
        | ChatEntry::Receipt { id, .. }
        | ChatEntry::TurnEnd { id, .. } => Some(id),
        ChatEntry::Unknown => None,
    }
}

/// Transcript lines in the default agent's shape, for the mirror's tests.
#[cfg(test)]
pub(crate) mod test_lines {
    use serde_json::json;

    /// The time of the `n`th second of the test's day.
    pub(crate) fn stamp(n: usize) -> String {
        format!(
            "2026-09-27T{:02}:{:02}:{:02}.000Z",
            n / 3600,
            n / 60 % 60,
            n % 60
        )
    }

    /// A typed prompt `uuid` at second `n`, stamped with `prompt_id`.
    pub(crate) fn prompt(uuid: &str, n: usize, prompt_id: Option<&str>, text: &str) -> String {
        let mut record = json!({
            "type": "user", "uuid": uuid, "timestamp": stamp(n),
            "message": {"role": "user", "content": text},
        });
        if let Some(prompt_id) = prompt_id {
            record["promptId"] = json!(prompt_id);
        }
        record.to_string()
    }

    /// An answer `uuid` at second `n`.
    pub(crate) fn answer(uuid: &str, n: usize, text: &str) -> String {
        json!({
            "type": "assistant", "uuid": uuid, "timestamp": stamp(n),
            "message": {"id": format!("msg-{uuid}"), "role": "assistant", "type": "message",
                "content": [{"type": "text", "text": text}]},
        })
        .to_string()
    }

    /// A narrated reply `uuid` at second `n`: one thinking block whose
    /// signature names the `narration` kind.
    pub(crate) fn narration(uuid: &str, n: usize, text: &str) -> String {
        json!({
            "type": "assistant", "uuid": uuid, "timestamp": stamp(n),
            "message": {"id": format!("msg-{uuid}"), "role": "assistant", "type": "message",
                "content": [{"type": "thinking", "thinking": text,
                    "signature": NARRATION_SIGNATURE}]},
        })
        .to_string()
    }

    /// A thinking block signature whose decoded header names the `narration`
    /// kind.
    const NARRATION_SIGNATURE: &str =
        "CAQSLwoRCCQYAjgBQgluYXJyYXRpb24SDGZha2VmYWtlZmFrZRoMZmFrZWZha2VmYWtl";

    /// A message typed mid-turn, `uuid`, written at second `n`.
    pub(crate) fn queued(uuid: &str, n: Option<usize>, text: &str) -> String {
        let mut record = json!({
            "type": "attachment", "uuid": uuid,
            "attachment": {"type": "queued_command", "prompt": text},
        });
        if let Some(n) = n {
            record["timestamp"] = json!(stamp(n));
        }
        record.to_string()
    }

    /// A thinking block's record `uuid` at second `n`, which narrates nothing.
    pub(crate) fn thinking(uuid: &str, n: usize) -> String {
        json!({
            "type": "assistant", "uuid": uuid, "timestamp": stamp(n),
            "message": {"id": format!("msg-{uuid}"), "role": "assistant", "type": "message",
                "content": [{"type": "thinking", "thinking": "hmm", "signature": "c2ln"}]},
        })
        .to_string()
    }

    /// The transcript's record that the user queued `text`.
    pub(crate) fn enqueued(text: &str) -> String {
        json!({
            "type": "queue-operation", "operation": "enqueue",
            "timestamp": stamp(2), "content": text,
        })
        .to_string()
    }

    /// The `last-prompt` record a Restore writes: the leaf of zeros, no
    /// prompt text.
    pub(crate) fn rewound() -> String {
        json!({
            "type": "last-prompt",
            "leafUuid": "00000000-0000-0000-0000-000000000000",
            "explicit": true,
        })
        .to_string()
    }

    /// A `MessageDisplay` hook body: piece `index` of message `message_id` in
    /// the turn of `prompt_id`.
    pub(crate) fn live_body(
        prompt_id: &str,
        message_id: &str,
        index: u64,
        delta: &str,
    ) -> serde_json::Value {
        json!({
            "hook_event_name": "MessageDisplay", "prompt_id": prompt_id,
            "message_id": message_id, "index": index, "final": false, "delta": delta,
        })
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
pub(crate) mod tests {
    use super::test_lines::{
        answer, enqueued, narration, prompt, queued, rewound, stamp, thinking,
    };
    use super::*;
    use agent_api::{LiveLine, QueuedItem};

    fn claude() -> &'static dyn AgentPlugin {
        agent_registry::plugin(&agent_registry::default_agent()).expect("Claude is registered")
    }

    pub(crate) fn apply(chat: &mut ChatState, line: &str) -> Change {
        let facts = claude().chat_line_facts(line);
        chat.apply_line(claude(), line, &facts)
    }

    fn ids(entries: &[ChatEntry]) -> Vec<&str> {
        entries.iter().filter_map(entry_id).collect()
    }

    /// A live piece of `prompt_id`'s message `message_id` with no place, as a
    /// turn this run did not see begin sends it.
    fn live(prompt_id: &str, message_id: &str, index: u64, text: &str) -> PlacedLine {
        placed(prompt_id, message_id, index, text, None)
    }

    /// A live piece of `prompt_id`'s message `message_id` at `place`.
    fn placed(
        prompt_id: &str,
        message_id: &str,
        index: u64,
        text: &str,
        place: Option<usize>,
    ) -> PlacedLine {
        PlacedLine {
            line: LiveLine {
                text: text.to_owned(),
                index,
                message_key: Some(message_id.to_owned()),
                prompt_key: Some(prompt_id.to_owned()),
            },
            place,
        }
    }

    #[test]
    fn a_narrated_reply_leaves_the_turns_live_message_up() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        chat.merge_live(placed("P1", "m1", 0, "one", Some(0)));
        let change = apply(&mut chat, &narration("n-1", 2, "one, narrated"));
        assert!(
            change.removed.is_empty(),
            "the narration takes no live line's place"
        );
        assert_eq!(ids(&chat.reply().0), ["u-1", "n-1", "live:m1"]);
        let second = apply(&mut chat, &answer("a-1", 3, "one, in full"));
        assert_eq!(second.removed, ["live:m1"]);
        assert_eq!(ids(&chat.reply().0), ["u-1", "n-1", "a-1"]);
    }

    #[test]
    fn a_live_message_after_a_narrated_reply_is_shown() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        apply(&mut chat, &narration("n-1", 2, "one, narrated"));
        chat.merge_live(placed("P1", "m1", 0, "one", Some(0)));
        assert_eq!(ids(&chat.reply().0), ["u-1", "n-1", "live:m1"]);
        let change = apply(&mut chat, &answer("a-1", 3, "one, in full"));
        assert_eq!(change.removed, ["live:m1"]);
    }

    #[test]
    fn a_live_message_with_no_place_after_a_narrated_reply_pairs_with_its_answer() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        apply(&mut chat, &narration("n-1", 2, "one, narrated"));
        chat.merge_live(live("P1", "m1", 0, "one"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "n-1", "live:m1"]);
        let change = apply(&mut chat, &answer("a-1", 3, "one, in full"));
        assert_eq!(change.removed, ["live:m1"]);
    }

    #[test]
    fn a_placed_line_whose_answer_landed_before_catch_up_is_not_shown() {
        let mut chat = ChatState::starting_with(None, true);
        chat.merge_live(placed("P1", "m1", 0, "one", Some(0)));
        chat.merge_live(placed("P1", "m2", 0, "two", Some(1)));
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        assert!(chat.catch_up(), "the held pieces are sent with the chat");
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "live:m2"]);
        chat.merge_live(placed("P1", "m1", 1, " more", Some(0)));
        assert!(
            chat.take_changed_live().is_empty(),
            "m1's later piece is dropped"
        );
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "live:m2"]);
        let second = apply(&mut chat, &answer("a-2", 3, "two, in full"));
        assert_eq!(second.removed, ["live:m2"]);
    }

    #[test]
    fn an_unplaced_line_after_placed_ones_takes_the_next_free_ordinal() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        for (place, message) in ["m0", "m1", "m2"].into_iter().enumerate() {
            chat.merge_live(placed("P1", message, 0, message, Some(place)));
        }
        // The turn's kept lines were forgotten: m3 comes with no place.
        chat.merge_live(live("P1", "m3", 0, "m3"));
        for (n, id) in ["a0", "a1", "a2", "a3"].into_iter().enumerate() {
            let change = apply(&mut chat, &answer(id, n + 2, "in full"));
            assert_eq!(change.removed, [format!("live:m{n}")], "{id}");
        }
        assert!(!has_live(&chat.reply().0), "no duplicate row remains");
    }

    #[test]
    fn a_placed_line_pairs_by_its_place_not_by_the_answers_count() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        apply(&mut chat, &answer("a-1", 2, "one"));
        // m2, at place 1, was never seen here; m3 is the turn's third message.
        chat.merge_live(placed("P1", "m3", 0, "three", Some(2)));
        let second = apply(&mut chat, &answer("a-2", 3, "two"));
        assert!(second.removed.is_empty(), "a-2 is m2's answer, not m3's");
        let third = apply(&mut chat, &answer("a-3", 4, "three, in full"));
        assert_eq!(third.removed, ["live:m3"]);
    }

    #[test]
    fn merging_the_same_placed_lines_twice_changes_nothing() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        let seed = [
            placed("P1", "m1", 0, "one", Some(0)),
            placed("P1", "m2", 0, "tw", Some(1)),
            placed("P1", "m2", 1, "o", Some(1)),
        ];
        for line in seed.clone() {
            chat.merge_live(line);
        }
        let once = chat.reply();
        assert_eq!(ids(&once.0), ["u-1", "a-1", "live:m2"]);
        chat.take_changed_live();
        for line in seed {
            chat.merge_live(line);
        }
        assert_eq!(chat.reply(), once);
        let second = apply(&mut chat, &answer("a-2", 3, "two, in full"));
        assert_eq!(second.removed, ["live:m2"]);
    }

    #[tokio::test]
    async fn a_line_read_while_catching_up_leaves_the_pending_entry() {
        let live_task = tokio::spawn(async {}).abort_handle();
        let mut mirror = SessionMirror::new("s1", claude(), live_task);
        mirror.chat = ChatState::starting_with(None, true);
        mirror.pending.add("pending:1", "same");
        let line = prompt("u-1", 1, None, "same");
        let facts = claude().chat_line_facts(&line);
        mirror.apply_line("s1", claude(), &line, &facts);
        assert_eq!(
            mirror.pending.len(),
            1,
            "an old line with the send's text is not its record"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_queue_gone_from_a_working_screen_leaves_after_the_grace() {
        let (mut mirror, mut sent) = loaded_mirror();
        let queue = QueueReading {
            items: vec![QueuedItem::Command("/a".to_owned())],
            shown: true,
            ..QueueReading::default()
        };
        mirror.take_queue("s1", queue);
        assert_eq!(mirror.pending.len(), 1);
        mirror.take_queue("s1", QueueReading::default());
        tokio::time::advance(Duration::from_millis(1_999)).await;
        mirror.take_queue("s1", QueueReading::default());
        assert_eq!(mirror.pending.len(), 1);
        tokio::time::advance(Duration::from_millis(1)).await;
        mirror.take_queue("s1", QueueReading::default());
        assert_eq!(mirror.pending.len(), 0);
        let mut appends = 0;
        let mut held = Vec::new();
        while let Ok(msg) = sent.try_recv() {
            if let DaemonMessage::ChatAppend {
                entries, removed, ..
            } = msg
            {
                appends += 1;
                held.extend(ids(&entries).into_iter().map(str::to_owned));
                held.retain(|id| !removed.contains(id));
            }
        }
        assert_eq!(appends, 2, "one adds it, one removes it");
        assert!(held.is_empty(), "the loader hears of its end: {held:?}");
    }

    #[tokio::test]
    async fn a_queue_read_while_catching_up_shows_at_the_reads_end() {
        let (mut mirror, mut sent) = loaded_mirror();
        mirror.chat = ChatState::starting_with(None, true);
        let queue = QueueReading {
            items: vec![
                QueuedItem::Command("/done".to_owned()),
                QueuedItem::Command("/next".to_owned()),
            ],
            shown: true,
            ..QueueReading::default()
        };
        mirror.take_queue("s1", queue);
        assert!(sent.try_recv().is_err(), "nothing until the read ends");
        tail(
            &mut mirror,
            &prompt("u-1", 1, None, "<command-name>/done</command-name>"),
        );
        mirror.finish_read("s1");
        let shown = whole_chat(&mut sent).expect("the whole chat is sent");
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert_eq!(shown[0], "u-1");
        assert!(shown[1].starts_with("pending:"), "{shown:?}");
    }

    /// The record of command `name` as delivered, `uuid` at second `n`.
    fn delivered(uuid: &str, n: usize, name: &str) -> String {
        let text = format!("<command-name>{name}</command-name>");
        prompt(uuid, n, Some("P1"), &text)
    }

    #[test]
    fn the_run_of_messages_a_chat_ends_in_looks_past_thinking() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-0", 1, Some("P0"), "go"));
        apply(&mut chat, &answer("a-0", 2, "gone"));
        assert_eq!(chat.last_prompts(), Vec::<&str>::new(), "an answer ends it");
        apply(&mut chat, &delivered("u-1", 3, "/a"));
        apply(&mut chat, &thinking("t-1", 4));
        assert!(matches!(
            chat.entries.last(),
            Some(ChatEntry::Thinking { .. })
        ));
        apply(&mut chat, &prompt("u-2", 5, Some("P1"), "more detail"));
        apply(&mut chat, &thinking("t-2", 6));
        assert_eq!(chat.last_prompts(), ["/a", "more detail"]);
        chat.merge_live(live("P1", "m1", 0, ""));
        assert_eq!(chat.live.len(), 1);
        assert_eq!(chat.last_prompts(), ["/a", "more detail"], "no text yet");
        chat.merge_live(live("P1", "m1", 1, "On it"));
        assert_eq!(chat.last_prompts(), Vec::<&str>::new());
    }

    #[test]
    fn a_live_card_ends_the_run_of_messages() {
        let mut chat = ChatState::default();
        card_in_turn(&mut chat);
        assert_eq!(chat.last_prompts(), Vec::<&str>::new());
    }

    #[tokio::test]
    async fn a_delivered_command_is_known_under_thinking_but_not_under_an_answer() {
        let queue = || QueueReading {
            items: vec![QueuedItem::Command("/a".to_owned())],
            shown: true,
            ..QueueReading::default()
        };
        let (mut mirror, _sent) = loaded_mirror();
        tail(&mut mirror, &delivered("u-1", 1, "/a"));
        tail(&mut mirror, &thinking("t-1", 2));
        mirror.take_queue("s1", queue());
        assert_eq!(mirror.pending.len(), 0, "its row is the delivered one");
        let (mut mirror, _sent) = loaded_mirror();
        tail(&mut mirror, &delivered("u-1", 1, "/a"));
        tail(&mut mirror, &answer("a-1", 2, "done"));
        mirror.take_queue("s1", queue());
        assert_eq!(
            mirror.pending.len(),
            1,
            "another one waits under the answer"
        );
    }

    #[tokio::test]
    async fn a_loader_that_asks_while_catching_up_gets_no_message_nothing_confirms() {
        let (mut mirror, mut first) = loaded_mirror();
        mirror.chat = ChatState::starting_with(None, true);
        tail(&mut mirror, &prompt("u-1", 1, None, "hello"));
        tail(&mut mirror, &enqueued("left behind"));
        tail(&mut mirror, &enqueued("also run clippy"));
        let (out, mut second) = mpsc::unbounded_channel();
        let reply = mirror.register(LoadKind::Chat, "s1", Some("r1".to_owned()), 8, &out);
        let DaemonMessage::Chat {
            entries, hidden, ..
        } = reply
        else {
            unreachable!("a chat load is answered with the chat: {reply:?}");
        };
        assert_eq!(ids(&entries), ["u-1"]);
        assert_eq!(hidden, 0);
        let queue = QueueReading {
            items: vec![QueuedItem::Message("also run clippy".to_owned())],
            shown: true,
            ..QueueReading::default()
        };
        mirror.take_queue("s1", queue);
        mirror.finish_read("s1");
        let waiting = mirror.pending.entries();
        assert!(
            matches!(waiting.as_slice(), [ChatEntry::User { text, .. }] if text == "also run clippy"),
            "{waiting:?}"
        );
        for loader in [&mut first, &mut second] {
            let shown = whole_chat(loader).expect("the whole chat is sent");
            assert_eq!(shown, ["u-1", ids(&waiting)[0]]);
        }
    }

    #[tokio::test]
    async fn a_held_reading_orders_a_command_among_the_queued_messages() {
        for place in 0..=2 {
            let (mut mirror, mut sent) = loaded_mirror();
            mirror.chat = ChatState::starting_with(None, true);
            tail(&mut mirror, &prompt("u-1", 1, None, "hello"));
            tail(&mut mirror, &enqueued("also run clippy"));
            tail(&mut mirror, &enqueued("then tell me the time"));
            let mut items = vec![
                QueuedItem::Message("also run clippy".to_owned()),
                QueuedItem::Message("then tell me the time".to_owned()),
            ];
            let mut listed = vec!["also run clippy", "then tell me the time"];
            items.insert(place, QueuedItem::Command("/a".to_owned()));
            listed.insert(place, "/a");
            let queue = QueueReading {
                items,
                shown: true,
                ..QueueReading::default()
            };
            mirror.take_queue("s1", queue);
            mirror.finish_read("s1");
            let waiting = mirror.pending.entries();
            let texts: Vec<&str> = waiting
                .iter()
                .filter_map(|entry| match entry {
                    ChatEntry::User { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(texts, listed);
            let shown = whole_chat(&mut sent).expect("the whole chat is sent");
            assert_eq!(shown[1..], ids(&waiting)[..], "{listed:?}");
        }
    }

    #[tokio::test]
    async fn a_queue_record_read_after_the_stop_leaves_nothing_queued() {
        let (mut mirror, mut sent) = loaded_mirror();
        mirror.pending.add("pending:a", "also run clippy");
        mirror.take_stopped("s1", true);
        assert_eq!(mirror.pending.len(), 1, "the send was not queued");
        tail(&mut mirror, &enqueued("also run clippy"));
        tail(&mut mirror, &enqueued("then tell me the time"));
        assert_eq!(mirror.pending.len(), 0);
        let mut gone = Vec::new();
        while let Ok(msg) = sent.try_recv() {
            if let DaemonMessage::ChatAppend {
                entries, removed, ..
            } = msg
            {
                assert!(entries.is_empty(), "{entries:?}");
                gone.extend(removed);
            }
        }
        assert!(gone.contains(&"pending:a".to_owned()), "{gone:?}");
    }

    #[tokio::test]
    async fn a_load_answered_while_catching_up_says_so() {
        let (mut mirror, mut sent) = loaded_mirror();
        mirror.chat = ChatState::starting_with(None, true);
        let (out, _other) = mpsc::unbounded_channel();
        let reply = mirror.register(LoadKind::Chat, "s1", Some("r1".to_owned()), 8, &out);
        assert!(
            matches!(
                reply,
                DaemonMessage::Chat {
                    catching_up: true,
                    request_id: Some(_),
                    ..
                }
            ),
            "a reply sent before the read ends says it is not the whole chat: {reply:?}"
        );
        tail(&mut mirror, &prompt("u-1", 1, None, "hello"));
        if mirror.chat.catch_up() {
            mirror.reset("s1");
        }
        let mut whole = None;
        while let Ok(msg) = sent.try_recv() {
            if let DaemonMessage::Chat {
                request_id: None,
                catching_up,
                ..
            } = msg
            {
                whole = Some(catching_up);
            }
        }
        assert_eq!(
            whole,
            Some(false),
            "the whole chat sent when the read ends is the whole chat"
        );
    }

    #[tokio::test]
    async fn a_catch_up_that_changes_no_row_still_sends_the_whole_chat() {
        let (mut mirror, mut sent) = loaded_mirror();
        mirror.chat = ChatState::starting_with(None, true);
        let (out, _other) = mpsc::unbounded_channel();
        let reply = mirror.register(LoadKind::Chat, "s1", Some("r1".to_owned()), 8, &out);
        assert!(
            matches!(
                reply,
                DaemonMessage::Chat {
                    catching_up: true,
                    ..
                }
            ),
            "the reply is sent before the read ends: {reply:?}"
        );
        if mirror.chat.catch_up() {
            mirror.reset("s1");
        }
        let mut whole = None;
        while let Ok(msg) = sent.try_recv() {
            if let DaemonMessage::Chat {
                request_id: None,
                catching_up,
                ..
            } = msg
            {
                whole = Some(catching_up);
            }
        }
        assert_eq!(
            whole,
            Some(false),
            "a read that changed no row still sends the whole chat it promised"
        );
    }

    /// A question card read with a tab bar of two questions, asking
    /// `subject`, its options each a label and the description it shows.
    fn question_card(subject: &str, options: &[(&str, Option<&str>)]) -> ChatScreen {
        let tab = |label: &str| protocol::ChatQuestionTab {
            label: label.to_owned(),
            answered: false,
            current: false,
        };
        ChatScreen {
            composer: protocol::ComposerState::Dialog,
            prompt: Some(ChatPrompt {
                id: "p1".to_owned(),
                kind: ChatPromptKind::Question,
                subject: subject.to_owned(),
                body: String::new(),
                options: (1..)
                    .zip(options)
                    .map(|(number, &(label, description))| protocol::ChatOption {
                        number,
                        label: label.to_owned(),
                        description: description.map(str::to_owned),
                        selected: false,
                    })
                    .collect(),
                questions: vec![tab("Notes"), tab("Mocks")],
                can_amend: false,
                always_allow_tip: None,
                multi: false,
                cursor: Some(1),
                adjust: None,
                preview: None,
            }),
        }
    }

    /// A plan card awaiting approval with no subject or body of its own.
    fn plan_card() -> ChatScreen {
        ChatScreen {
            composer: protocol::ComposerState::Dialog,
            prompt: Some(ChatPrompt {
                id: "p1".to_owned(),
                kind: ChatPromptKind::Plan,
                subject: String::new(),
                body: String::new(),
                options: Vec::new(),
                questions: Vec::new(),
                can_amend: false,
                always_allow_tip: None,
                multi: false,
                cursor: None,
                adjust: None,
                preview: None,
            }),
        }
    }

    /// A hook question asking `question`, its options each a label and a
    /// description.
    fn hook_question(question: &str, options: &[(&str, &str)]) -> PendingQuestion {
        PendingQuestion {
            question: question.to_owned(),
            header: String::new(),
            options: options.iter().map(|&(label, _)| label.to_owned()).collect(),
            option_descriptions: options.iter().map(|&(_, text)| text.to_owned()).collect(),
            multi_select: false,
            preview: false,
        }
    }

    fn card_prompt(screen: &ChatScreen) -> &ChatPrompt {
        screen.prompt.as_ref().expect("a question card")
    }

    #[test]
    fn a_plan_subject_filled_from_the_hook_drops_its_leading_hashes() {
        let subject = |plan: &str| {
            card_prompt(&filled(&plan_card(), Some(plan), &[]))
                .subject
                .clone()
        };
        assert_eq!(subject("# Long smoke plan\nstep 1"), "Long smoke plan");
        assert_eq!(subject("## Two\nstep 1"), "Two");
        assert_eq!(
            subject("#hashtag plan\nstep 1"),
            "#hashtag plan",
            "a hash that begins a word is not a heading"
        );
        assert_eq!(subject("#\nThe real plan"), "The real plan");
    }

    #[test]
    fn a_plan_indented_like_code_keeps_its_marks_in_the_subject() {
        let shown = filled(&plan_card(), Some("    # not a heading\nstep 1"), &[]);
        assert_eq!(card_prompt(&shown).subject, "# not a heading");
    }

    #[test]
    fn a_heading_is_read_only_within_three_spaces_of_the_margin() {
        assert_eq!(heading_text("   # Indented"), "Indented");
        assert_eq!(
            heading_text("    # Code"),
            "    # Code",
            "four spaces read as a code block"
        );
        assert_eq!(heading_text("Plan: fix #12"), "Plan: fix #12");
        assert_eq!(
            heading_text("\t# Tab"),
            "\t# Tab",
            "a tab indents like code"
        );
    }

    #[test]
    fn a_tabbed_question_card_takes_the_matching_hooks_question() {
        let asked = "See X:\\dev\\rt\\city-142-ui-mocks.tmp\\x.md now?";
        let card = question_card(
            "See X:\\dev\\rt\\city-142-ui-mo cks.tmp\\x.md now?",
            &[("Yes", None)],
        );
        let hooks = [
            hook_question("Which notes should stay?", &[("Keep", "")]),
            hook_question(asked, &[("Yes", "")]),
        ];
        let shown = filled(&card, None, &hooks);
        assert_eq!(
            card_prompt(&shown).subject,
            asked,
            "the second hook question is the one on screen"
        );
    }

    #[test]
    fn a_cards_option_description_takes_the_hooks_description() {
        let whole = "Open X:\\dev\\rt\\city-1-mocks.tmp\\x.md first";
        let card = question_card(
            "Which mock?",
            &[
                (
                    "City  mocks",
                    Some("Open X:\\dev\\rt\\city-1-mo cks.tmp\\x.md first"),
                ),
                ("None", Some("Skip the mocks")),
            ],
        );
        let hooks = [hook_question(
            "Which mock?",
            &[("City mocks", whole), ("None", "Leave every mock alone")],
        )];
        let shown = filled(&card, None, &hooks);
        let options = &card_prompt(&shown).options;
        assert_eq!(options[0].description.as_deref(), Some(whole));
        assert_eq!(
            options[1].description.as_deref(),
            Some("Skip the mocks"),
            "a description the screen does not show stays the screen's"
        );
    }

    #[test]
    fn a_card_matching_no_hook_question_keeps_its_screen_text() {
        let subject = "See X:\\dev\\rt\\city-142-ui-mo cks.tmp\\x.md now?";
        let description = "Open X:\\dev\\rt\\a- b.md";
        let card = question_card(subject, &[("Yes", Some(description))]);
        let hooks = [hook_question(
            "Where should the next release go?",
            &[("Yes", "Open X:\\dev\\rt\\a-b.md")],
        )];
        let shown = filled(&card, None, &hooks);
        let prompt = card_prompt(&shown);
        assert_eq!(prompt.subject, subject);
        assert_eq!(prompt.options[0].description.as_deref(), Some(description));
    }

    #[test]
    fn a_moved_effort_reads_as_a_changed_prompt() {
        let screen = |kind: protocol::ChatPromptKind, cursor: u32, adjust: &str| ChatScreen {
            composer: protocol::ComposerState::Dialog,
            prompt: Some(ChatPrompt {
                id: "p1".to_owned(),
                kind,
                subject: "Select model".to_owned(),
                body: String::new(),
                options: Vec::new(),
                questions: Vec::new(),
                can_amend: false,
                always_allow_tip: None,
                multi: false,
                cursor: Some(cursor),
                adjust: Some(adjust.to_owned()),
                preview: None,
            }),
        };
        let picker = |cursor: u32, adjust: &str| {
            screen(protocol::ChatPromptKind::ModelPicker, cursor, adjust)
        };
        let permission =
            |cursor: u32| screen(protocol::ChatPromptKind::Permission, cursor, "High effort");
        assert!(
            same_but_cursor(&permission(1), &permission(2)),
            "a moved cursor alone is no change on a permission"
        );
        assert!(
            !same_but_cursor(&picker(1, "High effort"), &picker(2, "High effort")),
            "a moved picker cursor moves the filled row"
        );
        assert!(
            !same_but_cursor(&picker(1, "High effort"), &picker(1, "xHigh effort")),
            "a moved effort redraws the card"
        );
    }

    #[test]
    fn a_moved_cursor_on_a_preview_question_reads_as_a_changed_prompt() {
        let screen = |cursor: u32, preview: Option<&str>| ChatScreen {
            composer: protocol::ComposerState::Dialog,
            prompt: Some(ChatPrompt {
                id: "p1".to_owned(),
                kind: protocol::ChatPromptKind::Question,
                subject: "Which layout?".to_owned(),
                body: String::new(),
                options: Vec::new(),
                questions: Vec::new(),
                can_amend: false,
                always_allow_tip: None,
                multi: false,
                cursor: Some(cursor),
                adjust: None,
                preview: preview.map(str::to_owned),
            }),
        };
        assert!(
            same_but_cursor(&screen(1, None), &screen(2, None)),
            "a moved cursor alone is no change on a question without previews"
        );
        assert!(
            !same_but_cursor(&screen(1, Some("+--+")), &screen(2, Some("+--+"))),
            "a moved cursor on a preview question shows the new option's preview"
        );
        assert!(
            !same_but_cursor(&screen(1, Some("")), &screen(2, Some(""))),
            "a moved cursor on a preview question is a change even with no box drawn"
        );
    }

    #[test]
    fn a_cursor_move_on_a_rewind_prompt_is_a_change() {
        let overlay = |cursor: Option<u32>, count: u32| {
            let options = (1..=count)
                .map(|number| protocol::ChatOption {
                    number,
                    label: if number == count {
                        "Close".to_owned()
                    } else {
                        format!("message {number}")
                    },
                    description: None,
                    selected: Some(number) == cursor,
                })
                .collect();
            ChatScreen {
                composer: protocol::ComposerState::Overlay {
                    name: "rewind".to_owned(),
                },
                prompt: Some(ChatPrompt {
                    id: String::new(),
                    kind: protocol::ChatPromptKind::Overlay,
                    subject: "Rewind".to_owned(),
                    body: "Restore the code and/or conversation to the point before…".to_owned(),
                    options,
                    questions: Vec::new(),
                    can_amend: false,
                    always_allow_tip: None,
                    multi: false,
                    cursor,
                    adjust: None,
                    preview: None,
                }),
            }
        };
        assert!(
            !same_but_cursor(&overlay(Some(2), 3), &overlay(Some(3), 3)),
            "a moved cursor on a Rewind prompt fills another row"
        );
        assert!(
            same_but_cursor(&overlay(None, 1), &overlay(Some(1), 1)),
            "a Close-only overlay keeps the no-push rule"
        );
    }

    #[test]
    fn an_answered_side_question_keeps_its_prompt_id() {
        let side_question = |body: &str| ChatScreen {
            composer: protocol::ComposerState::Overlay {
                name: "btw".to_owned(),
            },
            prompt: Some(ChatPrompt {
                id: String::new(),
                kind: protocol::ChatPromptKind::Overlay,
                subject: "Side question".to_owned(),
                body: body.to_owned(),
                options: vec![protocol::ChatOption {
                    number: 1,
                    label: "Close".to_owned(),
                    description: None,
                    selected: false,
                }],
                questions: Vec::new(),
                can_amend: false,
                always_allow_tip: None,
                multi: false,
                cursor: None,
                adjust: None,
                preview: None,
            }),
        };
        let mut state = ScreenState::default();
        assert!(state.observe(side_question("what is 2+2? one word"), None, &[]));
        let pending = card_prompt(&state.shown).id.clone();
        assert!(
            state.observe(side_question("what is 2+2? one word\n\nFour"), None, &[]),
            "the answer is sent to the clients"
        );
        let answered = card_prompt(&state.shown);
        assert_eq!(answered.id, pending, "the card keeps its id");
        assert_eq!(answered.body, "what is 2+2? one word\n\nFour");
    }

    const REPL: &str = include_str!("../../agents/claude/tests/fixtures/transcripts/repl.jsonl");

    #[test]
    fn a_scripts_calls_name_it_and_its_result_carries_its_run_time() {
        let mut chat = ChatState::default();
        for line in REPL.lines() {
            apply(&mut chat, line);
        }
        let parent = |id: &str| match chat.get(id) {
            Some(ChatEntry::Tool { parent_id, .. }) => parent_id,
            other => unreachable!("{id} is not a tool: {other:?}"),
        };
        for (inner, script) in [
            ("repl_00000000-0000-4000-8000-0000000000a1", "toolu_r1"),
            ("repl_00000000-0000-4000-8000-0000000000a2", "toolu_r1"),
            ("repl_00000000-0000-4000-8000-0000000000b1", "toolu_r2"),
            ("repl_00000000-0000-4000-8000-0000000000c1", "toolu_r3"),
            ("repl_00000000-0000-4000-8000-0000000000c3", "toolu_r4"),
        ] {
            assert_eq!(parent(inner).as_deref(), Some(script), "{inner}");
        }
        assert_eq!(
            parent("toolu_r2"),
            None,
            "a later script is no script's call"
        );
        let script_ms = |id: &str| match chat.get(id) {
            Some(ChatEntry::Tool {
                script: Some(facts),
                result: Some(_),
                ..
            }) => facts.ms,
            other => unreachable!("{id} is not an answered script: {other:?}"),
        };
        assert_eq!(
            script_ms("toolu_r1"),
            Some(7250),
            "10:00:17.250 less 10:00:10.000"
        );
        assert_eq!(script_ms("toolu_r2"), Some(400));
        for (script, ms) in [
            ("toolu_r3", 4194),
            ("toolu_r4", 842),
            ("toolu_r5", 34020),
            ("toolu_r6", 2149),
        ] {
            assert_eq!(script_ms(script), Some(ms), "{script}: the event's time");
        }
    }

    #[test]
    fn a_dispatched_script_runs_untimed_until_its_event_settles_it() {
        let mut chat = ChatState::default();
        let receipt = REPL
            .lines()
            .position(|line| line.contains("(dispatched #156)"))
            .unwrap_or_else(|| unreachable!("no receipt in the fixture"));
        for line in REPL.lines().take(receipt + 1) {
            apply(&mut chat, line);
        }
        assert!(
            matches!(
                chat.get("toolu_r3"),
                Some(ChatEntry::Tool {
                    result: None,
                    script: Some(protocol::ScriptFacts {
                        eval: Some(156),
                        ms: None,
                        ..
                    }),
                    ..
                })
            ),
            "{:?}",
            chat.get("toolu_r3")
        );
    }

    #[test]
    fn a_restarted_transcript_forgets_its_scripts() {
        let mut chat = ChatState::default();
        let lines: Vec<&str> = REPL.lines().collect();
        // The first script's call and its at-once result: its window is open.
        for line in &lines[..3] {
            apply(&mut chat, line);
        }
        chat.restart();
        apply(&mut chat, lines[3]);
        assert!(
            matches!(
                chat.get("repl_00000000-0000-4000-8000-0000000000a1"),
                Some(ChatEntry::Tool {
                    parent_id: None,
                    ..
                })
            ),
            "{:?}",
            chat.entries
        );
    }

    #[test]
    fn the_reply_carries_the_newest_entries_and_counts_the_rest() {
        let mut chat = ChatState::default();
        let total = CHAT_REPLY_CAP + 3;
        for n in 1..=total {
            apply(&mut chat, &prompt(&format!("u-{n}"), n, None, "hi"));
        }
        let (entries, hidden) = chat.reply();
        assert_eq!(entries.len(), CHAT_REPLY_CAP);
        assert_eq!(hidden, 3);
        assert_eq!(entry_id(&entries[0]), Some("u-4"));
        assert_eq!(
            entry_id(&entries[CHAT_REPLY_CAP - 1]),
            Some(format!("u-{total}").as_str())
        );
    }

    #[test]
    fn entries_keep_the_order_the_transcript_wrote_them() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, None, "first"));
        apply(&mut chat, &answer("a-3", 3, "an answer"));
        let change = apply(&mut chat, &queued("q-2", Some(2), "typed mid-turn"));
        assert_eq!(ids(&change.entries), ["q-2"]);
        apply(&mut chat, &queued("q-untimed", None, "no time"));
        let (entries, hidden) = chat.reply();
        assert_eq!(hidden, 0);
        assert_eq!(
            ids(&entries),
            ["u-1", "a-3", "q-2", "q-untimed"],
            "an append has no place, so a reload must not order otherwise"
        );
    }

    #[test]
    fn a_live_line_without_a_prompt_key_is_not_shown() {
        let mut chat = ChatState::default();
        for message_key in [Some("m1".to_owned()), None] {
            chat.merge_live(PlacedLine {
                line: LiveLine {
                    text: "stray".to_owned(),
                    index: 0,
                    message_key,
                    prompt_key: None,
                },
                place: Some(0),
            });
        }
        assert_eq!(chat.take_changed_live(), Vec::new());
        assert_eq!(chat.reply(), (Vec::new(), 0));
    }

    #[test]
    fn a_live_piece_held_through_the_first_read_is_not_taken_by_its_answers() {
        let mut chat = ChatState::starting_with(None, true);
        chat.merge_live(live("P1", "m2", 0, "two"));
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        let first = apply(&mut chat, &answer("a-1", 2, "one, in full"));
        assert_eq!(
            first.removed,
            Vec::<String>::new(),
            "a-1 was in the file before m2 arrived"
        );
        assert!(chat.catch_up(), "the held piece is sent with the chat");
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "live:m2"]);
        let second = apply(&mut chat, &answer("a-2", 3, "two, in full"));
        assert_eq!(second.removed, ["live:m2"]);
    }

    #[test]
    fn live_pieces_join_in_index_order() {
        let mut chat = ChatState::default();
        chat.merge_live(live("P1", "m1", 1, "second"));
        chat.merge_live(live("P1", "m1", 0, "first\n"));
        assert_eq!(
            chat.take_changed_live(),
            [ChatEntry::Answer {
                id: "live:m1".to_owned(),
                text: "first\nsecond".to_owned(),
                live: true,
            }]
        );
        assert!(chat.take_changed_live().is_empty(), "nothing changed since");
        chat.merge_live(live("P1", "m2", 0, "print(1)\n"));
        chat.merge_live(live("P1", "m2", 1, "print(2)\n"));
        assert_eq!(
            chat.take_changed_live(),
            [ChatEntry::Answer {
                id: "live:m2".to_owned(),
                text: "print(1)\nprint(2)\n".to_owned(),
                live: true,
            }],
            "a piece carries its own line breaks: no blank line between them"
        );
    }

    #[test]
    fn the_answers_of_a_turn_replace_its_live_messages_in_arrival_order() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        chat.merge_live(live("P1", "m1", 0, "one"));
        chat.merge_live(live("P1", "m2", 0, "two"));
        let first = apply(&mut chat, &answer("a-1", 2, "one, in full"));
        assert_eq!(first.removed, ["live:m1"]);
        assert_eq!(ids(&first.entries), ["a-1"]);
        let second = apply(&mut chat, &answer("a-2", 3, "two, in full"));
        assert_eq!(second.removed, ["live:m2"]);
        let (entries, _) = chat.reply();
        assert_eq!(ids(&entries), ["u-1", "a-1", "a-2"]);
        chat.merge_live(live("P1", "m1", 1, "late piece"));
        assert!(
            chat.take_changed_live().is_empty(),
            "a finished message stays gone"
        );
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "a-2"]);
    }

    /// The record of a turn's end, `uuid`, at second `n`.
    fn turn_end(uuid: &str, n: usize) -> String {
        serde_json::json!({
            "type": "system", "subtype": "turn_duration", "uuid": uuid,
            "timestamp": stamp(n), "durationMs": 4200,
        })
        .to_string()
    }

    fn has_live(entries: &[ChatEntry]) -> bool {
        ids(entries).iter().any(|id| id.starts_with("live:"))
    }

    /// P1's turn with a live answer `live:m1` its transcript never matched,
    /// ended; the change the turn's end made.
    fn ended_unmatched_turn(chat: &mut ChatState) -> Change {
        apply(chat, &prompt("u-1", 1, Some("P1"), "go"));
        chat.merge_live(live("P1", "m1", 0, "on its way"));
        assert_eq!(ids(&chat.take_changed_live()), ["live:m1"]);
        apply(chat, &turn_end("e-1", 3))
    }

    #[test]
    fn a_turn_end_ends_its_unmatched_live_answers() {
        let mut chat = ChatState::default();
        let change = ended_unmatched_turn(&mut chat);
        assert_eq!(change.removed, ["live:m1"]);
        assert!(!has_live(&chat.reply().0), "no live row outlives its turn");
    }

    #[test]
    fn an_interrupt_ends_the_turns_live_answer_without_starting_a_turn() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        chat.merge_live(live("P1", "m1", 0, "on its way"));
        assert_eq!(ids(&chat.take_changed_live()), ["live:m1"]);
        let interrupt = serde_json::json!({
            "type": "user", "uuid": "i-2", "timestamp": stamp(3),
            "message": {"role": "user", "content": "[Request interrupted by user]"},
        })
        .to_string();
        let change = apply(&mut chat, &interrupt);
        assert_eq!(
            change.removed,
            ["live:m1"],
            "the interrupt ends the live answer like a prompt does"
        );
        assert!(
            !has_live(&chat.reply().0),
            "no live row outlives the interrupt"
        );
        assert!(
            !chat.turn_starts.contains("i-2"),
            "an interrupt notice starts no turn"
        );
        let lines = chat.stretch_lines();
        let line_ids: Vec<&str> = lines.iter().map(|line| line.id.as_str()).collect();
        assert_eq!(line_ids, ["u-1"]);
    }

    #[test]
    fn a_peer_message_starts_a_turn() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        let body = "The fix is on main.";
        let peer = serde_json::json!({
            "type": "user", "uuid": "g-2", "timestamp": stamp(3), "promptId": "P2",
            "isMeta": true, "promptSource": "system", "turnOrigin": "peer",
            "message": {"role": "user", "content": format!(
                "Another Claude session sent a message:\n<cross-session-message from=\"uds:x\" \
                 from-name=\"yaat-3a\">\n{body}\n</cross-session-message>\n\nThis came from another session."
            )},
            "origin": {"kind": "peer", "from": "uds:x", "name": "yaat-3a", "body": body},
        })
        .to_string();
        apply(&mut chat, &peer);
        assert!(
            chat.turn_starts.contains("g-2"),
            "a peer message starts a turn"
        );
        let lines = chat.stretch_lines();
        let line_ids: Vec<&str> = lines.iter().map(|line| line.id.as_str()).collect();
        assert_eq!(line_ids, ["u-1", "g-2"]);
        assert!(
            lines[1].text.starts_with(body),
            "the turn is named by the message: {:?}",
            lines[1]
        );
    }

    #[test]
    fn a_late_piece_of_an_ended_message_is_dropped() {
        let mut chat = ChatState::default();
        ended_unmatched_turn(&mut chat);
        chat.merge_live(live("P1", "m1", 1, "late piece"));
        assert!(chat.take_changed_live().is_empty(), "m1 is finished");
        assert!(!has_live(&chat.reply().0));
        chat.merge_live(live("P1", "m2", 0, "a later turn's"));
        assert_eq!(
            ids(&chat.take_changed_live()),
            ["live:m2"],
            "a turn's end does not block a later turn under the same prompt"
        );
    }

    #[test]
    fn a_late_live_line_of_a_command_turns_landed_answer_is_not_shown() {
        let mut chat = ChatState::default();
        apply(
            &mut chat,
            &prompt("c-1", 41, Some("P1"), "<bash-input> echo hi</bash-input>"),
        );
        let output = serde_json::json!({
            "type": "user", "uuid": "o-1", "parentUuid": "c-1", "promptId": "P1",
            "timestamp": stamp(41), "message": {"role": "user",
                "content": "<bash-stdout>hi</bash-stdout><bash-stderr></bash-stderr>"},
        });
        apply(&mut chat, &output.to_string());
        apply(&mut chat, &answer("a-1", 43, "alpha\nbeta\ngamma"));
        apply(&mut chat, &turn_end("e-1", 43));
        chat.merge_live(live("P1", "m1", 0, "alpha\n"));
        chat.merge_live(live("P1", "m1", 1, "beta\ngamma"));
        assert_eq!(ids(&chat.reply().0), ["c-1", "a-1", "e-1"]);
    }

    /// P1's turn, its prompt read, no line of it placed.
    fn unplaced_turn() -> ChatState {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        chat
    }

    #[test]
    fn a_live_message_before_its_answer_is_replaced_by_it() {
        let mut chat = unplaced_turn();
        chat.merge_live(live("P1", "m1", 0, "one"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "live:m1"]);
        let change = apply(&mut chat, &answer("a-1", 2, "one, in full"));
        assert_eq!(change.removed, ["live:m1"]);
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1"]);
    }

    #[test]
    fn a_first_live_piece_after_its_landed_answer_is_not_shown() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        chat.merge_live(live("P1", "m1", 0, "one"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1"]);
    }

    #[test]
    fn of_two_messages_only_the_one_whose_answer_has_not_landed_is_shown() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        chat.merge_live(live("P1", "m1", 0, "one"));
        chat.merge_live(live("P1", "m2", 0, "two"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "live:m2"]);
        let change = apply(&mut chat, &answer("a-2", 3, "two, in full"));
        assert_eq!(change.removed, ["live:m2"]);
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "a-2"]);
    }

    #[test]
    fn two_messages_after_both_their_answers_are_not_shown() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        apply(&mut chat, &answer("a-2", 3, "two, in full"));
        chat.merge_live(live("P1", "m1", 0, "one"));
        chat.merge_live(live("P1", "m2", 0, "two"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "a-2"]);
    }

    #[test]
    fn a_live_message_read_before_its_prompts_record_is_replaced_by_its_answer() {
        let mut chat = ChatState::default();
        chat.merge_live(live("P1", "m1", 0, "one"));
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "live:m1"]);
        let change = apply(&mut chat, &answer("a-1", 2, "one, in full"));
        assert_eq!(change.removed, ["live:m1"]);
    }

    /// P1's turn with `a-1` already written when the chat was loaded.
    fn loaded_mid_turn() -> ChatState {
        let mut chat = ChatState::starting_with(None, true);
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        chat.catch_up();
        chat
    }

    #[test]
    fn a_message_after_a_mid_turn_load_is_replaced_by_its_answer() {
        let mut chat = loaded_mid_turn();
        chat.merge_live(live("P1", "m2", 0, "two"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "live:m2"]);
        let change = apply(&mut chat, &answer("a-2", 3, "two, in full"));
        assert_eq!(change.removed, ["live:m2"]);
    }

    #[test]
    fn a_message_after_its_answer_following_a_mid_turn_load_is_not_shown() {
        let mut chat = loaded_mid_turn();
        apply(&mut chat, &answer("a-2", 3, "two, in full"));
        chat.merge_live(live("P1", "m2", 0, "two"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "a-2"]);
    }

    #[test]
    fn a_new_message_under_the_same_prompt_after_its_turn_end_is_shown() {
        let mut chat = unplaced_turn();
        chat.merge_live(live("P1", "m1", 0, "one"));
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        apply(&mut chat, &turn_end("e-1", 3));
        chat.merge_live(live("P1", "m2", 0, "two"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "e-1", "live:m2"]);
    }

    #[test]
    fn a_message_of_a_prompt_typed_again_after_a_rewind_is_shown() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        apply(&mut chat, &prompt("u-2", 3, Some("P2"), "go"));
        assert!(chat.rewind("go", None));
        chat.merge_live(live("P2", "m2", 0, "two"));
        assert_eq!(ids(&chat.reply().0), ["u-2", "live:m2"]);
    }

    #[test]
    fn a_later_piece_arriving_first_after_the_turn_end_is_not_shown() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "alpha\nbeta\ngamma\ndelta"));
        apply(&mut chat, &turn_end("e-1", 3));
        chat.merge_live(live("P1", "m1", 3, "delta"));
        chat.merge_live(live("P1", "m1", 0, "alpha\n"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "e-1"]);
    }

    #[test]
    fn a_blank_piece_arriving_first_after_the_turn_end_leaves_the_text_to_decide() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "alpha\n\nbeta"));
        apply(&mut chat, &turn_end("e-1", 3));
        chat.merge_live(live("P1", "m1", 1, "\n"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "e-1"]);
        chat.merge_live(live("P1", "m1", 0, "alpha\n"));
        chat.merge_live(live("P1", "m1", 2, "beta"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "e-1"]);
    }

    #[test]
    fn an_answer_with_no_live_line_leaves_the_next_message_its_place() {
        let mut chat = unplaced_turn();
        chat.merge_live(live("P1", "m1", 0, "one"));
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        apply(&mut chat, &answer("a-2", 3, "two, in full"));
        chat.merge_live(live("P1", "m3", 0, "three"));
        chat.merge_live(live("P1", "m2", 0, "two"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "a-2", "live:m3"]);
        let change = apply(&mut chat, &answer("a-3", 4, "three, in full"));
        assert_eq!(change.removed, ["live:m3"]);
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "a-2", "a-3"]);
    }

    #[test]
    fn a_message_after_an_answer_landed_unseen_after_the_load_is_replaced_by_its_own() {
        let mut chat = loaded_mid_turn();
        apply(&mut chat, &answer("a-2", 3, "two, in full"));
        chat.merge_live(live("P1", "m3", 0, "three"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "a-2", "live:m3"]);
        let change = apply(&mut chat, &answer("a-3", 4, "three, in full"));
        assert_eq!(change.removed, ["live:m3"]);
    }

    #[test]
    fn a_late_piece_of_an_answer_written_before_the_load_is_not_shown() {
        let mut chat = loaded_mid_turn();
        chat.merge_live(live("P1", "m1", 1, "in full"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1"]);
    }

    #[test]
    fn a_message_after_an_answer_no_live_line_sent_is_replaced_by_its_own() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "API Error: overloaded"));
        chat.merge_live(live("P1", "m1", 0, "one"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "live:m1"]);
        let change = apply(&mut chat, &answer("a-2", 3, "one, in full"));
        assert_eq!(change.removed, ["live:m1"]);
    }

    #[test]
    fn a_live_message_of_another_prompt_is_not_compared_with_the_turns_answers() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        chat.merge_live(live("P2", "m2", 0, "one"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "live:m2"]);
    }

    #[test]
    fn a_common_line_arriving_before_a_messages_first_piece_does_not_hide_it() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "Run it:\n```\nls\n```"));
        chat.merge_live(live("P1", "m2", 3, "```"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1"]);
        chat.merge_live(live("P1", "m2", 0, "Next I will"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "live:m2"]);
        let change = apply(&mut chat, &answer("a-2", 3, "Next I will\n```"));
        assert_eq!(change.removed, ["live:m2"]);
    }

    #[test]
    fn a_late_copy_with_its_pieces_out_of_order_is_not_shown() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "alpha\nbeta\ngamma"));
        chat.merge_live(live("P1", "m1", 2, "gamma"));
        chat.merge_live(live("P1", "m1", 0, "alpha\n"));
        chat.merge_live(live("P1", "m1", 1, "beta\n"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1"]);
    }

    #[test]
    fn a_late_copy_whose_first_piece_is_lost_is_not_shown() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "alpha\nbeta\ngamma"));
        chat.merge_live(live("P1", "m1", 1, "beta\n"));
        chat.merge_live(live("P1", "m1", 2, "gamma"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1"]);
    }

    #[test]
    fn a_second_prompt_row_of_a_turn_does_not_hide_its_earlier_answers() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        apply(&mut chat, &prompt("u-2", 3, Some("P1"), "and this"));
        chat.merge_live(live("P1", "m1", 0, "one"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "u-2"]);
    }

    /// P1's turn answered, then P2's, whose prompt record makes no entry.
    fn turn_after_a_prompt_with_no_entry() -> ChatState {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "Done. All tests pass."));
        let clear = "<command-name>/clear</command-name>\n<command-args></command-args>";
        let change = apply(&mut chat, &prompt("u-2", 3, Some("P2"), clear));
        assert!(change.entries.is_empty(), "{:?}", change.entries);
        chat
    }

    #[test]
    fn a_new_turns_message_is_not_compared_with_the_turn_before() {
        let mut chat = turn_after_a_prompt_with_no_entry();
        chat.merge_live(live("P2", "m2", 0, "Done."));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "live:m2"]);
        let change = apply(&mut chat, &answer("a-2", 4, "Done."));
        assert_eq!(change.removed, ["live:m2"]);
    }

    #[test]
    fn a_new_turns_blank_first_piece_opens_its_message() {
        let mut chat = turn_after_a_prompt_with_no_entry();
        chat.merge_live(live("P2", "m2", 0, "\n"));
        chat.merge_live(live("P2", "m2", 1, "Done."));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "live:m2"]);
    }

    #[test]
    fn a_late_copy_after_a_narrated_reply_is_not_shown() {
        let mut chat = unplaced_turn();
        apply(&mut chat, &answer("a-1", 2, "one, in full"));
        apply(&mut chat, &narration("n-1", 3, "two, narrated"));
        chat.merge_live(live("P1", "m1", 0, "one"));
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "n-1"]);
    }

    #[test]
    fn a_reapplied_turn_end_keeps_the_new_live_answer() {
        let mut chat = ChatState::default();
        ended_unmatched_turn(&mut chat);
        chat.merge_live(live("P1", "m2", 0, "a later turn's"));
        let again = apply(&mut chat, &turn_end("e-1", 3));
        assert!(again.removed.is_empty(), "{:?}", again.removed);
        assert_eq!(ids(&chat.reply().0), ["u-1", "e-1", "live:m2"]);
    }

    #[test]
    fn a_turn_end_keeps_another_prompts_live_answer() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        chat.merge_live(live("P2", "m2", 0, "the next turn's"));
        let change = apply(&mut chat, &turn_end("e-1", 3));
        assert!(change.removed.is_empty(), "{:?}", change.removed);
        assert_eq!(ids(&chat.reply().0), ["u-1", "e-1", "live:m2"]);
    }

    #[test]
    fn a_live_message_after_its_turns_landed_answers_takes_the_next_place() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        let change = apply(&mut chat, &answer("a-1", 2, "done"));
        assert!(change.removed.is_empty(), "no live message to replace");
        chat.merge_live(live("P1", "m2", 0, "the next one"));
        assert_eq!(
            ids(&chat.take_changed_live()),
            ["live:m2"],
            "m2 follows a-1, it is not a-1's message"
        );
        let second = apply(&mut chat, &answer("a-2", 3, "the next one, in full"));
        assert_eq!(second.removed, ["live:m2"]);
    }

    #[test]
    fn a_piece_of_an_ended_prompt_under_a_new_message_is_not_shown() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        apply(&mut chat, &prompt("u-2", 2, Some("P2"), "again"));
        chat.merge_live(live("P1", "m9", 0, "late, under a new key"));
        assert!(chat.take_changed_live().is_empty(), "P1's turn is over");
        assert_eq!(ids(&chat.reply().0), ["u-1", "u-2"]);
    }

    /// The card the screen shows for script `eval` running `Build it`.
    fn live_card(eval: u32) -> ChatEntry {
        live_card_named(eval, "Build it")
    }

    /// The card the screen shows for script `eval` running `description`.
    fn live_card_named(eval: u32, description: &str) -> ChatEntry {
        ChatEntry::Tool {
            id: format!("live-script:{eval}"),
            name: "REPL".to_owned(),
            summary: description.to_owned(),
            input: String::new(),
            result: None,
            parent_id: None,
            tail_paths: Vec::new(),
            kind: ToolKind::Script,
            script: Some(protocol::ScriptFacts {
                description: description.to_owned(),
                eval: Some(eval),
                ms: None,
                error: None,
            }),
        }
    }

    /// A model's `REPL` call `tool_id` running `Build it`, record `uuid` at
    /// second `n`.
    fn repl_call(uuid: &str, n: usize, tool_id: &str) -> String {
        repl_call_named(uuid, n, tool_id, "Build it")
    }

    /// A model's `REPL` call `tool_id` running `description`, record `uuid`
    /// at second `n`.
    fn repl_call_named(uuid: &str, n: usize, tool_id: &str, description: &str) -> String {
        serde_json::json!({
            "type": "assistant", "uuid": uuid, "timestamp": stamp(n), "madeBy": "model",
            "message": {"role": "assistant", "type": "message", "model": "fake-model",
                "content": [{"type": "tool_use", "id": tool_id, "name": "REPL",
                    "input": {"code": "1", "description": description}}],
                "stop_reason": "tool_use"},
        })
        .to_string()
    }

    /// The receipt of `REPL` call `tool_id`, record `uuid` at second `n`: it
    /// runs in the background as `eval`.
    fn repl_receipt(uuid: &str, n: usize, tool_id: &str, eval: u32) -> String {
        let text = format!("(dispatched #{eval})");
        serde_json::json!({
            "type": "user", "uuid": uuid, "timestamp": stamp(n),
            "toolUseResult": {"code": "1", "result": text, "stdout": "", "stderr": "",
                "evalId": eval, "asyncDispatched": true},
            "message": {"role": "user", "content": [{"tool_use_id": tool_id,
                "type": "tool_result", "content": text, "is_error": false}]},
        })
        .to_string()
    }

    /// The result of `REPL` call `tool_id`, record `uuid` at second `n`: the
    /// script ran at once and returned `done`, with no receipt.
    fn repl_done(uuid: &str, n: usize, tool_id: &str) -> String {
        serde_json::json!({
            "type": "user", "uuid": uuid, "timestamp": stamp(n),
            "toolUseResult": {"code": "1", "result": "done", "stdout": "", "stderr": ""},
            "message": {"role": "user", "content": [{"tool_use_id": tool_id,
                "type": "tool_result", "content": "done", "is_error": false}]},
        })
        .to_string()
    }

    /// P1's turn showing the live cards of script 9 (`Build it`) and script
    /// 10 (`Test it`).
    fn two_cards_in_turn(chat: &mut ChatState) {
        apply(chat, &prompt("u-1", 1, Some("P1"), "go"));
        assert!(chat.merge_cards(vec![live_card(9), live_card_named(10, "Test it")]));
    }

    /// P1's turn showing script 9's live card, sent.
    fn card_in_turn(chat: &mut ChatState) {
        apply(chat, &prompt("u-1", 1, Some("P1"), "go"));
        assert!(chat.merge_cards(vec![live_card(9)]));
        assert_eq!(ids(&chat.take_changed_live()), ["live-script:9"]);
    }

    fn has_live_card(entries: &[ChatEntry]) -> bool {
        ids(entries).iter().any(|id| id.starts_with("live-script:"))
    }

    #[test]
    fn a_live_card_follows_the_live_answer_before_it() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        chat.merge_live(live("P1", "m1", 0, "building"));
        assert!(chat.merge_cards(vec![live_card(9)]));
        assert_eq!(ids(&chat.reply().0), ["u-1", "live:m1", "live-script:9"]);
        assert_eq!(ids(&chat.take_changed_live()), ["live:m1", "live-script:9"]);
    }

    #[test]
    fn a_live_card_merged_again_changes_nothing() {
        let mut chat = ChatState::default();
        card_in_turn(&mut chat);
        assert!(!chat.merge_cards(vec![live_card(9)]));
        assert_eq!(chat.take_changed_live(), Vec::new());
        assert_eq!(ids(&chat.reply().0), ["u-1", "live-script:9"]);
    }

    #[test]
    fn the_transcripts_script_card_ends_its_live_card() {
        let mut chat = ChatState::default();
        card_in_turn(&mut chat);
        let call = apply(&mut chat, &repl_call("a-2", 2, "toolu_9"));
        assert!(call.removed.is_empty(), "the call has no eval yet");
        let receipt = apply(&mut chat, &repl_receipt("r-3", 3, "toolu_9", 9));
        assert_eq!(receipt.removed, ["live-script:9"]);
        assert_eq!(ids(&receipt.entries), ["toolu_9"]);
        assert!(!chat.merge_cards(vec![live_card(9)]), "script 9 landed");
        assert_eq!(chat.take_changed_live(), Vec::new());
        assert_eq!(ids(&chat.reply().0), ["u-1", "toolu_9"]);
    }

    #[test]
    fn a_live_card_ends_with_its_turn() {
        let interrupt = serde_json::json!({
            "type": "user", "uuid": "i-2", "timestamp": stamp(3),
            "message": {"role": "user", "content": "[Request interrupted by user]"},
        })
        .to_string();
        let ends = [
            turn_end("e-1", 3),
            prompt("u-2", 3, Some("P2"), "again"),
            interrupt,
        ];
        for end in ends {
            let mut chat = ChatState::default();
            card_in_turn(&mut chat);
            let change = apply(&mut chat, &end);
            assert_eq!(change.removed, ["live-script:9"], "{end}");
            assert!(!has_live_card(&chat.reply().0), "{end}");
            assert!(!chat.merge_cards(vec![live_card(9)]), "{end}: card 9 ended");
        }
    }

    #[test]
    fn a_live_card_of_a_landed_script_makes_nothing() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        apply(&mut chat, &repl_call("a-2", 2, "toolu_9"));
        apply(&mut chat, &repl_receipt("r-3", 3, "toolu_9", 9));
        assert!(!chat.merge_cards(vec![live_card(9)]));
        assert_eq!(chat.take_changed_live(), Vec::new());
        assert!(!has_live_card(&chat.reply().0));
    }

    #[test]
    fn a_live_card_needs_a_turn_and_a_caught_up_chat() {
        let mut chat = ChatState::default();
        assert!(!chat.merge_cards(vec![live_card(9)]), "no turn");
        assert_eq!(chat.take_changed_live(), Vec::new());
        let mut chat = ChatState::starting_with(None, true);
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        assert!(!chat.merge_cards(vec![live_card(9)]), "catching up");
        chat.catch_up();
        assert!(!has_live_card(&chat.reply().0));
        assert!(chat.merge_cards(vec![live_card(9)]), "offered again");
    }

    #[test]
    fn a_live_card_takes_no_answer_ordinal() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        chat.merge_live(live("P1", "m1", 0, "one"));
        assert!(chat.merge_cards(vec![live_card(9)]));
        chat.merge_live(live("P1", "m2", 0, "two"));
        let first = apply(&mut chat, &answer("a-1", 2, "one, in full"));
        assert_eq!(first.removed, ["live:m1"]);
        let second = apply(&mut chat, &answer("a-2", 3, "two, in full"));
        assert_eq!(second.removed, ["live:m2"]);
        assert_eq!(ids(&chat.reply().0), ["u-1", "a-1", "a-2", "live-script:9"]);
    }

    #[test]
    fn a_script_that_ran_at_once_ends_its_live_card() {
        let mut chat = ChatState::default();
        card_in_turn(&mut chat);
        apply(&mut chat, &repl_call("a-2", 2, "toolu_9"));
        let done = apply(&mut chat, &repl_done("r-3", 3, "toolu_9"));
        assert_eq!(done.removed, ["live-script:9"]);
        assert_eq!(ids(&chat.reply().0), ["u-1", "toolu_9"]);
        assert!(chat.merge_cards(vec![live_card_named(10, "Test it")]));
        let again = apply(&mut chat, &repl_done("r-3", 3, "toolu_9"));
        assert!(
            again.removed.is_empty(),
            "script 9's outcome already landed"
        );
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        apply(&mut chat, &repl_call("a-2", 2, "toolu_9"));
        let done = apply(&mut chat, &repl_done("r-3", 3, "toolu_9"));
        assert!(done.removed.is_empty(), "the turn has no live card");
    }

    #[test]
    fn a_script_that_ran_at_once_ends_the_live_card_of_its_description_else_the_oldest() {
        let mut chat = ChatState::default();
        two_cards_in_turn(&mut chat);
        apply(&mut chat, &repl_call_named("a-2", 2, "toolu_10", "Test it"));
        let done = apply(&mut chat, &repl_done("r-3", 3, "toolu_10"));
        assert_eq!(done.removed, ["live-script:10"]);
        assert_eq!(ids(&chat.reply().0), ["u-1", "toolu_10", "live-script:9"]);
        let mut chat = ChatState::default();
        two_cards_in_turn(&mut chat);
        apply(&mut chat, &repl_call_named("a-2", 2, "toolu_11", "Lint it"));
        let done = apply(&mut chat, &repl_done("r-3", 3, "toolu_11"));
        assert_eq!(
            done.removed,
            ["live-script:9"],
            "no card shows its description"
        );
    }

    #[test]
    fn a_live_card_is_known_by_its_eval_and_description() {
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        apply(&mut chat, &repl_call("a-2", 2, "toolu_9"));
        apply(&mut chat, &repl_receipt("r-3", 3, "toolu_9", 9));
        assert!(
            chat.merge_cards(vec![live_card_named(9, "Other script")]),
            "a new agent process numbers its scripts anew"
        );
        let mut chat = ChatState::default();
        card_in_turn(&mut chat);
        apply(&mut chat, &turn_end("e-1", 3));
        assert!(
            !chat.merge_cards(vec![live_card(9)]),
            "card 9 ended with its turn"
        );
        apply(&mut chat, &prompt("u-2", 4, Some("P2"), "again"));
        assert!(!chat.merge_cards(vec![live_card(9)]), "card 9 ended");
        assert!(chat.merge_cards(vec![live_card_named(9, "Other script")]));
        assert_eq!(ids(&chat.take_changed_live()), ["live-script:9"]);
    }

    #[test]
    fn a_rewrapped_live_card_is_sent_again_and_would_take_agrees_with_merging() {
        let mut chat = ChatState::default();
        assert!(!chat.would_take(&[live_card(9)]), "no turn");
        card_in_turn(&mut chat);
        assert!(!chat.would_take(&[live_card(9)]), "unchanged");
        assert!(
            chat.would_take(&[live_card(9), live_card(10)]),
            "card 10 is new"
        );
        let rewrapped = live_card_named(9, "Build it all");
        assert!(chat.would_take(std::slice::from_ref(&rewrapped)));
        assert!(chat.merge_cards(vec![rewrapped.clone()]));
        assert_eq!(chat.take_changed_live(), std::slice::from_ref(&rewrapped));
        assert_eq!(ids(&chat.reply().0), ["u-1", "live-script:9"]);
        apply(
            &mut chat,
            &repl_call_named("a-2", 2, "toolu_9", "Build it all"),
        );
        apply(&mut chat, &repl_receipt("r-3", 3, "toolu_9", 9));
        assert!(!chat.would_take(&[rewrapped]), "script 9 landed");
    }

    #[test]
    fn a_held_piece_of_a_prompt_the_first_read_ended_is_not_shown() {
        let mut chat = ChatState::starting_with(None, true);
        chat.merge_live(live("P1", "m1", 0, "held"));
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        apply(&mut chat, &prompt("u-2", 2, Some("P2"), "again"));
        chat.catch_up();
        assert!(chat.take_changed_live().is_empty(), "P1's turn is over");
        assert_eq!(ids(&chat.reply().0), ["u-1", "u-2"]);
    }

    #[test]
    fn a_replacement_entry_keeps_its_first_time() {
        let call = serde_json::json!({
            "type": "assistant", "uuid": "c-1", "timestamp": stamp(10),
            "message": {"id": "msg-c-1", "role": "assistant", "type": "message",
                "content": [{"type": "tool_use", "id": "t-1", "name": "Bash",
                    "input": {"command": "ls"}}]},
        })
        .to_string();
        let done = serde_json::json!({
            "type": "user", "uuid": "r-1", "timestamp": stamp(70),
            "message": {"role": "user",
                "content": [{"type": "tool_result", "tool_use_id": "t-1", "content": "ok"}]},
        })
        .to_string();
        let mut chat = ChatState::default();
        apply(&mut chat, &call);
        let change = apply(&mut chat, &done);
        assert!(
            ids(&change.entries).contains(&"t-1"),
            "the result replaces the card"
        );
        let first: DateTime<Utc> = stamp(10).parse().expect("a valid time");
        assert_eq!(chat.times.get("t-1"), Some(&Some(first)));
    }

    #[test]
    fn a_system_prompt_row_starts_its_own_stretch() {
        let hour = 3600;
        let bang = serde_json::json!({
            "type": "user", "uuid": "bang", "timestamp": stamp(14 * hour),
            "message": {"role": "user", "content": "<bash-input>git status</bash-input>"},
        })
        .to_string();
        let mut chat = ChatState::default();
        apply(&mut chat, &prompt("p", 10 * hour, Some("P1"), "Fix it"));
        apply(&mut chat, &answer("a", 10 * hour + 120, "Done"));
        apply(&mut chat, &bang);
        let lines = chat.stretch_lines();
        let line_ids: Vec<&str> = lines.iter().map(|line| line.id.as_str()).collect();
        assert_eq!(line_ids, ["p", "bang"]);
        assert_eq!(lines[0].text, "Fix it (2m)");
        assert_eq!(lines[0].to_entry, "a", "nothing after 10:02 joins p");
        let answered: DateTime<Utc> = stamp(10 * hour + 120).parse().expect("a valid time");
        assert_eq!(lines[0].ended_at, Some(answered));
        assert_eq!(
            (lines[1].from_entry.as_str(), lines[1].text.as_str()),
            ("bang", "! git status (<1m)")
        );
    }

    #[test]
    fn a_restart_keeps_only_the_starting_row() {
        let cleared = ChatEntry::System {
            id: "cleared:c2".to_owned(),
            text: CLEARED_TEXT.to_owned(),
        };
        let mut chat = ChatState::starting_with(Some(cleared.clone()), false);
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
        chat.merge_live(live("P1", "m1", 0, "on its way"));
        chat.restart();
        assert_eq!(chat.reply(), (vec![cleared], 0));
    }

    /// A chat of the turns `a`, `b` and `c` and the new turn `new`.
    fn three_turns() -> ChatState {
        let mut chat = ChatState::starting_with(None, false);
        for line in [
            prompt("u-1", 1, Some("P1"), "a"),
            answer("m-1", 2, "one"),
            prompt("u-2", 3, Some("P2"), "b"),
            answer("m-2", 4, "two"),
            prompt("u-3", 5, Some("P3"), "c"),
            answer("m-3", 6, "three"),
            prompt("u-4", 7, Some("P4"), "new"),
        ] {
            apply(&mut chat, &line);
        }
        chat
    }

    #[test]
    fn a_rewind_drops_the_turns_after_the_restored_message() {
        let mut chat = three_turns();
        assert!(chat.rewind("b", None));
        assert_eq!(ids(&chat.entries), ["u-1", "m-1", "u-4"]);
        assert_eq!(chat.index.len(), 3, "the index follows the entries");
        assert!(
            chat.turn_starts.contains("u-4"),
            "the new turn still begins one"
        );
        assert!(!chat.turn_starts.contains("u-2"));
        assert!(chat.stale, "the loaders are sent the chat whole");
    }

    #[test]
    fn a_rewind_of_a_message_sent_twice_drops_from_its_last_turn() {
        let mut chat = ChatState::starting_with(None, false);
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "a"));
        apply(&mut chat, &prompt("u-2", 2, Some("P2"), "b"));
        apply(&mut chat, &prompt("u-3", 3, Some("P3"), "b"));
        apply(&mut chat, &prompt("u-4", 4, Some("P4"), "new"));
        assert!(chat.rewind("b", None));
        assert_eq!(ids(&chat.entries), ["u-1", "u-2", "u-4"]);
    }

    /// A chat of the turn `a`, two turns `continue` at seconds 10 and 100,
    /// and the new turn `new` at second 200.
    fn two_continues() -> ChatState {
        repeated(10, 100, 200)
    }

    /// A chat of the turn `a`, two turns `continue` at seconds `older` and
    /// `newer`, and the new turn `new` at second `new`.
    fn repeated(older: usize, newer: usize, new: usize) -> ChatState {
        let mut chat = ChatState::starting_with(None, false);
        for line in [
            prompt("u-1", 1, Some("P1"), "a"),
            answer("m-1", 2, "one"),
            prompt("u-2", older, Some("P2"), "continue"),
            answer("m-2", older + 1, "two"),
            prompt("u-3", newer, Some("P3"), "continue"),
            answer("m-3", newer + 1, "three"),
            prompt("u-4", new, Some("P4"), "new"),
        ] {
            apply(&mut chat, &line);
        }
        chat
    }

    /// The age `secs`, in a row whose unit is `unit` seconds, read at second
    /// `at` of the test's day.
    fn aged(secs: u64, unit: u64, at: usize) -> RestoreAge {
        RestoreAge {
            age: Duration::from_secs(secs),
            unit: Duration::from_secs(unit),
            at: stamp(at).parse().expect("a stamp parses"),
        }
    }

    #[test]
    fn a_restore_to_the_older_copy_of_a_repeated_prompt_drops_from_the_older_copy() {
        let mut chat = two_continues();
        // Noted at second 205: the older copy is 195 s old, the newer 105 s.
        assert!(chat.rewind("continue", Some(aged(190, 1, 205))));
        assert_eq!(ids(&chat.entries), ["u-1", "m-1", "u-4"]);
    }

    #[test]
    fn an_hour_age_row_picks_the_older_copy_it_rounds_down_to() {
        // Read at second 7000: the copies are 6600 s and 3000 s old, and the
        // screen shows the older as "(1h ago)".
        let mut chat = repeated(400, 4000, 6990);
        assert!(chat.rewind("continue", Some(aged(3_600, 3_600, 7000))));
        assert_eq!(ids(&chat.entries), ["u-1", "m-1", "u-4"]);
    }

    #[test]
    fn a_minute_age_row_picks_the_older_copy_it_rounds_down_to() {
        // Read at second 300: the copies are 172 s and 102 s old, and the
        // screen shows the older as "(2m ago)".
        let mut chat = repeated(128, 198, 290);
        assert!(chat.rewind("continue", Some(aged(120, 60, 300))));
        assert_eq!(ids(&chat.entries), ["u-1", "m-1", "u-4"]);
    }

    #[test]
    fn a_restore_with_no_age_keeps_the_newest_copy() {
        let mut chat = two_continues();
        assert!(chat.rewind("continue", None));
        assert_eq!(ids(&chat.entries), ["u-1", "m-1", "u-2", "m-2", "u-4"]);
    }

    #[test]
    fn a_restore_whose_ages_tie_keeps_the_newest_copy() {
        // Both copies were sent in the same second, so both are 195 s old.
        let mut chat = repeated(10, 10, 200);
        assert!(chat.rewind("continue", Some(aged(180, 60, 205))));
        assert_eq!(ids(&chat.entries), ["u-1", "m-1", "u-2", "m-2", "u-4"]);
    }

    #[test]
    fn a_rewind_when_the_new_turn_repeats_the_restored_message_drops_the_old_turn() {
        let mut chat = ChatState::starting_with(None, false);
        apply(&mut chat, &prompt("u-1", 1, Some("P1"), "a"));
        apply(&mut chat, &answer("m-1", 2, "one"));
        apply(&mut chat, &prompt("u-2", 3, Some("P2"), "b"));
        apply(&mut chat, &answer("m-2", 4, "two"));
        apply(&mut chat, &prompt("u-3", 5, Some("P3"), "b"));
        assert!(
            chat.rewind("b", None),
            "the re-sent message names the old turn"
        );
        assert_eq!(ids(&chat.entries), ["u-1", "m-1", "u-3"]);
    }

    /// A chat of the turn `Plan the release notes for v2 and list every
    /// change`, the turn `say ok`, and the new turn `new`.
    fn long_prompt_chat() -> ChatState {
        let mut chat = ChatState::starting_with(None, false);
        for line in [
            prompt(
                "u-1",
                1,
                Some("P1"),
                "Plan the release notes for v2 and list every change",
            ),
            answer("m-1", 2, "one"),
            prompt("u-2", 3, Some("P2"), "say ok"),
            answer("m-2", 4, "two"),
            prompt("u-3", 5, Some("P3"), "new"),
        ] {
            apply(&mut chat, &line);
        }
        chat
    }

    #[test]
    fn a_rewind_matches_a_message_the_screen_cut_short() {
        let mut chat = long_prompt_chat();
        assert!(chat.rewind("Plan the release notes for v2 and…", None));
        assert_eq!(ids(&chat.entries), ["u-3"], "the new turn alone stays");
    }

    #[test]
    fn a_rewind_matches_across_whitespace_runs() {
        let mut chat = long_prompt_chat();
        assert!(
            chat.rewind("Plan  the release notes  for v2 and…", None),
            "the screen's spaces need not be the turn's"
        );
        assert_eq!(ids(&chat.entries), ["u-3"]);
    }

    #[test]
    fn a_rewind_with_no_cut_matches_a_multi_line_turn_by_its_words() {
        let mut chat = ChatState::starting_with(None, false);
        apply(
            &mut chat,
            &prompt("u-1", 1, Some("P1"), "Plan the release\nnotes  for v2"),
        );
        apply(&mut chat, &answer("m-1", 2, "one"));
        apply(&mut chat, &prompt("u-2", 3, Some("P2"), "new"));
        assert!(
            chat.rewind("Plan the release notes for v2", None),
            "a pasted message's words are the same however it wraps"
        );
        assert_eq!(ids(&chat.entries), ["u-2"]);
    }

    #[test]
    fn a_rewind_with_no_cut_matches_the_whole_message_only() {
        let mut chat = long_prompt_chat();
        assert!(!chat.rewind("Plan the release", None));
        assert_eq!(
            ids(&chat.entries),
            ["u-1", "m-1", "u-2", "m-2", "u-3"],
            "a cut is what makes a shorter message match"
        );
    }

    #[test]
    fn a_rewind_of_a_message_no_turn_began_with_changes_nothing() {
        let mut chat = three_turns();
        assert!(!chat.rewind("nowhere", None));
        assert_eq!(
            ids(&chat.entries),
            ["u-1", "m-1", "u-2", "m-2", "u-3", "m-3", "u-4"]
        );
        assert!(!chat.stale, "nothing is owed a send");
    }

    /// The cards of calls the transcript says have started, before their
    /// records.
    mod started_calls {
        use super::*;

        /// The line written as `REPL` call `tool_id` running `Build it` starts.
        pub(super) fn started(tool_id: &str) -> String {
            serde_json::json!({
                "type": "call-started", "sessionId": "conv", "timestamp": stamp(2),
                "toolUseId": tool_id, "name": "REPL",
                "input": {"code": "1", "description": "Build it"},
                "promptUuid": "u-1", "lastRowUuid": "u-1",
            })
            .to_string()
        }

        /// The notice that the user interrupted a turn, naming `prompt_id`.
        pub(super) fn interrupted(prompt_id: Option<&str>) -> String {
            prompt("i-3", 3, prompt_id, "[Request interrupted by user]")
        }

        /// The entry ids and the removed ids of each append `sent` holds.
        pub(super) fn appends(
            sent: &mut mpsc::UnboundedReceiver<DaemonMessage>,
        ) -> Vec<(Vec<String>, Vec<String>)> {
            let mut appends = Vec::new();
            while let Ok(msg) = sent.try_recv() {
                if let DaemonMessage::ChatAppend {
                    entries, removed, ..
                } = msg
                {
                    let shown = ids(&entries).into_iter().map(str::to_owned).collect();
                    appends.push((shown, removed));
                }
            }
            appends
        }

        pub(super) fn append(entries: &[&str], removed: &[&str]) -> (Vec<String>, Vec<String>) {
            let owned = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
            (owned(entries), owned(removed))
        }

        /// A loaded mirror in P1's turn, its appends read.
        pub(super) fn mirror_in_turn() -> (SessionMirror, mpsc::UnboundedReceiver<DaemonMessage>) {
            let (mut mirror, mut sent) = loaded_mirror();
            tail(&mut mirror, &prompt("u-1", 1, Some("P1"), "go"));
            appends(&mut sent);
            (mirror, sent)
        }

        /// A chat in P1's turn.
        fn chat_in_turn() -> ChatState {
            let mut chat = ChatState::default();
            apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
            chat
        }

        #[tokio::test]
        async fn a_started_call_is_shown_at_once_after_the_live_answer_before_it() {
            let (mut mirror, mut sent) = mirror_in_turn();
            mirror.chat.merge_live(live("P1", "m1", 0, "building"));
            tail(&mut mirror, &started("toolu_9"));
            assert_eq!(
                appends(&mut sent),
                [append(&["live:m1", "toolu_9"], &[])],
                "no row of it is on the screen"
            );
            assert!(mirror.chat.last_prompts().is_empty(), "the card is work");
        }

        #[tokio::test]
        async fn a_calls_record_replaces_its_card_below_what_was_written_before_it() {
            let (mut mirror, mut sent) = mirror_in_turn();
            tail(&mut mirror, &started("toolu_9"));
            tail(&mut mirror, &thinking("t-2", 2));
            tail(&mut mirror, &answer("a-2", 2, "building"));
            appends(&mut sent);
            tail(&mut mirror, &repl_call("c-2", 2, "toolu_9"));
            assert_eq!(appends(&mut sent), [append(&["toolu_9"], &["toolu_9"])]);
            assert_eq!(
                ids(&mirror.chat.reply().0),
                ["u-1", "t-2", "a-2", "toolu_9"]
            );
            tail(&mut mirror, &repl_receipt("r-3", 3, "toolu_9", 9));
            assert_eq!(appends(&mut sent), [append(&["toolu_9"], &[])]);
        }

        #[tokio::test]
        async fn a_started_line_after_its_calls_record_or_read_twice_changes_nothing() {
            let (mut mirror, mut sent) = mirror_in_turn();
            tail(&mut mirror, &repl_call("c-2", 2, "toolu_9"));
            tail(&mut mirror, &started("toolu_10"));
            appends(&mut sent);
            tail(&mut mirror, &started("toolu_9"));
            tail(&mut mirror, &started("toolu_10"));
            assert_eq!(appends(&mut sent), []);
            assert_eq!(ids(&mirror.chat.reply().0), ["u-1", "toolu_9", "toolu_10"]);
        }

        #[test]
        fn two_open_calls_land_in_turn() {
            let mut chat = chat_in_turn();
            apply(&mut chat, &started("toolu_9"));
            apply(&mut chat, &started("toolu_10"));
            assert_eq!(ids(&chat.take_changed_live()), ["toolu_9", "toolu_10"]);
            let first = apply(&mut chat, &repl_call("c-2", 2, "toolu_9"));
            assert_eq!(first.removed, ["toolu_9"]);
            let done = apply(&mut chat, &repl_done("r-3", 3, "toolu_9"));
            assert!(done.removed.is_empty(), "the other script still runs");
            assert_eq!(ids(&chat.reply().0), ["u-1", "toolu_9", "toolu_10"]);
            let second = apply(&mut chat, &repl_call("c-4", 4, "toolu_10"));
            assert_eq!(second.removed, ["toolu_10"]);
            assert_eq!(ids(&chat.reply().0), ["u-1", "toolu_9", "toolu_10"]);
            assert!(chat.live.is_empty());
        }

        #[test]
        fn a_started_call_ends_with_its_turn() {
            for end in [
                turn_end("e-1", 3),
                prompt("u-2", 3, Some("P2"), "again"),
                interrupted(None),
                interrupted(Some("P1")),
            ] {
                let mut chat = chat_in_turn();
                apply(&mut chat, &started("toolu_9"));
                let change = apply(&mut chat, &end);
                assert_eq!(change.removed, ["toolu_9"], "{end}");
                assert!(chat.live.is_empty(), "{end}");
            }
        }

        #[tokio::test]
        async fn a_started_call_ends_with_a_stop_and_a_record_read_later_still_shows() {
            let (mut mirror, mut sent) = mirror_in_turn();
            tail(&mut mirror, &started("toolu_9"));
            appends(&mut sent);
            mirror.take_stopped("s1", true);
            mirror.take_stopped("s1", true);
            assert_eq!(appends(&mut sent), [append(&[], &["toolu_9"])]);
            tail(&mut mirror, &started("toolu_10"));
            assert_eq!(appends(&mut sent), [], "nothing runs after the stop");
            assert_eq!(ids(&mirror.chat.reply().0), ["u-1"]);
            tail(&mut mirror, &repl_call("c-2", 2, "toolu_9"));
            assert_eq!(
                appends(&mut sent),
                [append(&["toolu_9"], &["toolu_9"])],
                "a client refuses an id that left unless the append names it in both"
            );
        }

        #[tokio::test]
        async fn a_rewind_keeps_only_the_new_turns_started_call() {
            let (mut mirror, mut sent) = mirror_in_turn();
            tail(&mut mirror, &answer("a-1", 2, "one"));
            tail(&mut mirror, &prompt("u-2", 3, Some("P2"), "b"));
            tail(&mut mirror, &started("toolu_9"));
            mirror.pending_rewind.note("b".to_owned(), None);
            tail(&mut mirror, &prompt("u-3", 4, Some("P3"), "b"));
            tail(&mut mirror, &started("toolu_10"));
            tail(&mut mirror, &rewound());
            assert_eq!(
                whole_chat(&mut sent),
                Some(append(&["u-1", "a-1", "u-3", "toolu_10"], &[]).0)
            );
        }

        #[test]
        fn a_first_read_holding_a_call_and_its_record_shows_only_the_record() {
            let mut chat = ChatState::starting_with(None, true);
            for line in [
                prompt("u-1", 1, Some("P1"), "go"),
                started("toolu_9"),
                answer("a-2", 2, "building"),
                repl_call("c-2", 2, "toolu_9"),
            ] {
                apply(&mut chat, &line);
            }
            chat.catch_up();
            assert!(chat.live.is_empty());
            assert_eq!(ids(&chat.reply().0), ["u-1", "a-2", "toolu_9"]);
        }

        #[test]
        fn an_open_call_of_the_first_read_follows_the_held_live_answer_until_its_record() {
            let mut chat = ChatState::starting_with(None, true);
            apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
            apply(&mut chat, &started("toolu_9"));
            chat.merge_live(live("P1", "m1", 0, "building"));
            assert!(chat.catch_up(), "the chat is sent whole");
            assert_eq!(ids(&chat.reply().0), ["u-1", "live:m1", "toolu_9"]);
            apply(&mut chat, &answer("a-2", 2, "building"));
            let call = apply(&mut chat, &repl_call("c-2", 2, "toolu_9"));
            assert_eq!(call.removed, ["toolu_9"]);
            assert_eq!(ids(&chat.reply().0), ["u-1", "a-2", "toolu_9"]);
        }

        #[tokio::test]
        async fn a_first_read_of_a_stopped_session_shows_no_open_call() {
            let (mut mirror, mut sent) = loaded_mirror();
            mirror.chat = ChatState::starting_with(None, true);
            mirror.take_stopped("s1", true);
            tail(&mut mirror, &prompt("u-1", 1, Some("P1"), "go"));
            tail(&mut mirror, &started("toolu_9"));
            mirror.finish_read("s1");
            assert_eq!(whole_chat(&mut sent), Some(append(&["u-1"], &[]).0));
            assert!(mirror.chat.live.is_empty());
        }

        #[test]
        fn a_started_line_ends_the_screens_cards_and_refuses_later_ones() {
            let mut chat = ChatState::default();
            card_in_turn(&mut chat);
            let change = apply(&mut chat, &started("toolu_9"));
            assert_eq!(change.removed, ["live-script:9"]);
            assert_eq!(ids(&chat.take_changed_live()), ["toolu_9"]);
            let other = vec![live_card_named(10, "Test it")];
            assert!(!chat.would_take(&other));
            assert!(!chat.merge_cards(other));
            assert_eq!(ids(&chat.reply().0), ["u-1", "toolu_9"]);
        }

        #[test]
        fn a_started_call_with_no_turn_is_not_shown_and_still_refuses_the_screens_cards() {
            let mut chat = ChatState::default();
            let change = apply(&mut chat, &started("toolu_9"));
            assert!(change.entries.is_empty() && change.removed.is_empty());
            assert!(chat.live.is_empty());
            apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
            assert!(!chat.would_take(&[live_card(9)]));
        }

        /// A loaded mirror in P1's turn with the cards of `tool_ids` sent.
        fn mirror_with_calls(
            tool_ids: &[&str],
        ) -> (SessionMirror, mpsc::UnboundedReceiver<DaemonMessage>) {
            let (mut mirror, mut sent) = mirror_in_turn();
            for tool_id in tool_ids {
                tail(&mut mirror, &started(tool_id));
            }
            appends(&mut sent);
            (mirror, sent)
        }

        #[tokio::test]
        async fn a_live_answer_arriving_after_a_started_call_goes_above_its_card() {
            let (mut mirror, mut sent) = mirror_with_calls(&["toolu_9"]);
            mirror.chat.merge_live(live("P1", "m1", 0, "building"));
            mirror.flush_live("s1");
            assert_eq!(
                appends(&mut sent),
                [append(&["live:m1", "toolu_9"], &["toolu_9"])]
            );
            assert_eq!(ids(&mirror.chat.reply().0), ["u-1", "live:m1", "toolu_9"]);
            mirror.chat.merge_live(live("P1", "m1", 1, " it"));
            mirror.flush_live("s1");
            assert_eq!(appends(&mut sent), [append(&["live:m1"], &[])]);
        }

        #[tokio::test]
        async fn a_later_messages_answer_stays_below_the_card_of_the_one_before() {
            let (mut mirror, mut sent) = mirror_in_turn();
            mirror.chat.merge_live(live("P1", "m1", 0, "building"));
            tail(&mut mirror, &started("toolu_9"));
            appends(&mut sent);
            mirror.chat.merge_live(live("P1", "m2", 0, "built"));
            mirror.flush_live("s1");
            assert_eq!(appends(&mut sent), [append(&["live:m2"], &[])]);
            assert_eq!(
                ids(&mirror.chat.reply().0),
                ["u-1", "live:m1", "toolu_9", "live:m2"]
            );
        }

        #[tokio::test]
        async fn a_live_answer_sent_later_still_moves_the_cards_once() {
            let (mut mirror, mut sent) = mirror_with_calls(&["toolu_9", "toolu_10"]);
            mirror.chat.merge_live(live("P1", "m1", 0, "building"));
            mirror.chat.merge_live(live("P1", "m1", 1, " it"));
            mirror.flush_live("s1");
            assert_eq!(
                appends(&mut sent),
                [append(
                    &["live:m1", "toolu_9", "toolu_10"],
                    &["toolu_9", "toolu_10"]
                )]
            );
            mirror.flush_live("s1");
            assert_eq!(appends(&mut sent), []);
        }

        #[tokio::test]
        async fn a_record_landing_before_the_answer_is_sent_keeps_its_row() {
            let (mut mirror, mut sent) = mirror_with_calls(&["toolu_9"]);
            mirror.chat.merge_live(live("P1", "m1", 0, "building"));
            tail(&mut mirror, &repl_call("c-2", 2, "toolu_9"));
            assert_eq!(appends(&mut sent), [append(&["toolu_9"], &["toolu_9"])]);
            mirror.flush_live("s1");
            assert_eq!(appends(&mut sent), [append(&["live:m1"], &[])]);
        }

        #[tokio::test]
        async fn a_call_ending_before_the_answer_is_sent_is_named_once() {
            let ends = [
                Some(turn_end("e-1", 3)),
                Some(prompt("u-2", 3, Some("P2"), "again")),
                Some(interrupted(None)),
                Some(interrupted(Some("P1"))),
                None,
            ];
            for end in ends {
                let (mut mirror, mut sent) = mirror_with_calls(&["toolu_9"]);
                mirror.chat.merge_live(live("P1", "m1", 0, "building"));
                match &end {
                    Some(line) => tail(&mut mirror, line),
                    None => mirror.take_stopped("s1", true),
                }
                mirror.flush_live("s1");
                let told = appends(&mut sent);
                let named = told.iter().flat_map(|(_, removed)| removed);
                assert_eq!(named.filter(|id| *id == "toolu_9").count(), 1, "{end:?}");
                let shown = told.iter().flat_map(|(entries, _)| entries);
                assert_eq!(shown.filter(|id| *id == "toolu_9").count(), 0, "{end:?}");
            }
        }

        #[tokio::test]
        async fn a_chat_loaded_before_the_answer_is_sent_keeps_its_order() {
            let (mut mirror, mut sent) = mirror_with_calls(&["toolu_9"]);
            mirror.chat.merge_live(live("P1", "m1", 0, "building"));
            let loaded = mirror.chat.reply().0;
            assert_eq!(ids(&loaded), ["u-1", "live:m1", "toolu_9"]);
            mirror.flush_live("s1");
            assert_eq!(
                appends(&mut sent),
                [append(&["live:m1", "toolu_9"], &["toolu_9"])]
            );
        }

        #[tokio::test]
        async fn a_resend_after_a_lag_still_moves_the_cards() {
            let (mut mirror, mut sent) = mirror_with_calls(&["toolu_9"]);
            mirror.chat.merge_live(live("P1", "m1", 0, "building"));
            mirror.chat.mark_live_changed();
            mirror.flush_live("s1");
            assert_eq!(
                appends(&mut sent),
                [append(&["live:m1", "toolu_9"], &["toolu_9"])]
            );
        }

        #[tokio::test]
        async fn a_live_answer_held_through_the_first_read_goes_above_the_open_call() {
            let (mut mirror, mut sent) = loaded_mirror();
            mirror.chat = ChatState::starting_with(None, true);
            tail(&mut mirror, &prompt("u-1", 1, Some("P1"), "go"));
            tail(&mut mirror, &started("toolu_9"));
            mirror.chat.merge_live(live("P1", "m1", 0, "building"));
            mirror.finish_read("s1");
            assert_eq!(
                whole_chat(&mut sent),
                Some(append(&["u-1", "live:m1", "toolu_9"], &[]).0)
            );
            mirror.flush_live("s1");
            assert_eq!(appends(&mut sent), []);
        }

        #[test]
        fn a_restart_takes_the_screens_cards_again() {
            let mut chat = chat_in_turn();
            apply(&mut chat, &started("toolu_9"));
            assert!(!chat.would_take(&[live_card(9)]));
            chat.restart();
            apply(&mut chat, &prompt("u-1", 1, Some("P1"), "go"));
            chat.catch_up();
            assert!(chat.merge_cards(vec![live_card(9)]));
            assert_eq!(ids(&chat.reply().0), ["u-1", "live-script:9"]);
        }
    }

    /// Narrated replies, which the screen shows while the transcript holds
    /// nothing of their message but the calls it started.
    mod narrated_replies {
        use super::compaction::holding;
        use super::started_calls::{append, appends, interrupted, mirror_in_turn, started};
        use super::*;
        use crate::screen::fixture_screen::screen_from;

        const REPLY: &str = "● The old labels are saved.\n  Next come the new ones. · summary\n\n\
                             ● Running sh label.sh\n  ⎿  $ sh label.sh (4s)\n";
        const REWRAPPED: &str = "● The old labels are\n  saved. Next come the new\n  ones.\n  \
                                 · summary\n\n● Running sh label.sh\n";
        const TEXT: &str = "The old labels are saved. Next come the new ones.";
        const LIVE: &str = "live:reply:toolu_9";

        /// A loaded chat whose screen and transcript a test writes.
        struct Watched {
            chat: ChatMirror,
            sent: mpsc::UnboundedReceiver<DaemonMessage>,
        }

        impl Watched {
            /// In P1's turn, its appends read.
            fn in_turn() -> Self {
                let (mirror, sent) = mirror_in_turn();
                Self {
                    chat: holding(mirror),
                    sent,
                }
            }

            /// In P1's turn with call `toolu_9` open, its appends read.
            fn with_call() -> Self {
                let mut watched = Self::in_turn();
                watched.line(&started("toolu_9"));
                watched.appends();
                watched
            }

            /// As [`Self::with_call`], the narrated reply shown above the card.
            fn with_reply() -> Self {
                let mut watched = Self::with_call();
                watched.see(REPLY);
                assert_eq!(watched.texts(), [TEXT]);
                watched.appends();
                watched
            }

            fn with_mirror<T>(&self, act: impl FnOnce(&mut SessionMirror) -> T) -> T {
                let mut sessions = lock(&self.chat.inner.sessions);
                act(sessions.get_mut("s1").expect("s1 is mirrored"))
            }

            fn line(&self, line: &str) {
                self.with_mirror(|mirror| tail(mirror, line));
            }

            fn see(&self, screen: &str) {
                self.chat
                    .tap("s1", &agent_registry::default_agent())
                    .observe(&screen_from(screen));
            }

            fn appends(&mut self) -> Vec<(Vec<String>, Vec<String>)> {
                appends(&mut self.sent)
            }

            /// The entries a load now would carry.
            fn loaded(&self) -> Vec<ChatEntry> {
                let msg = self.with_mirror(|mirror| mirror.chat_message("s1", None));
                let DaemonMessage::Chat { entries, .. } = msg else {
                    unreachable!("a chat message is a chat");
                };
                entries
            }

            fn loaded_ids(&self) -> Vec<String> {
                ids(&self.loaded()).into_iter().map(str::to_owned).collect()
            }

            /// The text of each live answer a load now would carry.
            fn texts(&self) -> Vec<String> {
                self.loaded()
                    .into_iter()
                    .filter_map(|entry| match entry {
                        ChatEntry::Answer {
                            text, live: true, ..
                        } => Some(text),
                        _ => None,
                    })
                    .collect()
            }
        }

        #[tokio::test]
        async fn a_narrated_reply_is_shown_above_the_open_call_in_one_append() {
            let mut watched = Watched::with_call();
            watched.see(REPLY);
            assert_eq!(
                watched.appends(),
                [append(&[LIVE, "toolu_9"], &["toolu_9"])],
                "the card leaves and comes back under the reply"
            );
            assert_eq!(watched.texts(), [TEXT]);
            watched.with_mirror(|mirror| {
                assert_eq!(mirror.chat.last_prompts(), Vec::<&str>::new());
            });
        }

        #[tokio::test]
        async fn without_an_open_call_no_narrated_reply_is_read() {
            let mut watched = Watched::in_turn();
            watched.see(REPLY);
            assert_eq!(watched.appends(), []);
            assert_eq!(watched.loaded_ids(), ["u-1"]);
        }

        #[tokio::test]
        async fn the_same_narrated_reply_on_a_later_frame_sends_nothing() {
            let mut watched = Watched::with_reply();
            for screen in [REPLY, REWRAPPED, "● Running sh label.sh\n"] {
                watched.see(screen);
                assert_eq!(watched.appends(), [], "{screen}");
                assert_eq!(watched.texts(), [TEXT], "{screen}");
            }
        }

        #[tokio::test]
        async fn a_narrated_reply_that_grew_is_replaced_in_its_place() {
            let mut watched = Watched::with_reply();
            watched
                .see("● The old labels are saved.\n  Next come the new ones, in blue. · summary\n");
            assert_eq!(watched.appends(), [append(&[LIVE], &[])]);
            assert_eq!(
                watched.texts(),
                ["The old labels are saved. Next come the new ones, in blue."]
            );
            assert_eq!(watched.loaded_ids(), ["u-1", LIVE, "toolu_9"]);
        }

        /// A chat holding the narrated answer `held` of an earlier turn, with
        /// call `toolu_9` open in the next one, its appends read.
        fn after_answer(held: &str) -> Watched {
            let mut watched = Watched::in_turn();
            watched.line(&narration("a-1", 2, held));
            watched.line(&prompt("u-2", 3, Some("P2"), "go on"));
            watched.line(&started("toolu_9"));
            watched.appends();
            watched
        }

        /// Two texts of at least 60 letters and digits each.
        const OPENING: &str = "The spring photos are sorted by album and every blurry one is gone \
                               from the folder now.";
        const ENDING: &str = "The summer ones come next, and the labels of last year will follow \
                              once they are done.";

        #[tokio::test]
        async fn a_narrated_reply_an_earlier_answer_holds_is_refused() {
            for held in [
                TEXT,
                "The **old** `labels` are saved.\n\n- Next come the _new_ ones.",
                "The [old labels](https://labels.test/old/2) are saved. Next come the new ones.",
                "The old {{labels|that is, the {{paper|thin}} ones}} are saved. Next come the \
                 {{new|blue}} ones.",
            ] {
                let mut watched = after_answer(held);
                watched.see(REPLY);
                watched.see(REPLY);
                assert_eq!(watched.appends(), [], "{held}");
                assert_eq!(watched.texts(), Vec::<String>::new(), "{held}");
                watched.see("● Something else. · summary\n");
                assert_eq!(watched.texts(), ["Something else."], "{held}");
            }
        }

        #[tokio::test]
        async fn a_narrated_reply_whose_words_stand_inside_a_longer_answer_is_shown() {
            for (held, reply) in [
                (
                    "First this. The old labels are saved. Next come the new ones. Then that.",
                    TEXT,
                ),
                ("Now running the tests. All passed.", "Running the tests"),
                ("Now Running the tests. All passed.", "Running the tests"),
            ] {
                let watched = after_answer(held);
                watched.see(&format!("● {reply} · summary\n"));
                assert_eq!(watched.texts(), [reply], "{held}");
            }
        }

        #[tokio::test]
        async fn a_short_narrated_reply_a_long_answer_opens_with_is_shown() {
            let watched = after_answer(&format!("{TEXT} {OPENING} {ENDING}"));
            watched.see(REPLY);
            assert_eq!(watched.texts(), [TEXT]);
        }

        #[tokio::test]
        async fn a_long_narrated_reply_drawn_without_its_code_language_is_refused() {
            let mut watched =
                after_answer(&format!("{OPENING}\n\n```sh\nls photos\n```\n\n{ENDING}"));
            watched.see(&format!(
                "● {OPENING}\n\n  ls photos\n\n  {ENDING} · summary\n"
            ));
            assert_eq!(watched.appends(), []);
        }

        #[tokio::test]
        async fn a_long_narrated_reply_drawn_with_its_list_renumbered_is_refused() {
            let mut watched = after_answer(&format!(
                "{OPENING}\n\n1. spring\n1. summer\n1. autumn\n\n{ENDING}"
            ));
            watched.see(&format!(
                "● {OPENING}\n\n  1. spring\n  2. summer\n  3. autumn\n\n  {ENDING} · summary\n"
            ));
            assert_eq!(watched.appends(), []);
        }

        #[tokio::test]
        async fn a_long_narrated_reply_in_another_script_is_refused_by_one_shared_end() {
            let shared = "é→".repeat(60);
            for (held, reply) in [
                (format!("{shared} sh"), format!("{shared} ß")),
                (format!("sh {shared}"), format!("ß {shared}")),
            ] {
                let mut watched = after_answer(&held);
                watched.see(&format!("● {reply} · summary\n"));
                assert_eq!(watched.appends(), [], "{held}");
            }
        }

        #[tokio::test]
        async fn long_texts_that_share_59_letters_at_each_end_are_two_replies() {
            let text = |middle: &str| {
                let (opening, ending) = ("a".repeat(59), "c".repeat(59));
                format!("{opening} {} {ending}", middle.repeat(80))
            };
            let watched = after_answer(&text("b"));
            watched.see(&format!("● {} · summary\n", text("d")));
            assert_eq!(watched.texts(), [text("d")]);
        }

        #[tokio::test]
        async fn a_narrated_reply_gives_way_to_its_record() {
            let mut watched = Watched::with_reply();
            watched.line(&narration("a-2", 2, TEXT));
            assert_eq!(watched.appends(), [append(&["a-2"], &[LIVE])]);
            watched.see(REPLY);
            assert_eq!(watched.appends(), [], "the chat holds it once");
            watched.line(&repl_call("c-2", 2, "toolu_9"));
            assert_eq!(watched.appends(), [append(&["toolu_9"], &["toolu_9"])]);
            assert_eq!(watched.loaded_ids(), ["u-1", "a-2", "toolu_9"]);
        }

        #[tokio::test]
        async fn a_narrated_reply_leaves_when_its_call_lands_without_an_answer() {
            let mut watched = Watched::with_reply();
            watched.line(&repl_call("c-2", 2, "toolu_9"));
            assert_eq!(
                watched.appends(),
                [append(&["toolu_9"], &[LIVE, "toolu_9"])]
            );
            assert_eq!(watched.loaded_ids(), ["u-1", "toolu_9"]);
        }

        #[tokio::test]
        async fn a_narrated_reply_leaves_with_the_last_open_call() {
            for end in [
                Some(turn_end("e-1", 3)),
                Some(prompt("u-2", 3, Some("P2"), "again")),
                Some(interrupted(None)),
                Some(interrupted(Some("P1"))),
                None,
            ] {
                let mut watched = Watched::with_reply();
                match &end {
                    Some(line) => watched.line(line),
                    None => watched.with_mirror(|mirror| mirror.take_stopped("s1", true)),
                }
                let removed: Vec<String> =
                    watched.appends().into_iter().flat_map(|a| a.1).collect();
                assert_eq!(removed, [LIVE, "toolu_9"], "{end:?}");
                assert_eq!(watched.texts(), Vec::<String>::new(), "{end:?}");
            }
        }

        #[tokio::test]
        async fn a_narrated_reply_that_left_is_not_shown_over_the_next_turns_call() {
            let mut watched = Watched::with_reply();
            watched.line(&prompt("u-2", 3, Some("P2"), "again"));
            watched.line(&started("toolu_10"));
            watched.appends();
            watched.see(REPLY);
            assert_eq!(watched.appends(), [], "the screen still draws the old one");
        }

        #[tokio::test]
        async fn a_narrated_reply_stands_before_every_open_call_of_its_message() {
            let mut watched = Watched::with_reply();
            watched.line(&started("toolu_10"));
            assert_eq!(watched.appends(), [append(&["toolu_10"], &[])]);
            assert_eq!(watched.loaded_ids(), ["u-1", LIVE, "toolu_9", "toolu_10"]);
            watched.line(&narration("a-2", 2, TEXT));
            watched.line(&repl_call("c-2", 2, "toolu_9"));
            watched.see(REPLY);
            assert_eq!(watched.loaded_ids(), ["u-1", "a-2", "toolu_9", "toolu_10"]);

            let mut both = Watched::with_call();
            both.line(&started("toolu_10"));
            both.appends();
            both.see(REPLY);
            assert_eq!(
                both.appends(),
                [append(
                    &[LIVE, "toolu_9", "toolu_10"],
                    &["toolu_9", "toolu_10"]
                )]
            );
        }

        #[tokio::test]
        async fn a_narrated_reply_in_a_subagents_view_is_not_read() {
            let mut watched = Watched::with_call();
            let rule = "─".repeat(40);
            let agents = format!("{} Sleeper A ─", "─".repeat(28));
            watched.see(&format!(
                "{REPLY}\n{agents}\n❯ Message @general-purpose…\n{rule}\n"
            ));
            assert_eq!(watched.appends(), []);
            watched.see(&format!("{REPLY}\n{rule}\n❯ \n{rule}\n"));
            assert_eq!(watched.texts(), [TEXT], "the main view shows it");
        }

        #[tokio::test]
        async fn a_later_load_carries_the_narrated_reply_then_the_card() {
            let watched = Watched::with_reply();
            assert_eq!(watched.loaded_ids(), ["u-1", LIVE, "toolu_9"]);
        }
    }

    /// A rewind's record read with no pending Restore, as a restart's re-read
    /// or a rewind typed in the terminal gives it: the dropped turns are
    /// found by the record the re-sent prompt hangs from. In a module of its
    /// own so the `rewind` filter reaches every test of it.
    mod rewind_at_fork {
        use super::*;

        /// `line` with `parentUuid` set to `parent`.
        fn linked(line: &str, parent: Option<&str>) -> String {
            let mut record: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
            record["parentUuid"] =
                parent.map_or(serde_json::Value::Null, |parent| serde_json::json!(parent));
            record.to_string()
        }

        /// A prompt `uuid` at second `n` following `parent`.
        fn user(uuid: &str, n: usize, parent: Option<&str>, text: &str) -> String {
            linked(&prompt(uuid, n, Some(&format!("P-{uuid}")), text), parent)
        }

        /// An answer `uuid` at second `n` following `parent`.
        fn reply(uuid: &str, n: usize, parent: &str, text: &str) -> String {
            linked(&answer(uuid, n, text), Some(parent))
        }

        /// The turns `a`, `b` and `c`, each record following the one
        /// before it.
        fn three_linked_turns() -> Vec<String> {
            vec![
                user("u1", 1, None, "a"),
                reply("a1", 2, "u1", "one"),
                user("u2", 3, Some("a1"), "b"),
                reply("a2", 4, "u2", "two"),
                user("u3", 5, Some("a2"), "c"),
                reply("a3", 6, "u3", "three"),
            ]
        }

        fn tail_all(mirror: &mut SessionMirror, lines: &[String]) {
            for line in lines {
                tail(mirror, line);
            }
        }

        #[tokio::test]
        async fn a_rewind_in_the_first_read_keeps_the_ended_prompts() {
            let (mut mirror, _sent) = loaded_mirror();
            mirror.chat = ChatState::starting_with(None, true);
            // Seeded before the read: P-u2's message, which its turn ended.
            mirror
                .chat
                .merge_live(placed("P-u2", "m9", 0, "stale", Some(5)));
            tail_all(&mut mirror, &three_linked_turns());
            tail(&mut mirror, &user("u2b", 7, Some("a1"), "b"));
            tail(&mut mirror, &rewound());
            mirror.chat.catch_up();
            assert_eq!(ids(&mirror.chat.reply().0), ["u1", "a1", "u2b"]);
        }

        #[tokio::test]
        async fn a_rewind_replayed_after_a_restart_drops_the_turns_after_the_fork() {
            let (mut mirror, _sent) = loaded_mirror();
            tail_all(&mut mirror, &three_linked_turns());
            tail(&mut mirror, &user("u2b", 7, Some("a1"), "b"));
            tail(&mut mirror, &rewound());
            tail(&mut mirror, &reply("a2b", 8, "u2b", "two again"));
            assert_eq!(ids(&mirror.chat.entries), ["u1", "a1", "u2b", "a2b"]);
        }

        #[tokio::test]
        async fn a_rewind_whose_resent_message_differs_drops_by_the_fork() {
            let (mut mirror, _sent) = loaded_mirror();
            tail_all(&mut mirror, &three_linked_turns());
            tail(&mut mirror, &user("u2b", 7, Some("a1"), "b edited"));
            tail(&mut mirror, &rewound());
            tail(&mut mirror, &reply("a2b", 8, "u2b", "two again"));
            assert_eq!(ids(&mirror.chat.entries), ["u1", "a1", "u2b", "a2b"]);
        }

        #[tokio::test]
        async fn two_rewinds_replayed_both_apply() {
            let (mut mirror, _sent) = loaded_mirror();
            tail_all(&mut mirror, &three_linked_turns());
            for line in [
                user("u2b", 7, Some("a1"), "b"),
                rewound(),
                reply("a2b", 8, "u2b", "two again"),
                user("u3x", 9, Some("a2b"), "x"),
                reply("a3x", 10, "u3x", "ex"),
                user("u3c", 11, Some("a2b"), "c"),
                rewound(),
            ] {
                tail(&mut mirror, &line);
            }
            assert_eq!(ids(&mirror.chat.entries), ["u1", "a1", "u2b", "a2b", "u3c"]);
        }

        #[tokio::test]
        async fn a_second_rewind_back_to_the_first_prompt_drops_everything_after_its_fork() {
            let (mut mirror, _sent) = loaded_mirror();
            // A record that draws no entry, placed before every entry: the
            // fork of a rewind back to the first prompt.
            let hook = serde_json::json!({
                "type": "attachment", "uuid": "h0", "parentUuid": null,
                "attachment": {"type": "file-history-snapshot"},
            })
            .to_string();
            let mut lines = vec![hook];
            lines.extend(three_linked_turns());
            lines[1] = user("u1", 1, Some("h0"), "a");
            lines.extend([
                user("u3b", 7, Some("a2"), "c"),
                rewound(),
                reply("a3b", 8, "u3b", "three again"),
                user("u1b", 9, Some("h0"), "a"),
                rewound(),
            ]);
            tail_all(&mut mirror, &lines);
            assert_eq!(ids(&mirror.chat.entries), ["u1b"]);
        }

        #[tokio::test]
        async fn a_rewind_marker_with_no_fork_changes_nothing() {
            let (mut mirror, mut sent) = loaded_mirror();
            tail(&mut mirror, &user("u1", 1, None, "a"));
            tail(&mut mirror, &reply("a1", 2, "u1", "one"));
            tail(&mut mirror, &user("u2", 3, Some("a1"), "b"));
            tail(&mut mirror, &rewound());
            assert_eq!(ids(&mirror.chat.entries), ["u1", "a1", "u2"]);
            assert!(!mirror.chat.stale);
            assert_eq!(whole_chat(&mut sent), None, "no whole chat is sent");
        }

        #[tokio::test]
        async fn a_rewind_with_an_unseen_parent_falls_back_to_the_pending_restore() {
            let (mut mirror, _sent) = loaded_mirror();
            tail_all(&mut mirror, &three_linked_turns());
            mirror.pending_rewind.note("b".to_owned(), None);
            tail(&mut mirror, &user("u4", 7, Some("never-read"), "new"));
            tail(&mut mirror, &rewound());
            assert_eq!(
                ids(&mirror.chat.entries),
                ["u1", "a1", "u4"],
                "the restored message names the turn"
            );
            assert!(mirror.pending_rewind.message.is_none());
        }

        #[tokio::test]
        async fn a_live_rewind_with_uuids_drops_by_the_fork_and_clears_the_pending_restore() {
            let (mut mirror, mut sent) = loaded_mirror();
            tail_all(&mut mirror, &three_linked_turns());
            mirror.pending_rewind.note("b".to_owned(), None);
            tail(&mut mirror, &user("u2b", 7, Some("a1"), "b"));
            tail(&mut mirror, &rewound());
            assert_eq!(
                whole_chat(&mut sent),
                Some(vec!["u1".to_owned(), "a1".to_owned(), "u2b".to_owned()]),
                "the chat goes back to the fork, and is sent whole"
            );
            assert!(
                mirror.pending_rewind.message.is_none(),
                "the fork applied the pending restore"
            );
        }

        #[tokio::test]
        async fn a_marker_after_a_later_prompt_still_applies_the_rewinds_fork() {
            let (mut mirror, _sent) = loaded_mirror();
            tail_all(&mut mirror, &three_linked_turns());
            for line in [
                user("u2b", 7, Some("a1"), "b"),
                reply("a2b", 8, "u2b", "two again"),
                user("u4", 9, Some("a2b"), "d"),
                rewound(),
            ] {
                tail(&mut mirror, &line);
            }
            assert_eq!(
                ids(&mirror.chat.entries),
                ["u1", "a1", "u2b", "a2b", "u4"],
                "the re-sent turn's fork drops the turns it replaced"
            );
        }

        #[tokio::test]
        async fn a_marker_after_two_later_prompts_applies_the_fork() {
            let (mut mirror, _sent) = loaded_mirror();
            tail_all(&mut mirror, &three_linked_turns());
            for line in [
                user("u2b", 7, Some("a1"), "b"),
                reply("a2b", 8, "u2b", "two again"),
                user("u4", 9, Some("a2b"), "d"),
                reply("a4", 10, "u4", "four"),
                user("u5", 11, Some("a4"), "e"),
                rewound(),
            ] {
                tail(&mut mirror, &line);
            }
            assert_eq!(
                ids(&mirror.chat.entries),
                ["u1", "a1", "u2b", "a2b", "u4", "a4", "u5"]
            );
        }

        #[tokio::test]
        async fn a_later_turn_that_does_not_fork_drops_nothing_by_fork() {
            let (mut mirror, _sent) = loaded_mirror();
            tail_all(&mut mirror, &three_linked_turns());
            mirror.pending_rewind.note("b".to_owned(), None);
            tail(&mut mirror, &user("u4", 7, Some("a3"), "b"));
            tail(&mut mirror, &rewound());
            assert_eq!(
                ids(&mirror.chat.entries),
                ["u1", "a1", "u4"],
                "no turn forks, so the pending restore's message names the turn"
            );
            assert!(mirror.pending_rewind.message.is_none());
        }

        #[tokio::test]
        async fn a_sidechain_record_never_counts_as_the_fork() {
            let (mut mirror, _sent) = loaded_mirror();
            let mut side: serde_json::Value =
                serde_json::from_str(&reply("s1", 3, "a1", "side")).unwrap_or_default();
            side["isSidechain"] = serde_json::json!(true);
            let mut lines = three_linked_turns();
            lines.insert(2, side.to_string());
            tail_all(&mut mirror, &lines);
            tail(&mut mirror, &user("u2b", 7, Some("s1"), "b"));
            tail(&mut mirror, &rewound());
            assert_eq!(
                ids(&mirror.chat.entries),
                ["u1", "a1", "s1", "u2", "a2", "u3", "a3", "u2b"],
                "a sidechain's id is no fork"
            );
            tail(&mut mirror, &user("u2c", 8, Some("a1"), "b"));
            tail(&mut mirror, &rewound());
            assert_eq!(
                ids(&mirror.chat.entries),
                ["u1", "a1", "s1", "u2c"],
                "a sidechain's entry has no place to drop by"
            );
        }
    }

    mod compaction {
        use super::*;
        use crate::screen::fixture_screen::screen_from;

        const RUNNING: &str = include_str!("screen/fixtures/claude--v2358-compacting-w119.txt");
        const IDLE: &str = include_str!("screen/fixtures/claude--v2358-compacted-idle-w119.txt");
        const DIALOG: &str = include_str!("screen/fixtures/v21-perm-bash.txt");
        const VERB: &str =
            include_str!("screen/fixtures/claude--v2358-compacting-auto-verb-w119.txt");

        /// Second `n` of the test's day.
        fn at(n: usize) -> DateTime<Utc> {
            stamp(n).parse().expect("a valid time")
        }

        fn running(seconds: u64) -> CompactionRow {
            CompactionRow::Running {
                seconds: Some(seconds),
            }
        }

        /// The compaction start of each strip `sent` holds.
        fn strips(sent: &mut mpsc::UnboundedReceiver<DaemonMessage>) -> Vec<Option<DateTime<Utc>>> {
            let mut starts = Vec::new();
            while let Ok(msg) = sent.try_recv() {
                if let DaemonMessage::ChatWork {
                    compacting_since, ..
                } = msg
                {
                    starts.push(compacting_since);
                }
            }
            starts
        }

        /// A loaded mirror whose first read is over, with a compaction held
        /// that its row, seen at second 100, counted 10 seconds of.
        fn compacting() -> (SessionMirror, mpsc::UnboundedReceiver<DaemonMessage>) {
            let (mut mirror, mut sent) = loaded_mirror();
            mirror.take_compaction("s1", running(10), at(100));
            assert_eq!(strips(&mut sent), [Some(at(90))], "back-dated by the count");
            (mirror, sent)
        }

        fn boundary(n: Option<usize>) -> String {
            let mut record = serde_json::json!({
                "type": "system", "subtype": "compact_boundary", "uuid": "b-1",
                "content": "Conversation compacted",
            });
            if let Some(n) = n {
                record["timestamp"] = serde_json::json!(stamp(n));
            }
            record.to_string()
        }

        fn command_output(n: usize, content: &str) -> String {
            serde_json::json!({
                "type": "system", "subtype": "local_command", "uuid": "c-1",
                "timestamp": stamp(n), "content": content,
            })
            .to_string()
        }

        /// A chat mirror that holds `mirror` as `s1`'s.
        pub(super) fn holding(mirror: SessionMirror) -> ChatMirror {
            let chat = ChatMirror::new(
                SessionRegistry::new(crate::history::test_support::scratch_dirs("compaction")),
                LiveLines::default(),
                Arc::new(watch::channel(0_usize).0),
            );
            lock(&chat.inner.sessions).insert("s1".to_owned(), mirror);
            chat
        }

        #[tokio::test]
        async fn a_row_with_no_count_starts_now() {
            let (mut mirror, mut sent) = loaded_mirror();
            mirror.take_compaction("s1", CompactionRow::Running { seconds: None }, at(100));
            assert_eq!(strips(&mut sent), [Some(at(100))]);
        }

        /// The start of the compaction held once `rows`, each with the
        /// second it was seen at, were taken; the last at second 100.
        fn start_after(rows: &[(CompactionRow, usize)]) -> Option<DateTime<Utc>> {
            let (mut mirror, _sent) = loaded_mirror();
            for &(row, n) in rows {
                mirror.take_compaction("s1", row, at(n));
            }
            mirror.compacting_since()
        }

        #[tokio::test]
        async fn a_compaction_from_an_idle_box_uses_the_rows_count() {
            let rows = [(CompactionRow::NoSpinner, 95), (running(3), 100)];
            assert_eq!(start_after(&rows), Some(at(97)));
        }

        #[tokio::test]
        async fn a_compaction_seen_first_uses_the_rows_count() {
            assert_eq!(start_after(&[(running(3), 100)]), Some(at(97)));
        }

        /// In the middle of a turn the row counts the turn's age.
        #[tokio::test]
        async fn a_compaction_inside_a_turn_starts_at_zero() {
            let rows = [(CompactionRow::OtherSpinner, 99), (running(723), 100)];
            assert_eq!(start_after(&rows), Some(at(100)));
        }

        #[tokio::test]
        async fn a_frame_that_does_not_say_keeps_the_last_reading() {
            let (mirror, _sent) = loaded_mirror();
            let chat = holding(mirror);
            let tap = chat.tap("s1", &agent_registry::default_agent());
            tap.observe(&screen_from(VERB));
            tap.observe(&screen_from(DIALOG));
            lock(&chat.inner.sessions)
                .get_mut("s1")
                .expect("the mirror is held")
                .take_compaction("s1", running(723), at(100));
            let since = lock(&chat.inner.sessions)["s1"].compacting_since();
            assert_eq!(since, Some(at(100)));
        }

        #[tokio::test]
        async fn words_back_after_another_spinner_keep_the_start() {
            let (mut mirror, mut sent) = compacting();
            mirror.take_compaction("s1", CompactionRow::OtherSpinner, at(104));
            mirror.take_compaction("s1", running(15), at(105));
            assert_eq!(strips(&mut sent), []);
            assert_eq!(mirror.compacting_since(), Some(at(90)));
        }

        #[tokio::test]
        async fn a_switch_a_restart_and_a_stop_forget_the_last_reading() {
            let turning = || {
                let (mut mirror, _) = loaded_mirror();
                mirror.take_compaction("s1", CompactionRow::OtherSpinner, at(99));
                mirror
            };
            let start = |mirror: &mut SessionMirror| {
                mirror.take_compaction("s1", running(3), at(100));
                mirror.compacting_since()
            };

            let mut switched = turning();
            holding(turning()).switch("s1", &mut switched, None, false);
            assert_eq!(start(&mut switched), Some(at(97)), "a switch");

            let mirror = turning();
            let epoch = mirror.epoch;
            let chat = holding(mirror);
            chat.tail_event("s1", epoch, claude(), TailEvent::Restarted);
            let mut restarted = lock(&chat.inner.sessions)
                .remove("s1")
                .expect("the mirror is held");
            assert_eq!(start(&mut restarted), Some(at(97)), "a restart");

            let mut stopped = turning();
            stopped.take_stopped("s1", true);
            stopped.take_stopped("s1", false);
            assert_eq!(start(&mut stopped), Some(at(97)), "a stop");
        }

        #[tokio::test]
        async fn a_boundary_from_earlier_in_the_turn_does_not_end_it() {
            let (mut mirror, _sent) = loaded_mirror();
            mirror.take_compaction("s1", CompactionRow::OtherSpinner, at(799));
            mirror.take_compaction("s1", running(723), at(800));
            tail(&mut mirror, &boundary(Some(400)));
            assert_eq!(mirror.compacting_since(), Some(at(800)));
        }

        #[tokio::test]
        async fn a_held_compaction_does_not_restart() {
            let (mut mirror, mut sent) = compacting();
            mirror.take_compaction("s1", running(11), at(102));
            mirror.take_compaction("s1", running(0), at(103));
            assert_eq!(strips(&mut sent), [], "no strip while nothing changed");
            assert_eq!(mirror.compacting_since(), Some(at(90)));
        }

        #[tokio::test]
        async fn its_ending_records_end_it() {
            let cases = [
                ("a boundary", boundary(Some(105))),
                ("within the count's slack", boundary(Some(88))),
                ("no time", boundary(None)),
                (
                    "canceled",
                    command_output(
                        105,
                        "<local-command-stdout>Compaction canceled.</local-command-stdout>",
                    ),
                ),
                (
                    "failed",
                    command_output(
                        105,
                        "<local-command-stderr>Error during compaction: API Error</local-command-stderr>",
                    ),
                ),
            ];
            for (name, line) in cases {
                let (mut mirror, mut sent) = compacting();
                tail(&mut mirror, &line);
                assert_eq!(strips(&mut sent), [None], "{name}");
            }
        }

        #[tokio::test]
        async fn a_boundary_a_fork_copied_does_not_end_it() {
            let (mut mirror, mut sent) = compacting();
            tail(&mut mirror, &boundary(Some(87)));
            assert_eq!(strips(&mut sent), []);
            assert_eq!(mirror.compacting_since(), Some(at(90)));
        }

        #[tokio::test]
        async fn another_spinner_keeps_it_for_ten_seconds_after_its_words() {
            let (mut mirror, mut sent) = compacting();
            mirror.take_compaction("s1", running(15), at(105));
            mirror.take_compaction("s1", CompactionRow::OtherSpinner, at(114));
            assert_eq!(strips(&mut sent), [], "9 s after its words");
            mirror.take_compaction("s1", CompactionRow::OtherSpinner, at(115));
            assert_eq!(strips(&mut sent), [None], "10 s after them");
            mirror.take_compaction("s1", CompactionRow::OtherSpinner, at(116));
            assert_eq!(strips(&mut sent), [], "an ordinary turn starts none");
        }

        #[tokio::test]
        async fn no_spinner_ends_it() {
            let (mut mirror, mut sent) = compacting();
            mirror.take_compaction("s1", CompactionRow::NoSpinner, at(101));
            assert_eq!(strips(&mut sent), [None]);
        }

        #[tokio::test]
        async fn a_stopped_session_compacts_nothing() {
            let (mut mirror, mut sent) = compacting();
            mirror.take_stopped("s1", true);
            assert_eq!(strips(&mut sent), [None]);
            mirror.take_compaction("s1", running(12), at(102));
            assert_eq!(strips(&mut sent), [], "the last frame starts it again");
        }

        #[tokio::test]
        async fn a_conversation_switch_ends_it() {
            let (mut mirror, mut sent) = compacting();
            let (other, _) = loaded_mirror();
            holding(other).switch("s1", &mut mirror, None, false);
            assert_eq!(strips(&mut sent), [None]);
        }

        #[tokio::test]
        async fn a_transcript_restart_ends_it() {
            let (mirror, mut sent) = compacting();
            let epoch = mirror.epoch;
            let chat = holding(mirror);
            chat.tail_event("s1", epoch, claude(), TailEvent::Restarted);
            chat.tail_event("s1", epoch, claude(), TailEvent::CaughtUp);
            assert_eq!(strips(&mut sent), [None]);
        }

        #[tokio::test]
        async fn a_loader_joining_midway_gets_it_from_its_first_screen() {
            let (mut mirror, _sent) = loaded_mirror();
            let agent = agent_registry::default_agent();
            mirror.take_first_screen("s1", &agent, &screen_from(RUNNING), at(100));
            mirror.update_work("s1");
            assert!(
                matches!(
                    &mirror.work_shown,
                    DaemonMessage::ChatWork { compacting_since, .. }
                        if *compacting_since == Some(at(99))
                ),
                "the strip a new loader is sent: {:?}",
                mirror.work_shown
            );
        }

        /// The chat of `s1` under a paused clock, as its one loader shows it.
        struct Shown {
            chat: ChatMirror,
            epoch: u64,
            sent: mpsc::UnboundedReceiver<DaemonMessage>,
            entries: Vec<ChatEntry>,
            /// Whether the strip shows a compaction.
            strip: bool,
            /// The `/compact` entries after each message, pending or not.
            history: Vec<Vec<bool>>,
        }

        const WAITS: bool = true;
        const LANDED: bool = false;
        const NONE: [bool; 0] = [];

        /// The screen while a `/compact` runs that its row counts `seconds` of,
        /// another one waiting in the queue when `queued`.
        fn compact_frame(seconds: u64, queued: bool) -> Screen {
            const ROW: &str = "\x1b[48;2;50;50;50m❯ /compact\x1b[0m";
            assert!(RUNNING.contains("(1s · ") && RUNNING.contains("\n❯\n"));
            let text = RUNNING.replace("(1s · ", &format!("({seconds}s · "));
            screen_from(&if queued {
                let hint = "  ⎿  Queued · ctrl+x ctrl+s to send now";
                text.replace("❯ /compact", &format!("{ROW}\n\n{ROW}\n{hint}"))
                    .replace("\n❯\n", "\n❯ Press up to edit queued messages\n")
            } else {
                text.replace("❯ /compact", ROW)
            })
        }

        /// The record of a `/compact` that ran, written at `time`.
        fn compact_record(uuid: &str, time: Option<DateTime<Utc>>) -> String {
            let mut record = serde_json::json!({
                "type": "user", "uuid": uuid,
                "message": {
                    "role": "user", "content": "<command-name>/compact</command-name>",
                },
            });
            if let Some(time) = time {
                record["timestamp"] = serde_json::json!(time.to_rfc3339());
            }
            record.to_string()
        }

        impl Shown {
            fn new() -> Self {
                let (mirror, sent) = loaded_mirror();
                let epoch = mirror.epoch;
                Self {
                    chat: holding(mirror),
                    epoch,
                    sent,
                    entries: Vec::new(),
                    strip: false,
                    history: Vec::new(),
                }
            }

            /// [`Self::new`] with a `/compact` running, counted to 5 seconds.
            fn running() -> Self {
                let mut shown = Self::new();
                shown.see(&compact_frame(5, false));
                assert_eq!(shown.compacts(), [WAITS]);
                assert!(shown.strip);
                shown
            }

            fn take(&mut self) {
                while let Ok(msg) = self.sent.try_recv() {
                    match msg {
                        DaemonMessage::Chat { entries, .. } => self.entries = entries,
                        DaemonMessage::ChatAppend {
                            entries, removed, ..
                        } => {
                            self.entries.retain(|entry| {
                                entry_id(entry)
                                    .is_none_or(|id| !removed.iter().any(|gone| gone == id))
                            });
                            self.entries.extend(entries);
                        }
                        DaemonMessage::ChatWork {
                            compacting_since, ..
                        } => self.strip = compacting_since.is_some(),
                        _ => continue,
                    }
                    self.history.push(self.compacts());
                }
            }

            fn see(&mut self, screen: &Screen) {
                self.chat
                    .tap("s1", &agent_registry::default_agent())
                    .observe(screen);
                self.take();
            }

            fn idle(&mut self) {
                self.see(&screen_from(IDLE));
                assert!(!self.strip, "the strip goes with the spinner");
            }

            fn line(&mut self, line: String) {
                self.chat
                    .tail_event("s1", self.epoch, claude(), TailEvent::Line(line));
                self.take();
            }

            /// The records of a `/compact` that succeeded, its command's `uuid`.
            fn lands(&mut self, uuid: &str) {
                self.line(boundary(None));
                self.line(compact_record(uuid, None));
            }

            fn send(&mut self) -> String {
                let id = self.chat.note_sent("s1", "/compact");
                self.take();
                id.expect("the chat is loaded")
            }

            async fn pass(&mut self, millis: u64) {
                tokio::time::sleep(Duration::from_millis(millis)).await;
                self.take();
            }

            /// Whether each `/compact` the loader shows is pending, in order.
            fn compacts(&self) -> Vec<bool> {
                let entries = self.entries.iter();
                entries
                    .filter_map(|entry| match entry {
                        ChatEntry::User { text, pending, .. } if text == "/compact" => {
                            Some(*pending)
                        }
                        _ => None,
                    })
                    .collect()
            }

            fn pending_ids(&self) -> Vec<String> {
                let entries = self.entries.iter();
                entries
                    .filter_map(|entry| match entry {
                        ChatEntry::User {
                            id, pending: true, ..
                        } => Some(id.clone()),
                        _ => None,
                    })
                    .collect()
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_record_after_the_idle_frame_finds_its_entry() {
            let mut shown = Shown::running();
            shown.history.clear();
            shown.idle();
            shown.pass(100).await;
            shown.lands("c-1");
            shown.pass(3_000).await;
            assert_eq!(shown.compacts(), [LANDED]);
            assert!(
                shown.history.iter().all(|compacts| compacts.len() == 1),
                "one entry throughout: {:?}",
                shown.history
            );
        }

        #[tokio::test(start_paused = true)]
        async fn an_entry_with_no_record_goes_two_seconds_after_the_idle_frame() {
            let mut shown = Shown::running();
            shown.idle();
            shown.pass(1_999).await;
            assert_eq!(shown.compacts(), [WAITS]);
            shown.pass(2).await;
            assert_eq!(shown.compacts(), NONE, "with no other frame or line");
        }

        #[tokio::test(start_paused = true)]
        async fn more_idle_frames_do_not_lengthen_the_wait() {
            let mut shown = Shown::running();
            shown.idle();
            shown.pass(1_500).await;
            shown.idle();
            shown.pass(501).await;
            assert_eq!(shown.compacts(), NONE);
        }

        #[tokio::test(start_paused = true)]
        async fn a_spinner_that_said_something_else_too_long_leaves_the_same_wait() {
            let mut shown = Shown::running();
            let later = Utc::now() + COMPACTING_WORDS_GAP + TimeDelta::seconds(1);
            lock(&shown.chat.inner.sessions)
                .get_mut("s1")
                .expect("the mirror is held")
                .take_compaction("s1", CompactionRow::OtherSpinner, later);
            shown.take();
            assert!(!shown.strip);
            assert_eq!(shown.compacts(), [WAITS]);
        }

        #[tokio::test(start_paused = true)]
        async fn words_back_within_the_wait_keep_the_entry() {
            let mut shown = Shown::running();
            let ids = shown.pending_ids();
            shown.idle();
            shown.pass(500).await;
            shown.see(&compact_frame(6, false));
            shown.pass(5_000).await;
            assert_eq!(shown.pending_ids(), ids, "it runs on");
            shown.idle();
            shown.pass(1_999).await;
            assert_eq!(shown.pending_ids(), ids, "a whole wait again");
            shown.pass(2).await;
            assert_eq!(shown.compacts(), NONE);
        }

        /// The next `/compact` starts within the first one's wait, the first's
        /// record landing before or after its first frame.
        #[tokio::test(start_paused = true)]
        async fn a_new_one_within_the_wait_has_its_own_entry() {
            for (sent, record_first) in [(true, true), (true, false), (false, true), (false, false)]
            {
                let name = format!("sent {sent}, record first {record_first}");
                let mut shown = Shown::running();
                let first = shown.pending_ids();
                shown.idle();
                shown.pass(500).await;
                if record_first {
                    shown.lands("c-1");
                }
                if sent {
                    shown.send();
                }
                shown.see(&compact_frame(0, false));
                let second = shown.pending_ids().pop().expect("the second waits");
                assert!(!first.contains(&second), "{name}: its own entry");
                if !record_first {
                    assert_eq!(shown.compacts(), [WAITS, WAITS], "{name}");
                    shown.lands("c-1");
                }
                assert_eq!(shown.pending_ids(), [second.as_str()], "{name}");
                shown.pass(500).await;
                shown.see(&compact_frame(1, false));
                shown.pass(700).await;
                shown.idle();
                // The first one's wait is over by now, the second's is not.
                shown.pass(1_000).await;
                assert_eq!(
                    shown.pending_ids(),
                    [second.as_str()],
                    "{name}: its own wait"
                );
                shown.lands("c-2");
                assert_eq!(shown.compacts(), [LANDED, LANDED], "{name}");
            }
        }

        /// The first's record lands before or after the second's first frame.
        #[tokio::test(start_paused = true)]
        async fn the_second_of_two_queued_is_held_with_no_frame_between() {
            for lagging in [false, true] {
                let mut shown = Shown::running();
                shown.see(&compact_frame(6, true));
                assert_eq!(shown.compacts(), [WAITS, WAITS], "lagging {lagging}");
                let second = shown.pending_ids().remove(1);
                if lagging {
                    shown.see(&compact_frame(0, false));
                }
                shown.lands("c-1");
                shown.see(&compact_frame(1, false));
                assert_eq!(shown.pending_ids(), [second.as_str()], "lagging {lagging}");
                shown.pass(5_000).await;
                shown.see(&compact_frame(6, false));
                assert_eq!(shown.pending_ids(), [second.as_str()], "held, not queued");
                shown.idle();
                shown.pass(100).await;
                assert_eq!(shown.pending_ids(), [second.as_str()]);
                shown.lands("c-2");
                assert_eq!(shown.compacts(), [LANDED, LANDED], "lagging {lagging}");
            }
        }

        #[tokio::test(start_paused = true)]
        async fn late_frames_of_a_landed_one_add_no_entry() {
            let mut shown = Shown::running();
            shown.lands("c-1");
            for seconds in [5, 5, 6] {
                shown.see(&compact_frame(seconds, false));
                assert_eq!(shown.compacts(), [LANDED], "{seconds} s");
            }
            shown.idle();
            shown.see(&compact_frame(7, false));
            assert_eq!(shown.compacts(), [LANDED, WAITS], "the next one");
        }

        #[tokio::test(start_paused = true)]
        async fn an_exit_or_a_clear_within_the_wait_takes_it_at_once() {
            for exit in [true, false] {
                let mut shown = Shown::running();
                shown.idle();
                shown.pass(1_000).await;
                {
                    let mut sessions = lock(&shown.chat.inner.sessions);
                    let mirror = sessions.get_mut("s1").expect("the mirror is held");
                    if exit {
                        mirror.take_stopped("s1", true);
                        mirror.take_stopped("s1", false);
                    } else {
                        shown.chat.switch("s1", mirror, None, false);
                    }
                }
                shown.take();
                assert_eq!(shown.compacts(), NONE, "exit {exit}");
                shown.see(&compact_frame(0, false));
                let ids = shown.pending_ids();
                assert_eq!(ids.len(), 1, "exit {exit}");
                shown.idle();
                shown.pass(1_500).await;
                assert_eq!(shown.pending_ids(), ids, "the old timer does nothing");
                shown.pass(501).await;
                assert_eq!(shown.compacts(), NONE, "its own does");
            }
        }

        #[tokio::test(start_paused = true)]
        async fn the_last_chat_closing_within_the_wait_leaves_the_timer_nothing() {
            let mut shown = Shown::running();
            shown.idle();
            shown.pass(1_000).await;
            shown.chat.unload("s1", 7);
            assert_eq!(shown.chat.mirror_count(), 0);
            shown.history.clear();
            shown.pass(3_000).await;
            assert!(shown.history.is_empty(), "nothing is sent");
            assert_eq!(shown.chat.mirror_count(), 0);
        }

        #[tokio::test(start_paused = true)]
        async fn a_sent_one_keeps_its_id_until_its_record() {
            let mut shown = Shown::new();
            let id = shown.send();
            shown.see(&compact_frame(0, false));
            assert_eq!(shown.pending_ids(), [id.as_str()], "running");
            shown.idle();
            shown.pass(170).await;
            assert_eq!(shown.pending_ids(), [id.as_str()], "idle");
            shown.lands("c-1");
            assert_eq!(shown.compacts(), [LANDED]);
        }

        #[tokio::test(start_paused = true)]
        async fn a_record_a_fork_copied_lands_no_running_one() {
            let mut shown = Shown::running();
            let ids = shown.pending_ids();
            let old = Utc::now() - TimeDelta::minutes(5);
            shown.line(compact_record("c-old", Some(old)));
            assert_eq!(shown.pending_ids(), ids, "older than its start");
            shown.line(compact_record("c-1", Some(Utc::now())));
            assert_eq!(shown.pending_ids(), Vec::<String>::new());
        }

        #[tokio::test]
        async fn the_screens_frames_start_keep_and_end_it() {
            let (mirror, mut sent) = loaded_mirror();
            let tap = holding(mirror).tap("s1", &agent_registry::default_agent());
            let before = Utc::now();
            tap.observe(&screen_from(RUNNING));
            let after = Utc::now();
            let shown = strips(&mut sent);
            assert_eq!(shown.len(), 1, "one strip: {shown:?}");
            let since = shown[0].expect("a compaction runs");
            let second = TimeDelta::seconds(1);
            assert!(
                (before - second..=after - second).contains(&since),
                "back-dated by the row's one second"
            );
            tap.observe(&screen_from(DIALOG));
            assert_eq!(strips(&mut sent), [], "a dialog's frame does not say");
            tap.observe(&screen_from(IDLE));
            assert_eq!(strips(&mut sent), [None]);
        }
    }

    mod activity {
        use super::compaction::holding;
        use super::*;
        use crate::screen::fixture_screen::screen_from;

        const SAYING: &str = include_str!(
            "../../agents/claude/tests/fixtures/screens/claude--v2.1.332-script-running-w120.txt"
        );
        const DIALOG: &str = include_str!("screen/fixtures/v21-perm-bash.txt");
        const WORDS: &str = "Wait out the capture probe sleep";

        /// The words of each strip `sent` holds.
        fn words(sent: &mut mpsc::UnboundedReceiver<DaemonMessage>) -> Vec<Option<String>> {
            let mut said = Vec::new();
            while let Ok(msg) = sent.try_recv() {
                if let DaemonMessage::ChatWork { activity, .. } = msg {
                    said.push(activity);
                }
            }
            said
        }

        /// A loaded mirror that holds [`WORDS`].
        fn saying() -> (SessionMirror, mpsc::UnboundedReceiver<DaemonMessage>) {
            let (mut mirror, mut sent) = loaded_mirror();
            let row = ActivityRow::Doing(WORDS.to_owned());
            mirror.take_activity("s1", row, Utc::now());
            assert_eq!(words(&mut sent), [Some(WORDS.to_owned())]);
            (mirror, sent)
        }

        #[tokio::test]
        async fn a_loader_hears_new_words_once() {
            let (mirror, mut sent) = loaded_mirror();
            let tap = holding(mirror).tap("s1", &agent_registry::default_agent());
            tap.observe(&screen_from(SAYING));
            tap.observe(&screen_from(SAYING));
            assert_eq!(words(&mut sent), [Some(WORDS.to_owned())]);
        }

        #[tokio::test]
        async fn a_frame_that_does_not_say_keeps_the_words() {
            let (mirror, mut sent) = loaded_mirror();
            let tap = holding(mirror).tap("s1", &agent_registry::default_agent());
            tap.observe(&screen_from(SAYING));
            // No mode line under the box: a frame caught half drawn.
            let (half_drawn, _) = SAYING.trim_end().rsplit_once('\n').expect("rows");
            tap.observe(&screen_from(half_drawn));
            assert_eq!(words(&mut sent), [Some(WORDS.to_owned())]);
        }

        #[tokio::test]
        async fn a_dialog_drops_the_words() {
            let (mirror, mut sent) = loaded_mirror();
            let tap = holding(mirror).tap("s1", &agent_registry::default_agent());
            tap.observe(&screen_from(SAYING));
            tap.observe(&screen_from(DIALOG));
            assert_eq!(words(&mut sent), [Some(WORDS.to_owned()), None]);
        }

        #[tokio::test]
        async fn a_stopped_session_drops_the_words_and_takes_none() {
            let (mut mirror, mut sent) = saying();
            mirror.take_stopped("s1", true);
            assert_eq!(words(&mut sent), [None]);
            let row = ActivityRow::Doing(WORDS.to_owned());
            mirror.take_activity("s1", row, Utc::now());
            assert_eq!(words(&mut sent), []);
        }

        #[tokio::test]
        async fn a_conversation_switch_drops_them() {
            let (mut mirror, mut sent) = saying();
            let (other, _) = loaded_mirror();
            holding(other).switch("s1", &mut mirror, None, false);
            assert_eq!(words(&mut sent), [None]);
        }

        #[tokio::test]
        async fn a_transcript_restart_drops_them() {
            let (mirror, mut sent) = saying();
            let epoch = mirror.epoch;
            let chat = holding(mirror);
            chat.tail_event("s1", epoch, claude(), TailEvent::Restarted);
            chat.tail_event("s1", epoch, claude(), TailEvent::CaughtUp);
            assert_eq!(words(&mut sent), [None]);
        }

        #[tokio::test]
        async fn a_loader_joining_midway_gets_them_from_its_first_screen() {
            let (mut mirror, _sent) = loaded_mirror();
            let agent = agent_registry::default_agent();
            mirror.take_first_screen("s1", &agent, &screen_from(SAYING), Utc::now());
            assert!(
                matches!(
                    &mirror.work_shown,
                    DaemonMessage::ChatWork { activity, .. }
                        if activity.as_deref() == Some(WORDS)
                ),
                "the strip a new loader is sent: {:?}",
                mirror.work_shown
            );
        }
    }

    /// A mirror of `s1` with one chat loader, and what the loader is sent.
    fn loaded_mirror() -> (SessionMirror, mpsc::UnboundedReceiver<DaemonMessage>) {
        let live_task = tokio::spawn(async {}).abort_handle();
        let mut mirror = SessionMirror::new("s1", claude(), live_task);
        let (out, sent) = mpsc::unbounded_channel();
        mirror.loaders.insert(
            7,
            Loader {
                out,
                floor: 0,
                chat: true,
                summary: false,
            },
        );
        (mirror, sent)
    }

    /// Apply `line` to `mirror` as its tail would.
    fn tail(mirror: &mut SessionMirror, line: &str) {
        let facts = claude().chat_line_facts(line);
        mirror.apply_line("s1", claude(), line, &facts);
    }

    /// The entry ids of the last whole chat `sent` holds, `None` when it holds
    /// none.
    fn whole_chat(sent: &mut mpsc::UnboundedReceiver<DaemonMessage>) -> Option<Vec<String>> {
        let mut whole = None;
        while let Ok(msg) = sent.try_recv() {
            if let DaemonMessage::Chat { entries, .. } = msg {
                whole = Some(entries);
            }
        }
        whole.map(|entries| {
            entries
                .iter()
                .filter_map(entry_id)
                .map(str::to_owned)
                .collect()
        })
    }

    /// An attachment line that yields no entry, as the transcript writes
    /// several between a turn's user record and its other records.
    fn quiet_attachment() -> String {
        serde_json::json!({
            "type": "attachment", "uuid": "at-1",
            "attachment": {"type": "file-history-snapshot"},
        })
        .to_string()
    }

    #[tokio::test]
    async fn a_restores_record_drops_the_turns_the_restore_threw_away() {
        let (mut mirror, mut sent) = loaded_mirror();
        for line in [
            prompt("u-1", 1, Some("P1"), "a"),
            answer("m-1", 2, "one"),
            prompt("u-2", 3, Some("P2"), "b"),
            answer("m-2", 4, "two"),
            prompt("u-3", 5, Some("P3"), "c"),
            answer("m-3", 6, "three"),
        ] {
            tail(&mut mirror, &line);
        }
        mirror.pending_rewind.note("b".to_owned(), None);
        // The transcript writes the new turn's user record, its attachments,
        // and then the rewind's record.
        tail(&mut mirror, &prompt("u-4", 7, Some("P4"), "new"));
        tail(&mut mirror, &quiet_attachment());
        tail(&mut mirror, &rewound());
        assert_eq!(
            whole_chat(&mut sent),
            Some(vec!["u-1".to_owned(), "m-1".to_owned(), "u-4".to_owned()]),
            "the chat goes back to the restored turn, and is sent whole"
        );
        assert!(
            mirror.pending_rewind.message.is_none(),
            "the record applied it once"
        );
    }

    #[tokio::test]
    async fn a_restores_record_keeps_the_summary_lines_already_written() {
        let (mut mirror, _sent) = loaded_mirror();
        mirror.writer = Some(SummaryWriter {
            jobs: None,
            memo: HashMap::from([(
                "s-1".to_owned(),
                ("d-1".to_owned(), Some("a line".to_owned())),
            )]),
            queued: HashMap::new(),
            watched: None,
            run: 0,
            pending: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        for line in [
            prompt("u-1", 1, Some("P1"), "a"),
            answer("m-1", 2, "one"),
            prompt("u-2", 3, Some("P2"), "b"),
            answer("m-2", 4, "two"),
            prompt("u-3", 5, Some("P3"), "c"),
            answer("m-3", 6, "three"),
        ] {
            tail(&mut mirror, &line);
        }
        mirror.pending_rewind.note("b".to_owned(), None);
        tail(&mut mirror, &prompt("u-4", 7, Some("P4"), "new"));
        tail(&mut mirror, &quiet_attachment());
        tail(&mut mirror, &rewound());
        assert!(
            mirror
                .writer
                .as_ref()
                .is_some_and(|writer| writer.holds("s-1", "d-1")),
            "the kept stretches' lines are not asked for again"
        );
    }

    #[tokio::test]
    async fn a_restores_record_with_no_pending_restore_changes_nothing() {
        let (mut mirror, mut sent) = loaded_mirror();
        tail(&mut mirror, &prompt("u-1", 1, Some("P1"), "a"));
        tail(&mut mirror, &answer("m-1", 2, "one"));
        tail(&mut mirror, &rewound());
        assert_eq!(ids(&mirror.chat.entries), ["u-1", "m-1"]);
        assert!(!mirror.chat.stale);
        assert_eq!(whole_chat(&mut sent), None, "no whole chat is sent");
    }

    #[tokio::test]
    async fn a_second_prompt_with_no_restores_record_drops_the_pending_restore() {
        let (mut mirror, mut sent) = loaded_mirror();
        tail(&mut mirror, &prompt("u-1", 1, Some("P1"), "a"));
        mirror.pending_rewind.note("a".to_owned(), None);
        tail(&mut mirror, &prompt("u-2", 2, Some("P2"), "new"));
        assert!(
            mirror.pending_rewind.message.is_some(),
            "the restore's own turn keeps the pending"
        );
        tail(&mut mirror, &prompt("u-3", 3, Some("P3"), "another"));
        assert!(
            mirror.pending_rewind.message.is_none(),
            "the turn between them passed with no record"
        );
        tail(&mut mirror, &rewound());
        assert_eq!(ids(&mirror.chat.entries), ["u-1", "u-2", "u-3"]);
        assert_eq!(whole_chat(&mut sent), None, "no whole chat is sent");
    }
}
