//! The Dashboard's facts service: a session facts record per listed session,
//! read from the agent plugin's transcript reader and sent only to the
//! connections that watch a Dashboard.
//!
//! A connection is a watcher while it is open and its last `WatchDashboard`
//! said on. While at least one watcher exists a task ticks every
//! [`TICK`]: it reads each listed session's transcript, rebuilds its facts,
//! and sends each watcher the entries that changed since that watcher's last
//! send. With no watcher the task parks and reads nothing. A new watcher's
//! first message holds every listed session's facts.

pub(crate) mod gates;
pub(crate) mod ledger;
pub(crate) mod linear;
pub(crate) mod now;
pub(crate) mod pr;
pub(crate) mod tracks;
pub(crate) mod work;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_api::{
    ActivityReader, ActivitySnapshot, ActivitySource, BackgroundTask, EndedTask, SubagentNode,
};
use chrono::{DateTime, Utc};
use protocol::{
    ActivitySegment, AgentId, AgentKind, AgentNode, AgentState, DaemonMessage, DayTotals,
    DispatchRunSnapshot, DispatchRunStatus, RecentWork, SegmentKind, SessionFacts, SessionKind,
    SessionMember, SessionStatus, StuckReason,
};
use tokio::sync::{mpsc, watch};
use tracing::warn;

use crate::activity_log;
use crate::server::linear::LinearHub;
use crate::session::{SessionRecord, SessionRegistry};
use crate::sync::lock;

use self::gates::Placed;
use self::linear::{is_done, session_issue};
use self::now::{NowInput, now_line, one_line, running_text, subagent_name};

/// How often the facts are read while a Dashboard is watched.
pub(crate) const TICK: Duration = Duration::from_secs(2);

/// How many failed tool results in a row make a session or a node stuck.
const STUCK_FAILURES: u32 = 3;

/// The context share past which a session is stuck on a full context.
const CONTEXT_HIGH_PERCENT: u8 = 80;

/// Builds an agent's transcript reader for one session, `None` when the
/// agent has none or the transcript cannot be located.
pub(crate) type ReaderFactory =
    Arc<dyn Fn(&AgentId, &ActivitySource) -> Option<Box<dyn ActivityReader>> + Send + Sync>;

/// How the Dashboard reads the gate's live state: the claims and tickets it
/// draws under the sessions that run them, `None` when the gate holds any.
pub(crate) type GateStateSource = Arc<dyn Fn() -> Option<protocol::GateState> + Send + Sync>;

/// The Dashboard's facts service, shared by the hub, every connection and
/// the tick task.
#[derive(Clone)]
pub(crate) struct Dashboard {
    inner: Arc<Inner>,
}

struct Inner {
    sessions: Arc<SessionRegistry>,
    factory: ReaderFactory,
    /// The folder the status-change logs are read from.
    activity_dir: PathBuf,
    state: Mutex<State>,
    /// The number of watchers, which wakes and parks the tick task.
    watcher_count: watch::Sender<usize>,
    /// Held across a whole read pass and its sends, so a tick and a new
    /// watcher's first pass never read at once or interleave their sends.
    pass: tokio::sync::Mutex<()>,
    /// Each worktree's recent-work read, reused for [`work::TTL`].
    work: work::WorkCache,
    /// Each branch's pull-request read, reused for [`pr::TTL`].
    pr: pr::PrCache,
    /// The daemon's live dispatch runs, whose linked runs nest under their
    /// sessions; `None` when it follows none.
    runs: Option<Arc<crate::dispatch_runs::DispatchRuns>>,
    /// The gate runs of the last window, whose holds land on the sessions
    /// that ran them; `None` when the daemon reads no gate state.
    gate_runs_since: Option<crate::gate_state::RunsSinceSource>,
    /// The gate's live state, whose claims and queued tickets nest under the
    /// sessions that run them; `None` when the daemon reads no gate state.
    gate_state: Option<GateStateSource>,
    /// The gate runs the last successful window read returned, replaced whole
    /// by each successful read and drawn as holds until the next one. Locked
    /// only inside a pass's blocking task.
    gate_runs: Arc<Mutex<Vec<protocol::GateHistoryRun>>>,
    /// The daemon's Linear hub: its team keys find a first prompt's issue, the
    /// issues the live sessions name join its refresh, and its copies' fetch
    /// times give the sync age.
    linear: Arc<LinearHub>,
}

/// The daemon's services the Dashboard reads besides its sessions.
pub(crate) struct Handles {
    /// The daemon's live dispatch runs, whose linked runs nest under their
    /// sessions; `None` when it follows none.
    pub(crate) runs: Option<Arc<crate::dispatch_runs::DispatchRuns>>,
    /// The daemon's one Linear client and cache.
    pub(crate) linear: Arc<LinearHub>,
}

struct State {
    watchers: HashMap<u64, Watcher>,
    /// One entry per listed session, by session id.
    entries: BTreeMap<String, Entry>,
    /// What the day's listed sessions spent and the commits they made.
    ledger: ledger::Ledger,
    /// The issues of the workspace's teams the live sessions name: the
    /// Dashboard's share of the Linear refresh, whose copies give the sync
    /// age.
    live_issues: BTreeSet<String>,
    /// The issues of the workspace's teams that listed sessions which ended
    /// today name and that are not yet Done today: they stay in the Linear
    /// refresh so a finish after the session's end still counts, but never
    /// age the sync.
    ended_issues: BTreeSet<String>,
    /// Each worktree folder's commits, by folder, from the last merged read.
    commits: HashMap<PathBuf, FolderCommits>,
}

/// One folder's commits as of the last merged read.
struct FolderCommits {
    /// When that read ran.
    read_at: DateTime<Utc>,
    /// The commits it returned, newest first.
    commits: Vec<crate::git_inspect::CommitSummary>,
}

/// A connection that watches a Dashboard.
struct Watcher {
    out_tx: mpsc::UnboundedSender<DaemonMessage>,
    /// The facts last sent to it, by session id.
    sent: HashMap<String, SessionFacts>,
    /// The day's totals last sent to it.
    totals_sent: DayTotals,
    /// The activity track last sent to it; `None` until it has had one.
    tracks_sent: Option<Vec<ActivitySegment>>,
    /// The window start that track was built at, beside [`Self::tracks_sent`].
    tracks_window_start: Option<DateTime<Utc>>,
    /// The sync age last sent to it.
    synced_sent: Option<DateTime<Utc>>,
    /// Whether it has had its first message.
    greeted: bool,
}

/// Which transcript a reader follows; a change needs a fresh reader.
#[derive(Clone, PartialEq, Eq)]
struct ReaderKey {
    conversation_id: String,
    folder: PathBuf,
    process_started_at: DateTime<Utc>,
}

/// One listed session's cached reading.
struct Entry {
    key: Option<ReaderKey>,
    /// Taken out while a read pass runs.
    reader: Option<Box<dyn ActivityReader>>,
    /// The newest reading of the session's transcript.
    snapshot: Option<ActivitySnapshot>,
    /// The status seen on the previous pass, to tell when a turn starts.
    last_status: Option<SessionStatus>,
    /// When the session's current or latest turn started: finished nodes from
    /// before it are no longer listed.
    turn_started_at: Option<DateTime<Utc>>,
    facts: SessionFacts,
    /// The issues of the workspace's teams that the session's commits since
    /// it started name, as of the folders' last read.
    commit_issues: Vec<String>,
    /// Whether those issues are final: every folder was read after a session
    /// that ended, so no later commit can add one.
    commit_issues_final: bool,
}

/// What a read pass needs of one listed session, copied out of its record.
struct Listed {
    id: String,
    agent: AgentId,
    status: SessionStatus,
    status_since: Option<DateTime<Utc>>,
    background: bool,
    started_at: DateTime<Utc>,
    key: Option<ReaderKey>,
    extra_env: Vec<(String, String)>,
    /// The lane its activity track draws in.
    repo: String,
    /// Its display label.
    label: String,
    /// Its first member's branch, which may name its issue.
    branch: String,
    /// Its members' worktree folders, whose commits the day ledger counts.
    folders: Vec<PathBuf>,
    /// Whether it resumed abandoned sessions in place, so its figures already
    /// carry a conversation's earlier spend.
    resumed: bool,
    /// The listed dispatch runs on its conversation, oldest first.
    runs: Vec<DispatchRunSnapshot>,
}

/// One session's read, handed to the blocking pool and back.
struct Job {
    id: String,
    agent: AgentId,
    key: Option<ReaderKey>,
    extra_env: Vec<(String, String)>,
    reader: Option<Box<dyn ActivityReader>>,
    snapshot: Option<ActivitySnapshot>,
}

impl Dashboard {
    /// The service over `sessions`, reading with each agent plugin's reader,
    /// the status-change logs under `activity_dir` and its day ledger in
    /// `ledger_path`, nesting the runs of `handles`' runs and reading Linear
    /// through its hub.
    pub(crate) fn new(
        sessions: Arc<SessionRegistry>,
        activity_dir: PathBuf,
        ledger_path: PathBuf,
        handles: Handles,
    ) -> Self {
        Self::with_reader_factory(
            sessions,
            activity_dir,
            ledger_path,
            Arc::new(plugin_reader),
            handles,
        )
    }

