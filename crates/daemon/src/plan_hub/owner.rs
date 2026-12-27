//! The Plan board's owner task: the watchers, the last good read, the joined
//! sessions and when the next read starts. Every wait is one `select!`.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use protocol::{DaemonMessage, PlanBoard, RepoEntry};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::{JoinError, JoinHandle};
use tokio::time::Instant;
use tracing::{debug, warn};

use super::asks::{AskCtx, AskEnd, AskEnv, AskRefusal, Asks};
use super::board::{
    BoardCopy, InferredTeams, SessionIndex, Stamp, board_of, feed_problem, index_sessions,
    problem_of, teams_in_use,
};
use super::pass::{Job, Outcome, PassEnd, Previous, Reader};
use super::{Command, Sources};
use crate::linear::LinearError;
use crate::linear::rate::RateState;
use crate::server::StateEvent;
use crate::server::linear::LinearFeed;
use crate::session::{SessionEvent, SessionRegistry};
use crate::state::AppState;

/// The wait between the end of one read and the start of the next.
const REFRESH: Duration = Duration::from_secs(60);
/// How old the last good read may be for a first watcher to start none.
const FRESH: Duration = Duration::from_secs(30);
/// How long session changes gather before the registry is read again.
const JOIN_WAIT: Duration = Duration::from_secs(1);
/// The error of a read whose task stopped without an answer.
pub(super) const READ_STOPPED: &str = "the Plan board's read stopped unexpectedly";

/// A connection that watches the board.
struct Watcher {
    out_tx: mpsc::UnboundedSender<DaemonMessage>,
    /// The board it was last sent.
    last: Option<Arc<PlanBoard>>,
}

/// The read that is running.
struct Running {
    task: JoinHandle<PassEnd>,
    started: Instant,
    /// It fetches the team list itself, so the team keys that first appear
    /// are its own doing and do not outdate it.
    fetches_teams: bool,
}

/// What woke the owner.
enum Event {
    /// The Linear feed or the repos may have changed.
    Inputs,
    /// A session changed.
    Sessions,
    /// Something the board does not show.
    Nothing,
    /// The Linear hub's rate-limit wait changed: a reply, of a read running
    /// or stopped or of the hub's own request, says how long to wait.
    Wait,
    Finished(Box<Result<PassEnd, JoinError>>),
    AskEnd(Box<AskEnd>),
    JoinDue,
    ReadDue,
    Command(Command),
}

pub(super) struct Owner {
    inbox: mpsc::UnboundedReceiver<Command>,
    feed_changes: watch::Receiver<LinearFeed>,
    state_events: broadcast::Receiver<StateEvent>,
    session_events: broadcast::Receiver<SessionEvent>,
    /// The Linear hub's rate-limit wait.
    waits: watch::Receiver<RateState>,
    state: Arc<AppState>,
    sessions: Arc<SessionRegistry>,
    reader: Reader,

    watchers: BTreeMap<u64, Watcher>,
    /// The inputs as last read: the feed, the registered repos and the stamp
    /// made of them and the saved teams.
    feed: LinearFeed,
    repos: Vec<RepoEntry>,
    stamp: Stamp,
    inferred: InferredTeams,

    copy: Option<BoardCopy>,
    /// The last read's error, until a read answers or the key changes.
    failure: Option<String>,
    /// The error texts warned about since the last good read.
    warned: HashSet<String>,
    running: Option<Running>,
    /// When the next read starts while someone watches, and why.
    next_at: Instant,
    why: &'static str,
    /// No read starts before this, however much one is wanted.
    not_before: Option<Instant>,

    index: SessionIndex,
    /// When the registry was last read for `index`.
    joined_at: Option<Instant>,
    /// When the first session change since then came.
    dirty_since: Option<Instant>,
    asks: Asks,
}

impl Owner {
    pub(super) fn new(inbox: mpsc::UnboundedReceiver<Command>, sources: Sources) -> Self {
        let Sources {
            state,
            sessions,
            linear,
            events,
            teams,
            clock,
        } = sources;
        // Subscribed before the first look at each source, so no change after
        // that look is lost.
        let feed_changes = linear.feed();
        let state_events = events.subscribe();
        let session_events = sessions.subscribe();
        let waits = linear.rate_changes();
        let feed = feed_changes.borrow().clone();
        let repos = state.with_persisted(|s| s.repos.clone());
        let stamp = Stamp::of(&feed, state.linear_teams(), &repos);
        let now = Instant::now();
        let not_before = waits.borrow().of(feed.generation);
        Self {
            inbox,
            feed_changes,
            state_events,
            session_events,
            waits,
            state,
            sessions,
            reader: Reader {
                linear,
                teams,
                events,
                clock,
            },
            watchers: BTreeMap::new(),
            feed,
            repos,
            stamp,
            inferred: InferredTeams::default(),
            copy: None,
            failure: None,
            warned: HashSet::new(),
            running: None,
            next_at: now,
            why: "first watcher",
            not_before,
            index: SessionIndex::new(),
            joined_at: None,
            dirty_since: Some(now),
            asks: Asks::new(),
        }
    }