    /// The service over `sessions`, reading with `factory`'s readers, nesting
    /// the runs of `handles`' runs and reading Linear through its hub.
    pub(crate) fn with_reader_factory(
        sessions: Arc<SessionRegistry>,
        activity_dir: PathBuf,
        ledger_path: PathBuf,
        factory: ReaderFactory,
        handles: Handles,
    ) -> Self {
        let Handles { runs, linear } = handles;
        Self {
            inner: Arc::new(Inner {
                sessions,
                factory,
                activity_dir,
                state: Mutex::new(State {
                    watchers: HashMap::new(),
                    entries: BTreeMap::new(),
                    ledger: ledger::Ledger::open(ledger_path, Utc::now()),
                    live_issues: BTreeSet::new(),
                    ended_issues: BTreeSet::new(),
                    commits: HashMap::new(),
                }),
                watcher_count: watch::Sender::new(0),
                pass: tokio::sync::Mutex::new(()),
                work: work::WorkCache::default(),
                pr: pr::PrCache::default(),
                runs,
                gate_runs_since: None,
                gate_state: None,
                gate_runs: Arc::default(),
                linear,
            }),
        }
    }

    /// The service with its pull-request reads running `program` instead of
    /// `gh`: a test's stand-in, so no test spawns the real CLI.
    #[cfg(test)]
    #[expect(
        clippy::expect_used,
        reason = "a freshly built service has no other holder"
    )]
    pub(crate) fn with_pr_program(mut self, program: &str) -> Self {
        Arc::get_mut(&mut self.inner)
            .expect("a Dashboard no one else holds retargets its pull-request reads")
            .pr = pr::PrCache::with_program(program);
        self
    }

    /// The service reading the gate's runs through `runs_since`, whose
    /// runs it draws as holds on the listed sessions' tracks.
    pub(crate) fn with_gate_runs(mut self, runs_since: crate::gate_state::RunsSinceSource) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.gate_runs_since = Some(runs_since);
        } else {
            warn!("dashboard: another holder shares the service; holds are not drawn");
        }
        self
    }

    /// The service reading the gate's live state through `read`, whose claims
    /// and queued tickets it draws under the sessions that run them.
    pub(crate) fn with_gate_state(mut self, read: GateStateSource) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.gate_state = Some(read);
        } else {
            warn!("dashboard: another holder shares the service; gate rows are not drawn");
        }
        self
    }

    /// Make `connection` a watcher sending on `out_tx`, and send it every
    /// listed session's facts and the activity track. The first watcher gets
    /// a read pass at once, so it never waits for a tick or sees a reading
    /// from before it came.
    pub(crate) async fn watch(
        &self,
        connection: u64,
        out_tx: mpsc::UnboundedSender<DaemonMessage>,
    ) {
        let _pass = self.inner.pass.lock().await;
        let now = Utc::now();
        let first = {
            let mut state = lock(&self.inner.state);
            let first = state.watchers.is_empty();
            state.watchers.insert(
                connection,
                Watcher {
                    out_tx,
                    sent: HashMap::new(),
                    totals_sent: DayTotals::default(),
                    tracks_sent: None,
                    tracks_window_start: None,
                    synced_sent: None,
                    greeted: false,
                },
            );
            self.watchers_changed(&mut state);
            first
        };
        if first {
            self.read_pass(now).await;
        }
        self.send_changes(now);
        self.send_tracks(now).await;
    }

    /// Stop `connection` watching; a connection that was not is left alone.
    /// The last watcher leaving writes the day ledger when it changed since
    /// its last write, so a restart before the next interval loses nothing.
    pub(crate) fn unwatch(&self, connection: u64) {
        let write = {
            let mut state = lock(&self.inner.state);
            if state.watchers.remove(&connection).is_none() {
                return;
            }
            self.watchers_changed(&mut state);
            if !state.watchers.is_empty() {
                return;
            }
            let path = state.ledger.path().to_path_buf();
            state
                .ledger
                .take_dirty_write(ledger::local_date(Utc::now()), Instant::now())
                .map(|bytes| (path, bytes))
        };
        if let Some((path, bytes)) = write {
            write_ledger(&path, &bytes);
        }
    }

    /// A guard that stops `connection` watching when dropped, so a closed
    /// connection is never left a watcher.
    pub(crate) fn watch_guard(&self, connection: u64) -> WatchGuard {
        WatchGuard {
            dashboard: self.clone(),
            connection,
        }
    }

    /// The first prompt of `session_id`'s conversation, as last read.
    pub(crate) fn prompt(&self, session_id: &str) -> Option<String> {
        let state = lock(&self.inner.state);
        state
            .entries
            .get(session_id)
            .and_then(|entry| entry.snapshot.as_ref())
            .and_then(|snapshot| snapshot.first_prompt.clone())
    }

    /// The last text the assistant wrote in `session_id`'s transcript, as
    /// last read; `None` while no connection watches, so nothing outlives
    /// the watch.
    pub(crate) fn last_assistant_text(&self, session_id: &str) -> Option<String> {
        let state = lock(&self.inner.state);
        if state.watchers.is_empty() {
            return None;
        }
        state
            .entries
            .get(session_id)
            .and_then(|entry| entry.snapshot.as_ref())
            .and_then(|snapshot| snapshot.last_assistant_text.clone())
    }

    /// The recent work of a session's `members`, each worktree's read reused
    /// for [`work::TTL`] and each branch's pull request for [`pr::TTL`].
    /// `bases` names, member by member, the ref its repo cuts new worktrees
    /// from, when known.
    pub(crate) async fn recent_work(
        &self,
        members: &[SessionMember],
        bases: &[Option<String>],
        started_at: DateTime<Utc>,
    ) -> RecentWork {
        work::recent_work(&self.inner.work, &self.inner.pr, members, bases, started_at).await
    }

    /// The issues Done the drawer lists for `session_id`: every issue it
    /// names, as last read, when the copy the clients were last sent is Done
    /// for a session started at `started_at`, with that copy's title. None
    /// while no connection watches.
    pub(crate) fn issues_done(
        &self,
        session_id: &str,
        started_at: DateTime<Utc>,
    ) -> Vec<protocol::WorkIssue> {
        let team_keys = self.inner.linear.team_keys();
        let issues: Vec<String> = {
            let state = lock(&self.inner.state);
            session_issues(&state, session_id, &team_keys)
                .into_iter()
                .map(str::to_owned)
                .collect()
        };
        if issues.is_empty() {
            return Vec::new();
        }
        self.inner
            .linear
            .published_copies(issues.iter().map(String::as_str))
            .into_iter()
            .filter(|copy| is_done(copy, started_at))
            .map(|copy| protocol::WorkIssue {
                key: copy.identifier,
                title: copy.title,
            })
            .collect()
    }

    /// One tick: read every listed session's transcript as of `now` and send
    /// each watcher what changed. Reads nothing with no watcher.
    pub(crate) async fn tick(&self, now: DateTime<Utc>) {
        let _pass = self.inner.pass.lock().await;
        if self.read_pass(now).await {
            self.send_changes(now);
            self.send_tracks(now).await;
        }
    }

    /// Start the tick task for the daemon's life: it parks while no
    /// connection watches and ticks every [`TICK`] while one does.
    pub(crate) fn spawn_ticker(&self) -> tokio::task::JoinHandle<()> {
        let dashboard = self.clone();
        let mut count = self.inner.watcher_count.subscribe();
        tokio::spawn(async move {
            loop {
                if count.wait_for(|watchers| *watchers > 0).await.is_err() {
                    return;
                }
                let mut interval = tokio::time::interval(TICK);
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                // The first tick completes at once; the new watcher's own
                // pass has just read.
                interval.tick().await;
                loop {
                    tokio::select! {
                        _ = interval.tick() => dashboard.tick(Utc::now()).await,
                        changed = count.changed() => {
                            if changed.is_err() {
                                return;
                            }
                            if *count.borrow_and_update() == 0 {
                                break;
                            }
                        }
                    }
                }
            }
        })
    }

    /// The number of watchers, as the tick task and the working refresh see
    /// it.
    pub(crate) fn watcher_count(&self) -> watch::Receiver<usize> {
        self.inner.watcher_count.subscribe()
    }

    /// Publish the watcher count after the watchers changed. With none left
    /// the cache empties, so no session's facts outlive the watch; the next
    /// first watcher's pass rebuilds it.
    fn watchers_changed(&self, state: &mut State) {
        if state.watchers.is_empty() {
            state.entries.clear();
            state.live_issues.clear();
            state.ended_issues.clear();
            self.inner.linear.set_dashboard_identifiers(BTreeSet::new());
        }
        let watchers = state.watchers.len();
        self.inner.watcher_count.send_if_modified(|count| {
            let changed = *count != watchers;
            *count = watchers;
            changed
        });
    }

    /// Read every listed session's transcript and rebuild its facts; a
    /// session no longer listed leaves the cache. Answers false, having read
    /// nothing, when no connection watches.
    async fn read_pass(&self, now: DateTime<Utc>) -> bool {
        let listed = listed_sessions(&self.inner.sessions, self.inner.runs.as_deref());
        let placed = self.placed_gates(&listed, now);
        let team_keys = self.inner.linear.team_keys();
        let jobs = {
            let mut state = lock(&self.inner.state);
            if state.watchers.is_empty() {
                return false;
            }
            take_jobs(&mut state, &listed)
        };
        let factory = Arc::clone(&self.inner.factory);
        let done = match tokio::task::spawn_blocking(move || run_jobs(jobs, &factory, now)).await {
            Ok(done) => done,
            Err(err) => {
                warn!(
                    ?err,
                    "dashboard: the transcript read pass failed; its readers start again next pass"
                );
                return true;
            }
        };
        let reads = self.read_commits(&listed, now).await;
        let mut state = lock(&self.inner.state);
        // The last watcher may have left while the pass read; its emptied
        // cache stays empty.
        if state.watchers.is_empty() {
            return false;
        }
        apply_jobs(&mut state, &listed, &placed, done, now);
        apply_commits(&mut state, &listed, &team_keys, reads, now);
        // Set under the state lock, so a last watcher leaving meanwhile, which
        // empties the set, is never undone.
        state.live_issues = name_issues(&mut state, &listed, &team_keys);
        let today = ledger::local_date(now);
        let done = done_issues(&state, &listed, &team_keys, &self.inner.linear, now);
        state.ledger.record_issues_done(today, done);
        state.ended_issues = ended_issues(&state, &listed, &team_keys, today);
        let share = state
            .live_issues
            .union(&state.ended_issues)
            .cloned()
            .collect();
        self.inner.linear.set_dashboard_identifiers(share);
        true
    }

    /// Every live gate claim and queued ticket placed under the listed session
    /// that runs it, none when the daemon reads no gate state.
    fn placed_gates(&self, listed: &[Listed], now: DateTime<Utc>) -> Vec<Placed> {
        let Some(state) = self.inner.gate_state.as_ref().and_then(|read| read()) else {
            return Vec::new();
        };
        let owners: Vec<gates::Owner> = listed
            .iter()
            .map(|session| gates::Owner {
                id: session.id.clone(),
                folders: session.folders.clone(),
            })
            .collect();
        gates::nodes(&state, &owners, now)
    }

    /// Read each listed session's worktree folders' commits since the earlier
    /// of local midnight and the earliest session start in that folder, at
    /// most once every [`ledger::COMMIT_TTL`] per folder, for the day's
    /// commits and the sessions' issues alike. The git processes run without
    /// the state lock held.
    async fn read_commits(
        &self,
        listed: &[Listed],
        now: DateTime<Utc>,
    ) -> Vec<(
        PathBuf,
        Result<Vec<crate::git_inspect::CommitSummary>, String>,
    )> {
        let folders: BTreeSet<PathBuf> = listed
            .iter()
            .flat_map(|listed| listed.folders.iter().cloned())
            .collect();
        if folders.is_empty() {
            return Vec::new();
        }
        let due = {
            let state = lock(&self.inner.state);
            state.ledger.due_folders(&folders, Instant::now())
        };
        let midnight = ledger::local_midnight_utc(ledger::local_date(now));
        let mut reads = Vec::with_capacity(due.len());
        for folder in due {
            let since = folder_since(listed, &folder, midnight);
            let read =
                crate::git_inspect::commits_since_summary(&folder, since, ledger::COMMIT_LIMIT)
                    .await
                    .map_err(|err| format!("{err:#}"));
            reads.push((folder, read));
        }
        reads
    }

    /// Send each watcher the entries that changed since its last send, and a
    /// first message to one that has had none; a change of the day's totals is
    /// a change for every watcher. A watcher whose connection is gone is
    /// dropped. The day ledger's file is written, outside the state lock, when
    /// a write is due.
    fn send_changes(&self, now: DateTime<Utc>) {
        let today = ledger::local_date(now);
        let write = {
            let mut state = lock(&self.inner.state);
            let mut totals = state.ledger.totals(today);
            totals.releases = self.inner.linear.release_progress(
                state
                    .live_issues
                    .union(&state.ended_issues)
                    .map(String::as_str),
            );
            let synced = self
                .inner
                .linear
                .oldest_fetch(state.live_issues.iter().map(String::as_str));
            let State {
                watchers,
                entries,
                ledger,
                ..
            } = &mut *state;
            watchers.retain(|connection, watcher| {
                watcher.sent.retain(|id, _| entries.contains_key(id));
                let changed: Vec<SessionFacts> = entries
                    .iter()
                    .filter(|(id, entry)| watcher.sent.get(*id) != Some(&entry.facts))
                    .map(|(_, entry)| entry.facts.clone())
                    .collect();
                if changed.is_empty()
                    && watcher.greeted
                    && watcher.totals_sent == totals
                    && watcher.synced_sent == synced
                {
                    return true;
                }
                let message = DaemonMessage::DashboardFacts {
                    facts: changed.clone(),
                    totals: totals.clone(),
                    linear_synced_at: synced,
                };
                if watcher.out_tx.send(message).is_err() {
                    warn!(
                        connection,
                        "dashboard: a watcher's connection is gone; it stops watching"
                    );
                    return false;
                }
                watcher.greeted = true;
                watcher.totals_sent = totals.clone();
                watcher.synced_sent = synced;
                for facts in changed {
                    watcher.sent.insert(facts.session_id.clone(), facts);
                }
                true
            });
            let path = ledger.path().to_path_buf();
            // With the last watcher gone, a changed ledger is written now
            // rather than at an interval no later pass will reach.
            let bytes = if watchers.is_empty() {
                ledger.take_dirty_write(today, Instant::now())
            } else {
                ledger.take_write(today, Instant::now())
            };
            let write = bytes.map(|bytes| (path, bytes));
            self.watchers_changed(&mut state);
            write
        };
        if let Some((path, bytes)) = write {
            write_ledger(&path, &bytes);
        }
    }

    /// Build the whole activity track once for this pass, then send it to
    /// every watcher holding another copy; a watcher whose connection is gone
    /// is dropped. No log is read with no watcher.
    async fn send_tracks(&self, now: DateTime<Utc>) {
        let (tracked, owners) = {
            if lock(&self.inner.state).watchers.is_empty() {
                return;
            }
            let mut tracked = Vec::new();
            let mut owners = Vec::new();
            for listed in listed_sessions(&self.inner.sessions, self.inner.runs.as_deref()) {
                let repo = listed.repo;
                let key = activity_log::session_key(&listed.id);
                owners.push(tracks::HoldOwner {
                    key: key.clone(),
                    repo: repo.clone(),
                    folders: listed.folders,
                });
                tracked.push(tracks::Tracked {
                    key,
                    kind: SegmentKind::Session,
                    repo: repo.clone(),
                    label: listed.label,
                });
                tracked.extend(listed.runs.iter().map(|run| tracks::Tracked {
                    key: activity_log::dispatch_key(&run.run_id),
                    kind: SegmentKind::Dispatch,
                    repo: repo.clone(),
                    label: run.title.clone(),
                }));
            }
            (tracked, owners)
        };
        let dir = self.inner.activity_dir.clone();
        let runs_since = self.inner.gate_runs_since.clone();
        let gate_runs = Arc::clone(&self.inner.gate_runs);
        let built = tokio::task::spawn_blocking(move || {
            let segments = tracks::build(&dir, &tracked, now);
            tracks_with_holds(segments, &owners, &gate_runs, runs_since, now)
        })
        .await;
        let segments = match built {
            Ok(segments) => segments,
            Err(err) => {
                warn!(
                    ?err,
                    "dashboard: the activity track read failed; the next pass builds it again"
                );
                return;
            }
        };
        let window_start = tracks::window_start(now);
        let mut state = lock(&self.inner.state);
        state.watchers.retain(|connection, watcher| {
            let unchanged = match (&watcher.tracks_sent, watcher.tracks_window_start) {
                (Some(sent), Some(sent_start)) => {
                    tracks::same_tracks(sent, &segments, sent_start, window_start)
                }
                _ => false,
            };
            if unchanged {
                return true;
            }
            let message = DaemonMessage::ActivityTracks {
                now,
                hours: tracks::TRACK_HOURS,
                segments: segments.clone(),
            };
            if watcher.out_tx.send(message).is_err() {
                warn!(
                    connection,
                    "dashboard: a watcher's connection is gone; it stops watching"
                );
                return false;
            }
            watcher.tracks_sent = Some(segments.clone());
            watcher.tracks_window_start = Some(window_start);
            true
        });
        self.watchers_changed(&mut state);
    }
}