    pub(super) async fn run(mut self) {
        while let Some(event) = self.next_event().await {
            self.handle(event);
            self.show_held();
        }
        self.stop_read();
    }

    /// What wakes the owner next; `None` once a source is gone. The commands
    /// come last, so a command is answered from inputs that are all applied.
    async fn next_event(&mut self) -> Option<Event> {
        let join_at = self.join_at();
        let read_at = self.read_at();
        tokio::select! {
            biased;
            changed = self.feed_changes.changed() => changed.ok().map(|()| Event::Inputs),
            event = self.state_events.recv() => of_state(&event),
            event = self.session_events.recv() => of_session(&event),
            // Before the read's result and the next read, which it may hold.
            changed = self.waits.changed() => changed.ok().map(|()| Event::Wait),
            end = self.asks.finishes.recv() => end.map(|end| Event::AskEnd(Box::new(end))),
            ended = finished(&mut self.running) => Some(Event::Finished(Box::new(ended))),
            () = until(join_at) => Some(Event::JoinDue),
            () = until(read_at) => Some(Event::ReadDue),
            command = self.inbox.recv() => command.map(Event::Command),
        }
    }

    /// When the registry is read again: a second after the first change since
    /// it last was, while anyone watches.
    fn join_at(&self) -> Option<Instant> {
        self.dirty_since
            .filter(|_| !self.watchers.is_empty())
            .map(|since| since + JOIN_WAIT)
    }