/// Stops its connection watching when dropped.
pub(crate) struct WatchGuard {
    dashboard: Dashboard,
    connection: u64,
}

impl Drop for WatchGuard {
    fn drop(&mut self) {
        self.dashboard.unwatch(self.connection);
    }
}

/// The built track with the gate's holds joined in: one per run that held a
/// slot inside one of `owners`' worktrees. `gate_runs` holds the runs of the
/// last successful window read, replaced whole by each successful read and
/// drawn again when a read fails; a service that reads no gate runs draws the
/// runs it last read.
fn tracks_with_holds(
    segments: Vec<ActivitySegment>,
    owners: &[tracks::HoldOwner],
    gate_runs: &Mutex<Vec<protocol::GateHistoryRun>>,
    source: Option<crate::gate_state::RunsSinceSource>,
    now: DateTime<Utc>,
) -> Vec<ActivitySegment> {
    let runs = {
        let mut stored = lock(gate_runs);
        if let Some(source) = source
            && let Some(read) = source(tracks::window_start(now))
        {
            *stored = read;
        }
        stored.clone()
    };
    tracks::with_holds(segments, tracks::holds(&runs, owners, now))
}

/// The agent plugin's reader for `source`.
fn plugin_reader(agent: &AgentId, source: &ActivitySource) -> Option<Box<dyn ActivityReader>> {
    agent_registry::plugin(agent)?.activity_reader(source)
}

/// The sessions the Dashboard lists: every one with an agent, headless runs
/// included, but no plain shell and no parked or abandoned session, each with
/// the dispatch runs on its conversation.
fn listed_sessions(
    sessions: &SessionRegistry,
    runs: Option<&crate::dispatch_runs::DispatchRuns>,
) -> Vec<Listed> {
    sessions
        .listed_snapshots()
        .into_iter()
        .filter(|snapshot| {
            snapshot.agent.is_some() && !snapshot.is_inactive && !snapshot.is_abandoned
        })
        .filter_map(|snapshot| {
            let record = sessions.get(&snapshot.id)?;
            let record = lock(&record);
            let folder = crate::history::agent_folder(&record);
            let key =
                record
                    .conversation_id
                    .clone()
                    .zip(folder)
                    .map(|(conversation_id, folder)| ReaderKey {
                        conversation_id,
                        folder: PathBuf::from(folder),
                        process_started_at: record.started_at,
                    });
            let repo = lane_name(&record);
            let label = record.label.clone();
            let branch = record
                .members
                .first()
                .map_or_else(String::new, |member| member.branch.clone());
            let folders = record
                .members
                .iter()
                .map(|member| PathBuf::from(&member.worktree_path))
                .collect();
            let linked = runs
                .zip(record.conversation_id.as_deref())
                .map_or_else(Vec::new, |(runs, conversation_id)| {
                    runs.runs_of(conversation_id)
                });
            Some(Listed {
                id: snapshot.id,
                agent: record.agent.clone(),
                status: record.status,
                status_since: record.status_since,
                background: record.background,
                started_at: record.started_at,
                key,
                extra_env: record
                    .spawn_config
                    .as_ref()
                    .map_or_default(|config| config.extra_env.clone()),
                repo,
                label,
                branch,
                folders,
                resumed: !record.resumed_from.is_empty(),
                runs: linked,
            })
        })
        .collect()
}

/// The lane a session draws its activity track in: its workspace's name, else
/// its repo's name.
fn lane_name(record: &SessionRecord) -> String {
    if matches!(record.kind, SessionKind::Workspace)
        // The daemon builds a workspace's default label as
        // `<workspace name>: <branch>`, and a branch name holds no colon.
        && let Some((name, _)) = record.default_label.rsplit_once(": ")
    {
        return name.to_owned();
    }
    record
        .members
        .first()
        .map_or_else(|| record.label.clone(), |member| member.repo_name.clone())
}

/// Drop the entries of sessions no longer listed, and take each listed
/// session's reader out for the pass; a reader of another transcript is
/// left behind, so the pass builds a fresh one.
fn take_jobs(state: &mut State, listed: &[Listed]) -> Vec<Job> {
    let ids: HashSet<&str> = listed.iter().map(|session| session.id.as_str()).collect();
    state.entries.retain(|id, _| ids.contains(id.as_str()));
    listed
        .iter()
        .map(|session| {
            let reader = state
                .entries
                .get_mut(&session.id)
                .filter(|entry| entry.key == session.key)
                .and_then(|entry| entry.reader.take());
            Job {
                id: session.id.clone(),
                agent: session.agent.clone(),
                key: session.key.clone(),
                extra_env: session.extra_env.clone(),
                reader,
                snapshot: None,
            }
        })
        .collect()
}

/// Build the readers the jobs lack and read every one: blocking file IO.
fn run_jobs(jobs: Vec<Job>, factory: &ReaderFactory, now: DateTime<Utc>) -> Vec<Job> {
    jobs.into_iter()
        .map(|mut job| {
            if job.reader.is_none()
                && let Some(key) = &job.key
            {
                let source = ActivitySource {
                    folder: key.folder.clone(),
                    conversation_id: key.conversation_id.clone(),
                    rows: crate::conversations::lookup_rows(&job.extra_env),
                    process_started_at: Some(key.process_started_at),
                };
                job.reader = factory(&job.agent, &source);
            }
            job.snapshot = job.reader.as_mut().map(|reader| reader.read(now));
            job
        })
        .collect()
}

/// Put a pass's readings into the cache, rebuild each session's facts, and
/// keep the session's renewed figures in the day ledger.
fn apply_jobs(
    state: &mut State,
    listed: &[Listed],
    placed: &[Placed],
    done: Vec<Job>,
    now: DateTime<Utc>,
) {
    let today = ledger::local_date(now);
    let mut done: HashMap<String, Job> =
        done.into_iter().map(|job| (job.id.clone(), job)).collect();
    for session in listed {
        let Some(job) = done.remove(&session.id) else {
            continue;
        };
        let entry = state
            .entries
            .entry(session.id.clone())
            .or_insert_with(|| empty_entry(&session.id));
        if entry.key != job.key || job.reader.is_none() {
            entry.snapshot = None;
        }
        entry.key = job.key;
        entry.reader = job.reader;
        if job.snapshot.is_some() {
            entry.snapshot = job.snapshot;
        }
        note_status(entry, session);
        entry.facts = build_facts(
            session,
            entry.snapshot.as_ref(),
            entry.turn_started_at,
            placed,
            now,
        );
        // A transcript not read yet says nothing about what the session spent,
        // so its base is set by the first pass that has a reading.
        if entry.snapshot.is_some() {
            state.ledger.note(
                today,
                &ledger::Seen {
                    id: &session.id,
                    started_at: session.started_at,
                    resumed: session.resumed,
                    tokens: entry.facts.tokens_in.saturating_add(entry.facts.tokens_out),
                    cost_usd: entry.facts.cost_usd,
                },
            );
        }
    }
}

/// Write the day ledger's `bytes` to `path`, logging a failure at warn.
fn write_ledger(path: &std::path::Path, bytes: &[u8]) {
    if let Err(err) = crate::atomic_file::write_atomic(path, bytes) {
        warn!(
            ?err,
            path = %path.display(),
            "dashboard: the day ledger did not write"
        );
    }
}

/// The time `folder`'s commits are read from: the earlier of `midnight` and
/// the earliest start of the listed sessions that name the folder.
fn folder_since(listed: &[Listed], folder: &Path, midnight: DateTime<Utc>) -> DateTime<Utc> {
    listed
        .iter()
        .filter(|session| session.folders.iter().any(|named| named == folder))
        .map(|session| session.started_at)
        .fold(midnight, std::cmp::min)
}

/// Keep each folder's read for the sessions' issues and record the day's
/// commits from it, then set each listed session's commit issues. Runs under
/// the state lock, once the pass knows a watcher remains.
fn apply_commits(
    state: &mut State,
    listed: &[Listed],
    team_keys: &[String],
    reads: Vec<(
        PathBuf,
        Result<Vec<crate::git_inspect::CommitSummary>, String>,
    )>,
    now: DateTime<Utc>,
) {
    let today = ledger::local_date(now);
    let midnight = ledger::local_midnight_utc(today);
    let read_at = Instant::now();
    for (folder, read) in reads {
        state.ledger.note_commit_read(&folder, read_at);
        match read {
            Ok(commits) => {
                let today_shas = commits
                    .iter()
                    .filter(|commit| commit.at >= midnight)
                    .map(|commit| commit.sha.clone());
                state.ledger.record_commits(today, today_shas);
                state.commits.insert(
                    folder,
                    FolderCommits {
                        read_at: now,
                        commits,
                    },
                );
            }
            Err(error) => state.ledger.record_failure(&folder, &error),
        }
    }
    if team_keys.is_empty() {
        return;
    }
    for session in listed {
        derive_commit_issues(state, session, team_keys);
    }
}

/// Set `session`'s commit issues from its folders' last reads: the subjects of
/// its commits since it started, and for a session that ended, only those at
/// or before its `status_since`. A session whose folders were all read after
/// it ended keeps that answer for good.
fn derive_commit_issues(state: &mut State, session: &Listed, team_keys: &[String]) {
    let ended_at = matches!(
        session.status,
        SessionStatus::Stopped | SessionStatus::Error
    )
    .then_some(session.status_since)
    .flatten();
    let State {
        commits, entries, ..
    } = state;
    let Some(entry) = entries.get_mut(&session.id) else {
        return;
    };
    if entry.commit_issues_final {
        return;
    }
    let mut subjects: Vec<&str> = Vec::new();
    let mut covered = !session.folders.is_empty();
    for folder in &session.folders {
        let Some(read) = commits.get(folder) else {
            covered = false;
            continue;
        };
        covered &= ended_at.is_none_or(|end| read.read_at >= end);
        for commit in &read.commits {
            if commit.at < session.started_at || ended_at.is_some_and(|end| commit.at > end) {
                continue;
            }
            subjects.push(commit.subject.as_str());
        }
    }
    entry.commit_issues = crate::linear::commit_issues(&subjects, team_keys);
    entry.commit_issues_final = covered && ended_at.is_some();
}

/// Every issue of `team_keys`' teams that `id`'s entry names: the one its
/// facts carry, and those its commits since it started name.
fn session_issues<'a>(state: &'a State, id: &str, team_keys: &[String]) -> Vec<&'a str> {
    let Some(entry) = state.entries.get(id) else {
        return Vec::new();
    };
    let mut issues: Vec<&str> = Vec::new();
    if let Some(issue) = entry.facts.issue.as_deref()
        && of_a_team(issue, team_keys)
    {
        issues.push(issue);
    }
    for issue in &entry.commit_issues {
        let issue = issue.as_str();
        if of_a_team(issue, team_keys) && !issues.contains(&issue) {
            issues.push(issue);
        }
    }
    issues
}

/// The issues of `team_keys`' teams the listed sessions name, live or ended,
/// whose copies the clients were last sent are Done for the session that
/// names them: completed at or after the later of that session's start and
/// local midnight starting `now`'s day, so an issue finished yesterday is not
/// counted again today.
fn done_issues(
    state: &State,
    listed: &[Listed],
    team_keys: &[String],
    linear: &LinearHub,
    now: DateTime<Utc>,
) -> Vec<String> {
    let named: BTreeSet<&str> = listed
        .iter()
        .flat_map(|session| session_issues(state, &session.id, team_keys))
        .collect();
    if named.is_empty() {
        return Vec::new();
    }
    let copies: HashMap<String, protocol::LinearIssue> = linear
        .published_copies(named.iter().copied())
        .into_iter()
        .map(|copy| (copy.identifier.clone(), copy))
        .collect();
    let midnight = ledger::local_midnight_utc(ledger::local_date(now));
    let mut done: Vec<String> = Vec::new();
    for session in listed {
        let started_at = session.started_at.max(midnight);
        for issue in session_issues(state, &session.id, team_keys) {
            if copies
                .get(issue)
                .is_some_and(|copy| is_done(copy, started_at))
            {
                done.push(issue.to_owned());
            }
        }
    }
    done
}