    /// When the next read starts: none without a watcher or beside a running
    /// one, and none before the rate limit allows it.
    fn read_at(&self) -> Option<Instant> {
        if self.watchers.is_empty() || self.running.is_some() {
            return None;
        }
        Some(
            self.not_before
                .map_or(self.next_at, |wait| wait.max(self.next_at)),
        )
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Nothing => return,
            Event::Sessions => {
                self.dirty_since.get_or_insert_with(Instant::now);
                return;
            }
            Event::Wait => return self.hold(),
            Event::Inputs => self.resync(),
            Event::Finished(ended) => self.finish(*ended),
            Event::AskEnd(end) => return self.finish_ask(*end),
            Event::JoinDue => self.join_sessions(),
            Event::ReadDue => self.start_read(),
            Event::Command(command) => return self.obey(command),
        }
        self.push(false);
    }

    /// Start no read before the Linear hub's wait is over, unless its key is
    /// out of use.
    fn hold(&mut self) {
        let generation = self.feed_changes.borrow().generation;
        let wait = self.waits.borrow_and_update().of(generation);
        self.not_before = self.not_before.max(wait);
    }

    /// While the wait holds the next read and there is neither a copy nor a
    /// failure to show, the board says the rate limit is why, so it does not
    /// read as loading until the reset.
    fn show_held(&mut self) {
        let held = self.running.is_none() && self.not_before.is_some_and(|at| at > Instant::now());
        let nothing_to_show = self.copy.is_none() && self.failure.is_none();
        if held && nothing_to_show && feed_problem(&self.feed).is_none() {
            self.failure = Some(LinearError::RateLimited.to_string());
            self.push(false);
        }
    }

    fn obey(&mut self, command: Command) {
        match command {
            Command::Watch { connection, out_tx } => self.watch(connection, out_tx),
            Command::Unwatch { connection } => {
                self.watchers.remove(&connection);
            }
            Command::Closed { connection } => {
                self.watchers.remove(&connection);
                self.asks.closed(connection);
            }
            Command::Backlog {
                connection,
                team_key,
                request_id,
                out_tx,
            } => {
                self.resync();
                let sessions = self.answer_sessions();
                let teams = teams_in_use(&self.inferred.list(&self.stamp).repos);
                let env = AskEnv {
                    problem: feed_problem(&self.feed),
                    generation: self.feed.generation,
                    teams,
                    not_before: self.not_before,
                    reader: &self.reader,
                    sessions: &sessions,
                };
                self.asks
                    .backlog(connection, &team_key, request_id, out_tx, env);
            }
            Command::Issue {
                connection,
                identifier,
                request_id,
                out_tx,
            } => {
                self.resync();
                let sessions = self.answer_sessions();
                let teams = teams_in_use(&self.inferred.list(&self.stamp).repos);
                let env = AskEnv {
                    problem: feed_problem(&self.feed),
                    generation: self.feed.generation,
                    teams,
                    not_before: self.not_before,
                    reader: &self.reader,
                    sessions: &sessions,
                };
                self.asks
                    .issue(connection, &identifier, request_id, out_tx, env);
            }
            Command::TeamSaved => {
                self.resync();
                self.want_read("team saved");
                self.push(true);
            }
            #[cfg(test)]
            Command::Settle(done) => {
                let _ = done.send(());
            }
        }
    }

    /// Add `connection`, or keep its one subscription, and send it the board.
    fn watch(&mut self, connection: u64, out_tx: mpsc::UnboundedSender<DaemonMessage>) {
        self.drop_closed();
        self.resync();
        if self.watchers.is_empty() && !self.has_fresh_copy() {
            self.want_read("first watcher");
        }
        let last = self
            .watchers
            .remove(&connection)
            .and_then(|watcher| watcher.last);
        self.watchers.insert(connection, Watcher { out_tx, last });
        let rested = self
            .joined_at
            .is_none_or(|joined| joined.elapsed() >= JOIN_WAIT);
        if self.dirty_since.is_some() && rested {
            self.join_sessions();
        }
        self.push(false);
    }

    /// Whether the last good read is recent and under the inputs as they are.
    fn has_fresh_copy(&self) -> bool {
        self.copy
            .as_ref()
            .is_some_and(|copy| copy.stamp == self.stamp && copy.read_at.elapsed() <= FRESH)
    }

    /// Start a read as soon as one may.
    fn want_read(&mut self, why: &'static str) {
        self.next_at = Instant::now();
        self.why = why;
    }

    /// Read the inputs again. A change outdates the running read and wants a
    /// new one, as does a problem that went away; a new key forgets what the
    /// old one read, its error and its rate limit, keeping only a wait the
    /// Linear hub already holds for the new key.
    fn resync(&mut self) {
        let feed = self.feed_changes.borrow().clone();
        self.repos = self.state.with_persisted(|s| s.repos.clone());
        let stamp = Stamp::of(&feed, self.state.linear_teams(), &self.repos);
        let cleared = feed_problem(&self.feed).is_some() && feed_problem(&feed).is_none();
        let new_key = feed.generation != self.feed.generation;
        let changed = stamp != self.stamp;
        let own_teams = changed && feed.teams_read && self.stamp.same_but_team_keys(&stamp);
        self.feed = feed;
        self.stamp = stamp;
        if new_key {
            self.copy = None;
            self.failure = None;
            self.not_before = self.waits.borrow().of(self.feed.generation);
            self.warned.clear();
            self.inferred.clear();
            self.asks.drop_copies();
        }
        self.abort_ask_reads(new_key);
        if changed {
            // The teams a title may name changed with the inputs.
            self.join_sessions();
            if !(own_teams && self.read_fetched_teams()) {
                self.stop_read();
                self.want_read("inputs changed");
            }
        } else if cleared {
            self.stop_read();
            self.want_read("problem cleared");
        }
    }

    /// Abort every ask read on a new key or a feed problem, answering its
    /// waiters with the refusal.
    fn abort_ask_reads(&mut self, new_key: bool) {
        let problem = feed_problem(&self.feed);
        if new_key || problem.is_some() {
            let refusal = problem.map_or(AskRefusal::KeyChanged, AskRefusal::Problem);
            self.asks.abort_refused(&refusal);
        }
    }

    /// Whether the running read fetches the team list, so the first one to
    /// appear is its own; only the first is.
    fn read_fetched_teams(&mut self) -> bool {
        self.running
            .as_mut()
            .is_some_and(|running| std::mem::take(&mut running.fetches_teams))
    }

    fn stop_read(&mut self) {
        if let Some(running) = self.running.take() {
            running.task.abort();
            debug!(
                elapsed_ms = millis(running.started.elapsed()),
                "plan board: the running read is outdated and stopped"
            );
        }
    }

    fn start_read(&mut self) {
        self.drop_closed();
        self.resync();
        if self.watchers.is_empty() {
            return;
        }
        let previous = self
            .copy
            .as_ref()
            .filter(|copy| copy.stamp == self.stamp)
            .map(Previous::of);
        let job = Job {
            stamp: self.stamp.clone(),
            repos: self.repos.clone(),
            teams_read: self.feed.teams_read,
            previous,
        };
        debug!(why = self.why, "plan board: a read starts");
        self.running = Some(Running {
            task: tokio::spawn(self.reader.clone().run(job)),
            started: Instant::now(),
            fetches_teams: !self.feed.teams_read,
        });
    }

    /// Take a read's result, unless its inputs are no longer the ones it began
    /// with.
    fn finish(&mut self, ended: Result<PassEnd, JoinError>) {
        let elapsed = self
            .running
            .take()
            .map_or(Duration::ZERO, |running| running.started.elapsed());
        let end = match ended {
            Ok(end) => end,
            Err(err) => {
                warn!(error = %err, "plan board: the read's task failed");
                self.rest();
                self.failure = Some(READ_STOPPED.to_owned());
                return;
            }
        };
        debug!(
            requests = end.cost.requests,
            complexity = end.cost.complexity,
            duration_ms = millis(elapsed),
            "plan board: a read ended"
        );
        self.resync();
        if end.stamp != self.stamp {
            debug!("plan board: the read's inputs changed; its result is dropped");
            self.want_read("inputs changed");
            return;
        }
        self.rest();
        self.inferred.learn(&end.stamp, &end.repos);
        self.settle(end.outcome);
    }

    /// The next read starts a minute from now.
    fn rest(&mut self) {
        self.next_at = Instant::now() + REFRESH;
        self.why = "refresh";
    }

    /// Keep what a read under the current inputs came to.
    fn settle(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Read(copy) => {
                self.copy = Some(*copy);
                self.failure = None;
                self.warned.clear();
            }
            Outcome::NoBoard => self.failure = None,
            Outcome::Held => {
                self.hold();
                self.want_read("rate limit");
            }
            Outcome::Failed(error) => {
                if self.warned.insert(error.clone()) {
                    warn!(error = %error, "plan board: the read failed; the last copy stays");
                }
                self.failure = Some(error);
            }
        }
    }

    /// The session index to answer an ask with: the kept one while anyone
    /// watches, else the registry read now.
    fn answer_sessions(&self) -> SessionIndex {
        if self.watchers.is_empty() {
            index_sessions(&self.sessions.listed_snapshots(), &self.stamp.known_teams())
        } else {
            self.index.clone()
        }
    }

    /// Take an ask read's result, after the inputs that may have changed it.
    fn finish_ask(&mut self, end: AskEnd) {
        self.resync();
        let sessions = self.answer_sessions();
        let problem = feed_problem(&self.feed);
        let refusal = if let Some(problem) = problem {
            Some(AskRefusal::Problem(problem))
        } else if end.generation != self.feed.generation {
            Some(AskRefusal::KeyChanged)
        } else {
            None
        };
        let ctx = AskCtx {
            refusal,
            generation: self.feed.generation,
            sessions: &sessions,
        };
        self.asks.finish(end, &ctx);
    }

    /// Read the sessions from the registry again, the listed ones: a client
    /// knows no other.
    fn join_sessions(&mut self) {
        if self.watchers.is_empty() {
            // The next watcher reads them.
            self.dirty_since.get_or_insert_with(Instant::now);
            self.joined_at = None;
            return;
        }
        self.index = index_sessions(&self.sessions.listed_snapshots(), &self.stamp.known_teams());
        self.joined_at = Some(Instant::now());
        self.dirty_since = None;
    }

    fn drop_closed(&mut self) {
        self.watchers
            .retain(|_, watcher| !watcher.out_tx.is_closed());
    }

    /// Send every watcher the board when it differs from the last one it was
    /// sent, or whatever it was sent when `always`.
    fn push(&mut self, always: bool) {
        if self.watchers.is_empty() {
            return;
        }
        let list = self.inferred.list(&self.stamp);
        let board = Arc::new(board_of(
            problem_of(&self.feed, &list),
            list.repos,
            self.copy.as_ref(),
            self.failure.as_ref(),
            &self.index,
        ));
        self.watchers.retain(|_, watcher| {
            if !always && watcher.last.as_ref() == Some(&board) {
                return true;
            }
            watcher.last = Some(Arc::clone(&board));
            let board = PlanBoard::clone(&board);
            watcher
                .out_tx
                .send(DaemonMessage::PlanBoard { board })
                .is_ok()
        });
    }
}

/// What a state event means to the board; a stream that lagged may have
/// dropped a change of the repos.
fn of_state(event: &Result<StateEvent, RecvError>) -> Option<Event> {
    match event {
        Ok(StateEvent::Repos(_)) | Err(RecvError::Lagged(_)) => Some(Event::Inputs),
        Ok(_) => Some(Event::Nothing),
        Err(RecvError::Closed) => None,
    }
}

/// What a session event means to the board; a stream that lagged may have
/// dropped any change.
fn of_session(event: &Result<SessionEvent, RecvError>) -> Option<Event> {
    match event {
        Ok(SessionEvent::Updated(..) | SessionEvent::Removed(_)) | Err(RecvError::Lagged(_)) => {
            Some(Event::Sessions)
        }
        Ok(_) => Some(Event::Nothing),
        Err(RecvError::Closed) => None,
    }
}

/// The running read's result; never resolves without one.
async fn finished(running: &mut Option<Running>) -> Result<PassEnd, JoinError> {
    match running {
        Some(running) => (&mut running.task).await,
        None => std::future::pending().await,
    }
}

/// Wait until `at`; never resolves without one.
async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