/// The issues of `team_keys`' teams that listed sessions which ended, and
/// started on `today`, name and that are not yet Done `today`. An issue
/// leaves the set once recorded Done, once its session is no longer listed,
/// and at local midnight.
fn ended_issues(
    state: &State,
    listed: &[Listed],
    team_keys: &[String],
    today: chrono::NaiveDate,
) -> BTreeSet<String> {
    listed
        .iter()
        .filter(|session| {
            matches!(
                session.status,
                SessionStatus::Stopped | SessionStatus::Error
            ) && ledger::local_date(session.started_at) == today
        })
        .flat_map(|session| session_issues(state, &session.id, team_keys))
        .filter(|issue| !state.ledger.has_issue_done(today, issue))
        .map(str::to_owned)
        .collect()
}

/// Name each listed session's issue in its facts, from its branch, else from
/// its first prompt through one of `team_keys`' teams; the issues of those
/// teams the live sessions name, which join the Linear refresh. A branch key
/// of no team still names its row's issue but is never asked for.
fn name_issues(state: &mut State, listed: &[Listed], team_keys: &[String]) -> BTreeSet<String> {
    for session in listed {
        let Some(entry) = state.entries.get_mut(&session.id) else {
            continue;
        };
        let prompt = entry
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.first_prompt.as_deref());
        entry.facts.issue = session_issue(&session.branch, prompt, team_keys);
    }
    listed
        .iter()
        .filter(|session| {
            !matches!(
                session.status,
                SessionStatus::Stopped | SessionStatus::Error
            )
        })
        .flat_map(|session| session_issues(state, &session.id, team_keys))
        .map(str::to_owned)
        .collect()
}

/// Whether `identifier`'s key is one of `team_keys`.
fn of_a_team(identifier: &str, team_keys: &[String]) -> bool {
    identifier
        .split_once('-')
        .is_some_and(|(key, _)| team_keys.iter().any(|team| team == key))
}

/// Mark a turn's start: the session moved into `Working`, or was first seen
/// outside it (its latest turn's start is then unknown, so it counts from
/// when that status began).
fn note_status(entry: &mut Entry, session: &Listed) {
    let starts_turn = match entry.last_status {
        None => true,
        Some(previous) => {
            session.status == SessionStatus::Working && previous != SessionStatus::Working
        }
    };
    if starts_turn {
        entry.turn_started_at = session.status_since;
    }
    entry.last_status = Some(session.status);
}

/// The empty cache entry of session `id`.
fn empty_entry(id: &str) -> Entry {
    Entry {
        key: None,
        reader: None,
        snapshot: None,
        last_status: None,
        turn_started_at: None,
        facts: empty_facts(id),
        commit_issues: Vec::new(),
        commit_issues_final: false,
    }
}

fn empty_facts(session_id: &str) -> SessionFacts {
    SessionFacts {
        session_id: session_id.to_owned(),
        now: protocol::NowLine {
            kind: protocol::NowKind::Unknown,
            text: String::new(),
            since: None,
        },
        agents: Vec::new(),
        context_percent: None,
        context_tokens: None,
        tokens_in: 0,
        tokens_out: 0,
        cost_usd: 0.0,
        activity: Vec::new(),
        stuck: Vec::new(),
        last_activity_at: None,
        issue: None,
        model: None,
    }
}

/// One session's facts from its registry status and its newest reading.
fn build_facts(
    session: &Listed,
    snapshot: Option<&ActivitySnapshot>,
    turn_started_at: Option<DateTime<Utc>>,
    placed: &[Placed],
    now: DateTime<Utc>,
) -> SessionFacts {
    let gates: Vec<AgentNode> = placed
        .iter()
        .filter(|placed| placed.session_id == session.id)
        .map(|placed| placed.node.clone())
        .collect();
    let input = NowInput {
        status: session.status,
        status_since: session.status_since,
        background: session.background,
        snapshot,
        running_run: session
            .runs
            .iter()
            .find(|run| run.status != DispatchRunStatus::Ended),
        gates: &gates,
    };
    let mut facts = empty_facts(&session.id);
    facts.now = now_line(&input, now);
    let Some(snapshot) = snapshot else {
        facts.agents = session.runs.iter().map(run_node).chain(gates).collect();
        return facts;
    };
    let tree = TreeContext {
        running: crate::idle_exit::blocks_exit(session.status, false),
        turn_started_at,
        fallback_start: snapshot.last_record_at.unwrap_or(session.started_at),
        now,
    };
    facts.agents = agent_tree(snapshot, &session.runs, &tree);
    facts.agents.extend(gates);
    facts.context_percent = snapshot
        .context
        .as_ref()
        .and_then(|context| context.percent);
    facts.context_tokens = snapshot.context.as_ref().map(|context| context.tokens);
    facts.tokens_in = snapshot.tokens_in;
    facts.tokens_out = snapshot.tokens_out;
    facts.cost_usd = snapshot.cost_usd;
    facts.activity = snapshot.minute_counts.to_vec();
    facts.stuck = stuck_reasons(snapshot);
    facts.last_activity_at = snapshot.last_record_at;
    facts.model.clone_from(&snapshot.model);
    facts
}

/// Why a session looks stuck: a run of failed tool results, a full context.
fn stuck_reasons(snapshot: &ActivitySnapshot) -> Vec<StuckReason> {
    let mut reasons = Vec::new();
    if let Some(reason) = failures(snapshot.failure_run) {
        reasons.push(reason);
    }
    if snapshot
        .context
        .as_ref()
        .and_then(|context| context.percent)
        .is_some_and(|percent| percent > CONTEXT_HIGH_PERCENT)
    {
        reasons.push(StuckReason::ContextHigh);
    }
    reasons
}

fn failures(failure_run: u32) -> Option<StuckReason> {
    (failure_run >= STUCK_FAILURES).then(|| StuckReason::ToolFailures {
        count: u16::try_from(failure_run).unwrap_or(u16::MAX),
    })
}

/// What mapping a session's agent tree needs beyond the nodes.
struct TreeContext {
    /// False for a stopped or failed session: none of its nodes still runs.
    running: bool,
    turn_started_at: Option<DateTime<Utc>>,
    /// The start a node with no time of its own takes.
    fallback_start: DateTime<Utc>,
    now: DateTime<Utc>,
}

impl TreeContext {
    /// A node's state once a session that is not running has had its
    /// running and queued nodes finished.
    fn state(&self, state: AgentState) -> AgentState {
        match state {
            AgentState::Running | AgentState::Queued if !self.running => AgentState::Finished,
            other => other,
        }
    }

    /// Whether a node that ended at `ended_at` ended before the current turn.
    fn before_turn(&self, ended_at: Option<DateTime<Utc>>) -> bool {
        matches!((ended_at, self.turn_started_at), (Some(ended), Some(turn)) if ended < turn)
    }
}

/// The session's agent tree: its subagents, then its linked dispatch runs,
/// oldest first, then its background shells in launch order, running ones
/// before ended ones.
fn agent_tree(
    snapshot: &ActivitySnapshot,
    runs: &[DispatchRunSnapshot],
    tree: &TreeContext,
) -> Vec<AgentNode> {
    let subagents = snapshot
        .subagents
        .iter()
        .filter_map(|node| subagent_node(node, tree));
    let dispatch = runs.iter().map(run_node);
    let running = snapshot
        .background
        .iter()
        .map(|task| running_shell_node(task, tree));
    let ended = snapshot
        .ended_background
        .iter()
        .filter(|ended| !tree.before_turn(ended.ended_at))
        .map(|ended| ended_shell_node(ended, tree));
    subagents
        .chain(dispatch)
        .chain(running)
        .chain(ended)
        .collect()
}

/// One linked dispatch run as a node under its session. Its node is listed
/// whether or not the session has a reading, and a stopped session does not
/// finish it: the run outlives its session's process.
fn run_node(run: &DispatchRunSnapshot) -> AgentNode {
    let (state, task) = match run.status {
        DispatchRunStatus::Ended => (AgentState::Finished, "finished".to_owned()),
        DispatchRunStatus::Stopping => (AgentState::Running, "stopping".to_owned()),
        _ => (
            AgentState::Running,
            run.recent_actions
                .last()
                .map(String::as_str)
                .map_or_default(one_line),
        ),
    };
    AgentNode {
        key: format!("dispatch:{}", run.run_id),
        kind: AgentKind::Dispatch,
        name: run.title.clone(),
        task,
        activity: Vec::new(),
        state,
        started_at: run.started_at,
        stuck: None,
        model: None,
        effort: None,
        children: Vec::new(),
    }
}

/// A subagent and the ones it launched, or `None` for one that ended before
/// the current turn and keeps no listed child.
fn subagent_node(node: &SubagentNode, tree: &TreeContext) -> Option<AgentNode> {
    let children: Vec<AgentNode> = node
        .children
        .iter()
        .filter_map(|child| subagent_node(child, tree))
        .collect();
    let state = tree.state(node.state);
    let ended = !matches!(state, AgentState::Running | AgentState::Queued);
    if ended && children.is_empty() && tree.before_turn(node.finished_at) {
        return None;
    }
    Some(AgentNode {
        key: format!("subagent:{}", node.agent_id),
        kind: AgentKind::Subagent,
        name: subagent_name(node).to_owned(),
        model: node.model.clone(),
        effort: node.effort.clone(),
        // A node rule 1 finished never ended on its own: it has no result.
        task: if state == node.state {
            subagent_task(node, state, tree.now)
        } else {
            "finished".to_owned()
        },
        activity: Vec::new(),
        state,
        started_at: node
            .started_at
            .or(node.finished_at)
            .unwrap_or(tree.fallback_start),
        stuck: failures(node.failure_run),
        children,
    })
}

/// What a subagent runs now, or how it ended.
fn subagent_task(node: &SubagentNode, state: AgentState, now: DateTime<Utc>) -> String {
    let last_line = node
        .last_text
        .as_deref()
        .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
        .map(one_line);
    match state {
        AgentState::Running | AgentState::Queued => match &node.open_call {
            Some(call) => running_text(call, now),
            None => last_line.unwrap_or_default(),
        },
        AgentState::Finished => match last_line {
            Some(line) => format!("finished · {line}"),
            None => "finished".to_owned(),
        },
        AgentState::Failed => with_run_time(
            node.end_status.as_deref().unwrap_or("failed"),
            node.started_at,
            node.finished_at,
        ),
        AgentState::Unknown => String::new(),
    }
}

/// `word · <run time>`, or the word alone when either end is unknown.
fn with_run_time(
    word: &str,
    started: Option<DateTime<Utc>>,
    ended: Option<DateTime<Utc>>,
) -> String {
    match started.zip(ended) {
        Some((started, ended)) => format!("{word} · {}", now::age(started, ended)),
        None => word.to_owned(),
    }
}

fn shell_name(task: &BackgroundTask) -> String {
    format!("bg shell {}", task.id)
}

fn shell_start(task: &BackgroundTask, tree: &TreeContext) -> DateTime<Utc> {
    task.started.unwrap_or(tree.fallback_start)
}

/// A background shell still running, or finished with its stopped session.
fn running_shell_node(task: &BackgroundTask, tree: &TreeContext) -> AgentNode {
    let state = tree.state(AgentState::Running);
    let task_text = if state == AgentState::Running {
        task.command.as_deref().map_or_default(one_line)
    } else {
        "finished".to_owned()
    };
    AgentNode {
        key: format!("bg:{}", task.id),
        kind: AgentKind::Shell,
        name: shell_name(task),
        task: task_text,
        activity: Vec::new(),
        state,
        started_at: shell_start(task, tree),
        stuck: None,
        model: None,
        effort: None,
        children: Vec::new(),
    }
}

/// A background shell a task notification ended: its summary, else its
/// status word, with its run time.
fn ended_shell_node(ended: &EndedTask, tree: &TreeContext) -> AgentNode {
    let word = ended
        .summary
        .as_deref()
        .or(ended.status.as_deref())
        .map_or_else(|| "ended".to_owned(), one_line);
    AgentNode {
        key: format!("bg:{}", ended.task.id),
        kind: AgentKind::Shell,
        name: shell_name(&ended.task),
        task: with_run_time(&word, ended.task.started, ended.ended_at),
        activity: Vec::new(),
        state: tree.state(ended.state),
        started_at: shell_start(&ended.task, tree),
        stuck: None,
        model: None,
        effort: None,
        children: Vec::new(),
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    //! A scripted reader factory: each conversation id reads the snapshot the
    //! test last set for it, and every read is counted.

    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use agent_api::{ActivityReader, ActivitySnapshot};
    use chrono::{DateTime, Utc};

    use super::ReaderFactory;
    use crate::sync::lock;

    /// The snapshots a scripted reader returns, and its read and build counts.
    #[derive(Clone, Default)]
    pub(crate) struct Script {
        snapshots: Arc<Mutex<HashMap<String, ActivitySnapshot>>>,
        reads: Arc<AtomicUsize>,
        builds: Arc<AtomicUsize>,
    }

    impl Script {
        /// Make `conversation_id`'s reader return `snapshot` from now on.
        pub(crate) fn set(&self, conversation_id: &str, snapshot: ActivitySnapshot) {
            lock(&self.snapshots).insert(conversation_id.to_owned(), snapshot);
        }

        /// How many reads the readers made.
        pub(crate) fn reads(&self) -> usize {
            self.reads.load(Ordering::SeqCst)
        }

        /// How many readers were built.
        pub(crate) fn builds(&self) -> usize {
            self.builds.load(Ordering::SeqCst)
        }

        /// A factory building readers over this script.
        pub(crate) fn factory(&self) -> ReaderFactory {
            let script = self.clone();
            Arc::new(move |_, source| {
                script.builds.fetch_add(1, Ordering::SeqCst);
                Some(Box::new(ScriptedReader {
                    script: script.clone(),
                    conversation_id: source.conversation_id.clone(),
                }) as Box<dyn ActivityReader>)
            })
        }
    }

    struct ScriptedReader {
        script: Script,
        conversation_id: String,
    }

    impl ActivityReader for ScriptedReader {
        fn read(&mut self, _now: DateTime<Utc>) -> ActivitySnapshot {
            self.script.reads.fetch_add(1, Ordering::SeqCst);
            lock(&self.script.snapshots)
                .get(&self.conversation_id)
                .cloned()
                .unwrap_or_default()
        }
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests assert preconditions with expect")]
mod tests {
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    use std::sync::Arc;

    use agent_api::{
        ActivitySnapshot, BackgroundTask, ContextReading, EndedTask, OpenCall, SubagentNode,
    };
    use chrono::{DateTime, Duration, TimeZone as _, Utc};
    use protocol::{
        AgentKind, AgentState, DayTotals, DispatchRunSnapshot, DispatchRunStatus, SessionMetrics,
        SessionStatus, StuckReason,
    };

    use super::{
        Dashboard, Handles, Job, Listed, ReaderFactory, State, TreeContext, Watcher, agent_tree,
        apply_commits, apply_jobs, build_facts, empty_entry, ledger, listed_sessions, lock,
    };
    use crate::server::test_support::ScratchDir;

    #[test]
    fn the_dashboard_never_lists_a_pending_session() {
        let (hub, _dir) = crate::server::test_support::test_hub("dashboard-pending");
        hub.sessions
            .insert(crate::server::test_support::idle_record("s1"));
        let pending = hub
            .sessions
            .insert_pending(crate::server::test_support::idle_record("s2"));

        let ids: Vec<String> = listed_sessions(&hub.sessions, None)
            .into_iter()
            .map(|listed| listed.id)
            .collect();
        assert_eq!(ids, ["s1"], "a pending session is not on the Dashboard");

        pending.publish();
        let ids: Vec<String> = listed_sessions(&hub.sessions, None)
            .into_iter()
            .map(|listed| listed.id)
            .collect();
        assert_eq!(ids, ["s1", "s2"], "it is once clients hear of it");
    }

    fn at(minute: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 28, 12, 0, 0)
            .single()
            .expect("a valid time")
            + Duration::minutes(minute)
    }

    /// A gate run in the session's worktree, held for the two minutes
    /// `tracks::test_run` gives it, started `minutes` before `now`.
    fn gate_run(now: DateTime<Utc>, minutes_ago: i64) -> protocol::GateHistoryRun {
        crate::dashboard::tracks::test_run(
            protocol::GateRunState::Ok,
            Some("C:/work/s1"),
            Some(now - Duration::minutes(minutes_ago)),
        )
    }

    /// The one listed session's hold owner: `s1`'s track, its worktree at the
    /// folder its gate runs name.
    fn hold_owner() -> crate::dashboard::tracks::HoldOwner {
        crate::dashboard::tracks::HoldOwner {
            key: crate::activity_log::session_key("s1"),
            repo: "repo".to_owned(),
            folders: vec![std::path::PathBuf::from("C:/work/s1")],
        }
    }

    #[test]
    fn a_failed_read_keeps_the_cached_holds() {
        let now = at(0);
        let runs = std::sync::Mutex::new(Vec::new());
        let owners = [hold_owner()];
        let good_run = gate_run(now, 10);
        let good: crate::gate_state::RunsSinceSource =
            std::sync::Arc::new(move |_| Some(vec![good_run.clone()]));
        super::tracks_with_holds(Vec::new(), &owners, &runs, Some(good), now);

        let failed: crate::gate_state::RunsSinceSource = std::sync::Arc::new(|_| None);
        let segments = super::tracks_with_holds(Vec::new(), &owners, &runs, Some(failed), now);

        let holds: Vec<_> = segments
            .iter()
            .filter(|segment| segment.kind == protocol::SegmentKind::Hold)
            .collect();
        assert_eq!(holds.len(), 1, "the cached hold outlives a failed read");
        assert_eq!(holds[0].key, crate::activity_log::session_key("s1"));
    }

    #[test]
    fn a_run_the_next_read_leaves_out_draws_no_hold() {
        let now = at(0);
        let runs = std::sync::Mutex::new(Vec::new());
        let owners = [hold_owner()];
        let running = crate::dashboard::tracks::test_run(
            protocol::GateRunState::Running,
            Some("C:/work/s1"),
            Some(now - Duration::minutes(10)),
        );
        let first: crate::gate_state::RunsSinceSource =
            std::sync::Arc::new(move |_| Some(vec![running.clone()]));
        let drawn = super::tracks_with_holds(Vec::new(), &owners, &runs, Some(first), now);
        assert!(
            drawn
                .iter()
                .any(|segment| segment.kind == protocol::SegmentKind::Hold),
            "the running run draws a hold in the first read"
        );

        let second: crate::gate_state::RunsSinceSource = std::sync::Arc::new(|_| Some(Vec::new()));
        let segments = super::tracks_with_holds(Vec::new(), &owners, &runs, Some(second), now);

        assert!(
            !segments
                .iter()
                .any(|segment| segment.kind == protocol::SegmentKind::Hold),
            "the next read replaces the runs, so the run left out draws nothing"
        );
    }

    fn node(id: &str, state: AgentState) -> SubagentNode {
        SubagentNode {
            agent_id: id.to_owned(),
            parent_agent_id: None,
            agent_type: Some("Explore".to_owned()),
            description: Some(format!("look at {id}")),
            model: None,
            effort: None,
            started_at: Some(at(1)),
            finished_at: (state != AgentState::Running).then(|| at(4)),
            state,
            end_status: None,
            open_call: None,
            last_text: None,
            failure_run: 0,
            activity: [0; agent_api::MINUTE_COLUMNS],
            children: Vec::new(),
        }
    }

    fn tree(running: bool, turn_started_at: Option<DateTime<Utc>>) -> TreeContext {
        TreeContext {
            running,
            turn_started_at,
            fallback_start: at(0),
            now: at(10),
        }
    }

    fn listed(status: SessionStatus) -> Listed {
        Listed {
            id: "s1".to_owned(),
            agent: agent_registry::default_agent(),
            status,
            status_since: Some(at(0)),
            background: false,
            started_at: at(0),
            key: None,
            extra_env: Vec::new(),
            repo: "repo".to_owned(),
            label: "s1".to_owned(),
            branch: "main".to_owned(),
            folders: Vec::new(),
            resumed: false,
            runs: Vec::new(),
        }
    }

    /// A linked dispatch run `run_id` titled `title`, in `status`.
    fn dispatch_run(run_id: &str, title: &str, status: DispatchRunStatus) -> DispatchRunSnapshot {
        DispatchRunSnapshot {
            run_id: run_id.to_owned(),
            title: title.to_owned(),
            backend: "native".to_owned(),
            tier: None,
            worktree: "X:/dev/repo".to_owned(),
            main_checkout: None,
            run_dir: "X:/dev/repo/.tmp/dispatch/r1".to_owned(),
            started_at: at(2),
            status,
            metrics: SessionMetrics::default(),
            recent_actions: Vec::new(),
            agent_session_id: None,
            session_id: Some("conv1".to_owned()),
            resumed_from: None,
            auto_resume: false,
            subagents: Vec::new(),
        }
    }

    /// The pass's job for `session`, reading `snapshot` or nothing at all.
    fn job(session: &Listed, snapshot: Option<ActivitySnapshot>) -> Job {
        Job {
            id: session.id.clone(),
            agent: session.agent.clone(),
            key: None,
            extra_env: Vec::new(),
            reader: None,
            snapshot,
        }
    }

    #[test]
    fn a_session_with_no_reading_yet_is_not_noted() {
        let scratch = ScratchDir::new("dash-no-reading");
        let mut state = State {
            watchers: HashMap::new(),
            entries: BTreeMap::new(),
            ledger: ledger::Ledger::open(scratch.path().join("day-ledger.json"), at(0)),
            live_issues: BTreeSet::new(),
            ended_issues: BTreeSet::new(),
            commits: HashMap::new(),
        };
        let mut session = listed(SessionStatus::Idle);
        session.started_at = at(0) - Duration::days(3);
        let today = ledger::local_date(at(0));

        apply_jobs(
            &mut state,
            std::slice::from_ref(&session),
            &[],
            vec![job(&session, None)],
            at(0),
        );
        assert_eq!(
            state.ledger.totals(today),
            DayTotals::default(),
            "a pass whose transcript is unread notes nothing"
        );

        let reading = ActivitySnapshot {
            tokens_in: 2_000_000,
            ..ActivitySnapshot::default()
        };
        apply_jobs(
            &mut state,
            std::slice::from_ref(&session),
            &[],
            vec![job(&session, Some(reading))],
            at(0),
        );
        assert_eq!(
            state.ledger.totals(today).tokens,
            0,
            "its base is the first figures the daemon saw"
        );
    }

    /// The commit summary a folder read returns: `sha` at `moment`, subject
    /// `subject`.
    fn summary(
        sha: &str,
        moment: DateTime<Utc>,
        subject: &str,
    ) -> crate::git_inspect::CommitSummary {
        crate::git_inspect::CommitSummary {
            sha: sha.to_owned(),
            at: moment,
            subject: subject.to_owned(),
        }
    }

    #[test]
    fn no_team_keys_stamps_no_commit_read() {
        let scratch = ScratchDir::new("dash-commit-no-keys");
        let mut state = State {
            watchers: HashMap::new(),
            entries: BTreeMap::new(),
            ledger: ledger::Ledger::open(scratch.path().join("day-ledger.json"), at(0)),
            live_issues: BTreeSet::new(),
            ended_issues: BTreeSet::new(),
            commits: HashMap::new(),
        };
        let mut session = listed(SessionStatus::Stopped);
        let folder = scratch.path().join("repo");
        session.folders = vec![folder.clone()];
        session.status_since = Some(at(2));
        state.entries.insert("s1".to_owned(), empty_entry("s1"));
        let reads = vec![(folder, Ok(vec![summary("sha1", at(1), "RT-77 work")]))];

        apply_commits(
            &mut state,
            std::slice::from_ref(&session),
            &[],
            reads,
            at(2),
        );

        let entry = state.entries.get("s1").expect("the session's entry");
        assert!(entry.commit_issues.is_empty(), "no team keys name no issue");
        assert!(
            !entry.commit_issues_final,
            "a pass without team keys stamps nothing"
        );
        assert!(
            state.commits.contains_key(&session.folders[0]),
            "the day's read is kept"
        );

        let keys = vec!["RT".to_owned()];
        apply_commits(
            &mut state,
            std::slice::from_ref(&session),
            &keys,
            Vec::new(),
            at(3),
        );

        let entry = state.entries.get("s1").expect("the session's entry");
        assert_eq!(
            entry.commit_issues,
            ["RT-77"],
            "the kept read names its issue once the keys arrive"
        );
        assert!(
            entry.commit_issues_final,
            "a read at or after the end makes the stopped session's issues final"
        );
    }

    #[tokio::test]
    async fn a_read_finishing_after_the_last_watcher_left_fills_nothing() {
        let (hub, _scratch) = crate::server::test_support::test_hub("dash-watcher-gone");
        let dir = crate::git_inspect::test_support::init_repo("dash-watcher-gone").await;
        let repo = dir.path().to_path_buf();
        crate::git_inspect::test_support::commit_file(&repo, "a.txt", b"one\n").await;
        let mut record = crate::server::test_support::idle_record("s1");
        record.conversation_id = Some("conv1".to_owned());
        record.members = vec![protocol::SessionMember {
            repo_id: "r1".to_owned(),
            repo_name: "repo".to_owned(),
            branch: "main".to_owned(),
            worktree_path: repo.to_string_lossy().into_owned(),
            start_sha: None,
        }];
        hub.sessions.insert(record);
        hub.sessions.update("s1", |record| {
            record.started_at = Utc::now() - Duration::hours(1);
        });

        let started = Arc::new(std::sync::Barrier::new(2));
        let release = Arc::new(std::sync::Barrier::new(2));
        let factory: ReaderFactory = {
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            Arc::new(move |_agent, _source| {
                started.wait();
                release.wait();
                None
            })
        };
        let dashboard = Dashboard::with_reader_factory(
            Arc::clone(&hub.sessions),
            hub.dirs.activity_dir(),
            crate::paths::day_ledger_file(&hub.dirs),
            factory,
            Handles {
                runs: None,
                linear: Arc::clone(&hub.linear),
            },
        );
        let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
        {
            let mut state = lock(&dashboard.inner.state);
            state.watchers.insert(
                1,
                Watcher {
                    out_tx,
                    sent: HashMap::new(),
                    totals_sent: DayTotals::default(),
                    tracks_sent: None,
                    tracks_window_start: None,
                    synced_sent: None,
                    greeted: false,
                },
            );
        }
        let pass = tokio::spawn({
            let dashboard = dashboard.clone();
            async move { dashboard.read_pass(Utc::now()).await }
        });

        // The barriers are waited on a blocking thread of their own: waiting
        // on the test's runtime thread would stall the pass that must reach
        // the reader factory.
        let arrived = {
            let started = Arc::clone(&started);
            tokio::task::spawn_blocking(move || started.wait())
        };
        arrived.await.expect("the read starts");
        dashboard.unwatch(1);
        let released = {
            let release = Arc::clone(&release);
            tokio::task::spawn_blocking(move || release.wait())
        };
        released.await.expect("the read is released");
        pass.await.expect("the pass finishes");

        let state = lock(&dashboard.inner.state);
        assert_eq!(
            state.entries.len(),
            0,
            "a pass that read while the last watcher left fills no entry"
        );
        assert!(
            state.commits.is_empty(),
            "nor keeps the folder read the watchers' leaving emptied the cache of"
        );
    }

    #[test]
    fn a_subagent_maps_to_a_keyed_agent_node_with_its_children() {
        let mut launcher = node("a1", AgentState::Running);
        launcher.open_call = Some(OpenCall {
            id: "c1".to_owned(),
            name: "Bash".to_owned(),
            command: Some("cargo   build".to_owned()),
            started: at(8),
        });
        launcher.children = vec![node("a2", AgentState::Finished)];
        launcher.children[0].last_text = Some("\n2 findings, both fixed\nmore".to_owned());
        let snapshot = ActivitySnapshot {
            subagents: vec![launcher],
            ..ActivitySnapshot::default()
        };
        let nodes = agent_tree(&snapshot, &[], &tree(true, None));
        assert_eq!(nodes.len(), 1);
        let top = &nodes[0];
        assert_eq!(top.key, "subagent:a1");
        assert_eq!(top.kind, AgentKind::Subagent);
        assert_eq!(top.name, "look at a1");
        assert_eq!(top.task, "Running Bash · 2m: cargo build");
        assert_eq!(top.state, AgentState::Running);
        assert_eq!(top.started_at, at(1));
        assert_eq!(top.activity, Vec::<u16>::new());
        assert_eq!(top.children.len(), 1);
        assert_eq!(top.children[0].key, "subagent:a2");
        assert_eq!(top.children[0].task, "finished · 2 findings, both fixed");
    }

    #[test]
    fn a_subagent_node_carries_its_model_and_effort() {
        let mut launcher = node("a1", AgentState::Running);
        launcher.model = Some("Opus 5.5".to_owned());
        launcher.effort = Some("high".to_owned());
        let snapshot = ActivitySnapshot {
            subagents: vec![launcher],
            ..ActivitySnapshot::default()
        };
        let nodes = agent_tree(&snapshot, &[], &tree(true, None));
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].model.as_deref(), Some("Opus 5.5"));
        assert_eq!(nodes[0].effort.as_deref(), Some("high"));

        let unknown = ActivitySnapshot {
            subagents: vec![node("a2", AgentState::Running)],
            ..ActivitySnapshot::default()
        };
        let nodes = agent_tree(&unknown, &[], &tree(true, None));
        assert_eq!(nodes[0].model, None, "a subagent with none sends none");
        assert_eq!(nodes[0].effort, None);
    }

    #[test]
    fn a_killed_subagent_reads_its_end_status_as_the_task() {
        let mut killed = node("a1", AgentState::Failed);
        killed.end_status = Some("killed".to_owned());
        killed.finished_at = Some(at(13));
        let snapshot = ActivitySnapshot {
            subagents: vec![killed],
            ..ActivitySnapshot::default()
        };
        let nodes = agent_tree(&snapshot, &[], &tree(true, None));
        assert_eq!(nodes[0].task, "killed · 12m");
        assert_eq!(nodes[0].state, AgentState::Failed);
    }

    #[test]
    fn three_failed_results_in_a_row_mark_a_node_stuck() {
        let mut two = node("a1", AgentState::Running);
        two.failure_run = 2;
        let mut three = node("a2", AgentState::Running);
        three.failure_run = 3;
        let snapshot = ActivitySnapshot {
            subagents: vec![two, three],
            ..ActivitySnapshot::default()
        };
        let nodes = agent_tree(&snapshot, &[], &tree(true, None));
        assert_eq!(nodes[0].stuck, None);
        assert_eq!(nodes[1].stuck, Some(StuckReason::ToolFailures { count: 3 }));
    }

    #[test]
    fn context_over_80_percent_is_context_high_and_three_failures_tool_failures() {
        let reading = |percent| ContextReading {
            model: "m".to_owned(),
            tokens: 1,
            percent: Some(percent),
        };
        let mut snapshot = ActivitySnapshot {
            context: Some(reading(80)),
            failure_run: 2,
            ..ActivitySnapshot::default()
        };
        let facts = |snapshot: &ActivitySnapshot| {
            build_facts(
                &listed(SessionStatus::Working),
                Some(snapshot),
                None,
                &[],
                at(10),
            )
            .stuck
        };
        assert_eq!(facts(&snapshot), Vec::<StuckReason>::new());
        snapshot.context = Some(reading(81));
        snapshot.failure_run = 4;
        assert_eq!(
            facts(&snapshot),
            vec![
                StuckReason::ToolFailures { count: 4 },
                StuckReason::ContextHigh
            ]
        );
    }

    #[test]
    fn a_context_with_no_known_window_gives_its_tokens_and_no_percent() {
        let snapshot = ActivitySnapshot {
            context: Some(ContextReading {
                model: "m".to_owned(),
                tokens: 52_300,
                percent: None,
            }),
            ..ActivitySnapshot::default()
        };
        let facts = build_facts(
            &listed(SessionStatus::Working),
            Some(&snapshot),
            None,
            &[],
            at(10),
        );
        assert_eq!(facts.context_percent, None);
        assert_eq!(facts.context_tokens, Some(52_300));
        assert_eq!(facts.stuck, Vec::<StuckReason>::new());
    }

    #[test]
    fn rule_1_finishes_running_nodes_of_a_stopped_session() {
        let mut launcher = node("a1", AgentState::Running);
        launcher.last_text = Some("reading the tests".to_owned());
        launcher.children = vec![node("a2", AgentState::Running)];
        launcher.children[0].last_text = Some("half way".to_owned());
        let mut failed = node("a3", AgentState::Failed);
        failed.end_status = Some("killed".to_owned());
        let snapshot = ActivitySnapshot {
            subagents: vec![launcher, failed],
            background: vec![BackgroundTask {
                id: "b1".to_owned(),
                tool_use_id: None,
                started: Some(at(2)),
                command: Some("npm run dev".to_owned()),
            }],
            ..ActivitySnapshot::default()
        };
        for status in [SessionStatus::Stopped, SessionStatus::Error] {
            let facts = build_facts(&listed(status), Some(&snapshot), None, &[], at(10));
            let states: Vec<AgentState> = facts.agents.iter().map(|node| node.state).collect();
            assert_eq!(
                states,
                vec![
                    AgentState::Finished,
                    AgentState::Failed,
                    AgentState::Finished
                ],
                "{status:?}"
            );
            assert_eq!(facts.agents[0].children[0].state, AgentState::Finished);
            assert_eq!(facts.agents[0].task, "finished");
            assert_eq!(facts.agents[0].children[0].task, "finished");
            assert_eq!(facts.agents[2].task, "finished");
        }
        let running = build_facts(
            &listed(SessionStatus::Idle),
            Some(&snapshot),
            None,
            &[],
            at(10),
        );
        assert_eq!(running.agents[0].state, AgentState::Running);
        assert_eq!(running.agents[2].state, AgentState::Running);
    }

    #[test]
    fn a_linked_run_nests_after_the_subagents_and_before_the_shells() {
        let mut run = dispatch_run("r1", "Fix the parser", DispatchRunStatus::Working);
        run.recent_actions = vec!["tool: Read".to_owned(), "tool: Bash".to_owned()];
        let mut session = listed(SessionStatus::Working);
        session.runs = vec![run.clone()];
        let snapshot = ActivitySnapshot {
            subagents: vec![node("a1", AgentState::Running)],
            background: vec![BackgroundTask {
                id: "b1".to_owned(),
                tool_use_id: None,
                started: Some(at(2)),
                command: Some("npm run dev".to_owned()),
            }],
            ..ActivitySnapshot::default()
        };

        let facts = build_facts(&session, Some(&snapshot), None, &[], at(10));

        let kinds: Vec<AgentKind> = facts.agents.iter().map(|node| node.kind).collect();
        assert_eq!(
            kinds,
            vec![AgentKind::Subagent, AgentKind::Dispatch, AgentKind::Shell]
        );
        let dispatch = &facts.agents[1];
        assert_eq!(dispatch.key, "dispatch:r1");
        assert_eq!(dispatch.name, "Fix the parser");
        assert_eq!(dispatch.task, "tool: Bash");
        assert_eq!(dispatch.state, AgentState::Running);
        assert_eq!(dispatch.started_at, run.started_at);
    }

    #[test]
    fn a_run_node_is_listed_with_no_reading() {
        let mut session = listed(SessionStatus::Working);
        session.runs = vec![dispatch_run(
            "r1",
            "Fix the parser",
            DispatchRunStatus::Working,
        )];

        let facts = build_facts(&session, None, None, &[], at(10));

        assert_eq!(facts.agents.len(), 1, "{:?}", facts.agents);
        assert_eq!(facts.agents[0].key, "dispatch:r1");
        assert_eq!(facts.agents[0].kind, AgentKind::Dispatch);
    }

    #[test]
    fn a_stopped_sessions_run_keeps_running() {
        let mut session = listed(SessionStatus::Stopped);
        session.runs = vec![dispatch_run(
            "r1",
            "Fix the parser",
            DispatchRunStatus::Working,
        )];
        let snapshot = ActivitySnapshot {
            subagents: vec![node("a1", AgentState::Running)],
            ..ActivitySnapshot::default()
        };

        let facts = build_facts(&session, Some(&snapshot), None, &[], at(10));

        assert_eq!(facts.agents[0].state, AgentState::Finished, "rule 1");
        assert_eq!(facts.agents[1].kind, AgentKind::Dispatch);
        assert_eq!(facts.agents[1].state, AgentState::Running);
    }

    #[test]
    fn a_run_nodes_task_follows_its_status() {
        let mut stopping = listed(SessionStatus::Working);
        stopping.runs = vec![dispatch_run(
            "r1",
            "Fix the parser",
            DispatchRunStatus::Stopping,
        )];
        let facts = build_facts(&stopping, None, None, &[], at(10));
        assert_eq!(facts.agents[0].task, "stopping");
        assert_eq!(facts.agents[0].state, AgentState::Running);

        let mut ended = listed(SessionStatus::Working);
        ended.runs = vec![dispatch_run(
            "r2",
            "Fix the parser",
            DispatchRunStatus::Ended,
        )];
        let ended_facts = build_facts(&ended, None, None, &[], at(10));
        assert_eq!(ended_facts.agents[0].task, "finished");
        assert_eq!(ended_facts.agents[0].state, AgentState::Finished);
    }

    #[test]
    fn finished_nodes_from_before_the_turn_are_dropped() {
        let mut old = node("old", AgentState::Finished);
        old.finished_at = Some(at(2));
        let mut old_launcher = node("launcher", AgentState::Finished);
        old_launcher.finished_at = Some(at(2));
        old_launcher.children = vec![node("child", AgentState::Running)];
        let mut recent = node("recent", AgentState::Finished);
        recent.finished_at = Some(at(6));
        let task = BackgroundTask {
            id: "b1".to_owned(),
            tool_use_id: None,
            started: Some(at(1)),
            command: None,
        };
        let snapshot = ActivitySnapshot {
            subagents: vec![old, old_launcher, recent],
            ended_background: vec![EndedTask {
                task,
                state: AgentState::Finished,
                status: Some("completed".to_owned()),
                summary: None,
                ended_at: Some(at(3)),
            }],
            ..ActivitySnapshot::default()
        };
        let keys: Vec<String> = agent_tree(&snapshot, &[], &tree(true, Some(at(5))))
            .into_iter()
            .map(|node| node.key)
            .collect();
        assert_eq!(keys, vec!["subagent:launcher", "subagent:recent"]);
        let every = agent_tree(&snapshot, &[], &tree(true, None));
        assert_eq!(every.len(), 4);
        assert_eq!(every[3].task, "completed · 2m");
    }
}
