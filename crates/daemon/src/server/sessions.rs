//! Live sessions: listing, duplicating, renaming and restyling them, their input and scrollback, the per-connection session event stream, and stopping, parking and discarding them.
use super::connection::{ConnCtx, PtyLane};
use super::git::{blocked_discard_message, probe_locking_processes, retry_worktree_cleanup};
use super::recovery::{
    first_existing_conversation, mark_history_recovered, record_end, resume_abandoned_for,
};
use super::spawn::{
    SpawnExtras, VersionInput, agent_program, fresh_agent_version, is_repo_folder,
    remove_hook_settings, send_spawn_failure, spawn_session_with_extras,
};
use super::tabs::close_session_panes;
use super::{Hub, StateEvent};
use crate::branch_fate::{FateInput, SessionBase};
use crate::conversations::pre_create::{self, PreCreateSpec};
use crate::paths::Dirs;
use crate::registry::{set_repo_appearance, set_workspace_appearance};
use crate::session::{
    ScrollbackSnapshot, SessionEvent, SessionRegistry, UpdateOrigin, build_replay_snapshot,
    push_recent_action,
};
use crate::{branch_fate, branch_names, orphan};
use agent_api::{AgentPlugin, ResolvedRows};
use anyhow::{Context as _, anyhow};
use base64::Engine as _;
use protocol::{
    AppearanceOverrides, BranchCleanup, ClientMessage, DaemonMessage, MemberBranchFate, SessionEnd,
    SessionMember, SpawnRequest, SpawnTarget,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};
use tracing::{debug, info, warn};

/// Handle the session messages `dispatch` routes here.
#[expect(
    clippy::too_many_lines,
    reason = "one arm per routed message, moved verbatim from dispatch"
)]
pub(super) async fn handle(hub: &Hub, msg: ClientMessage, ctx: &ConnCtx<'_>) -> anyhow::Result<()> {
    let ConnCtx {
        out_tx,
        pty_lane,
        connection,
        ..
    } = *ctx;
    match msg {
        ClientMessage::ListSessions => {
            let _ = out_tx.send(DaemonMessage::Sessions {
                sessions: hub.sessions.listed_snapshots(),
            });
        }
        ClientMessage::DuplicateSession {
            session_id,
            request_id,
            carry_busy_excluded,
            same_checkout,
        } => {
            let ask = DuplicateAsk {
                session_id: &session_id,
                request_id,
                carry_busy_excluded,
                same_checkout,
            };
            duplicate_session(hub, ask, connection, out_tx).await;
        }
        ClientMessage::ResumeSession {
            session_id,
            request_id,
        } => {
            resume_session(hub, &session_id, request_id, connection, out_tx).await;
        }
        ClientMessage::GetSpawnConfig { session_id } => {
            let config = hub
                .sessions
                .get(&session_id)
                .and_then(|rec| crate::sync::lock(&rec).spawn_config.clone());
            let _ = out_tx.send(DaemonMessage::SpawnConfigReply { session_id, config });
        }
        ClientMessage::RenameSession { session_id, label } => {
            // Empty / whitespace-only labels clear the user override and
            // restore the daemon-generated default. The user sees their
            // typed value drop straight to None — no surprise reuse of an
            // accidental space-padded name.
            let normalized = label.and_then(|raw| {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            });
            // The registry update mirrors the new labels into the sidecar.
            hub.sessions.update(&session_id, |guard| {
                guard.user_label.clone_from(&normalized);
                guard.label = normalized
                    .clone()
                    .unwrap_or_else(|| guard.default_label.clone());
            });
        }
        ClientMessage::SetSessionBusyExcluded {
            session_id,
            excluded,
        } => {
            // The registry update mirrors the flag into the sidecar and
            // broadcasts the session; an unknown session is ignored, as a
            // rename of one is.
            hub.sessions.update(&session_id, |guard| {
                guard.busy_excluded = excluded;
            });
        }
        ClientMessage::SetRepoAppearance {
            repo_id,
            appearance,
        } => {
            let appearance = appearance.normalized()?;
            set_repo_appearance(&hub.state, &repo_id, appearance)?;
            let repos = hub.state.with_persisted(|s| s.repos.clone());
            let _ = hub.state_events.send(StateEvent::Repos(repos));
        }
        ClientMessage::SetWorkspaceAppearance {
            workspace_id,
            appearance,
        } => {
            let appearance = appearance.normalized()?;
            set_workspace_appearance(&hub.state, &workspace_id, appearance)?;
            let workspaces = hub.state.with_persisted(|s| s.workspaces.clone());
            let _ = hub.state_events.send(StateEvent::Workspaces(workspaces));
        }
        ClientMessage::SetSessionAppearance {
            session_id,
            appearance,
            request_id,
        } => {
            let change = AppearanceChangeRequest {
                session_id: &session_id,
                appearance: &appearance,
                request_id,
                connection,
            };
            set_session_appearance(&hub.sessions, change, out_tx);
        }
        ClientMessage::Detach { session_id } => {
            let mut forwarders = pty_lane.forwarders.lock().await;
            if let Some(handle) = forwarders.remove(&session_id) {
                handle.abort();
                // As in `reply_then_forward`: a forwarder mid-resync must not
                // queue its `Scrollback` after the detach, where a remount's
                // `LoadScrollback` reply could come before it. Only the
                // multi-threaded runtime can show the difference: on the
                // current-thread runtime the tests run on, `abort` already
                // stops an idle forwarder before it runs again.
                let _ = handle.await;
            }
        }
        ClientMessage::SendInput {
            session_id,
            data_b64,
            automatic,
        } => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data_b64.as_bytes())
                .context("decoding input b64")?;
            if let Some(rec) = hub.sessions.get(&session_id) {
                let (pty, notifier) = {
                    let guard = crate::sync::lock(&rec);
                    (guard.pty.clone(), guard.input_notifier.clone())
                };
                if let Some(pty) = pty {
                    if let Some(tx) = notifier {
                        let _ = tx.send(bytes.len());
                    }
                    // A run of keys under way learns the owner typed under
                    // it; the owner never waits for the typing lane.
                    if !automatic {
                        pty.typing().owner_typed();
                    }
                    pty.write_input(bytes);
                }
            }
        }
        ClientMessage::Resize {
            session_id,
            cols,
            rows,
            claim,
        } => {
            if let Some(rec) = hub.sessions.get(&session_id) {
                // The gate, the applied size and both resizes happen under one
                // record lock, so two clients' resizes never interleave. The PTY
                // resize is a channel send, and the screen lock is a leaf
                // that is never held while waiting on the record.
                let mut guard = crate::sync::lock(&rec);
                // The client that sized the session may resize it unclaimed:
                // a relaunch keeps its id and attaches without a claim.
                let from_size_client = guard.size_client.as_deref() == Some(ctx.client_id);
                if claim || guard.applied_size.is_none() || from_size_client {
                    if guard.applied_size == Some((cols, rows)) {
                        // ConPTY answers every resize, an unchanged one
                        // included, with a full repaint of the screen.
                        tracing::debug!(
                            session_id = %session_id,
                            cols,
                            rows,
                            "resize skipped: the session is already at this size"
                        );
                        guard.size_client = Some(ctx.client_id.to_owned());
                    } else {
                        if let Some(pty) = &guard.pty {
                            pty.resize(cols, rows);
                        }
                        if let Some(screen) = &guard.screen {
                            crate::sync::lock(screen).resize(cols, rows);
                        }
                        // Only a size the PTY was sent is remembered: a record
                        // without one yet must still forward a later claim to
                        // the PTY once the spawn attaches it.
                        if guard.pty.is_some() {
                            guard.applied_size = Some((cols, rows));
                            guard.size_client = Some(ctx.client_id.to_owned());
                        }
                    }
                } else {
                    tracing::debug!(
                        session_id = %session_id,
                        cols,
                        rows,
                        "resize ignored: unclaimed and the session is already sized by another client"
                    );
                }
            }
        }
        ClientMessage::StopSession {
            session_id,
            cleanup: _,
        } => {
            stop_session(hub, &session_id).await?;
        }
        ClientMessage::ParkSession { session_id } => {
            park_session(hub, &session_id).await;
        }
        ClientMessage::DiscardSession {
            session_id,
            cleanup,
        } => {
            discard_session(hub, &session_id, &cleanup, out_tx).await;
        }
        ClientMessage::PreviewDiscard { session_id } => {
            preview_discard(hub, &session_id, out_tx).await;
        }
        ClientMessage::RetryWorktreeCleanup {
            session_id,
            kill_pids,
            targets,
        } => {
            retry_worktree_cleanup(hub, &session_id, &kill_pids, &targets, out_tx).await;
        }
        ClientMessage::LoadScrollback {
            session_id,
            request_id,
        } => {
            load_scrollback_and_attach_forwarder(hub, &session_id, request_id, out_tx, pty_lane)
                .await;
        }
        _ => warn!("sessions::handle: dispatch routed a message this module does not handle"),
    }
    Ok(())
}

/// How long stopping the background copies of the sessions one call ends may
/// take, their version probes included, for all of them together.
const BACKGROUND_STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// How often a copy's task tree is walked again while its stop runs: a task
/// that leaves the copy's session is found only by a walk while its parent
/// still lives.
#[cfg(unix)]
const WALK_PERIOD: Duration = Duration::from_millis(100);

/// A longer stop limit than [`BACKGROUND_STOP_TIMEOUT`] a test set, in
/// milliseconds; zero when none was set.
#[cfg(test)]
static RAISED_STOP_TIMEOUT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The limit on stopping the background copies of the sessions one call
/// ends: [`BACKGROUND_STOP_TIMEOUT`], or in tests a longer one a test set.
fn background_stop_timeout() -> Duration {
    #[cfg(test)]
    {
        let raised = RAISED_STOP_TIMEOUT_MS.load(std::sync::atomic::Ordering::SeqCst);
        if raised > 0 {
            return Duration::from_millis(raised).max(BACKGROUND_STOP_TIMEOUT);
        }
    }
    BACKGROUND_STOP_TIMEOUT
}

/// Raises the background stop limit to `limit` for the rest of this test
/// process, so a loaded machine cannot outrun a stop that answers.
#[cfg(test)]
fn raise_stop_timeout(limit: Duration) {
    let millis = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
    RAISED_STOP_TIMEOUT_MS.fetch_max(millis, std::sync::atomic::Ordering::SeqCst);
}

/// The background copy stops running now, by session. A Discard, a Resume
/// and the daemon's exit wait for a session's before they act, each wait no
/// longer than the stop's own limit; a stop leaves when it ends.
#[derive(Clone, Default)]
pub(crate) struct CopyStops(Arc<std::sync::Mutex<RunningStops>>);

/// The stops [`CopyStops`] holds, and the serial the next one gets.
#[derive(Default)]
struct RunningStops {
    next: u64,
    by_session: std::collections::HashMap<String, Vec<RunningStop>>,
}

/// One running stop: its serial, the channel its end closes, and its limit.
struct RunningStop {
    serial: u64,
    done: tokio::sync::watch::Sender<()>,
    deadline: tokio::time::Instant,
}

/// A running stop's place in [`CopyStops`]; dropping it ends the stop there
/// and releases every waiter.
struct StopGuard {
    stops: CopyStops,
    session_id: String,
    serial: u64,
}

impl Drop for StopGuard {
    fn drop(&mut self) {
        let mut running = self.stops.lock();
        if let Some(stops) = running.by_session.get_mut(&self.session_id) {
            stops.retain(|stop| stop.serial != self.serial);
            if stops.is_empty() {
                running.by_session.remove(&self.session_id);
            }
        }
    }
}

impl CopyStops {
    fn lock(&self) -> std::sync::MutexGuard<'_, RunningStops> {
        crate::sync::lock(&self.0)
    }

    /// Note a stop of `session_id`'s copies, running until `deadline`.
    fn start(&self, session_id: &str, deadline: tokio::time::Instant) -> StopGuard {
        let mut running = self.lock();
        let serial = running.next;
        running.next += 1;
        let (done, _) = tokio::sync::watch::channel(());
        running
            .by_session
            .entry(session_id.to_owned())
            .or_default()
            .push(RunningStop {
                serial,
                done,
                deadline,
            });
        StopGuard {
            stops: self.clone(),
            session_id: session_id.to_owned(),
            serial,
        }
    }

    /// The ends of the stops running now, of `session_id` or of every
    /// session, each with its limit.
    fn ends(
        &self,
        session_id: Option<&str>,
    ) -> Vec<(tokio::sync::watch::Receiver<()>, tokio::time::Instant)> {
        let running = self.lock();
        running
            .by_session
            .iter()
            .filter(|(id, _)| session_id.is_none_or(|wanted| wanted == id.as_str()))
            .flat_map(|(_, stops)| stops.iter())
            .map(|stop| (stop.done.subscribe(), stop.deadline))
            .collect()
    }

    /// Wait for every stop in `ends` to end, or its limit or `deadline`,
    /// whichever comes first.
    async fn wait_for(
        ends: Vec<(tokio::sync::watch::Receiver<()>, tokio::time::Instant)>,
        deadline: Option<tokio::time::Instant>,
    ) {
        let waits = ends.into_iter().map(|(mut end, limit)| async move {
            let until = deadline.map_or(limit, |deadline| deadline.min(limit));
            // The channel closes when the stop ends; nothing is ever sent.
            let _ = tokio::time::timeout_at(until, end.changed()).await;
        });
        futures::future::join_all(waits).await;
    }

    /// Wait for `session_id`'s running stops, if any.
    pub(crate) async fn wait(&self, session_id: &str) {
        Self::wait_for(self.ends(Some(session_id)), None).await;
    }

    /// Wait for every running stop, none past `deadline`.
    async fn wait_all(&self, deadline: tokio::time::Instant) {
        Self::wait_for(self.ends(None), Some(deadline)).await;
    }

    /// Wait for every running stop, for at most [`background_stop_timeout`].
    pub(crate) async fn wait_running(&self) {
        self.wait_all(tokio::time::Instant::now() + background_stop_timeout())
            .await;
    }

    /// Whether something waits on one of `session_id`'s running stops.
    #[cfg(all(test, windows))]
    fn waiting(&self, session_id: &str) -> bool {
        self.lock()
            .by_session
            .get(session_id)
            .is_some_and(|stops| stops.iter().any(|stop| stop.done.receiver_count() > 0))
    }
}

/// Stop every active session (kill PTY / headless child, drop orphan sidecar)
/// and clear the registry. Worktrees are intentionally left in place — exit
/// is the wrong moment to ask the user about per-member cleanup.
pub(super) async fn shutdown_all(hub: &Hub) {
    let ids: Vec<String> = hub.sessions.snapshots().into_iter().map(|s| s.id).collect();
    info!(count = ids.len(), "shutdown_all: starting");
    // Recorded before the stops so the shutdown, not their `StoppedByUser`,
    // is what the history keeps.
    for id in &ids {
        record_end(hub, id, SessionEnd::DaemonShutdown);
    }
    let mut killed: Vec<&str> = Vec::new();
    for id in &ids {
        info!(session_id = %id, "shutdown_all: stopping session");
        match kill_session(hub, id).await {
            Ok(true) => killed.push(id),
            Ok(false) => {}
            Err(err) => {
                warn!(session_id = %id, ?err, "stop_session during shutdown failed");
            }
        }
    }
    // Every session is down before the copies' one wait, which the daemon
    // sees through before it exits, and each sidecar keeps its list until
    // that wait is over.
    // Stops a Stop or a Park started are waited for under the same limit.
    let batches = killed
        .iter()
        .filter_map(|id| gather_copies(hub, id))
        .collect();
    let deadline = tokio::time::Instant::now() + background_stop_timeout();
    Box::pin(async {
        tokio::join!(
            stop_background_copies(batches, deadline),
            hub.copy_stops.wait_all(deadline)
        )
    })
    .await;
    for id in &ids {
        drop_stopped_files(hub, id);
        info!(session_id = %id, "shutdown_all: session stopped");
    }
    info!("shutdown_all: complete");
}

/// What stopping one session's background copies needs, gathered from its
/// record once its process is killed: the copies, the agent's plugin, the
/// program a spawn would launch now, the session's own rows and its folder,
/// else the user's home. The stop reads nothing else, so a later change to
/// the record, or its removal, changes nothing it does.
struct CopiesToStop {
    session_id: String,
    copies: Vec<String>,
    plugin: &'static dyn AgentPlugin,
    program: String,
    leading_args: Vec<String>,
    rows: ResolvedRows,
    cwd: PathBuf,
}

impl CopiesToStop {
    /// The rows as variables set over the daemon's own environment.
    fn env_set(&self) -> Vec<(String, String)> {
        self.rows
            .iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }
}

/// Stop session `session_id`'s background copies in a task of their own, so
/// the caller, and the client it answers, never waits on the agent's program.
fn spawn_background_stop(hub: &Hub, session_id: &str) {
    if let Some(batch) = gather_copies(hub, session_id) {
        let deadline = tokio::time::Instant::now() + background_stop_timeout();
        let running = hub.copy_stops.start(session_id, deadline);
        tokio::spawn(async move {
            stop_background_copies(vec![batch], deadline).await;
            drop(running);
        });
    }
}

/// Stop the copies of every batch side by side, all by `deadline`, the
/// version probes included. A copy that cannot be stopped is logged and never
/// fails the caller.
async fn stop_background_copies(batches: Vec<CopiesToStop>, deadline: tokio::time::Instant) {
    if batches.is_empty() {
        return;
    }
    // Boxed, so the runs do not swell every caller's own future.
    Box::pin(futures::future::join_all(
        batches
            .into_iter()
            .map(|batch| stop_session_copies(batch, deadline)),
    ))
    .await;
}

/// Ask the program its version, then stop each copy the plugin gives
/// arguments for at that version, logging how many were asked and confirmed.
/// A plugin that asks a version and gets none stops nothing.
async fn stop_session_copies(batch: CopiesToStop, deadline: tokio::time::Instant) {
    let session_id = batch.session_id.as_str();
    let (version, mut trees) =
        tokio::join!(version_for_stop(&batch, deadline), CopyTrees::pin(&batch));
    let Ok(version) = version else {
        warn!(
            %session_id,
            "could not read the agent's version; its background copies were not stopped"
        );
        return;
    };
    let stops: Vec<(String, Vec<String>)> = batch
        .copies
        .iter()
        .filter_map(|id| {
            batch
                .plugin
                .background_stop_args(id, version.as_deref(), &batch.rows)
                .map(|args| (id.clone(), args))
        })
        .collect();
    if stops.is_empty() {
        debug!(%session_id, ?version, "no background copy is on record to stop");
    }
    let asked = stops.len();
    let env_set = batch.env_set();
    let runs = stops.into_iter().map(|(copy_id, args)| {
        let spec = PreCreateSpec {
            program: batch.program.clone(),
            args: batch.leading_args.iter().cloned().chain(args).collect(),
            cwd: batch.cwd.clone(),
            env_set: env_set.clone(),
            env_remove: Vec::new(),
        };
        let tree = trees.take(&copy_id);
        stop_one_copy(&batch, copy_id, spec, tree, deadline)
    });
    let outcomes = futures::future::join_all(runs).await;
    let confirmed = outcomes.iter().filter(|outcome| outcome.confirmed).count();
    let ended: usize = outcomes.iter().map(|outcome| outcome.ended).sum();
    let skipped: usize = outcomes.iter().map(|outcome| outcome.skipped).sum();
    info!(
        %session_id,
        asked,
        confirmed,
        ended,
        skipped,
        "background copies stopped"
    );
}

/// What stopping one copy did: whether its program confirmed the stop, how
/// many of its tasks were ended, and how many were left running: one for a
/// copy whose tasks were not ended (no proven tree, or an unconfirmed stop),
/// else those that failed to end or could not be matched to the copy.
struct CopyOutcome {
    confirmed: bool,
    ended: usize,
    skipped: usize,
}

/// Run copy `copy_id`'s stop and, once the program confirms it, end the
/// copy's tasks in `tree` (see [`stop_with_tasks`]).
async fn stop_one_copy(
    batch: &CopiesToStop,
    copy_id: String,
    spec: PreCreateSpec,
    tree: Option<CopyTree>,
    deadline: tokio::time::Instant,
) -> CopyOutcome {
    let stop = run_copy_stop(&batch.session_id, copy_id.clone(), spec, deadline);
    let (confirmed, ended) = match tree {
        Some(tree) => {
            let tasks = CopyTasks::new(batch, &copy_id, tree);
            stop_with_tasks(tasks, stop, deadline).await
        }
        None => (stop.await, Ok(None)),
    };
    let (ended, skipped) = tasks_outcome(&batch.session_id, &copy_id, ended);
    CopyOutcome {
        confirmed,
        ended,
        skipped,
    }
}

#[cfg(unix)]
use proc_tree::unix as copy_tree;
#[cfg(windows)]
use proc_tree::windows as copy_tree;

/// The batches whose copies' trees were pinned, in this test process.
#[cfg(test)]
static PINNED_BATCHES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The walks a copy's stop has finished beside its program, in this test
/// process.
#[cfg(all(test, unix))]
static FINISHED_WALKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A copy's task tree, found while the copy runs.
type CopyTree = copy_tree::Snapshot;

/// The task trees of a batch's copies, pinned before their stops, by copy id.
#[derive(Default)]
struct CopyTrees(std::collections::HashMap<String, CopyTree>);

impl CopyTrees {
    /// The batch's copies' trees, pinned in a blocking task: each copy's root
    /// is the one background process the plugin lists for its id, proven by
    /// its creation stamp (see [`snapshot_copy`]).
    async fn pin(batch: &CopiesToStop) -> Self {
        let plugin = batch.plugin;
        let rows = batch.rows.clone();
        let copies = batch.copies.clone();
        tokio::task::spawn_blocking(move || {
            let listed = plugin.agent_processes(&rows);
            let trees = copies
                .iter()
                .filter_map(|copy_id| Some((copy_id.clone(), snapshot_copy(&listed, copy_id)?)))
                .collect();
            #[cfg(test)]
            PINNED_BATCHES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Self(trees)
        })
        .await
        .unwrap_or_default()
    }

    /// Copy `copy_id`'s tree, when one was pinned.
    fn take(&mut self, copy_id: &str) -> Option<CopyTree> {
        self.0.remove(copy_id)
    }
}

/// Copy `copy_id`'s task tree, pinned: its root is the single background
/// process in `listed` whose conversation is `copy_id`, live with the
/// creation stamp listed; the processes [`protected_for`] names are spared
/// with all under them. `None` when no single background process is listed
/// for the copy, it records no stamp, it is not live with that stamp, or the
/// processes could not be listed.
fn snapshot_copy(listed: &[agent_api::AgentProcess], copy_id: &str) -> Option<CopyTree> {
    let mut roots = listed.iter().filter(|process| is_copy(process, copy_id));
    let root = roots.next()?;
    if roots.next().is_some() {
        return None;
    }
    let protected = protected_for(listed, copy_id);
    copy_tree::snapshot(root.pid, root.started?, &protected).unwrap_or_else(|err| {
        warn!(
            %copy_id,
            root = root.pid,
            %err,
            "the processes could not be listed to stop the background copy's tasks"
        );
        None
    })
}

/// Whether `process` is copy `copy_id`'s own background process.
fn is_copy(process: &agent_api::AgentProcess, copy_id: &str) -> bool {
    process.background && process.conversation_id == copy_id
}

/// What a copy's tree spares: every process in `listed` but copy
/// `copy_id`'s own, each only while its creation time is the stamp it
/// records (by pid alone when it records none), and this daemon.
fn protected_for(listed: &[agent_api::AgentProcess], copy_id: &str) -> Vec<proc_tree::Protected> {
    listed
        .iter()
        .filter(|process| !is_copy(process, copy_id))
        .map(|process| (process.pid, process.started))
        .chain(std::iter::once((std::process::id(), None)))
        .collect()
}

/// Runs `stop`, copy `tasks`' stop program, with `tasks` following the copy
/// beside it from before it starts (see [`CopyTasks::follow`]), so a task
/// started while the program runs is found while its parent still lives.
/// Answers whether the program confirmed the stop, and what ending the tasks
/// did.
#[cfg(unix)]
async fn stop_with_tasks(
    tasks: CopyTasks,
    stop: impl Future<Output = bool>,
    deadline: tokio::time::Instant,
) -> (bool, EndedTasks) {
    let limit =
        std::time::Instant::now() + deadline.saturating_duration_since(tokio::time::Instant::now());
    let (answer, verdict) = tokio::sync::oneshot::channel();
    let follow = tokio::task::spawn_blocking(move || tasks.follow(verdict, limit));
    let confirmed = stop.await;
    // Refused only when the follower panicked, which its join below reports.
    let _ = answer.send(confirmed);
    (confirmed, follow.await)
}

/// Runs `stop`, copy `tasks`' stop program, then, once it confirms the stop,
/// waits for the copy to exit until `deadline` and ends its tasks. Answers
/// whether the program confirmed the stop, and what ending the tasks did.
#[cfg(windows)]
async fn stop_with_tasks(
    tasks: CopyTasks,
    stop: impl Future<Output = bool>,
    deadline: tokio::time::Instant,
) -> (bool, EndedTasks) {
    if !stop.await {
        return (false, Ok(None));
    }
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    let ended = tokio::task::spawn_blocking(move || {
        let exited = tasks.tree.wait_root(remaining);
        Some(tasks.end(exited))
    });
    (true, ended.await)
}

/// What ending a copy's tasks did, or `None` when none was to be ended; an
/// error when its blocking task failed.
type EndedTasks = Result<Option<TasksEnd>, tokio::task::JoinError>;

/// How a confirmed stop's tasks ended: whether the copy had exited before
/// them, how many were ended in all, and the last round's counts.
struct TasksEnd {
    exited: bool,
    ended: usize,
    last: proc_tree::Counts,
}

/// A copy's task tree and what its re-walks need, owned by the blocking task
/// that ends it.
struct CopyTasks {
    session_id: String,
    copy_id: String,
    plugin: &'static dyn AgentPlugin,
    rows: ResolvedRows,
    tree: CopyTree,
    /// Whether a re-walk's failure was logged, which one stop does once.
    failure_logged: bool,
}

impl CopyTasks {
    fn new(batch: &CopiesToStop, copy_id: &str, tree: CopyTree) -> Self {
        Self {
            session_id: batch.session_id.clone(),
            copy_id: copy_id.to_owned(),
            plugin: batch.plugin,
            rows: batch.rows.clone(),
            tree,
            failure_logged: false,
        }
    }

    /// Re-walks the tree at once and then every [`WALK_PERIOD`] until the
    /// copy has exited or `limit` has come, on past the program's answer,
    /// since the copy may still be exiting then. Ends the tasks once
    /// `verdict` confirms the stop, waiting for it when the copy exits
    /// first; an unconfirmed stop, or a sender dropped without an answer,
    /// ends nothing and gives `None`.
    #[cfg(unix)]
    fn follow(
        mut self,
        mut verdict: tokio::sync::oneshot::Receiver<bool>,
        limit: std::time::Instant,
    ) -> Option<TasksEnd> {
        use tokio::sync::oneshot::error::TryRecvError;
        let mut confirmed = false;
        let exited = loop {
            self.walk();
            #[cfg(test)]
            FINISHED_WALKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if !confirmed {
                match verdict.try_recv() {
                    Ok(true) => confirmed = true,
                    Err(TryRecvError::Empty) => {}
                    Ok(false) | Err(TryRecvError::Closed) => return None,
                }
            }
            let left = limit.saturating_duration_since(std::time::Instant::now());
            if self.tree.wait_root(WALK_PERIOD.min(left)) {
                break true;
            }
            if left.is_zero() {
                break false;
            }
        };
        // The program's run ends by the same limit, so this wait does too.
        if !confirmed && !verdict.blocking_recv().unwrap_or(false) {
            return None;
        }
        Some(self.end(exited))
    }

    /// What the tree spares now: the processes [`protected_for`] names, read
    /// afresh.
    fn protected(&self) -> Vec<proc_tree::Protected> {
        protected_for(&self.plugin.agent_processes(&self.rows), &self.copy_id)
    }

    /// Adds to the tree what joined its members since the last walk, sparing
    /// what [`Self::protected`] names as it begins.
    fn walk(&mut self) {
        let protected = self.protected();
        if let Err(err) = self.tree.rewalk(&protected)
            && !std::mem::replace(&mut self.failure_logged, true)
        {
            warn!(
                session_id = %self.session_id,
                copy_id = %self.copy_id,
                %err,
                "the processes could not be listed again while stopping the background copy's tasks"
            );
        }
    }

    /// Ends the copy's tasks, never the copy itself, in two rounds, the
    /// second for any a dying parent started. Each walks the tree again,
    /// drops from it every member [`Self::protected`] names after that walk
    /// with all under it, which a walk may have taken in before the agent
    /// listed it, and ends every member left. The walk can take seconds on
    /// Windows, so the list it began with may be stale by its end.
    fn end(mut self, exited: bool) -> TasksEnd {
        let mut round = || {
            self.walk();
            let protected = self.protected();
            self.tree.release(&protected);
            self.tree.kill(false)
        };
        let first = round();
        let last = round();
        TasksEnd {
            exited,
            ended: first.ended + last.ended,
            last,
        }
    }
}

/// Logs what went wrong ending copy `copy_id`'s tasks: a copy still running
/// at the stop's limit, processes that could not be matched to it, a failed
/// blocking task. Answers how many tasks were ended and how many were left:
/// those that failed to end, or one when none was to be ended.
fn tasks_outcome(session_id: &str, copy_id: &str, ended: EndedTasks) -> (usize, usize) {
    let TasksEnd {
        exited,
        ended,
        last,
    } = match ended {
        Ok(Some(end)) => end,
        Ok(None) => return (0, 1),
        Err(err) => {
            warn!(%session_id, %copy_id, %err, "could not end the background copy's tasks");
            return (0, 1);
        }
    };
    if !exited {
        warn!(
            %session_id,
            %copy_id,
            "the background copy still ran at the stop's limit; its tasks were ended without it"
        );
    }
    if last.unsettled > 0 {
        warn!(
            %session_id,
            %copy_id,
            failed = last.failed,
            unsettled = last.unsettled,
            "a process started during the stop could not be matched to the background copy"
        );
    }
    (ended, last.failed)
}

/// The version the batch's program reports to the plugin's version probe,
/// asked afresh in the folder and with the rows the stop uses: `Ok(None)`
/// when the plugin asks none, `Err` when the program gives none before
/// `deadline`.
async fn version_for_stop(
    batch: &CopiesToStop,
    deadline: tokio::time::Instant,
) -> Result<Option<String>, ()> {
    let Some(probe) = batch.plugin.version_probe() else {
        return Ok(None);
    };
    let env_set = batch.env_set();
    let input = VersionInput {
        probe: &probe,
        program: &batch.program,
        leading_args: &batch.leading_args,
        cwd: &batch.cwd,
        env_set: &env_set,
        env_remove: &[],
    };
    fresh_agent_version(input, tokio::time::sleep_until(deadline))
        .await
        .map(Some)
        .ok_or(())
}

/// Run one copy's stop until its program names the copy as stopped or
/// `deadline` passes, answering whether it did.
async fn run_copy_stop(
    session_id: &str,
    copy_id: String,
    spec: PreCreateSpec,
    deadline: tokio::time::Instant,
) -> bool {
    let expire = tokio::time::sleep_until(deadline);
    let stopped = pre_create::run_until_parsed(spec, parse_stopped, expire).await;
    let confirmed = stopped.is_some_and(|short| !short.is_empty() && copy_id.starts_with(&short));
    if !confirmed {
        warn!(
            %session_id,
            %copy_id,
            "the agent's program did not say it stopped a background copy; it may still run"
        );
    }
    confirmed
}

/// The short id on the program's `stopped <short id>` line.
fn parse_stopped(out: &str) -> Option<String> {
    out.lines()
        .find_map(|line| line.trim().strip_prefix("stopped "))
        .map(|id| id.trim().to_owned())
}

/// What stopping session `session_id`'s background copies needs (see
/// [`CopiesToStop`]), read from its record now; `None` when it holds none.
fn gather_copies(hub: &Hub, session_id: &str) -> Option<CopiesToStop> {
    let record = hub.sessions.get(session_id)?;
    let (copies, agent, plugin, extra_env, folder) = {
        let record = crate::sync::lock(&record);
        if record.background_copies.is_empty() {
            return None;
        }
        let extra_env = record
            .spawn_config
            .as_ref()
            .map_or_default(|config| config.extra_env.clone());
        (
            record.background_copies.clone(),
            record.hook_plugin_agent()?,
            hub.pending_hooks.plugin_for(&record)?,
            extra_env,
            crate::history::agent_folder(&record),
        )
    };
    let (program, leading_args) = match agent_program(hub, plugin, &agent) {
        Ok(resolved) => resolved,
        Err(err) => {
            warn!(%session_id, ?err, "no program to stop the background copies with");
            return None;
        }
    };
    let Some(cwd) = existing_folder_or_home(folder) else {
        warn!(%session_id, "no folder to stop the background copies from");
        return None;
    };
    Some(CopiesToStop {
        session_id: session_id.to_owned(),
        copies,
        plugin,
        program,
        leading_args,
        rows: crate::conversations::lookup_rows(&extra_env),
        cwd,
    })
}

/// `folder` when it exists, else the user's home.
fn existing_folder_or_home(folder: Option<String>) -> Option<PathBuf> {
    folder
        .map(PathBuf::from)
        .filter(|folder| folder.is_dir())
        .or_else(|| directories::UserDirs::new().map(|dirs| dirs.home_dir().to_path_buf()))
}

/// How long the `LoadScrollback` handler waits for `attach_lifecycle`'s task
/// to reply with the atomic snapshot before falling back to a direct
/// scrollback file read. In normal operation the reply arrives within a
/// single task tick; the timeout protects against a hung lifecycle task
/// (which would otherwise block this client forever).
const SCROLLBACK_SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(5);

/// Atomic `LoadScrollback`: pull the scrollback bytes AND the
/// live receiver that starts at the next un-persisted PTY chunk from
/// `attach_lifecycle`'s task, spawn a per-client forwarder using that receiver
/// (so future PTY bytes for this session reach this WS client), and finally
/// reply with the Scrollback frame. Doing all three in one handler closes the
/// window in which output emitted between `Attach` and the file read would be
/// dropped or duplicated.
///
/// Sessions without an active PTY (orphans, abandoned, headless) have
/// `scrollback_snapshot_req == None`; the helper falls back to a direct file
/// read in that case and does NOT spawn a forwarder.
async fn load_scrollback_and_attach_forwarder(
    hub: &Hub,
    session_id: &str,
    request_id: Option<String>,
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
    pty_lane: &Arc<PtyLane>,
) {
    match take_snapshot(&hub.sessions, session_id).await {
        Snapshot::Taken(snap) => {
            let fwd = Forwarding {
                out_tx: out_tx.clone(),
                lane: Arc::clone(pty_lane),
                sessions: Arc::clone(&hub.sessions),
                dirs: hub.dirs.clone(),
            };
            reply_then_forward(snap, session_id, request_id, &fwd).await;
        }
        // No live PTY (orphan/abandoned/headless), or the session exited.
        Snapshot::Exited => {
            let _ = out_tx.send(file_scrollback_reply(&hub.dirs, session_id, request_id));
        }
        Snapshot::TimedOut => {
            warn!(
                %session_id,
                "load_scrollback: timed out waiting for snapshot from lifecycle task"
            );
            let _ = out_tx.send(file_scrollback_reply(&hub.dirs, session_id, request_id));
        }
    }
}

/// What a session's lifecycle task answered a snapshot request with.
enum Snapshot {
    /// The session's atomic snapshot.
    Taken(ScrollbackSnapshot),
    /// No snapshot will come: the session has no live PTY (no request
    /// channel), or its lifecycle task dropped the request because the
    /// session exited. Its scrollback file is final.
    Exited,
    /// The lifecycle task did not answer within
    /// [`SCROLLBACK_SNAPSHOT_TIMEOUT`]; the session may still be live.
    TimedOut,
}

/// Ask the session's lifecycle task for its atomic snapshot.
async fn take_snapshot(sessions: &SessionRegistry, session_id: &str) -> Snapshot {
    let snap_tx = sessions
        .get(session_id)
        .and_then(|arc| crate::sync::lock(&arc).scrollback_snapshot_req.clone());
    let Some(snap_tx) = snap_tx else {
        return Snapshot::Exited;
    };
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    if snap_tx.send(reply_tx).is_err() {
        return Snapshot::Exited;
    }
    match tokio::time::timeout(SCROLLBACK_SNAPSHOT_TIMEOUT, reply_rx).await {
        Ok(Ok(snap)) => Snapshot::Taken(snap),
        Ok(Err(_recv_err)) => {
            // The normal path for a request queued behind the exit: the file
            // it falls back to is final by then.
            debug!(%session_id, "take_snapshot: lifecycle task dropped snapshot reply");
            Snapshot::Exited
        }
        Err(_elapsed) => Snapshot::TimedOut,
    }
}

/// A `Scrollback` read straight from the session's scrollback file, for a
/// session without a live snapshot. It still re-asserts the child's
/// bracketed-paste mode from the persisted sidecar: on the snapshot-timeout
/// path the session *is* live, and handing it an unprefixed replay re-opens
/// the stale-paste-flag bug.
fn file_scrollback_reply(
    dirs: &Dirs,
    session_id: &str,
    request_id: Option<String>,
) -> DaemonMessage {
    let bp_enabled = crate::termstate::load(dirs, session_id);
    let (data, truncated) = build_replay_snapshot(Some(dirs), session_id, bp_enabled);
    scrollback_reply(session_id, &data, truncated, request_id, false)
}

/// What a session's PTY forwarder needs beyond its live receiver: the
/// connection's queue and PTY lane, and the registry and dirs a resync reads.
#[derive(Clone)]
pub(super) struct Forwarding {
    pub(super) out_tx: mpsc::UnboundedSender<DaemonMessage>,
    pub(super) lane: Arc<PtyLane>,
    pub(super) sessions: Arc<SessionRegistry>,
    pub(super) dirs: Dirs,
}

/// Queues the snapshot's `Scrollback` reply, then starts the per-client
/// forwarder for its live receiver. The lifecycle task has been sending every
/// chunk after the snapshot into it, so output produced meanwhile waits in it;
/// and since `out_tx` is a FIFO, the reply reaches the client before any
/// `PtyOutput` from the new forwarder.
async fn reply_then_forward(
    snap: ScrollbackSnapshot,
    session_id: &str,
    request_id: Option<String>,
    fwd: &Forwarding,
) {
    // Replace any existing forwarder for this session (e.g. a previous
    // Terminal mount in the same WS session that didn't get a clean
    // Detach). Stop it before the reply, spawn the fresh one after.
    let mut forwarders = fwd.lane.forwarders.lock().await;
    if let Some(old) = forwarders.remove(session_id) {
        old.abort();
        // `abort` does not wait, and on the multi-threaded runtime the old
        // forwarder may be mid-send on another worker, or mid-resync;
        // awaiting it (it yields `Err(Cancelled)` once stopped) keeps its
        // `PtyOutput` or its resync's `Scrollback` from landing after the
        // reply. It never takes this map's lock, so waiting here is safe.
        let _ = old.await;
    }
    let _ = fwd.out_tx.send(scrollback_reply(
        session_id,
        &snap.data,
        snap.truncated,
        request_id,
        true,
    ));
    let handle = tokio::spawn(forward(snap.live, session_id.to_string(), fwd.clone()));
    forwarders.insert(session_id.to_string(), handle);
}

/// A session's PTY forwarder on one connection: queues each chunk from `live`
/// as base64 `PtyOutput`, charged to the session in the connection's PTY lane.
/// A chunk that would take the session past
/// [`PTY_SESSION_BUDGET`](super::connection::PTY_SESSION_BUDGET) is dropped
/// with `live`, which stops the lifecycle task feeding this client (the
/// scrollback file still gets every chunk), and the forwarder resyncs the
/// client in this same task ([`resync`]), going on from the fresh snapshot's
/// receiver. Ends when `live` closes, the connection's queue closes, or a
/// resync leaves nothing to forward.
async fn forward(mut live: mpsc::UnboundedReceiver<Vec<u8>>, session_id: String, fwd: Forwarding) {
    loop {
        let Some(bytes) = live.recv().await else {
            return;
        };
        let data_b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        if fwd.lane.try_charge(&session_id, data_b64.len()) {
            let output = DaemonMessage::PtyOutput {
                session_id: session_id.clone(),
                data_b64,
            };
            if fwd.out_tx.send(output).is_err() {
                return;
            }
            continue;
        }
        drop(live);
        info!(
            %session_id,
            "PTY output is over the session's queue budget; resyncing the client"
        );
        let Some(fresh) = resync(&session_id, &fwd).await else {
            return;
        };
        live = fresh;
    }
}

/// Resync a client whose session went over its PTY budget, once the send
/// pump has taken everything the session queued: queue a fresh snapshot's
/// `Scrollback` (no request id, `forwarder_restarted`) and hand back its live
/// receiver. A session that exited gets its file's scrollback, not
/// restarted, and a session gone from the registry gets nothing; both hand
/// back `None`. A snapshot that timed out while the session still exists is
/// asked for again once the session's queue has drained again, for as long
/// as it takes.
async fn resync(session_id: &str, fwd: &Forwarding) -> Option<mpsc::UnboundedReceiver<Vec<u8>>> {
    loop {
        fwd.lane.drained(session_id).await;
        if fwd.sessions.get(session_id).is_none() {
            debug!(%session_id, "resync: the session is gone; nothing to send");
            return None;
        }
        match take_snapshot(&fwd.sessions, session_id).await {
            Snapshot::Taken(snap) => {
                let _ = fwd.out_tx.send(scrollback_reply(
                    session_id,
                    &snap.data,
                    snap.truncated,
                    None,
                    true,
                ));
                return Some(snap.live);
            }
            Snapshot::Exited => {
                let _ = fwd
                    .out_tx
                    .send(file_scrollback_reply(&fwd.dirs, session_id, None));
                return None;
            }
            Snapshot::TimedOut => debug!(
                %session_id,
                "resync: the snapshot timed out; asking again once the session's queue drains"
            ),
        }
    }
}

/// One `Scrollback` reply, echoing the request's id.
fn scrollback_reply(
    session_id: &str,
    data: &[u8],
    truncated: bool,
    request_id: Option<String>,
    forwarder_restarted: bool,
) -> DaemonMessage {
    DaemonMessage::Scrollback {
        session_id: session_id.to_string(),
        data_b64: base64::engine::general_purpose::STANDARD.encode(data),
        truncated,
        request_id,
        forwarder_restarted,
    }
}

/// A [`ClientMessage::DuplicateSession`], as the daemon handles it.
pub(super) struct DuplicateAsk<'a> {
    pub(super) session_id: &'a str,
    pub(super) request_id: Option<String>,
    pub(super) carry_busy_excluded: bool,
    pub(super) same_checkout: bool,
}

/// Spawns a copy of the asked session from its stored config, carrying its
/// busy exclusion when asked to, in the source's own checkout when asked
/// to. The copy's first broadcast carries
/// `request_id` on connection `connection`; a failure answers the requester
/// directly, carrying it too.
pub(super) async fn duplicate_session(
    hub: &Hub,
    ask: DuplicateAsk<'_>,
    connection: u64,
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
) {
    let DuplicateAsk {
        session_id,
        request_id,
        carry_busy_excluded,
        same_checkout,
    } = ask;
    let busy_excluded = carried_busy_excluded(&hub.sessions, session_id, carry_busy_excluded);
    let req = match duplicate_request(hub, session_id, same_checkout).await {
        Ok(req) => req,
        Err(err) => {
            let _ = out_tx.send(DaemonMessage::Error {
                message: err.to_string(),
                request_id,
                code: Some(protocol::error_codes::SPAWN_REFUSED.to_owned()),
            });
            return;
        }
    };
    let origin = request_origin(connection, request_id.clone());
    let resumed = req.resume_conversation.is_some();
    let extras = rerun_extras(hub, session_id, same_checkout);
    match spawn_session_with_extras(hub, req, origin, busy_excluded, extras).await {
        Ok(_) => finish_rerun(hub, session_id, resumed),
        Err(err) => send_spawn_failure(out_tx, &err, request_id.as_deref()),
    }
}

/// The extras of a copy of `source_id`: a rerun in the source's own checkout
/// (a Restart or a Resume) continues its line of work, so it keeps its
/// members' start commits; a Duplicate starts its own and carries none.
fn rerun_extras(hub: &Hub, source_id: &str, same_checkout: bool) -> SpawnExtras {
    let start_shas = hub
        .sessions
        .get(source_id)
        .filter(|_| same_checkout)
        .map_or_default(|rec| crate::history::start_shas_of(&crate::sync::lock(&rec).members));
    SpawnExtras {
        start_shas,
        ..SpawnExtras::default()
    }
}

/// The busy exclusion a copy of `source_id` starts with: the source's when
/// `carry` is set (a Restart or a Resume), else none (a Duplicate). A source
/// the registry no longer holds has nothing to carry.
fn carried_busy_excluded(sessions: &SessionRegistry, source_id: &str, carry: bool) -> bool {
    carry
        && sessions
            .get(source_id)
            .is_some_and(|rec| crate::sync::lock(&rec).busy_excluded)
}

/// The origin of a registry update made by connection `connection`'s
/// request `request_id`; `None` when the request carried no id, since
/// there is then nothing to echo.
pub(super) fn request_origin(connection: u64, request_id: Option<String>) -> Option<UpdateOrigin> {
    request_id.map(|request_id| UpdateOrigin {
        connection,
        request_id,
    })
}

/// How a [`ClientMessage::ResumeSession`] resumes a session, by its state.
#[derive(Debug, PartialEq, Eq)]
enum ResumeRoute {
    /// A parked or stopped session: rerun in its own checkout, as a Restart.
    Rerun,
    /// An abandoned session: resumed in place from its captured config.
    Abandoned,
}

/// A refused request: its error code and the message the user reads.
type Refusal = (&'static str, String);

/// How `session_id` resumes: a parked session or a stopped one reruns, an
/// abandoned one resumes in place; an unknown or running one is refused.
fn resume_route(sessions: &SessionRegistry, session_id: &str) -> Result<ResumeRoute, Refusal> {
    let rec = sessions.get(session_id).ok_or_else(|| {
        (
            protocol::error_codes::NOT_FOUND,
            format!("unknown session: {session_id}"),
        )
    })?;
    let rec = crate::sync::lock(&rec);
    if rec.is_inactive {
        Ok(ResumeRoute::Rerun)
    } else if rec.is_abandoned {
        Ok(ResumeRoute::Abandoned)
    } else if matches!(
        rec.status,
        protocol::SessionStatus::Stopped | protocol::SessionStatus::Error
    ) {
        Ok(ResumeRoute::Rerun)
    } else {
        Err((
            protocol::error_codes::INVALID_REQUEST,
            format!("Session {session_id} is still running; stop it before resuming it."),
        ))
    }
}

/// The duplicate a Resume of a parked or stopped session asks for: a
/// Restart's, keeping the session's busy exclusion and its checkout.
fn resume_rerun_ask(session_id: &str, request_id: Option<String>) -> DuplicateAsk<'_> {
    DuplicateAsk {
        session_id,
        request_id,
        carry_busy_excluded: true,
        same_checkout: true,
    }
}

/// Resumes `session_id` as its state asks ([`resume_route`]). The new
/// session's first broadcast carries `request_id` on connection
/// `connection`; a refusal or a failure answers the requester directly,
/// carrying it too.
pub(super) async fn resume_session(
    hub: &Hub,
    session_id: &str,
    request_id: Option<String>,
    connection: u64,
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
) {
    let refuse = |code: &str, message: String, request_id: Option<String>| {
        let _ = out_tx.send(DaemonMessage::Error {
            message,
            request_id,
            code: Some(code.to_owned()),
        });
    };
    match resume_route(&hub.sessions, session_id) {
        Err((code, message)) => refuse(code, message, request_id),
        Ok(ResumeRoute::Rerun) => {
            let ask = resume_rerun_ask(session_id, request_id);
            duplicate_session(hub, ask, connection, out_tx).await;
        }
        Ok(ResumeRoute::Abandoned) => {
            let origin = request_origin(connection, request_id.clone());
            if let Err(err) = resume_abandoned_for(hub, session_id, origin).await {
                warn!(
                    session_id,
                    ?err,
                    "resume_session: the abandoned resume failed"
                );
                let code = protocol::error_codes::RESUME_FAILED;
                refuse(code, err.to_string(), request_id);
            }
        }
    }
}

/// The request that duplicates `session_id`. A worktree duplicate runs on
/// its own branch: the source still holds its checkout, and a name the
/// daemon picks can't attach a leftover the user was never shown. With
/// `same_checkout` (a Restart or a Resume, whose source no longer holds the
/// checkout) it reruns on the source's branch, reusing its worktree, and
/// continues the source's agent conversation while its transcript exists.
async fn duplicate_request(
    hub: &Hub,
    session_id: &str,
    same_checkout: bool,
) -> anyhow::Result<SpawnRequest> {
    if same_checkout {
        return rerun_request(hub, session_id)
            .await
            .map(|rerun| rerun.request);
    }
    let (stored, _) = source_config(hub, session_id)?;
    let fresh = match stored.target.suggest_target() {
        Some(target) if stored.target.uses_worktree() => {
            Some(branch_names::suggest(&hub.state, &hub.state.worktrees_dir(), &target).await?)
        }
        _ => None,
    };
    info!(source = %session_id, ?fresh, "duplicate_session: spawning");
    Ok(stored.to_duplicate_request(fresh))
}

/// `session_id`'s stored spawn config and its recorded members.
fn source_config(
    hub: &Hub,
    session_id: &str,
) -> anyhow::Result<(protocol::SpawnConfig, Vec<SessionMember>)> {
    let (stored, members) = hub
        .sessions
        .get(session_id)
        .map(|rec| {
            let rec = crate::sync::lock(&rec);
            (rec.spawn_config.clone(), rec.members.clone())
        })
        .ok_or_else(|| anyhow!("unknown session: {session_id}"))?;
    let stored = stored.ok_or_else(|| {
        anyhow!("session {session_id} has no stored spawn config; cannot duplicate")
    })?;
    Ok((stored, members))
}

/// The request for a Restart or a Resume of `session_id`, once its child has
/// exited: its config with every worktree member pinned to the folder it ran
/// in, as Recover pins them, so the rerun binds the very worktree it left
/// wherever it sits; and its conversation continued while its agent still
/// holds it for that pinned folder, looked up with the source's own rows.
pub(super) async fn rerun_request(hub: &Hub, session_id: &str) -> anyhow::Result<Rerun> {
    // A conversation whose copy still runs cannot be continued.
    hub.copy_stops.wait(session_id).await;
    wait_for_source_exit(hub, session_id).await?;
    let (stored, members) = source_config(hub, session_id)?;
    let stored_env = stored.extra_env.clone();
    let conversation = hub
        .sessions
        .get(session_id)
        .and_then(|rec| resumable_conversation(&crate::sync::lock(&rec)));
    let mut req = stored.to_duplicate_request(None);
    let mut unpinned = false;
    if req.target.uses_worktree() {
        let (repos, workspaces) = hub
            .state
            .with_persisted(|s| (s.repos.clone(), s.workspaces.clone()));
        let registered = crate::history::Registered {
            repos: &repos,
            workspaces: &workspaces,
        };
        match crate::history::pin_recorded(&req.target, &members, &registered) {
            Some(pinned) => req.target = pinned,
            None => unpinned = true,
        }
    }
    req.resume_conversation = match conversation {
        Some(c) => {
            // The lookup reads the disk, as Recover's planning does.
            tokio::task::spawn_blocking(move || {
                let rows = crate::conversations::lookup_rows(&stored_env);
                first_existing_conversation(&c.agent, &c.folder, c.ids, &rows)
            })
            .await?
        }
        None => None,
    };
    info!(
        source = %session_id,
        resume = ?req.resume_conversation,
        "duplicate_session: rerunning in the source's checkout"
    );
    Ok(Rerun {
        request: req,
        unpinned,
    })
}

/// A rerun's request, and whether its worktree target kept the recorded
/// config's unpinned form because some member could not be pinned to the
/// folder it ran in.
pub(super) struct Rerun {
    pub(super) request: SpawnRequest,
    pub(super) unpinned: bool,
}

/// How long a rerun or a worktree removal gives a just-killed child to exit:
/// a Stop's kill is fire-and-forget and the actual `TerminateProcess` hop
/// runs through the tracer pipe asynchronously.
const KILL_GRACE: Duration = Duration::from_millis(250);

/// Wait up to [`KILL_GRACE`] for `session_id`'s child to have exited, so a
/// rerun never binds the worktree (and resumes the conversation) while the
/// old child may still write to it. A Stop marks the session stopped before
/// its kill lands, so the status alone doesn't say the child is gone.
async fn wait_for_source_exit(hub: &Hub, session_id: &str) -> anyhow::Result<()> {
    let mut events = hub.sessions.subscribe();
    let exited = || {
        hub.sessions
            .get(session_id)
            .is_none_or(|rec| child_gone(&crate::sync::lock(&rec)))
    };
    let wait = async {
        while !exited() {
            match events.recv().await {
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return false,
            }
        }
        true
    };
    if tokio::time::timeout(KILL_GRACE, wait)
        .await
        .unwrap_or(false)
    {
        return Ok(());
    }
    info!(source = %session_id, "duplicate_session: the source's child is still exiting");
    Err(anyhow!(
        "The session is still stopping; try Restart again in a moment."
    ))
}

/// Whether `rec`'s PTY child has exited: it holds no pty, and its exit
/// watcher has run (it drops the scrollback request, which a Stop leaves).
/// A headless record keeps no such trace, so it never waits.
pub(crate) fn child_gone(rec: &crate::session::SessionRecord) -> bool {
    rec.pty.is_none() && rec.scrollback_snapshot_req.is_none()
}

/// After a rerun of `source_id` spawned: one that continues the source's
/// conversation marks its history entry recovered, as Recover does, so
/// Recover never resumes that conversation a second time.
fn finish_rerun(hub: &Hub, source_id: &str, resumed: bool) {
    if resumed {
        mark_history_recovered(hub, source_id);
    }
}

/// The agent conversation a rerun of a session could continue.
struct SourceConversation {
    agent: protocol::AgentId,
    folder: String,
    /// The conversations to try, in order ([`crate::session::SessionRecord::conversation_candidates`]).
    ids: Vec<String>,
}

/// `rec`'s conversation: an interactive session's agent conversation id, if
/// it has one, in its launch folder (its first member's worktree, which a
/// rerun pins, else its standalone folder), where the agent files the
/// transcript.
fn resumable_conversation(rec: &crate::session::SessionRecord) -> Option<SourceConversation> {
    if rec.mode != protocol::SessionMode::Interactive {
        return None;
    }
    let ids = rec.conversation_candidates();
    if ids.is_empty() {
        return None;
    }
    let folder = crate::history::primary_cwd(rec).filter(|folder| !folder.is_empty())?;
    Some(SourceConversation {
        agent: rec.agent.clone(),
        folder,
        ids,
    })
}

/// What connection `connection` receives for a registry event. A
/// `SessionUpdated` carries the `request_id` of the request that made it
/// only on the connection that sent that request.
fn session_event_message(event: SessionEvent, connection: u64) -> DaemonMessage {
    match event {
        SessionEvent::Updated(snap, origin) => DaemonMessage::SessionUpdated {
            session: *snap,
            request_id: origin
                .filter(|origin| origin.connection == connection)
                .map(|origin| origin.request_id),
        },
        SessionEvent::Removed(session_id) => DaemonMessage::SessionRemoved { session_id },
        SessionEvent::Attention { session_id, reason } => {
            DaemonMessage::Attention { session_id, reason }
        }
        SessionEvent::AgentExited { session_id } => DaemonMessage::AgentExited { session_id },
        SessionEvent::Notice { session_id, notice } => {
            DaemonMessage::SessionNotice { session_id, notice }
        }
        SessionEvent::WaitingAlert {
            session_id,
            kind,
            notification,
            source,
        } => DaemonMessage::WaitingAlert {
            session_id,
            kind,
            notification,
            source,
        },
    }
}

/// A [`ClientMessage::SetSessionAppearance`], as the daemon handles it.
struct AppearanceChangeRequest<'a> {
    session_id: &'a str,
    appearance: &'a AppearanceOverrides,
    request_id: Option<String>,
    /// The connection that sent the request.
    connection: u64,
}

/// Stores a session's appearance. Every client sees the change through the
/// registry's one `SessionUpdated` broadcast, in order with every other
/// update; on the requester's connection it carries `request_id`. A refused
/// appearance, or a session the registry does not hold, answers the
/// requester with an `Error` carrying it.
fn set_session_appearance(
    sessions: &SessionRegistry,
    change: AppearanceChangeRequest<'_>,
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
) {
    let AppearanceChangeRequest {
        session_id,
        appearance,
        request_id,
        connection,
    } = change;
    let appearance = match appearance.normalized() {
        Ok(appearance) => appearance,
        Err(err) => {
            let _ = out_tx.send(DaemonMessage::Error {
                message: err.to_string(),
                request_id,
                code: Some(protocol::error_codes::INVALID_REQUEST.to_owned()),
            });
            return;
        }
    };
    let origin = request_origin(connection, request_id.clone());
    // The registry update mirrors the new appearance into the sidecar.
    let found = sessions.update_from(session_id, origin, |guard| {
        guard.appearance.clone_from(&appearance);
    });
    if !found {
        let _ = out_tx.send(DaemonMessage::Error {
            message: format!("unknown session: {session_id}"),
            request_id,
            code: Some(protocol::error_codes::NOT_FOUND.to_owned()),
        });
    }
}

/// Forwards the registry's session events to connection `connection`, in
/// the order the registry sent them. A connection that falls behind the
/// broadcast buffer gets the whole `Sessions` list in place of the events it
/// missed, and the events after it.
pub(super) fn spawn_session_forwarder(
    registry: Arc<SessionRegistry>,
    out_tx: mpsc::UnboundedSender<DaemonMessage>,
    connection: u64,
) -> tokio::task::JoinHandle<()> {
    // Subscribed before the task starts, so no event sent after this call
    // is missed.
    let mut rx = registry.subscribe();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let _ = out_tx.send(session_event_message(event, connection));
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    warn!(
                        lagged = n,
                        connection, "client event stream lagged; resending the session list"
                    );
                    // Subscribe before taking the list: the stale buffered
                    // events go with the old receiver, and every event after
                    // the list applies on top of it.
                    rx = registry.subscribe();
                    for msg in resync_messages(&registry, connection) {
                        let _ = out_tx.send(msg);
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

/// What a connection that lagged past the broadcast buffer gets: the whole
/// `Sessions` list, then each listed session's spawn reply once more for the
/// sessions this connection's own requests spawned, since the list carries
/// no `request_id` and the reply may have been among the events it missed.
fn resync_messages(registry: &SessionRegistry, connection: u64) -> Vec<DaemonMessage> {
    let listed = registry.listed_snapshots_with_spawn_origins();
    let replies: Vec<DaemonMessage> = listed
        .iter()
        .filter_map(|(session, origin)| {
            let origin = origin.as_ref().filter(|o| o.connection == connection)?;
            Some(DaemonMessage::SessionUpdated {
                session: session.clone(),
                request_id: Some(origin.request_id.clone()),
            })
        })
        .collect();
    let sessions = listed.into_iter().map(|(session, _)| session).collect();
    std::iter::once(DaemonMessage::Sessions { sessions })
        .chain(replies)
        .collect()
}

/// Kill the session's process if still alive, or wait for the stop already
/// ending its headless child, then mark it `is_inactive =
/// true` in the registry so the sidebar shows it as parked. The session
/// record stays in the registry — the user can Resume it later.
async fn park_session(hub: &Hub, session_id: &str) {
    if hub.sessions.get(session_id).is_none() {
        return;
    }
    // Recorded before the kill, so this wins over the exit watcher's later
    // `Exited` for the same session.
    record_end(hub, session_id, SessionEnd::StoppedByUser);
    // The handles are taken in the same update that marks the session
    // parked, before the kill, as `stop_session` does: the exit watcher then
    // either ran first (and took the pty itself) or finds it released, and
    // never reads a tracer lost during the kill as an unexpected loss.
    let mut pty = None;
    let mut headless_handle = None;
    let mut stopping = None;
    hub.sessions.update(session_id, |r| {
        r.is_inactive = true;
        // A parked session has nothing left waiting on it.
        r.clear_pending();
        r.background = false;
        pty = r.pty.take();
        headless_handle = r.take_headless();
        if pty.is_none() && headless_handle.is_none() {
            stopping.clone_from(&r.headless_stopping);
        }
        r.input_notifier = None;
        if !matches!(
            r.status,
            protocol::SessionStatus::Stopped | protocol::SessionStatus::Error
        ) {
            r.status = protocol::SessionStatus::Stopped;
        }
        push_recent_action(r, "parked — worktree retained".to_string());
    });
    let was_live = pty.is_some() || headless_handle.is_some();
    if let Some(pty) = pty {
        pty.kill();
    }
    if let Some(h) = headless_handle.or(stopping) {
        h.kill().await;
    }
    // A conversation whose copy still runs cannot be resumed.
    if was_live {
        spawn_background_stop(hub, session_id);
    }
    // Auto-close panes bound to this session in every client's layout; the
    // session record itself lives on in the registry for the Resume button.
    close_session_panes(hub, session_id);
}

/// Remove a stopped or inactive session from the registry. Optionally removes
/// per-member worktrees from disk. Does not kill a running session.
///
/// On cleanup failure (member dir still on disk after git remove + retry +
/// fs fallback), emits [`DaemonMessage::WorktreeCleanupFailed`] back to the
/// requesting client with the list of processes holding the dir open so the
/// user can decide whether to kill them and retry.
/// Snapshot the discard-relevant state of a session record: its members,
/// whether it owns per-session worktrees, and its label for failure
/// messages. Missing sessions fall back to empty/id defaults so a repeated
/// discard stays a no-op instead of an error.
fn discard_snapshot(hub: &Hub, session_id: &str) -> (Vec<SessionMember>, bool, String) {
    hub.sessions.get(session_id).map_or_else(
        || (Vec::new(), false, session_id.to_string()),
        |rec| {
            let guard = crate::sync::lock(&rec);
            let spawned_with_worktree =
                guard
                    .spawn_config
                    .as_ref()
                    .is_some_and(|cfg| match &cfg.target {
                        SpawnTarget::Single { use_worktree, .. }
                        | SpawnTarget::Workspace { use_worktree, .. } => *use_worktree,
                        SpawnTarget::Standalone { .. } => false,
                    });
            (
                guard.members.clone(),
                spawned_with_worktree || !guard.worktree_paths.is_empty(),
                guard.label.clone(),
            )
        },
    )
}

/// Reap the branch a removed session worktree leaves behind, per the
/// caller's [`BranchCleanup`] choice.
///
/// `git worktree remove` never deletes the branch it had checked out, and
/// left alone that branch pins a future spawn of the same name to this
/// session's old fork point. `Keep` leaves it regardless; `Delete` removes it
/// unconditionally; `Auto` (and any mode this build does not know) deletes it
/// only when its commits already exist in one of `targets`, by ancestry or by
/// patch equivalence. Failure is logged, never raised — the worktree the
/// user asked to delete is already gone.
async fn reap_discarded_session_branch(
    repo_path: &str,
    branch: &str,
    mode: BranchCleanup,
    targets: &[String],
) {
    match mode {
        BranchCleanup::Keep => {
            info!(
                branch,
                repo = %repo_path,
                "discard_session: keeping the session branch at the user's request"
            );
            return;
        }
        BranchCleanup::Delete => {
            force_delete_session_branch(repo_path, branch, "at the user's request").await;
            return;
        }
        BranchCleanup::Auto | BranchCleanup::Unknown => {}
    }

    match crate::git::branch_merge_status(Path::new(repo_path), branch, targets).await {
        Ok(crate::git::BranchMergeStatus::Merged { into, via }) => {
            let reason = format!("already in {into} ({via:?})");
            force_delete_session_branch(repo_path, branch, &reason).await;
        }
        Ok(crate::git::BranchMergeStatus::Unmerged { unique_commits }) => info!(
            branch,
            repo = %repo_path,
            unique_commits,
            ?targets,
            "discard_session: kept the session branch — it has unmerged commits"
        ),
        Err(err) => warn!(
            ?err,
            branch,
            repo = %repo_path,
            ?targets,
            "discard_session: merge check failed; branch left in place"
        ),
    }
}

/// `git branch -D` with the outcome logged either way. `why` is folded into
/// the success line so the log says what licensed the delete.
async fn force_delete_session_branch(repo_path: &str, branch: &str, why: &str) {
    match crate::git::delete_branch(Path::new(repo_path), branch).await {
        Ok(()) => info!(
            branch,
            repo = %repo_path,
            why,
            "discard_session: deleted the session branch"
        ),
        Err(err) => warn!(
            ?err,
            branch,
            repo = %repo_path,
            "discard_session: session branch delete failed; branch left in place"
        ),
    }
}

/// Answer [`ClientMessage::PreviewDiscard`]: what would happen to each
/// member's branch if the user confirmed the discard right now. Read-only.
/// An unknown session, or one with no per-session worktrees, yields an empty
/// member list — the same no-op stance a repeat discard takes.
async fn preview_discard(
    hub: &Hub,
    session_id: &str,
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
) {
    let (members, has_per_session_worktree, _) = discard_snapshot(hub, session_id);
    let SessionBase::Repo(explicit_base) = session_spawn_base(hub, session_id) else {
        info!(
            session_id,
            "preview_discard: standalone session has no branches"
        );
        let _ = out_tx.send(DaemonMessage::DiscardPreview {
            session_id: session_id.to_string(),
            members: Vec::new(),
        });
        return;
    };
    if members.is_empty() {
        info!(session_id, "preview_discard: no members to preview");
    }

    let worktrees_root = hub.state.worktrees_dir();
    let mut fates: Vec<MemberBranchFate> = Vec::new();
    for member in &members {
        let fate = if has_per_session_worktree {
            member_fate(hub, member, explicit_base.as_deref(), &worktrees_root).await
        } else {
            // An in-place session runs in the repo itself; its branch is not
            // the daemon's to reap.
            protocol::BranchFate::Untouched {
                reason: protocol::UntouchedReason::ExternalWorktree,
            }
        };
        fates.push(MemberBranchFate {
            repo_id: member.repo_id.clone(),
            repo_name: member.repo_name.clone(),
            branch: member.branch.clone(),
            fate,
        });
    }

    let _ = out_tx.send(DaemonMessage::DiscardPreview {
        session_id: session_id.to_string(),
        members: fates,
    });
}

/// Resolve one member's targets and run the fate rules against them.
async fn member_fate(
    hub: &Hub,
    member: &SessionMember,
    explicit_base: Option<&str>,
    worktrees_root: &Path,
) -> protocol::BranchFate {
    let Some(repo) = hub
        .state
        .with_persisted(|s| s.repos.iter().find(|r| r.id == member.repo_id).cloned())
    else {
        return protocol::BranchFate::Untouched {
            reason: protocol::UntouchedReason::ExternalWorktree,
        };
    };
    let targets = branch_fate::merge_targets(&hub.state, &repo, explicit_base).await;
    branch_fate::member_branch_fate(FateInput {
        repo_path: Path::new(&repo.path),
        member_worktree: Path::new(&member.worktree_path),
        worktrees_root,
        branch: &member.branch,
        targets: &targets,
    })
    .await
}

/// The base branch a session's members forked from, per its stored spawn
/// config. A session that is already gone reads as repo-backed with no
/// explicit base, which re-derives the repo default rather than guessing.
fn session_spawn_base(hub: &Hub, session_id: &str) -> SessionBase {
    hub.sessions
        .get(session_id)
        .map_or(SessionBase::Repo(None), |rec| {
            branch_fate::session_base(crate::sync::lock(&rec).spawn_config.as_ref())
        })
}

/// Write a session's spawn-time sidecar and mirror the record into it (see
/// [`SessionRegistry::write_sidecar`]).
pub(super) fn write_meta_then_sync(hub: &Hub, meta: &orphan::OrphanMeta) {
    hub.sessions.write_sidecar(meta);
}

#[expect(
    clippy::too_many_lines,
    reason = "one pass over the cleanup actions with its refusal, grace, \
              repo-folder guard, removal and prune steps in order; split, the \
              guard would sit away from the removal it protects"
)]
pub(crate) async fn discard_session(
    hub: &Hub,
    session_id: &str,
    cleanup: &[protocol::CleanupAction],
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
) {
    // A repeated discard reaches here after the record is gone — the client's
    // pane close following its own auto-discard for a self-exited session.
    // Every step below is a no-op for an unknown id at best (the history end,
    // the registry removal) and a needless write at worst: the layout sweep
    // rewrites state.json, and the sidecar deletes would take a session dir
    // the registry no longer vouches for with them.
    if hub.sessions.get(session_id).is_none() {
        debug!(%session_id, "discard_session for unknown session; ignoring");
        return;
    }
    // Discard drops the registry record and can delete worktrees from disk —
    // the most destructive thing a client can ask for. It left no trail at
    // all, which made "the session vanished" impossible to attribute from a
    // log alone.
    info!(
        %session_id,
        cleanup_targets = cleanup.len(),
        remove_worktrees = cleanup.iter().filter(|c| c.remove_worktree).count(),
        "discard_session: begin"
    );
    let (members, has_per_session_worktree, session_label) = discard_snapshot(hub, session_id);
    let explicit_base = match session_spawn_base(hub, session_id) {
        SessionBase::Repo(base) => base,
        SessionBase::Standalone => None,
    };

    // Refuse the whole discard if any worktree it would remove is still in
    // use by another live session. The user must close the other session(s)
    // first, or discard while keeping the worktree.
    if has_per_session_worktree
        && let Some(blocked) = blocked_discard_message(hub, session_id, cleanup, &members)
    {
        let _ = out_tx.send(blocked);
        return;
    }

    // A background stop still running holds the session's folder as its
    // working directory, and may still be writing there.
    hub.copy_stops.wait(session_id).await;

    // Brief grace period before touching the filesystem. The typical
    // call sequence is stop_session → discard_session back-to-back, and
    // stop_session's pty.kill() is fire-and-forget — the actual
    // TerminateProcess hop runs through the tracer pipe asynchronously.
    // Without this pause, `git worktree remove --force` races the still-
    // dying child's file handles and fails on Windows. 250 ms covers
    // the typical kill propagation; the fs fallback in
    // `worktree_cleanup::remove_member` handles the rest.
    let wants_removal = cleanup
        .iter()
        .any(|a| a.remove_worktree && has_per_session_worktree);
    if wants_removal {
        tokio::time::sleep(KILL_GRACE).await;
    }

    // Track each removed member's immediate parent so we can prune the
    // now-empty anchor skeleton + wt.<branch-slug>/ wrapper once all
    // members of the group have been processed. A `HashSet` would dedupe
    // in O(1), but the typical N is 1–3 members so a Vec scan is cheaper
    // and keeps allocations bounded.
    let worktrees_root = hub.state.worktrees_dir();
    let mut member_parents: Vec<PathBuf> = Vec::new();
    let mut failures: Vec<protocol::WorktreeCleanupFailure> = Vec::new();
    for action in cleanup {
        if !action.remove_worktree || !has_per_session_worktree {
            continue;
        }
        let Some(member) = members.iter().find(|m| m.repo_id == action.repo_id) else {
            continue;
        };
        let repo = hub
            .state
            .with_persisted(|s| s.repos.iter().find(|r| r.id == member.repo_id).cloned());
        let Some(repo) = repo else {
            continue;
        };
        if is_repo_folder(member, std::slice::from_ref(&repo)) {
            info!(
                %session_id,
                folder = %member.worktree_path,
                "discard_session: member runs in its repo's own folder, not a worktree; left in place"
            );
            continue;
        }
        let repo_path = repo.path.clone();
        // Resolved while the session record is still intact, and only for the
        // mode that consults them.
        let targets = if matches!(action.branch, BranchCleanup::Auto | BranchCleanup::Unknown) {
            branch_fate::merge_targets(&hub.state, &repo, explicit_base.as_deref()).await
        } else {
            Vec::new()
        };
        let worktree_path = PathBuf::from(&member.worktree_path);
        match crate::worktree_cleanup::remove_member(Path::new(&repo_path), &worktree_path).await {
            crate::worktree_cleanup::CleanupOutcome::Removed => {
                // Gated to worktrees under the daemon's own root so a pinned
                // external worktree never loses its branch.
                if worktree_path.starts_with(&worktrees_root) {
                    reap_discarded_session_branch(
                        &repo_path,
                        &member.branch,
                        action.branch,
                        &targets,
                    )
                    .await;
                }
            }
            crate::worktree_cleanup::CleanupOutcome::StillOnDisk { reason } => {
                warn!(
                    %reason,
                    member = %worktree_path.display(),
                    "discard_session: worktree cleanup failed; member dir still on disk"
                );
                let locking_processes = probe_locking_processes(&worktree_path);
                failures.push(protocol::WorktreeCleanupFailure {
                    member_path: worktree_path.to_string_lossy().into_owned(),
                    repo_path: repo_path.clone(),
                    reason,
                    locking_processes,
                });
            }
        }
        if let Some(parent) = worktree_path.parent()
            && !member_parents.iter().any(|p| p == parent)
        {
            member_parents.push(parent.to_path_buf());
        }
    }
    for parent in &member_parents {
        crate::worktree_cleanup::prune_empty_ancestors(parent, &worktrees_root);
    }
    record_end(hub, session_id, SessionEnd::StoppedByUser);
    hub.sessions.delete_sidecar(session_id);
    hub.sessions.delete_session_dir(session_id);
    hub.sessions.remove(session_id);
    hub.live_lines.forget(session_id);
    close_session_panes(hub, session_id);

    if !failures.is_empty() {
        let _ = out_tx.send(DaemonMessage::WorktreeCleanupFailed {
            session_id: session_id.to_string(),
            session_label,
            failures,
        });
    }
}

/// [`stop_session`] for a session whose record still holds its live pty or
/// headless handle; one that holds none (stopped already, or gone) is left
/// as it is, with no orphan kill, no history entry and no record change.
/// Whether it stopped the session.
pub(crate) async fn stop_session_if_live(hub: &Hub, session_id: &str) -> bool {
    let mut pty = None;
    let mut headless_handle = None;
    // The handles are taken in the update that checks them, so the exit
    // watcher either took them first or finds them released.
    hub.sessions.update_if_changed(session_id, |r| {
        if r.pty.is_none() && r.headless.is_none() {
            return false;
        }
        r.status = protocol::SessionStatus::Stopped;
        r.clear_pending();
        r.background = false;
        pty = r.pty.take();
        headless_handle = r.take_headless();
        r.input_notifier = None;
        r.is_inactive = false;
        push_recent_action(r, "stopped by user".to_string());
        true
    });
    if pty.is_none() && headless_handle.is_none() {
        return false;
    }
    // Before the kill, so this wins over the exit watcher's `Exited`.
    record_end(hub, session_id, SessionEnd::StoppedByUser);
    if let Some(pty) = pty {
        pty.kill();
    }
    if let Some(h) = headless_handle {
        h.kill().await;
    }
    spawn_background_stop(hub, session_id);
    drop_stopped_files(hub, session_id);
    true
}

/// Stop session `session_id`: kill its process, start stopping the background
/// copies it leaves when a live process was ended, then drop its sidecar.
pub(crate) async fn stop_session(hub: &Hub, session_id: &str) -> anyhow::Result<()> {
    if kill_session(hub, session_id).await? {
        spawn_background_stop(hub, session_id);
    }
    drop_stopped_files(hub, session_id);
    Ok(())
}

/// Drop what a stopped session keeps on disk for a reattach: its sidecar and
/// its hook settings.
fn drop_stopped_files(hub: &Hub, session_id: &str) {
    hub.sessions.delete_sidecar(session_id);
    remove_hook_settings(hub, session_id);
}

/// Mark session `session_id` stopped and kill its process, answering whether
/// that ended a live one. While another stop or a park is still ending its
/// headless child, only waits for that end, and answers `false`.
async fn kill_session(hub: &Hub, session_id: &str) -> anyhow::Result<bool> {
    if hub.sessions.get(session_id).is_none() {
        return Err(anyhow!("unknown session: {session_id}"));
    }
    // Recorded before the kill, so this wins over the exit watcher's later
    // `Exited` for the same session.
    record_end(hub, session_id, SessionEnd::StoppedByUser);
    // Mark the session stopped BEFORE killing the child.
    //
    // The session's exit handling (`session::handle_exit`) also marks it
    // stopped, but *with* an exit code — and a client reads a
    // running-to-stopped transition carrying an exit code as a self-exit,
    // which for a worktree-less session means auto-discard. Killing first
    // leaves a window where the exit watcher's snapshot is the first
    // "stopped" the client ever sees, making a deliberate Stop
    // indistinguishable from a crash and silently discarding a session the
    // user only asked to stop. Claiming the transition here closes it: the
    // watcher's later update finds the status already stopped.
    //
    // The handles are taken in this same update, so the exit watcher either
    // ran first (and took the pty itself) or finds it released: a tracer lost
    // during the kill never reads as an unexpected loss.
    let mut pty = None;
    let mut headless_handle = None;
    let mut stopping = None;
    hub.sessions.update(session_id, |r| {
        r.status = protocol::SessionStatus::Stopped;
        // A stopped session has nothing left waiting on it.
        r.clear_pending();
        r.background = false;
        pty = r.pty.take();
        headless_handle = r.take_headless();
        if pty.is_none() && headless_handle.is_none() {
            stopping.clone_from(&r.headless_stopping);
        }
        r.input_notifier = None;
        r.is_inactive = false;
        push_recent_action(r, "stopped by user".to_string());
    });
    let had_live_handle = pty.is_some() || headless_handle.is_some();
    if let Some(pty) = pty {
        pty.kill();
    }
    if let Some(h) = headless_handle {
        h.kill().await;
    }
    if let Some(h) = stopping {
        // Another stop or a park is ending this child's process tree: ending
        // the child alone here would let its tasks escape that.
        h.kill().await;
        return Ok(false);
    }
    let mut ended_live = had_live_handle;
    if !had_live_handle {
        // Orphan session — neither PTY nor headless handle survived the
        // daemon restart. Read the sidecar to recover the pid and try a
        // best-effort kill. Without this, `stop_session` on an orphan
        // would mark daemon state as stopped but leave the underlying
        // agent / shell process running forever.
        match orphan::load_meta(&hub.dirs, session_id) {
            Ok(meta) => {
                ended_live = orphan::kill_pid(&meta);
                if ended_live {
                    tracing::info!(%session_id, pid = meta.pid, "killed orphan process");
                } else {
                    tracing::warn!(
                        %session_id,
                        pid = meta.pid,
                        "orphan kill returned false (pid gone, name mismatch, or signal denied)",
                    );
                }
            }
            Err(err) => {
                tracing::warn!(?err, %session_id, "no orphan sidecar to drive kill");
            }
        }
    }
    Ok(ended_live)
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "tests assert preconditions with expect/unwrap; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::history;
    use crate::history::test_support::{FakeExit, fake_pty, insert_live};
    use crate::pty::PtyExit;
    use crate::server::connection::{AuthKind, FetchRegistry, PTY_SESSION_BUDGET, stop_transfers};
    use crate::server::dispatch;
    use crate::server::recovery::discard_abandoned;
    use crate::server::test_support::{
        MemClient, appearance_registry, deepseek_options, deepseek_spawn, dispatch_all,
        dispatch_one, env_spawn, hello, idle_record, mem_session, messages_before_sentinel,
        next_message, only_update, publish_sentinel, repo_entry, snapshot_of, spawnless_test_hub,
        test_hub, test_peer, wait_until,
    };
    use agent_api::Agent;
    use agent_api::test_agent::{TestAgent, TestOptions};
    use chrono::Utc;
    use protocol::SessionStatus;
    use protocol::{SessionKind, SessionMode};
    use std::collections::HashMap;
    use tokio::sync::Mutex as AsyncMutex;

    /// A stop, a park or a drain that meets another one still ending the
    /// same headless child's processes.
    mod headless_overlap {
        use super::*;
        use crate::headless::test_support::{
            ChildWithTask, EndOnDrop, HANG_GUARD, child_with_task, runs, stamp_of,
        };
        use crate::history::test_support::{record, sidecar_gone, write_meta_for};

        /// Session `id`'s sidecar naming process `pid`, a `program`, which
        /// an orphan stop would end.
        fn write_sidecar(hub: &Hub, id: &str, pid: u32, program: &str) {
            write_meta_for(&hub.dirs, id);
            let mut meta = orphan::load_meta(&hub.dirs, id).expect("load meta");
            meta.pid = pid;
            meta.program_name = Some(program.to_owned());
            orphan::write_meta(&hub.dirs, &meta).expect("write meta");
        }

        /// A live headless session `id`, its child running one task.
        async fn live(hub: &Hub, id: &str) -> ChildWithTask {
            hub.sessions.insert(record(id, SessionMode::Headless));
            let child = child_with_task(&hub.sessions, &hub.dirs, id).await;
            hub.sessions
                .update(id, |r| r.headless = Some(Arc::clone(&child.handle)));
            let shell = if cfg!(windows) { "cmd" } else { "sh" };
            write_sidecar(hub, id, child.root.0, shell);
            child
        }

        /// Whether session `id` still holds the handle a stop took.
        fn stopping(hub: &Hub, id: &str) -> bool {
            let rec = hub.sessions.get(id).expect("still listed");
            crate::sync::lock(&rec).headless_stopping.is_some()
        }

        async fn in_time<T>(what: &str, wait: impl Future<Output = T>) -> T {
            let done = tokio::time::timeout(HANG_GUARD, wait).await;
            assert!(done.is_ok(), "hung: {what}");
            done.expect("it ended in time")
        }

        #[tokio::test]
        async fn a_second_stop_waits_for_the_first_and_ends_nothing_itself() {
            let (hub, _scratch) = test_hub("headless-stop-stop");
            let child = live(&hub, "s1").await;
            let mut first = Box::pin(stop_session(&hub, "s1"));
            assert!(futures::poll!(&mut first).is_pending(), "the first waits");
            assert!(stopping(&hub, "s1"));

            let mut second = Box::pin(kill_session(&hub, "s1"));
            assert!(futures::poll!(&mut second).is_pending(), "the second waits");
            assert!(runs(child.root), "the second ended the child alone");
            let ended_live = in_time("the second stop", second).await.expect("stop");
            assert!(!ended_live, "the first stop ended it");
            child.gone().await;

            in_time("the first stop", first).await.expect("stop");
            wait_until("the exit is recorded", || !stopping(&hub, "s1")).await;
            let rec = hub.sessions.get("s1").expect("still listed");
            assert_eq!(crate::sync::lock(&rec).exit_code, None);
        }

        #[tokio::test]
        async fn a_drain_waits_for_a_stop_under_way() {
            let (hub, _scratch) = test_hub("headless-stop-drain");
            let child = live(&hub, "s1").await;
            let mut stop = Box::pin(stop_session(&hub, "s1"));
            assert!(futures::poll!(&mut stop).is_pending(), "the stop waits");

            let mut drain = Box::pin(shutdown_all(&hub));
            assert!(futures::poll!(&mut drain).is_pending(), "the drain waits");
            in_time("the drain", drain).await;
            child.gone().await;
            in_time("the stop", stop).await.expect("stop");
        }

        #[tokio::test]
        async fn a_park_and_a_stop_wait_for_each_other_in_either_order() {
            let (hub, _scratch) = test_hub("headless-park-stop");
            let child = live(&hub, "s1").await;
            let mut park = Box::pin(park_session(&hub, "s1"));
            assert!(futures::poll!(&mut park).is_pending(), "the park waits");
            assert!(stopping(&hub, "s1"));
            let mut stop = Box::pin(kill_session(&hub, "s1"));
            assert!(futures::poll!(&mut stop).is_pending(), "the stop waits");
            assert!(!in_time("the stop", stop).await.expect("stop"));
            child.gone().await;
            in_time("the park", park).await;

            let child = live(&hub, "s2").await;
            let mut stop = Box::pin(stop_session(&hub, "s2"));
            assert!(futures::poll!(&mut stop).is_pending(), "the stop waits");
            let mut park = Box::pin(park_session(&hub, "s2"));
            assert!(futures::poll!(&mut park).is_pending(), "the park waits");
            in_time("the park", park).await;
            child.gone().await;
            in_time("the stop", stop).await.expect("stop");
        }

        /// Once the exit is recorded a stop ends what the sidecar names, as
        /// for any session without a handle.
        #[tokio::test]
        async fn a_stop_after_the_exit_was_recorded_ends_the_sidecars_process() {
            let (hub, _scratch) = test_hub("headless-stop-orphan");
            let child = live(&hub, "s1").await;
            in_time("the stop", stop_session(&hub, "s1"))
                .await
                .expect("stop");
            child.gone().await;
            wait_until("the exit is recorded", || !stopping(&hub, "s1")).await;
            sidecar_gone(&hub.dirs, "s1").await;

            let (program, args) = if cfg!(windows) {
                ("ping", ["-n", "603", "127.0.0.1"].as_slice())
            } else {
                ("sleep", ["603"].as_slice())
            };
            let mut left = std::process::Command::new(program)
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .spawn()
                .expect("spawn the orphan");
            let pid = left.id();
            let stamp = stamp_of(pid);
            let _guard = EndOnDrop(vec![(pid, stamp)]);
            write_sidecar(&hub, "s1", pid, program);
            assert!(kill_session(&hub, "s1").await.expect("stop"));
            tokio::task::spawn_blocking(move || left.wait())
                .await
                .expect("the wait runs")
                .expect("the orphan is waited on");
        }

        #[tokio::test]
        async fn a_stop_racing_or_after_the_childs_own_exit_returns_and_leaves_no_handle() {
            let (hub, _scratch) = test_hub("headless-exit-stop");
            let racing = live(&hub, "s1").await;
            racing.end_task();
            in_time("the racing stop", stop_session(&hub, "s1"))
                .await
                .expect("stop");
            racing.gone().await;
            wait_until("the racing stop's handle is let go", || {
                !stopping(&hub, "s1")
            })
            .await;

            let exited = live(&hub, "s2").await;
            exited.end_task();
            sidecar_gone(&hub.dirs, "s2").await;
            in_time("the stop after the exit", stop_session(&hub, "s2"))
                .await
                .expect("stop");
            assert!(!stopping(&hub, "s2"), "nothing is left to clear it");
        }
    }

    /// A discard that removes worktrees leaves a plain member's folder, the
    /// user's own, in place, even when the session's list names it, and
    /// still removes the git member's worktree.
    #[tokio::test]
    async fn a_discard_never_removes_a_plain_members_folder() {
        use crate::server::test_support::{git_init, git_ok, repo_entry_plain};
        let (hub, scratch) = test_hub("discard-plain-member");
        let web = scratch.path().join("web");
        let notes = scratch.path().join("notes");
        std::fs::create_dir_all(&web).expect("create the git repo");
        std::fs::create_dir_all(&notes).expect("create the plain folder");
        std::fs::write(notes.join("keep.txt"), "mine\n").expect("write the user's file");
        git_init(&web);
        git_ok(&web, &["commit", "--allow-empty", "-m", "seed"]);
        let web_tree = hub.state.worktrees_dir().join("wt.feat").join("web");
        git_ok(
            &web,
            &["worktree", "add", "-b", "feat", &web_tree.to_string_lossy()],
        );
        hub.state
            .mutate(|s| {
                s.repos.push(repo_entry("web", "web", &web));
                s.repos.push(repo_entry_plain("notes", "notes", &notes));
            })
            .expect("register the repos");
        let member = |id: &str, branch: &str, path: &Path| SessionMember {
            repo_id: id.to_owned(),
            repo_name: id.to_owned(),
            branch: branch.to_owned(),
            worktree_path: path.to_string_lossy().into_owned(),
            start_sha: None,
        };
        let mut record = idle_record("s1");
        record.kind = SessionKind::Workspace;
        record.status = SessionStatus::Stopped;
        record.members = vec![
            member("web", "feat", &web_tree),
            member("notes", "", &notes),
        ];
        // The list an older build recorded: every member, the plain one too.
        record.worktree_paths = record
            .members
            .iter()
            .map(|m| m.worktree_path.clone())
            .collect();
        record.spawn_config = Some(protocol::SpawnConfig {
            target: SpawnTarget::Workspace {
                workspace_id: "w1".to_owned(),
                branch_name: "feat".to_owned(),
                base_branch: None,
                use_worktree: true,
                worktree_reuse: protocol::WorktreeReusePolicy::Reuse,
                existing_worktrees: Vec::new(),
            },
            mode: SessionMode::Interactive,
            dangerously_skip_permissions: false,
            agent: None,
            extra_args: Vec::new(),
            extra_env: Vec::new(),
        });
        hub.sessions.insert(record);
        let cleanup: Vec<protocol::CleanupAction> = ["web", "notes"]
            .iter()
            .map(|id| protocol::CleanupAction {
                repo_id: (*id).to_owned(),
                remove_worktree: true,
                branch: BranchCleanup::Keep,
            })
            .collect();
        let (out_tx, _out_rx) = mpsc::unbounded_channel();

        discard_session(&hub, "s1", &cleanup, &out_tx).await;

        assert!(
            notes.join("keep.txt").is_file(),
            "the plain member's folder is the user's and stays"
        );
        assert!(!web_tree.exists(), "the git member's worktree is removed");
    }

    /// Output the PTY produced after the snapshot waits in its live receiver;
    /// the reply must still reach the client first. Multi-threaded, so a
    /// forwarder spawned before the reply is queued gets the chance to win.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scrollback_reply_precedes_live_output_and_echoes_the_request_id() {
        let (live_tx, live) = mpsc::unbounded_channel();
        live_tx.send(b"after".to_vec()).unwrap();
        let snap = ScrollbackSnapshot {
            data: b"history".to_vec(),
            truncated: true,
            live,
        };
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let (hub, _scratch) = test_hub("reply-precedes-output");
        let fwd = Forwarding {
            out_tx,
            lane: Arc::default(),
            sessions: Arc::clone(&hub.sessions),
            dirs: hub.dirs.clone(),
        };
        let old = tokio::spawn(std::future::pending::<()>());
        fwd.lane
            .forwarders
            .lock()
            .await
            .insert("s1".to_string(), old);

        reply_then_forward(snap, "s1", Some("req-1".to_string()), &fwd).await;

        let first = out_rx.recv().await.unwrap();
        assert!(
            matches!(
                &first,
                DaemonMessage::Scrollback {
                    session_id,
                    truncated: true,
                    request_id: Some(id),
                    forwarder_restarted: true,
                    ..
                } if session_id == "s1" && id == "req-1"
            ),
            "{first:?}"
        );
        let second = tokio::time::timeout(HANG_GUARD, out_rx.recv())
            .await
            .expect("hung: the new forwarder never sent the queued output")
            .unwrap();
        let expected = base64::engine::general_purpose::STANDARD.encode(b"after");
        assert!(
            matches!(&second, DaemonMessage::PtyOutput { data_b64, .. } if *data_b64 == expected),
            "{second:?}"
        );
        assert!(fwd.lane.forwarders.lock().await.contains_key("s1"));
    }

    /// 48 KiB of PTY output, 64 KiB as base64, ending in `tag` and a newline.
    fn tagged_chunk(tag: &str) -> Vec<u8> {
        let mut bytes = vec![b'.'; 48 * 1024 - tag.len() - 1];
        bytes.extend_from_slice(tag.as_bytes());
        bytes.push(b'\n');
        bytes
    }

    /// Chunks enough to take one session past its budget: 64 of them fill it.
    const TRIP_CHUNKS: usize = 80;

    /// Send chunks `range` of session `id` through its tracer side.
    async fn send_chunks(exit: &FakeExit, id: &str, range: std::ops::Range<usize>) {
        for i in range {
            exit.chunk(tagged_chunk(&format!("<{id}:{i}>"))).await;
        }
    }

    /// Let every task run until all of them wait, well inside the send
    /// timeout of a stalled pump.
    async fn settle() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    /// Live sessions `ids` in `hub`, and a connection served as `auth` (a
    /// tailnet one as an approved device) that attached each of them and then
    /// stopped reading. Returns the client, the task serving it, and each
    /// session's tracer side, in `ids` order.
    async fn stalled_client_attached_to(
        hub: &Hub,
        ids: &[&str],
        auth: AuthKind,
    ) -> (MemClient, tokio::task::JoinHandle<()>, Vec<FakeExit>) {
        let mut exits = Vec::new();
        for id in ids {
            let (pty, exit) = fake_pty();
            insert_live(&hub.sessions, &hub.dirs, idle_record(id), &pty);
            exits.push(exit);
        }
        let token = if let AuthKind::Tailnet(peer) = &auth {
            let (_, token) = crate::sync::lock(&hub.devices)
                .issue(peer, Utc::now())
                .expect("issue a device token");
            token
        } else {
            hub.auth_token.clone()
        };
        let (mut client, session) = mem_session(hub, auth);
        client.send(&hello(&token, None));
        let welcome = tokio::time::timeout(Duration::from_secs(60), client.next(true))
            .await
            .expect("the daemon answers the Hello");
        assert!(matches!(welcome, Some(DaemonMessage::Welcome { .. })));
        client.stall();
        for id in ids {
            client.send(&ClientMessage::LoadScrollback {
                session_id: (*id).to_owned(),
                request_id: Some(format!("attach-{id}")),
            });
        }
        settle().await;
        (client, session, exits)
    }

    /// Every message the daemon sends until it has been quiet for a second
    /// of virtual time, or until it closes the connection.
    async fn drain_until_quiet(client: &mut MemClient) -> Vec<DaemonMessage> {
        let mut messages = Vec::new();
        while let Ok(Some(message)) =
            tokio::time::timeout(Duration::from_secs(1), client.next(true)).await
        {
            messages.push(message);
        }
        messages
    }

    /// The `Scrollback`s for `id` without a request id: `(restarted, data)`.
    fn resyncs(messages: &[DaemonMessage], id: &str) -> Vec<(bool, Vec<u8>)> {
        messages
            .iter()
            .filter_map(|message| match message {
                DaemonMessage::Scrollback {
                    session_id,
                    data_b64,
                    request_id: None,
                    forwarder_restarted,
                    ..
                } if session_id == id => Some((*forwarder_restarted, decode(data_b64))),
                _ => None,
            })
            .collect()
    }

    fn decode(data_b64: &str) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(data_b64)
            .expect("valid base64")
    }

    /// What a client shows for `id` after `messages`: the last `Scrollback`
    /// it accepted, then every `PtyOutput` after it.
    fn client_view(messages: &[DaemonMessage], id: &str) -> Vec<u8> {
        let mut view = Vec::new();
        for message in messages {
            match message {
                DaemonMessage::Scrollback {
                    session_id,
                    data_b64,
                    ..
                } if session_id == id => view = decode(data_b64),
                DaemonMessage::PtyOutput {
                    session_id,
                    data_b64,
                } if session_id == id => view.extend(decode(data_b64)),
                _ => {}
            }
        }
        view
    }

    fn outputs_contain(messages: &[DaemonMessage], id: &str, tag: &str) -> bool {
        messages.iter().any(|message| {
            matches!(message, DaemonMessage::PtyOutput { session_id, data_b64 }
                if session_id == id && decode(data_b64).ends_with(format!("{tag}\n").as_bytes()))
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_never_reading_client_keeps_each_sessions_queue_bounded_and_the_connection_closes() {
        let (hub, _scratch) = test_hub("never-reading-client");
        // The bound, on a queue nothing drains.
        let (pty, exit) = fake_pty();
        insert_live(&hub.sessions, &hub.dirs, idle_record("s1"), &pty);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let lane: Arc<PtyLane> = Arc::default();
        load_scrollback_and_attach_forwarder(&hub, "s1", None, &out_tx, &lane).await;
        send_chunks(&exit, "s1", 0..TRIP_CHUNKS).await;
        settle().await;
        let mut queued = 0;
        while let Ok(message) = out_rx.try_recv() {
            if let DaemonMessage::PtyOutput { data_b64, .. } = message {
                queued += data_b64.len();
            }
        }
        assert!(
            queued <= PTY_SESSION_BUDGET,
            "{queued} bytes queued past the budget"
        );
        assert_eq!(lane.queued("s1"), queued, "the lane counts what is queued");

        // The connection, an approved tailnet device's: its stalled send
        // closes it.
        let tailnet = AuthKind::Tailnet(test_peer());
        let (_client, session, exits) = stalled_client_attached_to(&hub, &["s2"], tailnet).await;
        send_chunks(&exits[0], "s2", 0..TRIP_CHUNKS).await;
        tokio::time::timeout(Duration::from_secs(600), session)
            .await
            .expect("the stalled connection closes")
            .expect("the session did not panic");
        assert_eq!(
            *hub.client_count.borrow(),
            0,
            "the client count is released"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn pty_output_over_the_budget_resyncs_with_one_scrollback() {
        let (hub, _scratch) = test_hub("budget-resync");
        let (mut client, _session, exits) =
            stalled_client_attached_to(&hub, &["s1"], AuthKind::Local).await;
        send_chunks(&exits[0], "s1", 0..TRIP_CHUNKS).await;
        settle().await;
        client.resume();
        send_chunks(&exits[0], "s1", TRIP_CHUNKS..TRIP_CHUNKS + 3).await;
        let messages = drain_until_quiet(&mut client).await;

        let resynced = resyncs(&messages, "s1");
        assert_eq!(resynced.len(), 1, "one resync");
        assert!(resynced[0].0, "the resync restarts the forwarder");
        let last_tag = format!("<s1:{}>\n", TRIP_CHUNKS + 2);
        let view = client_view(&messages, "s1");
        assert!(
            view.ends_with(last_tag.as_bytes()),
            "output goes on after the resync"
        );

        client.send(&ClientMessage::LoadScrollback {
            session_id: "s1".to_owned(),
            request_id: Some("check".to_owned()),
        });
        let fresh = drain_until_quiet(&mut client).await;
        let fresh = client_view(&fresh, "s1");
        assert!(
            fresh.ends_with(last_tag.as_bytes()),
            "a fresh attach holds the last output"
        );
        assert!(
            view.ends_with(&fresh),
            "the client's view after the resync matches the scrollback file: {} vs {} bytes",
            view.len(),
            fresh.len()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_noisy_session_does_not_resync_a_quiet_one() {
        let (hub, _scratch) = test_hub("noisy-and-quiet");
        let (mut client, _session, exits) =
            stalled_client_attached_to(&hub, &["s1", "s2"], AuthKind::Local).await;
        send_chunks(&exits[1], "s2", 0..1).await;
        send_chunks(&exits[0], "s1", 0..TRIP_CHUNKS).await;
        settle().await;
        client.resume();
        send_chunks(&exits[1], "s2", 1..2).await;
        let messages = drain_until_quiet(&mut client).await;

        assert_eq!(
            resyncs(&messages, "s1").len(),
            1,
            "the noisy session resyncs"
        );
        assert!(
            resyncs(&messages, "s2").is_empty(),
            "the quiet one does not"
        );
        assert!(outputs_contain(&messages, "s2", "<s2:0>"));
        assert!(outputs_contain(&messages, "s2", "<s2:1>"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_load_scrollback_during_a_resync_supersedes_it() {
        let (hub, _scratch) = test_hub("load-during-resync");
        let (mut client, _session, exits) =
            stalled_client_attached_to(&hub, &["s1"], AuthKind::Local).await;
        send_chunks(&exits[0], "s1", 0..TRIP_CHUNKS).await;
        settle().await;
        client.send(&ClientMessage::LoadScrollback {
            session_id: "s1".to_owned(),
            request_id: Some("again".to_owned()),
        });
        settle().await;
        client.resume();
        send_chunks(&exits[0], "s1", TRIP_CHUNKS..TRIP_CHUNKS + 2).await;
        let messages = drain_until_quiet(&mut client).await;

        assert!(
            messages.iter().any(|message| matches!(message,
                DaemonMessage::Scrollback { request_id: Some(id), .. } if id == "again")),
            "the requester's reply arrives"
        );
        assert!(resyncs(&messages, "s1").is_empty(), "no id-less Scrollback");
        assert!(outputs_contain(
            &messages,
            "s1",
            &format!("<s1:{}>", TRIP_CHUNKS + 1)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_detach_during_a_resync_sends_nothing_after_it() {
        let (hub, _scratch) = test_hub("detach-during-resync");
        let (mut client, _session, exits) =
            stalled_client_attached_to(&hub, &["s1"], AuthKind::Local).await;
        send_chunks(&exits[0], "s1", 0..TRIP_CHUNKS).await;
        settle().await;
        client.send(&ClientMessage::Detach {
            session_id: "s1".to_owned(),
        });
        settle().await;
        client.resume();
        send_chunks(&exits[0], "s1", TRIP_CHUNKS..TRIP_CHUNKS + 2).await;
        let messages = drain_until_quiet(&mut client).await;

        assert!(
            resyncs(&messages, "s1").is_empty(),
            "no resync after the detach"
        );
        assert!(
            !outputs_contain(&messages, "s1", &format!("<s1:{TRIP_CHUNKS}>")),
            "no output after the detach"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_closing_mid_resync_leaves_no_task() {
        let (hub, _scratch) = test_hub("close-mid-resync");
        let (pty, exit) = fake_pty();
        insert_live(&hub.sessions, &hub.dirs, idle_record("s1"), &pty);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let lane: Arc<PtyLane> = Arc::default();
        let fetches: FetchRegistry = Arc::new(AsyncMutex::new(HashMap::new()));
        load_scrollback_and_attach_forwarder(&hub, "s1", None, &out_tx, &lane).await;
        send_chunks(&exit, "s1", 0..TRIP_CHUNKS).await;
        settle().await;

        // The connection's teardown, while the forwarder waits to resync.
        stop_transfers(&lane, &fetches, &Arc::default()).await;
        drop(out_tx);
        let closed = tokio::time::timeout(Duration::from_secs(600), async {
            while out_rx.recv().await.is_some() {}
        })
        .await;
        assert!(
            closed.is_ok(),
            "a forwarder still holds the connection's queue"
        );
        assert_eq!(Arc::strong_count(&lane), 1, "nothing else holds the lane");
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_exiting_mid_resync_gets_its_final_scrollback() {
        let (hub, _scratch) = test_hub("exit-mid-resync");
        let (mut client, _session, mut exits) =
            stalled_client_attached_to(&hub, &["s1"], AuthKind::Local).await;
        send_chunks(&exits[0], "s1", 0..TRIP_CHUNKS).await;
        settle().await;
        exits.remove(0).finish(PtyExit::Code(0)).await;
        settle().await;
        client.resume();
        let messages = drain_until_quiet(&mut client).await;

        let resynced = resyncs(&messages, "s1");
        assert_eq!(resynced.len(), 1, "one final Scrollback");
        assert!(!resynced[0].0, "no forwarder follows it");
        let last_tag = format!("<s1:{}>\n", TRIP_CHUNKS - 1);
        assert!(
            resynced[0].1.ends_with(last_tag.as_bytes()),
            "it holds the session's last output"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_resync_whose_snapshot_times_out_retries_and_keeps_forwarding() {
        let (hub, _scratch) = test_hub("resync-snapshot-timeout");
        let (mut client, _session, exits) =
            stalled_client_attached_to(&hub, &["s1"], AuthKind::Local).await;
        // The lifecycle task's snapshot channel, swapped for one the test
        // holds, so the resync's first request goes unanswered.
        let record = hub.sessions.get("s1").expect("s1 is live");
        let (held_tx, mut held_rx) = mpsc::unbounded_channel();
        let lifecycle_tx = crate::sync::lock(&record)
            .scrollback_snapshot_req
            .replace(held_tx)
            .expect("s1 has a lifecycle task");
        send_chunks(&exits[0], "s1", 0..TRIP_CHUNKS).await;
        settle().await;
        client.resume();

        let unanswered = tokio::time::timeout(Duration::from_secs(60), held_rx.recv())
            .await
            .expect("the resync asks for a snapshot")
            .expect("the request channel is open");
        crate::sync::lock(&record).scrollback_snapshot_req = Some(lifecycle_tx);
        tokio::time::sleep(SCROLLBACK_SNAPSHOT_TIMEOUT * 2).await;
        drop(unanswered);
        send_chunks(&exits[0], "s1", TRIP_CHUNKS..TRIP_CHUNKS + 3).await;
        let messages = drain_until_quiet(&mut client).await;

        let resynced = resyncs(&messages, "s1");
        assert_eq!(resynced.len(), 1, "one resync, from the retried snapshot");
        assert!(resynced[0].0, "the retried resync restarts the forwarder");
        let last_tag = format!("<s1:{}>\n", TRIP_CHUNKS + 2);
        assert!(
            client_view(&messages, "s1").ends_with(last_tag.as_bytes()),
            "output goes on after the resync"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_removed_session_mid_resync_gets_no_scrollback() {
        let (hub, _scratch) = test_hub("removed-mid-resync");
        let (mut client, _session, exits) =
            stalled_client_attached_to(&hub, &["s1"], AuthKind::Local).await;
        send_chunks(&exits[0], "s1", 0..TRIP_CHUNKS).await;
        settle().await;
        hub.sessions.remove("s1");
        settle().await;
        client.resume();
        let messages = drain_until_quiet(&mut client).await;

        assert!(
            resyncs(&messages, "s1").is_empty(),
            "a removed session gets no resync"
        );
    }

    /// Dispatch `msg` against `hub` without expecting a reply.
    async fn dispatch_silently(hub: &Hub, msg: ClientMessage) {
        dispatch_silently_as(hub, "c1", msg).await;
    }

    /// Dispatch `msg` against `hub` from the client `client_id` without
    /// expecting a reply.
    async fn dispatch_silently_as(hub: &Hub, client_id: &str, msg: ClientMessage) {
        let (out_tx, _out_rx) = mpsc::unbounded_channel();
        let (file_tx, _file_rx) = mpsc::channel(1);
        let pty_lane: Arc<PtyLane> = Arc::default();
        let fetches: FetchRegistry = Arc::new(AsyncMutex::new(HashMap::new()));
        let local = AuthKind::Local;
        let ctx = ConnCtx {
            out_tx: &out_tx,
            file_tx: &file_tx,
            pty_lane: &pty_lane,
            fetches: &fetches,
            tails: &Arc::default(),
            client_id,
            client_name: None,
            connection: 1,
            auth: &local,
        };
        dispatch(hub, msg, &ctx)
            .await
            .expect("a send-input dispatch succeeds");
    }

    /// A hub holding `s1`, idle with no process, its screen at 80x24.
    fn hub_with_screen(tag: &str) -> (Hub, crate::server::test_support::ScratchDir) {
        let (hub, scratch) = test_hub(tag);
        let mut rec = idle_record("s1");
        rec.screen = Some(Arc::new(std::sync::Mutex::new(crate::screen::Screen::new(
            80, 24,
        ))));
        hub.sessions.insert(rec);
        (hub, scratch)
    }

    fn resize(cols: u16, rows: u16, claim: bool) -> ClientMessage {
        ClientMessage::Resize {
            session_id: "s1".to_owned(),
            cols,
            rows,
            claim,
        }
    }

    /// Gives `s1` a PTY with no process behind it, so a resize has somewhere to
    /// go.
    fn attach_test_pty(hub: &Hub) {
        #[derive(Debug)]
        struct NoopKiller;
        impl portable_pty::ChildKiller for NoopKiller {
            fn kill(&mut self) -> std::io::Result<()> {
                Ok(())
            }
            fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
                Box::new(NoopKiller)
            }
        }
        let (producer, lifecycle_output) = crate::pty::PtyProducer::channel(16);
        let (input_tx, _input_rx) = mpsc::unbounded_channel();
        let (resize_tx, _resize_rx) = mpsc::unbounded_channel();
        let pty = Arc::new(crate::pty::PtyHandle::from_parts(
            crate::pty::PtyHandleParts {
                output: producer.output(),
                lifecycle_output,
                input_tx,
                resize_tx,
                killer: Box::new(NoopKiller),
                pid: None,
            },
        ));
        hub.sessions
            .update("s1", |rec| rec.pty = Some(Arc::clone(&pty)));
    }

    /// The size `s1`'s screen is at.
    fn screen_size(hub: &Hub) -> (u16, u16) {
        let rec = hub.sessions.get("s1").expect("s1 is registered");
        let screen = crate::sync::lock(&rec)
            .screen
            .clone()
            .expect("s1 has a screen");
        crate::sync::lock(&screen).size()
    }

    #[tokio::test]
    async fn the_first_resize_sizes_an_unsized_session() {
        let (hub, _scratch) = hub_with_screen("first-resize");
        dispatch_silently(&hub, resize(100, 30, false)).await;
        assert_eq!(
            screen_size(&hub),
            (100, 30),
            "an unclaimed resize sizes a session no client has sized"
        );
    }

    /// A client relaunched at a new size keeps its id and attaches unclaimed;
    /// the size it left behind is its own, so its new one replaces it.
    #[tokio::test]
    async fn an_unclaimed_resize_from_the_client_that_sized_the_session_applies() {
        let (hub, _scratch) = hub_with_screen("unclaimed-same-client");
        attach_test_pty(&hub);
        dispatch_silently(&hub, resize(100, 30, false)).await;
        dispatch_silently(&hub, resize(60, 20, false)).await;
        assert_eq!(
            screen_size(&hub),
            (60, 20),
            "the sizing client's unclaimed resize applies"
        );

        let (hub, _scratch) = hub_with_screen("unclaimed-after-own-claim");
        attach_test_pty(&hub);
        dispatch_silently(&hub, resize(100, 30, true)).await;
        dispatch_silently(&hub, resize(60, 20, false)).await;
        assert_eq!(
            screen_size(&hub),
            (60, 20),
            "an unclaimed resize after the same client's claim applies"
        );
    }

    #[tokio::test]
    async fn an_unclaimed_resize_from_another_client_is_still_ignored() {
        let (hub, _scratch) = hub_with_screen("unclaimed-other-client");
        attach_test_pty(&hub);
        dispatch_silently_as(&hub, "c1", resize(100, 30, false)).await;
        dispatch_silently_as(&hub, "c2", resize(60, 20, false)).await;
        assert_eq!(
            screen_size(&hub),
            (100, 30),
            "another client's unclaimed resize is ignored"
        );

        let (hub, _scratch) = hub_with_screen("unclaimed-other-after-claim");
        attach_test_pty(&hub);
        dispatch_silently_as(&hub, "c1", resize(100, 30, true)).await;
        dispatch_silently_as(&hub, "c2", resize(60, 20, false)).await;
        assert_eq!(
            screen_size(&hub),
            (100, 30),
            "another client's unclaimed resize after a claim is ignored"
        );
        dispatch_silently_as(&hub, "c2", resize(70, 22, true)).await;
        dispatch_silently_as(&hub, "c1", resize(60, 20, false)).await;
        assert_eq!(
            screen_size(&hub),
            (70, 22),
            "once another client claims, the first one's unclaimed resize is ignored"
        );
    }

    #[tokio::test]
    async fn a_claimed_resize_to_a_new_size_applies() {
        let (hub, _scratch) = hub_with_screen("claimed-resize");
        dispatch_silently(&hub, resize(100, 30, false)).await;
        dispatch_silently(&hub, resize(60, 20, true)).await;
        assert_eq!(screen_size(&hub), (60, 20), "a claim takes the size");
        dispatch_silently(&hub, resize(90, 25, true)).await;
        assert_eq!(screen_size(&hub), (90, 25), "another claim takes it again");
    }

    /// A claimed resize to the size the session's PTY already has sends nothing
    /// to the PTY: `ConPTY` answers every resize, an unchanged one included, with a
    /// full repaint of the screen.
    #[tokio::test]
    async fn a_claimed_resize_to_the_applied_size_does_not_resize_the_pty() {
        #[derive(Debug)]
        struct NoopKiller;
        impl portable_pty::ChildKiller for NoopKiller {
            fn kill(&mut self) -> std::io::Result<()> {
                Ok(())
            }
            fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
                Box::new(NoopKiller)
            }
        }
        let (hub, _scratch) = hub_with_screen("same-size-claim");
        let (producer, lifecycle_output) = crate::pty::PtyProducer::channel(16);
        let (input_tx, _input_rx) = mpsc::unbounded_channel();
        let (resize_tx, mut resize_rx) = mpsc::unbounded_channel();
        let pty = Arc::new(crate::pty::PtyHandle::from_parts(
            crate::pty::PtyHandleParts {
                output: producer.output(),
                lifecycle_output,
                input_tx,
                resize_tx,
                killer: Box::new(NoopKiller),
                pid: None,
            },
        ));
        hub.sessions
            .update("s1", |rec| rec.pty = Some(Arc::clone(&pty)));
        dispatch_silently(&hub, resize(77, 27, false)).await;
        dispatch_silently(&hub, resize(77, 27, true)).await;
        assert_eq!(
            resize_rx.try_recv().ok(),
            Some((77, 27)),
            "the first resize sizes the PTY"
        );
        assert!(
            resize_rx.try_recv().is_err(),
            "a claim at the applied size sends no second resize"
        );
        dispatch_silently(&hub, resize(77, 27, false)).await;
        dispatch_silently_as(&hub, "c2", resize(77, 27, true)).await;
        assert!(
            resize_rx.try_recv().is_err(),
            "neither the sizing client's unclaimed resize nor another client's claim \
             at the applied size sends a resize"
        );
        dispatch_silently_as(&hub, "c2", resize(60, 20, false)).await;
        assert_eq!(
            resize_rx.try_recv().ok(),
            Some((60, 20)),
            "a skipped claim still makes its client the one that sized the session"
        );
        dispatch_silently(&hub, resize(90, 25, true)).await;
        assert_eq!(
            resize_rx.try_recv().ok(),
            Some((90, 25)),
            "a claim at a new size still applies"
        );
    }

    /// A claimed resize before the session has a PTY sizes the screen but is not
    /// remembered as applied, so a later claim at that size still reaches the
    /// PTY once it exists.
    #[tokio::test]
    async fn a_resize_before_the_pty_exists_does_not_mark_the_size_applied() {
        #[derive(Debug)]
        struct NoopKiller;
        impl portable_pty::ChildKiller for NoopKiller {
            fn kill(&mut self) -> std::io::Result<()> {
                Ok(())
            }
            fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
                Box::new(NoopKiller)
            }
        }
        let (hub, _scratch) = hub_with_screen("no-pty-claim");
        dispatch_silently(&hub, resize(77, 27, true)).await;
        let (producer, lifecycle_output) = crate::pty::PtyProducer::channel(16);
        let (input_tx, _input_rx) = mpsc::unbounded_channel();
        let (resize_tx, mut resize_rx) = mpsc::unbounded_channel();
        let pty = Arc::new(crate::pty::PtyHandle::from_parts(
            crate::pty::PtyHandleParts {
                output: producer.output(),
                lifecycle_output,
                input_tx,
                resize_tx,
                killer: Box::new(NoopKiller),
                pid: None,
            },
        ));
        hub.sessions
            .update("s1", |rec| rec.pty = Some(Arc::clone(&pty)));
        dispatch_silently(&hub, resize(77, 27, true)).await;
        assert_eq!(
            resize_rx.try_recv().ok(),
            Some((77, 27)),
            "a claim at that size reaches the PTY once it exists"
        );
    }

    /// A press in the pane or an arrow key reaches the program and leaves its
    /// dialog up, so the session still needs the owner: only the agent's hook
    /// or the screen ends the prompt.
    #[tokio::test]
    async fn owner_input_leaves_a_hook_prompt_up() {
        use crate::history::test_support::{fake_pty, insert_live, record};
        // The bytes of a left press, its release, and Down, each sent as the
        // client sends them for an owner's gesture.
        for bytes in [
            &b"\x1b[<0;40;20M"[..],
            &b"\x1b[<0;40;20m"[..],
            &b"\x1b[B"[..],
        ] {
            let (hub, _scratch) = test_hub("owner-input-keeps-prompt");
            let (pty, _exit_tx) = fake_pty();
            insert_live(
                &hub.sessions,
                &hub.dirs,
                record("s1", SessionMode::Interactive),
                &pty,
            );
            hub.sessions.update("s1", |rec| {
                rec.hook_driven = true;
                rec.status = SessionStatus::AwaitingInput;
                rec.pending_input = Some(protocol::PendingInput::Other {
                    message: "approve?".to_owned(),
                });
            });
            dispatch_silently(
                &hub,
                ClientMessage::SendInput {
                    session_id: "s1".to_owned(),
                    data_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
                    automatic: false,
                },
            )
            .await;
            let snapshot = snapshot_of(&hub, "s1");
            assert_eq!(
                snapshot.status,
                SessionStatus::AwaitingInput,
                "{bytes:?} must leave the session awaiting input"
            );
            assert!(
                snapshot.pending_input.is_some(),
                "{bytes:?} must leave the pending prompt in place"
            );
        }
    }

    /// An owner key bumps the typing lane's owner epoch; the terminal's own
    /// reply does not, and neither takes the lane.
    #[tokio::test]
    async fn send_input_bumps_the_owner_epoch_only_for_an_owner_key() {
        use crate::history::test_support::{insert_live, record};
        let (hub, _scratch) = test_hub("send-input-owner-epoch");
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &hub.sessions,
            &hub.dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        let send = |bytes: &[u8], automatic: bool| ClientMessage::SendInput {
            session_id: "s1".to_owned(),
            data_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
            automatic,
        };
        dispatch_silently(&hub, send(b"\x1b[12;1R", true)).await;
        assert_eq!(
            pty.typing().owner_epoch(),
            0,
            "a terminal reply is no owner key"
        );
        dispatch_silently(&hub, send(b"y", false)).await;
        assert_eq!(
            pty.typing().owner_epoch(),
            1,
            "the owner's key bumps the epoch"
        );
        assert_eq!(pty.typing().holder(), None, "input never takes the lane");
    }

    /// The terminal's own replies never answer a hook-reported prompt.
    #[tokio::test]
    async fn automatic_input_leaves_a_hook_prompt_pending() {
        use crate::history::test_support::{fake_pty, insert_live, record};
        let (hub, _scratch) = test_hub("automatic-input-keeps");
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &hub.sessions,
            &hub.dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        hub.sessions.update("s1", |rec| {
            rec.hook_driven = true;
            rec.status = SessionStatus::AwaitingInput;
            rec.pending_input = Some(protocol::PendingInput::Other {
                message: "approve?".to_owned(),
            });
        });
        let data_b64 = base64::engine::general_purpose::STANDARD.encode(b"\x1b[12;1R");
        dispatch_silently(
            &hub,
            ClientMessage::SendInput {
                session_id: "s1".to_owned(),
                data_b64,
                automatic: true,
            },
        )
        .await;
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(
            snapshot.status,
            SessionStatus::AwaitingInput,
            "a terminal reply does not answer the prompt"
        );
        assert!(
            snapshot.pending_input.is_some(),
            "the pending prompt survives a terminal reply"
        );
    }

    /// A session with no hook events keeps exactly today's behaviour: input
    /// never touches its status or pending state.
    #[tokio::test]
    async fn owner_input_leaves_a_heuristic_prompt_alone() {
        use crate::history::test_support::{fake_pty, insert_live, record};
        let (hub, _scratch) = test_hub("owner-input-heuristic");
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &hub.sessions,
            &hub.dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        hub.sessions.update("s1", |rec| {
            rec.status = SessionStatus::AwaitingInput;
            rec.pending_input = Some(protocol::PendingInput::Other {
                message: "approve?".to_owned(),
            });
        });
        let data_b64 = base64::engine::general_purpose::STANDARD.encode(b"y");
        dispatch_silently(
            &hub,
            ClientMessage::SendInput {
                session_id: "s1".to_owned(),
                data_b64,
                automatic: false,
            },
        )
        .await;
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(
            snapshot.status,
            SessionStatus::AwaitingInput,
            "a heuristic prompt is the classifier's to clear"
        );
        assert!(
            snapshot.pending_input.is_some(),
            "the heuristic's pending input is untouched"
        );
    }

    #[tokio::test]
    async fn stop_then_exit_keeps_stopped_by_user() {
        use crate::history::test_support::{fake_pty, insert_live, record};
        use crate::pty::PtyExit;
        let (hub, _scratch) = test_hub("stop-then-exit");
        let (pty, exit_tx) = fake_pty();
        insert_live(
            &hub.sessions,
            &hub.dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        stop_session(&hub, "s1").await.expect("stop");
        // The exit watcher deletes meta.json as its last step, so a fresh one
        // tells the test when the watcher has finished.
        let meta = orphan::meta_from_record(
            "s1".to_string(),
            1,
            "s1".to_string(),
            SessionKind::Standalone,
            SessionMode::Interactive,
            Vec::new(),
            Utc::now(),
            None,
            None,
            Some(agent_registry::default_agent()),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("build meta");
        orphan::write_meta(&hub.dirs, &meta).expect("write meta");
        exit_tx.send(PtyExit::Code(0)).expect("report the exit");
        // The exit watcher's last step drops the sidecar.
        crate::history::test_support::sidecar_gone(&hub.dirs, "s1").await;
        let entries = history::read_all(&hub.dirs);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].end, SessionEnd::StoppedByUser);
    }

    #[tokio::test]
    async fn discard_writes_stopped_by_user() {
        use crate::history::test_support::record;
        let (hub, _scratch) = test_hub("discard-history");
        hub.sessions.insert(record("s1", SessionMode::PlainShell));
        let (out_tx, _out_rx) = mpsc::unbounded_channel();
        discard_session(&hub, "s1", &[], &out_tx).await;
        assert!(hub.sessions.get("s1").is_none(), "the session is gone");
        let entries = history::read_all(&hub.dirs);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].session_id, "s1");
        assert_eq!(entries[0].end, SessionEnd::StoppedByUser);
    }

    /// The spawn-time sidecar is built from a snapshot taken before the
    /// session's first status tick; the sync right after the write must leave
    /// the status that actually reached the record on disk.
    #[tokio::test]
    async fn spawn_sidecar_sync_picks_up_a_status_change() {
        use crate::history::test_support::record;
        let (hub, _scratch) = test_hub("spawn-sidecar-sync");
        hub.sessions.insert(record("s1", SessionMode::Interactive));
        let mut meta = orphan::meta_from_record(
            "s1".to_string(),
            1,
            "s1".to_string(),
            SessionKind::Standalone,
            SessionMode::Interactive,
            Vec::new(),
            Utc::now(),
            None,
            None,
            Some(agent_registry::default_agent()),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("build meta");
        meta.status = Some(SessionStatus::Working);
        meta.status_since =
            Some(chrono::DateTime::from_timestamp(1_600_000_000, 0).expect("a fixed stamp"));

        // The first status tick lands after the snapshot was taken, and its own
        // sync found no sidecar to update.
        hub.sessions.update("s1", |rec| {
            rec.status = SessionStatus::AwaitingInput;
        });

        write_meta_then_sync(&hub, &meta);

        let loaded = orphan::load_meta(&hub.dirs, "s1").expect("load meta");
        assert_eq!(loaded.status, Some(SessionStatus::AwaitingInput));
        let live = hub
            .sessions
            .snapshots()
            .into_iter()
            .next()
            .expect("the record");
        assert_eq!(loaded.status_since, live.status_since);
    }

    /// A discard for a session the registry no longer holds — the client's
    /// pane close racing its own auto-discard — must leave the disk alone.
    #[tokio::test]
    async fn discard_of_unknown_session_is_a_no_op() {
        let (hub, _scratch) = test_hub("discard-unknown");
        hub.state.mutate(|_| ()).expect("persist state.json");
        // A sidecar left behind by a session the registry no longer lists.
        let stray = hub.dirs.sessions_dir.join("ghost");
        std::fs::create_dir_all(&stray).expect("create stray session dir");
        std::fs::write(stray.join("meta.json"), b"{}").expect("write stray meta");
        let before = std::fs::read(&hub.dirs.state_file).expect("read state.json");
        let before_mtime = std::fs::metadata(&hub.dirs.state_file)
            .and_then(|m| m.modified())
            .expect("state.json mtime");

        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        discard_session(&hub, "ghost", &[], &out_tx).await;

        assert!(
            out_rx.try_recv().is_err(),
            "an unknown session produces no reply"
        );
        assert!(
            stray.join("meta.json").is_file(),
            "the stray sidecar survives"
        );
        assert_eq!(
            std::fs::read(&hub.dirs.state_file).expect("read state.json"),
            before,
            "state.json keeps its contents"
        );
        assert_eq!(
            std::fs::metadata(&hub.dirs.state_file)
                .and_then(|m| m.modified())
                .expect("state.json mtime"),
            before_mtime,
            "state.json is not rewritten"
        );
        assert!(
            crate::history::read_one(&hub.dirs, "ghost").is_none(),
            "no history entry for a session that never existed"
        );
    }

    #[tokio::test]
    async fn drained_shutdown_writes_daemon_shutdown() {
        use crate::history::test_support::{fake_pty, insert_live, record};
        let (hub, _scratch) = test_hub("shutdown-history");
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &hub.sessions,
            &hub.dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        shutdown_all(&hub).await;
        let entries = history::read_all(&hub.dirs);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].end, SessionEnd::DaemonShutdown);
    }

    #[tokio::test]
    async fn park_writes_stopped_by_user() {
        use crate::history::test_support::{fake_pty, insert_live, record};
        let (hub, _scratch) = test_hub("park-history");
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &hub.sessions,
            &hub.dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        park_session(&hub, "s1").await;
        let entries = history::read_all(&hub.dirs);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].end, SessionEnd::StoppedByUser);
    }

    /// A stopped session drops the hook prompt it was waiting on: nothing
    /// is left to answer once the process is gone.
    #[tokio::test]
    async fn a_stopped_session_drops_its_pending_input() {
        use crate::history::test_support::{fake_pty, insert_live, record};
        let (hub, _scratch) = test_hub("stop-drops-pending");
        let (pty, _exit_tx) = fake_pty();
        let mut rec = record("s1", SessionMode::Interactive);
        rec.status = SessionStatus::AwaitingInput;
        rec.pending_input = Some(protocol::PendingInput::Permission {
            tool_name: "Bash".to_owned(),
            summary: "cargo build".to_owned(),
        });
        rec.hook_driven = true;
        rec.background = true;
        insert_live(&hub.sessions, &hub.dirs, rec, &pty);
        stop_session(&hub, "s1").await.expect("stop");
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(snapshot.status, SessionStatus::Stopped);
        assert_eq!(
            snapshot.pending_input, None,
            "the prompt left with the stop"
        );
        assert!(!snapshot.background, "no background work outlives the stop");
    }

    /// A parked session drops its prompt the same way: it keeps its record
    /// for Resume, but nothing is waiting on it.
    #[tokio::test]
    async fn a_parked_session_drops_its_pending_input() {
        use crate::history::test_support::{fake_pty, insert_live, record};
        let (hub, _scratch) = test_hub("park-drops-pending");
        let (pty, _exit_tx) = fake_pty();
        let mut rec = record("s1", SessionMode::Interactive);
        rec.status = SessionStatus::AwaitingInput;
        rec.pending_input = Some(protocol::PendingInput::Permission {
            tool_name: "Bash".to_owned(),
            summary: "cargo build".to_owned(),
        });
        rec.hook_driven = true;
        insert_live(&hub.sessions, &hub.dirs, rec, &pty);
        park_session(&hub, "s1").await;
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(snapshot.status, SessionStatus::Stopped);
        assert_eq!(
            snapshot.pending_input, None,
            "the prompt left with the park"
        );
    }

    #[tokio::test]
    async fn stop_session_sends_no_attention() {
        use crate::history::test_support::{fake_pty, insert_live, record};
        use crate::pty::PtyExit;
        let (hub, _scratch) = test_hub("stop-no-attention");
        let (pty, exit_tx) = fake_pty();
        insert_live(
            &hub.sessions,
            &hub.dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        let mut events = hub.sessions.subscribe();
        let sent = dispatch_all(
            &hub,
            ClientMessage::StopSession {
                session_id: "s1".to_owned(),
                cleanup: Vec::new(),
            },
        )
        .await;
        assert!(
            !sent
                .iter()
                .any(|msg| matches!(msg, DaemonMessage::Attention { .. })),
            "a user stop asks for no attention: {sent:?}"
        );
        exit_tx
            .send(PtyExit::Code(1))
            .expect("deliver the kill's exit");
        // The watcher's update, attention and sidecar delete run in one poll
        // with no await between them, so on this current-thread runtime any
        // attention has gone out once the update shows.
        let watcher_ran = || {
            hub.sessions
                .get("s1")
                .is_some_and(|rec| crate::sync::lock(&rec).scrollback_snapshot_req.is_none())
        };
        wait_until("the exit watcher", watcher_ran).await;
        while let Ok(event) = events.try_recv() {
            assert!(
                !matches!(event, SessionEvent::Attention { .. }),
                "the kill's exit asks for no attention: {event:?}"
            );
        }
        let snapshot = snapshot_of(&hub, "s1");
        assert_eq!(snapshot.status, SessionStatus::Stopped);
        assert_eq!(snapshot.exit_code, None);
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong target shape fails the test loudly")]
    async fn restart_duplicate_pins_the_source_worktree() {
        let (hub, scratch) = spawnless_test_hub("restart-pin");
        hub.state
            .mutate(|s| {
                s.repos
                    .push(repo_entry("r1", "r1", &scratch.path().join("repo")));
            })
            .expect("register repo");
        let elsewhere = scratch
            .path()
            .join("old-root")
            .join("wt.silly-gecko")
            .join("r1")
            .to_string_lossy()
            .into_owned();
        let target = SpawnTarget::Single {
            repo_id: "r1".to_owned(),
            branch_name: "wt/silly-gecko".to_owned(),
            base_branch: Some("main".to_owned()),
            use_worktree: true,
            checkout_strategy: None,
            worktree_reuse: protocol::WorktreeReusePolicy::Reuse,
            existing_worktree: None,
        };
        let mut source = idle_record("src");
        source.members = vec![SessionMember {
            repo_id: "r1".to_owned(),
            repo_name: "r1".to_owned(),
            branch: "wt/silly-gecko".to_owned(),
            worktree_path: elsewhere.clone(),
            start_sha: None,
        }];
        source.spawn_config = Some(protocol::SpawnConfig::from_request(&env_spawn(
            target,
            SessionMode::Interactive,
            Vec::new(),
            None,
        )));
        hub.sessions.insert(source);
        let request = duplicate_request(&hub, "src", true)
            .await
            .expect("a restart reruns the source's config");
        match request.target {
            SpawnTarget::Single {
                branch_name,
                existing_worktree,
                ..
            } => {
                assert_eq!(branch_name, "wt/silly-gecko");
                assert_eq!(
                    existing_worktree.as_deref(),
                    Some(elsewhere.as_str()),
                    "pinned to the folder the source ran in"
                );
            }
            other => panic!("expected a single target, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn restart_refuses_while_the_stopped_child_is_still_dying() {
        use crate::history::test_support::{fake_pty, insert_live, record};
        let (hub, _scratch) = test_hub("restart-still-stopping");
        let (pty, _exit_tx) = fake_pty();
        insert_live(
            &hub.sessions,
            &hub.dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        hub.sessions.update("s1", |rec| {
            rec.status = SessionStatus::Stopped;
            rec.pty = None;
        });
        let err = duplicate_request(&hub, "s1", true)
            .await
            .expect_err("the stopped child has not exited");
        assert_eq!(
            err.to_string(),
            "The session is still stopping; try Restart again in a moment."
        );
    }

    #[tokio::test]
    async fn a_rerun_that_resumes_marks_the_source_recovered() {
        let (hub, _scratch) = test_hub("rerun-marks-recovered");
        hub.sessions.insert(idle_record("src"));
        record_end(&hub, "src", SessionEnd::StoppedByUser);
        let recovered = || {
            history::read_one(&hub.dirs, "src")
                .expect("the source's history entry")
                .recovered_at
        };
        finish_rerun(&hub, "src", false);
        assert_eq!(
            recovered(),
            None,
            "a fresh conversation leaves Recover alone"
        );
        finish_rerun(&hub, "src", true);
        assert!(
            recovered().is_some(),
            "Recover must not resume it a second time"
        );
    }

    #[tokio::test]
    async fn tracer_lost_after_user_stop_does_not_abandon() {
        use crate::history::test_support::{fake_pty, insert_live, record, write_meta_for};
        use crate::pty::PtyExit;
        let (hub, _scratch) = test_hub("stop-then-lost");
        let (pty, exit_tx) = fake_pty();
        insert_live(
            &hub.sessions,
            &hub.dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        write_meta_for(&hub.dirs, "s1");
        stop_session(&hub, "s1").await.expect("stop");
        exit_tx.send(PtyExit::TracerLost).expect("report the loss");
        // Only the exit watcher drops the scrollback request (a stop leaves
        // it), so this waits for the watcher to have run.
        let watcher_ran = || {
            hub.sessions
                .get("s1")
                .is_some_and(|rec| crate::sync::lock(&rec).scrollback_snapshot_req.is_none())
        };
        // The exit watcher ends a stopped session like any exit.
        wait_until("the exit watcher", watcher_ran).await;
        let rec = hub.sessions.get("s1").expect("still listed");
        assert!(!crate::sync::lock(&rec).is_abandoned);
        assert!(
            orphan::load_meta(&hub.dirs, "s1").is_err(),
            "a stopped session's sidecar is deleted"
        );
        let entries = history::read_all(&hub.dirs);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].end, SessionEnd::StoppedByUser);
    }

    #[tokio::test]
    async fn dismiss_after_tracer_loss_keeps_tracer_lost_history() {
        use crate::history::test_support::{fake_pty, insert_live, record, write_meta_for};
        use crate::pty::PtyExit;
        let (hub, _scratch) = test_hub("lost-then-dismiss");
        let (pty, exit_tx) = fake_pty();
        insert_live(
            &hub.sessions,
            &hub.dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        write_meta_for(&hub.dirs, "s1");
        exit_tx.send(PtyExit::TracerLost).expect("report the loss");
        let abandoned = || {
            hub.sessions
                .get("s1")
                .is_some_and(|rec| crate::sync::lock(&rec).is_abandoned)
        };
        wait_until("the session to be abandoned", abandoned).await;
        discard_abandoned(&hub, "s1");
        assert!(hub.sessions.get("s1").is_none(), "dismissed");
        let entries = history::read_all(&hub.dirs);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].end, SessionEnd::TracerLost);
    }

    /// A backstop for the waits below: a passing run never reaches it.
    const HANG_GUARD: Duration = Duration::from_secs(300);

    /// More chunks than tokio's cooperative budget of 128, fewer than the
    /// lifecycle queue's 256.
    const TRAILING_CHUNKS: usize = 200;

    /// A live `s1` on `hub` with its own `pty` reference dropped, so only the
    /// record and the tracer side keep it, and a client's `live` receiver
    /// from a snapshot taken before any output.
    async fn live_session_with_client(
        hub: &Hub,
    ) -> (
        history::test_support::FakeExit,
        mpsc::UnboundedReceiver<Vec<u8>>,
    ) {
        use crate::history::test_support::{fake_pty, insert_live, record};
        let (pty, exit_tx) = fake_pty();
        insert_live(
            &hub.sessions,
            &hub.dirs,
            record("s1", SessionMode::Interactive),
            &pty,
        );
        drop(pty);
        let snap_tx = hub
            .sessions
            .get("s1")
            .and_then(|rec| crate::sync::lock(&rec).scrollback_snapshot_req.clone())
            .expect("a live session takes snapshot requests");
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        snap_tx.send(reply_tx).expect("the lifecycle task is alive");
        let snap = tokio::time::timeout(HANG_GUARD, reply_rx)
            .await
            .expect("hung: no snapshot reply")
            .expect("a snapshot reply");
        (exit_tx, snap.live)
    }

    /// Sends `<0>`, `<1>`, … without yielding and returns the bytes sent.
    async fn send_numbered_chunks(exit_tx: &history::test_support::FakeExit) -> Vec<u8> {
        tokio::task::unconstrained(async {
            let mut sent = Vec::new();
            for seq in 0..TRAILING_CHUNKS {
                let chunk = format!("<{seq}>").into_bytes();
                sent.extend_from_slice(&chunk);
                exit_tx.chunk(chunk).await;
            }
            sent
        })
        .await
    }

    /// Waits for the next update that reports `s1` stopped.
    async fn wait_for_stopped(events: &mut tokio::sync::broadcast::Receiver<SessionEvent>) {
        let stopped = async {
            loop {
                match events.recv().await {
                    Ok(SessionEvent::Updated(snap, _))
                        if snap.id == "s1" && snap.status == protocol::SessionStatus::Stopped =>
                    {
                        return;
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        std::future::pending::<()>().await;
                    }
                }
            }
        };
        tokio::time::timeout(HANG_GUARD, stopped)
            .await
            .expect("hung: the session never read Stopped");
    }

    /// Waits for a client's `live` receiver to close.
    async fn wait_for_live_closed(live: &mut mpsc::UnboundedReceiver<Vec<u8>>) {
        tokio::time::timeout(HANG_GUARD, async { while live.recv().await.is_some() {} })
            .await
            .expect("hung: the client's live receiver never closed");
    }

    /// A discard sent as the session reads `Stopped` leaves no session dir:
    /// no output still on its way recreates it.
    #[tokio::test]
    async fn a_discard_after_the_exit_leaves_no_session_dir() {
        let (hub, _scratch) = test_hub("discard-after-exit");
        let (exit_tx, mut live) = live_session_with_client(&hub).await;
        let mut events = hub.sessions.subscribe();
        send_numbered_chunks(&exit_tx).await;
        tokio::task::unconstrained(exit_tx.finish(crate::pty::PtyExit::Code(0))).await;

        wait_for_stopped(&mut events).await;
        dispatch_silently(
            &hub,
            ClientMessage::DiscardSession {
                session_id: "s1".to_owned(),
                cleanup: Vec::new(),
            },
        )
        .await;
        wait_for_live_closed(&mut live).await;

        assert!(
            !hub.dirs.sessions_dir.join("s1").exists(),
            "the discarded session's dir is gone"
        );
    }

    /// A `LoadScrollback` sent as the session reads `Stopped` gets every
    /// chunk the session sent before its exit.
    #[tokio::test]
    async fn load_scrollback_after_the_exit_has_every_chunk() {
        let (hub, _scratch) = test_hub("load-after-exit");
        let (exit_tx, _live) = live_session_with_client(&hub).await;
        let mut events = hub.sessions.subscribe();
        let sent = send_numbered_chunks(&exit_tx).await;
        tokio::task::unconstrained(exit_tx.finish(crate::pty::PtyExit::Code(0))).await;

        wait_for_stopped(&mut events).await;
        let replies = dispatch_all(
            &hub,
            ClientMessage::LoadScrollback {
                session_id: "s1".to_owned(),
                request_id: None,
            },
        )
        .await;

        let data = replies
            .iter()
            .find_map(|msg| match msg {
                DaemonMessage::Scrollback { data_b64, .. } => Some(
                    base64::engine::general_purpose::STANDARD
                        .decode(data_b64)
                        .expect("the reply's data is base64"),
                ),
                _ => None,
            })
            .expect("a Scrollback reply");
        assert_eq!(
            String::from_utf8_lossy(&data),
            String::from_utf8_lossy(&sent),
            "the scrollback a client loads once the session reads Stopped"
        );
    }

    /// Stop then Discard back to back, with output still queued behind them,
    /// leaves no session dir: the lifecycle task writes nothing for a
    /// session whose dir was deleted.
    #[tokio::test]
    async fn stop_then_discard_leaves_no_session_dir() {
        let (hub, _scratch) = test_hub("stop-then-discard");
        let (exit_tx, mut live) = live_session_with_client(&hub).await;
        stop_session(&hub, "s1").await.expect("stop");
        send_numbered_chunks(&exit_tx).await;
        let (out_tx, _out_rx) = mpsc::unbounded_channel();
        discard_session(&hub, "s1", &[], &out_tx).await;
        tokio::task::unconstrained(exit_tx.finish(crate::pty::PtyExit::Code(0))).await;

        wait_for_live_closed(&mut live).await;

        assert!(
            !hub.dirs.sessions_dir.join("s1").exists(),
            "the discarded session's dir is gone"
        );
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a missing broadcast fails the test loudly")]
    async fn set_session_busy_excluded_updates_the_registry_and_broadcasts() {
        let (hub, _scratch) = test_hub("busy-excluded-set");
        hub.sessions.insert(idle_record("s1"));
        let mut events = hub.sessions.subscribe();
        for excluded in [true, false] {
            let sent = dispatch_all(
                &hub,
                ClientMessage::SetSessionBusyExcluded {
                    session_id: "s1".to_owned(),
                    excluded,
                },
            )
            .await;
            assert!(sent.is_empty(), "the broadcast is the answer: {sent:?}");
            let rec = hub.sessions.get("s1").expect("s1 is registered");
            assert_eq!(crate::sync::lock(&rec).busy_excluded, excluded);
            let Ok(SessionEvent::Updated(snap, None)) = events.try_recv() else {
                panic!("expected a SessionUpdated broadcast for excluded = {excluded}");
            };
            assert_eq!(snap.busy_excluded, excluded);
        }
    }

    #[tokio::test]
    async fn set_session_busy_excluded_for_an_unknown_session_answers_like_rename() {
        let (hub, _scratch) = test_hub("busy-excluded-unknown");
        let renamed = dispatch_all(
            &hub,
            ClientMessage::RenameSession {
                session_id: "ghost".to_owned(),
                label: Some("x".to_owned()),
            },
        )
        .await;
        let excluded = dispatch_all(
            &hub,
            ClientMessage::SetSessionBusyExcluded {
                session_id: "ghost".to_owned(),
                excluded: true,
            },
        )
        .await;
        assert!(
            renamed.is_empty(),
            "a rename of an unknown session: {renamed:?}"
        );
        assert!(
            excluded.is_empty(),
            "answers as a rename does: {excluded:?}"
        );
        assert!(hub.sessions.get("ghost").is_none(), "no session is made");
    }

    #[test]
    fn carried_busy_excluded_is_the_sources_flag_only_when_carried() {
        let (sessions, _dirs) = appearance_registry("busy-carry");
        sessions.update("s1", |rec| rec.busy_excluded = true);
        assert!(
            !carried_busy_excluded(&sessions, "s1", false),
            "a Duplicate starts counted"
        );
        assert!(
            carried_busy_excluded(&sessions, "s1", true),
            "a Restart or Resume keeps the flag"
        );
        assert!(!carried_busy_excluded(&sessions, "ghost", true));
    }

    #[tokio::test]
    async fn duplicate_keeps_a_deepseek_provider() {
        let (hub, scratch) = spawnless_test_hub("duplicate-deepseek");
        let target = SpawnTarget::Standalone {
            cwd: Some(scratch.path().to_string_lossy().into_owned()),
            add_dirs: Vec::new(),
        };
        let mut source = idle_record("source");
        source.spawn_config = Some(protocol::SpawnConfig::from_request(&deepseek_spawn(
            target,
            SessionMode::Interactive,
            Vec::new(),
            None,
        )));
        hub.sessions.insert(source);
        let request = duplicate_request(&hub, "source", false)
            .await
            .expect("source can be duplicated");
        assert_eq!(
            request.agent.map(|selection| selection.options),
            Some(deepseek_options())
        );
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong target shape fails the test loudly")]
    async fn restart_duplicate_keeps_the_source_branch() {
        let (hub, _scratch) = spawnless_test_hub("restart-same-checkout");
        let target = SpawnTarget::Single {
            repo_id: "r1".to_owned(),
            branch_name: "wt/silly-gecko".to_owned(),
            base_branch: Some("main".to_owned()),
            use_worktree: true,
            checkout_strategy: None,
            worktree_reuse: protocol::WorktreeReusePolicy::Reuse,
            existing_worktree: None,
        };
        let mut source = idle_record("src");
        source.spawn_config = Some(protocol::SpawnConfig::from_request(&env_spawn(
            target,
            SessionMode::Interactive,
            Vec::new(),
            None,
        )));
        hub.sessions.insert(source);
        let request = duplicate_request(&hub, "src", true)
            .await
            .expect("a restart reruns the source's config");
        match request.target {
            SpawnTarget::Single {
                branch_name,
                worktree_reuse,
                use_worktree,
                ..
            } => {
                assert_eq!(branch_name, "wt/silly-gecko", "the source's branch");
                assert_eq!(worktree_reuse, protocol::WorktreeReusePolicy::Reuse);
                assert!(use_worktree);
            }
            other => panic!("expected a single target, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_duplicate_carries_no_lineage() {
        let (hub, _scratch) = spawnless_test_hub("duplicate-no-lineage");
        let mut source = idle_record("src");
        source.spawn_config = Some(protocol::SpawnConfig::from_request(&env_spawn(
            SpawnTarget::Standalone {
                cwd: Some(hub.dirs.config.to_string_lossy().into_owned()),
                add_dirs: Vec::new(),
            },
            SessionMode::Interactive,
            Vec::new(),
            None,
        )));
        source.resumed_from = vec!["predecessor-of-src".to_owned()];
        hub.sessions.insert(source);

        for same_checkout in [false, true] {
            let request = duplicate_request(&hub, "src", same_checkout)
                .await
                .expect("a duplicate reruns the source's config");
            let json = serde_json::to_string(&request).expect("encode the request");
            assert!(
                !json.contains("predecessor-of-src"),
                "same_checkout {same_checkout}: {json}"
            );
        }
        assert!(
            crate::server::spawn::SpawnExtras::default()
                .resumed_from
                .is_empty(),
            "and the plain spawn path a duplicate takes names no predecessor"
        );
    }

    /// A Restart or Resume of a Claude session continues its conversation
    /// while the transcript exists; a Duplicate never does.
    #[tokio::test]
    async fn restart_duplicate_resumes_the_conversation_while_its_transcript_exists() {
        let (hub, scratch) = spawnless_test_hub("restart-resume");
        let folder = scratch.path().join("work").to_string_lossy().into_owned();
        let target = SpawnTarget::Standalone {
            cwd: Some(folder.clone()),
            add_dirs: Vec::new(),
        };
        let home = scratch.path().join("claude-home");
        let mut source = idle_record("src");
        source.conversation_id = Some("conv-1".to_owned());
        source.spawn_config = Some(protocol::SpawnConfig::from_request(&env_spawn(
            target,
            SessionMode::Interactive,
            vec![("CLAUDE_CONFIG_DIR".to_owned(), home.display().to_string())],
            None,
        )));
        hub.sessions.insert(source);
        let resumed = |same_checkout| {
            let hub = &hub;
            async move {
                duplicate_request(hub, "src", same_checkout)
                    .await
                    .expect("src can be rerun")
                    .resume_conversation
            }
        };

        assert_eq!(
            resumed(true).await,
            None,
            "no transcript: a fresh conversation"
        );
        let project = home
            .join("projects")
            .join(agent_claude::encode_project_dir(&folder));
        std::fs::create_dir_all(&project).expect("create the transcript folder");
        std::fs::write(project.join("conv-1.jsonl"), "{}\n").expect("write the transcript");
        assert_eq!(resumed(true).await.as_deref(), Some("conv-1"));
        assert_eq!(resumed(false).await, None, "a Duplicate starts fresh");
    }

    /// A Restart of a session whose fork copy has no transcript yet resumes
    /// the conversation the copy forked from, and the copy once its own exists.
    #[tokio::test]
    async fn restart_falls_back_to_the_conversation_a_fork_copy_left() {
        let (hub, scratch) = spawnless_test_hub("restart-fork-fallback");
        let folder = scratch.path().join("work").to_string_lossy().into_owned();
        let home = scratch.path().join("claude-home");
        let mut source = rerunnable_record(
            "src",
            &folder,
            vec![("CLAUDE_CONFIG_DIR".to_owned(), home.display().to_string())],
        );
        source.conversation_id = Some("conv-copy".to_owned());
        source.fork_origin = Some(fork_origin("conv-copy", &["conv-orig"]));
        hub.sessions.insert(source);

        assert_eq!(
            rerun_resumes(&hub).await,
            None,
            "neither transcript: a fresh conversation"
        );
        write_rerun_transcript(&home, &folder, "conv-orig");
        assert_eq!(
            rerun_resumes(&hub).await.as_deref(),
            Some("conv-orig"),
            "the copy has no transcript: the original"
        );
        write_rerun_transcript(&home, &folder, "conv-copy");
        assert_eq!(
            rerun_resumes(&hub).await.as_deref(),
            Some("conv-copy"),
            "the copy once its transcript exists"
        );
    }

    /// A chain of fork copies none of which has a transcript falls back to the
    /// first conversation in it that has one.
    #[tokio::test]
    async fn restart_follows_a_chain_of_fork_copies_to_an_existing_transcript() {
        let (hub, scratch) = spawnless_test_hub("restart-fork-chain");
        let folder = scratch.path().join("work").to_string_lossy().into_owned();
        let home = scratch.path().join("claude-home");
        let mut source = rerunnable_record(
            "src",
            &folder,
            vec![("CLAUDE_CONFIG_DIR".to_owned(), home.display().to_string())],
        );
        source.conversation_id = Some("conv-copy-2".to_owned());
        source.fork_origin = Some(fork_origin("conv-copy-2", &["conv-copy-1", "conv-orig"]));
        hub.sessions.insert(source);
        write_rerun_transcript(&home, &folder, "conv-orig");
        assert_eq!(rerun_resumes(&hub).await.as_deref(), Some("conv-orig"));
    }

    /// The conversation a Restart of `src` resumes.
    async fn rerun_resumes(hub: &Hub) -> Option<String> {
        duplicate_request(hub, "src", true)
            .await
            .expect("src can be rerun")
            .resume_conversation
    }

    /// A fork origin keyed to `copy`, with `earlier` behind it.
    fn fork_origin(copy: &str, earlier: &[&str]) -> crate::session::ForkOrigin {
        crate::session::ForkOrigin {
            copy: copy.to_owned(),
            earlier: earlier.iter().map(|id| (*id).to_owned()).collect(),
        }
    }

    /// Writes conversation `id`'s transcript for `folder` under the Claude
    /// home `home`.
    fn write_rerun_transcript(home: &std::path::Path, folder: &str, id: &str) {
        let project = home
            .join("projects")
            .join(agent_claude::encode_project_dir(folder));
        std::fs::create_dir_all(&project).expect("create the transcript folder");
        std::fs::write(project.join(format!("{id}.jsonl")), "{}\n").expect("write the transcript");
    }

    /// A standalone interactive source `id` in `folder`, recorded with
    /// `env` as its stored extra env.
    fn rerunnable_record(
        id: &str,
        folder: &str,
        env: Vec<(String, String)>,
    ) -> crate::session::SessionRecord {
        let mut source = idle_record(id);
        source.spawn_config = Some(protocol::SpawnConfig::from_request(&env_spawn(
            SpawnTarget::Standalone {
                cwd: Some(folder.to_owned()),
                add_dirs: Vec::new(),
            },
            SessionMode::Interactive,
            env,
            None,
        )));
        source
    }

    /// Whether `reply` is the spawn's failure for `request_id`, which a
    /// spawnless hub answers a rerun with: the request reached the spawn.
    fn is_spawn_failure_for(reply: &DaemonMessage, request_id: &str) -> bool {
        matches!(
            reply,
            DaemonMessage::ActionFailed { request_id: Some(id), .. } if id == request_id
        )
    }

    fn resume_message(session_id: &str, request_id: &str) -> ClientMessage {
        ClientMessage::ResumeSession {
            session_id: session_id.to_owned(),
            request_id: Some(request_id.to_owned()),
        }
    }

    #[tokio::test]
    async fn resume_session_duplicates_a_parked_session_continuing_its_conversation() {
        let (hub, scratch) = spawnless_test_hub("resume-session-parked");
        let folder = scratch.path().join("work").to_string_lossy().into_owned();
        let home = scratch.path().join("claude-home");
        let env = vec![("CLAUDE_CONFIG_DIR".to_owned(), home.display().to_string())];
        let mut source = rerunnable_record("src", &folder, env);
        source.conversation_id = Some("conv-1".to_owned());
        source.is_inactive = true;
        source.status = SessionStatus::Stopped;
        source.busy_excluded = true;
        hub.sessions.insert(source);
        let project = home
            .join("projects")
            .join(agent_claude::encode_project_dir(&folder));
        std::fs::create_dir_all(&project).expect("create the transcript folder");
        std::fs::write(project.join("conv-1.jsonl"), "{}\n").expect("write the transcript");

        assert_eq!(resume_route(&hub.sessions, "src"), Ok(ResumeRoute::Rerun));
        let ask = resume_rerun_ask("src", Some("req-1".to_owned()));
        assert!(
            ask.carry_busy_excluded && ask.same_checkout,
            "a Restart's rerun"
        );
        assert!(carried_busy_excluded(
            &hub.sessions,
            "src",
            ask.carry_busy_excluded
        ));
        let request = duplicate_request(&hub, ask.session_id, ask.same_checkout)
            .await
            .expect("src can be rerun");
        assert_eq!(request.resume_conversation.as_deref(), Some("conv-1"));

        let reply = dispatch_one(&hub, resume_message("src", "req-1")).await;
        assert!(is_spawn_failure_for(&reply, "req-1"), "{reply:?}");
    }

    #[tokio::test]
    async fn resume_session_duplicates_a_stopped_session() {
        let (hub, scratch) = spawnless_test_hub("resume-session-stopped");
        let folder = scratch.path().to_string_lossy().into_owned();
        let mut source = rerunnable_record("src", &folder, Vec::new());
        source.status = SessionStatus::Error;
        hub.sessions.insert(source);

        assert_eq!(resume_route(&hub.sessions, "src"), Ok(ResumeRoute::Rerun));
        let reply = dispatch_one(&hub, resume_message("src", "req-2")).await;
        assert!(is_spawn_failure_for(&reply, "req-2"), "{reply:?}");
    }

    #[tokio::test]
    async fn resume_session_of_a_running_session_is_refused_with_its_request_id() {
        let (hub, scratch) = spawnless_test_hub("resume-session-running");
        let folder = scratch.path().to_string_lossy().into_owned();
        hub.sessions
            .insert(rerunnable_record("live", &folder, Vec::new()));

        let reply = dispatch_one(&hub, resume_message("live", "req-3")).await;
        assert!(
            matches!(
                &reply,
                DaemonMessage::Error { request_id: Some(id), code: Some(code), .. }
                    if id == "req-3" && code == protocol::error_codes::INVALID_REQUEST
            ),
            "{reply:?}"
        );
        assert!(hub.sessions.get("live").is_some(), "nothing was rerun");
    }

    #[tokio::test]
    async fn resume_session_of_an_unknown_session_is_refused() {
        let (hub, _scratch) = spawnless_test_hub("resume-session-unknown");
        let reply = dispatch_one(&hub, resume_message("ghost", "req-4")).await;
        assert!(
            matches!(
                &reply,
                DaemonMessage::Error { request_id: Some(id), code: Some(code), .. }
                    if id == "req-4" && code == protocol::error_codes::NOT_FOUND
            ),
            "{reply:?}"
        );
    }

    fn accent(color: &str) -> AppearanceOverrides {
        AppearanceOverrides {
            accent_color: Some(color.to_string()),
            ..AppearanceOverrides::default()
        }
    }

    /// The accent and `request_id` of every message on `rx` before the
    /// sentinel, which must all be `SessionUpdated`s.
    async fn updates_before_sentinel(
        rx: &mut mpsc::UnboundedReceiver<DaemonMessage>,
    ) -> Vec<(Option<String>, Option<String>)> {
        messages_before_sentinel(rx)
            .await
            .into_iter()
            .map(|msg| match msg {
                DaemonMessage::SessionUpdated {
                    session,
                    request_id,
                } => (session.appearance.accent_color, request_id),
                other => unreachable!("only SessionUpdated messages arrive, got {other:?}"),
            })
            .collect()
    }

    #[tokio::test]
    async fn session_appearance_echoes_the_request_id_in_order_to_the_requester_only() {
        let (sessions, _dirs) = appearance_registry("echo");
        let (out_tx, mut requester) = mpsc::unbounded_channel();
        let (other_tx, mut other) = mpsc::unbounded_channel();
        let forwarders = [
            spawn_session_forwarder(Arc::clone(&sessions), out_tx.clone(), 1),
            spawn_session_forwarder(Arc::clone(&sessions), other_tx, 2),
        ];

        sessions.update("s1", |guard| {
            guard.terminal_title = Some("busy".to_string());
        });
        for (color, id) in [("#38BDF8", "req-a"), ("#FB7185", "req-b")] {
            let change = AppearanceChangeRequest {
                session_id: "s1",
                appearance: &accent(color),
                request_id: Some(id.to_string()),
                connection: 1,
            };
            set_session_appearance(&sessions, change, &out_tx);
        }
        publish_sentinel(&sessions);

        let sky = Some("#38bdf8".to_string());
        let rose = Some("#fb7185".to_string());
        assert_eq!(
            updates_before_sentinel(&mut requester).await,
            [
                (None, None),
                (sky.clone(), Some("req-a".to_string())),
                (rose.clone(), Some("req-b".to_string())),
            ],
            "the requester's echoes follow the earlier broadcast, once each"
        );
        assert_eq!(
            updates_before_sentinel(&mut other).await,
            [(None, None), (sky, None), (rose, None)],
            "another connection sees the same updates without the id"
        );
        for forwarder in forwarders {
            forwarder.abort();
        }
    }

    #[tokio::test]
    async fn a_spawn_reply_reaches_the_requester_once_with_its_request_id() {
        let (sessions, _dirs) = appearance_registry("spawn-reply");
        let (requester_tx, mut requester) = mpsc::unbounded_channel();
        let (other_tx, mut other) = mpsc::unbounded_channel();
        let forwarders = [
            spawn_session_forwarder(Arc::clone(&sessions), requester_tx, 1),
            spawn_session_forwarder(Arc::clone(&sessions), other_tx, 2),
        ];

        // A spawn needs a real child, so this drives the seam the handler
        // uses: the origin it builds, published the way the interactive and
        // plain-shell spawn paths publish their record.
        let pending = sessions.insert_pending(idle_record("s2"));
        pending.publish_from(request_origin(1, Some("r1".to_string())));
        publish_sentinel(&sessions);

        assert_eq!(
            only_update(&mut requester).await,
            ("s2".to_string(), Some("r1".to_string())),
            "the requester hears of its spawn once, with its id"
        );
        assert_eq!(
            only_update(&mut other).await,
            ("s2".to_string(), None),
            "another connection hears of it once, without the id"
        );
        for forwarder in forwarders {
            forwarder.abort();
        }
    }

    #[tokio::test]
    async fn a_duplicate_reply_reaches_the_requester_once_with_its_request_id() {
        let (sessions, _dirs) = appearance_registry("duplicate-reply");
        let (other_tx, mut other) = mpsc::unbounded_channel();
        let (requester_tx, mut requester) = mpsc::unbounded_channel();
        let forwarders = [
            spawn_session_forwarder(Arc::clone(&sessions), other_tx, 1),
            spawn_session_forwarder(Arc::clone(&sessions), requester_tx, 2),
        ];

        // The duplicate's origin, published the way the headless spawn path
        // inserts its record.
        sessions.insert_from(idle_record("s2"), request_origin(2, Some("d1".to_string())));
        publish_sentinel(&sessions);
        assert_eq!(
            only_update(&mut requester).await,
            ("s2".to_string(), Some("d1".to_string())),
            "the requester hears of its duplicate once, with its id"
        );
        assert_eq!(only_update(&mut other).await, ("s2".to_string(), None));

        sessions.insert_from(idle_record("s3"), request_origin(2, None));
        publish_sentinel(&sessions);
        assert_eq!(
            only_update(&mut requester).await,
            ("s3".to_string(), None),
            "a request without an id has nothing to echo"
        );
        assert_eq!(only_update(&mut other).await, ("s3".to_string(), None));
        for forwarder in forwarders {
            forwarder.abort();
        }
    }

    #[tokio::test]
    async fn a_lagged_forwarder_resyncs_with_a_sessions_list() {
        let (sessions, _dirs) = appearance_registry("lagged");
        let (out_tx, mut rx) = mpsc::unbounded_channel();
        let forwarder = spawn_session_forwarder(Arc::clone(&sessions), out_tx, 1);

        // The current-thread runtime first polls the forwarder at the await
        // below, by which time the broadcast buffer has overflowed.
        for step in 0..=crate::session::EVENT_BROADCAST_CAPACITY {
            sessions.update("s1", |guard| {
                guard.terminal_title = Some(format!("step {step}"));
            });
        }
        let listed = match next_message(&mut rx).await {
            DaemonMessage::Sessions { sessions } => Some(sessions),
            _ => None,
        };
        assert_eq!(
            listed.expect("the lagged connection gets the session list"),
            sessions.snapshots(),
            "the list is the registry as it stands"
        );

        sessions.update("s1", |guard| {
            guard.terminal_title = Some("after".to_string());
        });
        let title = match next_message(&mut rx).await {
            DaemonMessage::SessionUpdated { session, .. } => Some(session.terminal_title),
            _ => None,
        };
        assert_eq!(
            title.expect("updates after the list still arrive"),
            Some("after".to_string()),
            "the missed updates are not replayed after the list"
        );
        forwarder.abort();
    }

    #[tokio::test]
    async fn a_lag_resends_the_spawn_reply_to_its_requester() {
        let (sessions, _dirs) = appearance_registry("lag-reply");
        let (out_tx, mut rx) = mpsc::unbounded_channel();
        let forwarder = spawn_session_forwarder(Arc::clone(&sessions), out_tx, 1);

        // Connection 1 spawns s2 and connection 2 spawns s3; the updates
        // after them push both replies out of connection 1's buffer.
        sessions
            .insert_pending(idle_record("s2"))
            .publish_from(request_origin(1, Some("r1".to_string())));
        sessions.insert_from(idle_record("s3"), request_origin(2, Some("r2".to_string())));
        for step in 0..=crate::session::EVENT_BROADCAST_CAPACITY {
            sessions.update("s1", |guard| {
                guard.terminal_title = Some(format!("step {step}"));
            });
        }

        let listed = match next_message(&mut rx).await {
            DaemonMessage::Sessions { sessions } => Some(sessions.len()),
            _ => None,
        };
        assert_eq!(listed, Some(3), "the resync lists every session first");
        // The forwarder sends the list and the resent replies in one go, so
        // the sentinel published now comes after all of them.
        publish_sentinel(&sessions);
        assert_eq!(
            only_update(&mut rx).await,
            ("s2".to_string(), Some("r1".to_string())),
            "the lost reply follows the list, to its requester only"
        );
        forwarder.abort();
    }

    #[test]
    fn a_discarded_pending_insert_leaves_no_trace() {
        let (sessions, _dirs) = appearance_registry("discard");
        let mut events = sessions.subscribe();

        sessions.insert_pending(idle_record("s2")).discard();

        assert!(sessions.get("s2").is_none(), "the record is gone");
        assert!(
            matches!(
                events.try_recv(),
                Err(broadcast::error::TryRecvError::Empty)
            ),
            "no client ever hears of a record that was never published"
        );
    }

    #[test]
    fn a_session_appearance_for_an_unknown_session_echoes_the_request_id_on_the_error() {
        let (sessions, _dirs) = appearance_registry("unknown");
        let mut other_client = sessions.subscribe();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let change = AppearanceChangeRequest {
            session_id: "gone",
            appearance: &accent("#FB7185"),
            request_id: Some("req-11".to_string()),
            connection: 1,
        };

        set_session_appearance(&sessions, change, &out_tx);

        let reply = out_rx.try_recv().expect("the requester hears of the miss");
        assert!(
            matches!(
                &reply,
                DaemonMessage::Error { message, request_id: Some(id), .. }
                    if id == "req-11" && message == "unknown session: gone"
            ),
            "{reply:?}"
        );
        assert!(other_client.try_recv().is_err(), "nothing changed");
    }

    #[test]
    fn a_refused_session_appearance_echoes_the_request_id_on_the_error() {
        let (sessions, _dirs) = appearance_registry("refused");
        let mut other_client = sessions.subscribe();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let change = AppearanceChangeRequest {
            session_id: "s1",
            appearance: &accent("blue"),
            request_id: Some("req-10".to_string()),
            connection: 1,
        };

        set_session_appearance(&sessions, change, &out_tx);

        let reply = out_rx.try_recv().expect("the requester hears the refusal");
        assert!(
            matches!(
                &reply,
                DaemonMessage::Error { message, request_id: Some(id), .. }
                    if id == "req-10" && message == "accent color must use #RRGGBB format"
            ),
            "{reply:?}"
        );
        assert!(other_client.try_recv().is_err(), "nothing changed");
    }

    /// A [`TestAgent`] whose program is asked its version, once a test says
    /// so: `probe` is its argument, and any output naming `version 1` answers.
    /// It can also list a process only from a later read of its processes on.
    #[derive(Default)]
    struct ProbedAgent {
        agent: TestAgent,
        probed: std::sync::atomic::AtomicBool,
        late: std::sync::Mutex<Option<LateProcess>>,
    }

    /// A process an agent lists once `hidden_reads` more reads have missed it.
    struct LateProcess {
        hidden_reads: usize,
        process: agent_api::AgentProcess,
    }

    impl ProbedAgent {
        /// From now on, the program is asked its version.
        fn set_probed(&self) {
            self.probed.store(true, std::sync::atomic::Ordering::SeqCst);
        }

        /// Lists `process` too, but not in the next `hidden_reads` reads.
        #[cfg(windows)]
        fn list_after(&self, hidden_reads: usize, process: agent_api::AgentProcess) {
            *self.late.lock().expect("the late process") = Some(LateProcess {
                hidden_reads,
                process,
            });
        }
    }

    impl std::ops::Deref for ProbedAgent {
        type Target = TestAgent;

        fn deref(&self) -> &TestAgent {
            &self.agent
        }
    }

    impl Agent for ProbedAgent {
        type Options = TestOptions;
        type ChatContext = ();

        fn descriptor(&self) -> &protocol::AgentDescriptor {
            Agent::descriptor(&self.agent)
        }

        fn program_env_var(&self) -> &'static str {
            Agent::program_env_var(&self.agent)
        }

        fn default_program(&self) -> &'static str {
            Agent::default_program(&self.agent)
        }

        fn liveness_tokens(&self) -> &'static [&'static str] {
            Agent::liveness_tokens(&self.agent)
        }

        fn recovery_options(&self, run: &agent_api::RecoveredRun<'_>) -> TestOptions {
            Agent::recovery_options(&self.agent, run)
        }

        fn check_request(
            &self,
            opts: &TestOptions,
            req: &agent_api::SpawnCheck<'_>,
        ) -> Result<(), agent_api::Refusal> {
            Agent::check_request(&self.agent, opts, req)
        }

        fn spawn_env(
            &self,
            opts: &TestOptions,
            rows: &ResolvedRows,
            keys: &dyn agent_api::KeyLookup,
        ) -> Result<agent_api::EnvPlan, agent_api::Refusal> {
            Agent::spawn_env(&self.agent, opts, rows, keys)
        }

        fn conversation_plan(
            &self,
            opts: &TestOptions,
            resume: Option<&str>,
        ) -> agent_api::ConversationPlan {
            Agent::conversation_plan(&self.agent, opts, resume)
        }

        fn interactive_args(
            &self,
            opts: &TestOptions,
            ctx: &agent_api::SpawnContext<'_>,
            members: &[protocol::SessionMember],
            initial_prompt: Option<&str>,
        ) -> Vec<String> {
            Agent::interactive_args(&self.agent, opts, ctx, members, initial_prompt)
        }

        fn version_probe(&self) -> Option<agent_api::VersionProbe> {
            let probed = self.probed.load(std::sync::atomic::Ordering::SeqCst);
            probed.then(|| agent_api::VersionProbe {
                args: vec!["probe".to_owned()],
                parse: |out| out.contains("version 1").then(|| "1".to_owned()),
            })
        }

        fn background_stop_args(
            &self,
            id: &str,
            version: Option<&str>,
            rows: &ResolvedRows,
        ) -> Option<Vec<String>> {
            Agent::background_stop_args(&self.agent, id, version, rows)
        }

        fn agent_processes(&self, rows: &ResolvedRows) -> Vec<agent_api::AgentProcess> {
            let mut listed = Agent::agent_processes(&self.agent, rows);
            if let Some(late) = self.late.lock().expect("the late process").as_mut() {
                match late.hidden_reads.checked_sub(1) {
                    Some(left) => late.hidden_reads = left,
                    None => listed.push(late.process.clone()),
                }
            }
            listed
        }
    }

    /// How many batches of copies had their trees pinned so far.
    fn pinned_batches() -> usize {
        PINNED_BATCHES.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Waits until a batch's trees were pinned since [`pinned_batches`]
    /// answered `before`.
    async fn trees_pinned(before: usize) {
        tokio::time::timeout(Duration::from_secs(60), async {
            while pinned_batches() == before {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("hung: no copy's tree was pinned while the version probe ran");
    }

    /// Stopping a background copy on Unix, with a shell script standing in
    /// for the agent's program.
    #[cfg(unix)]
    mod background_copies_unix {
        use super::*;
        use crate::hook_status::PendingHooks;
        use crate::server::test_support::ScratchDir;
        use std::sync::LazyLock;

        static STOP_AGENT: LazyLock<ProbedAgent> = LazyLock::new(ProbedAgent::default);

        #[expect(clippy::unnecessary_wraps, reason = "a PluginLookup answers an Option")]
        fn stop_agent(_agent: &protocol::AgentId) -> Option<&'static dyn agent_api::AgentPlugin> {
            Some(&*STOP_AGENT)
        }

        /// Ends the process `{root}` names, then answers for the copy.
        const ENDS_ROOT: &str = "kill {root}\necho stopped $2";

        /// The stop limit the rig's test runs under: long enough that a stop
        /// that answers is never cut off on a loaded machine.
        const RIG_STOP_TIMEOUT: Duration = Duration::from_secs(120);

        /// How long a confirmed stop's tasks may take to exit once the stop
        /// is over, well inside the test runner's own limit.
        const TASKS_END_GUARD: Duration = Duration::from_secs(60);

        /// The duration the marker sleep is started with, which finds it.
        const MARKER: &str = "24754";

        /// A hub whose agent's program is a shell script of `body`, where
        /// `{root}` names process `root`.
        fn stop_hub_for_root(tag: &str, body: &str, root: u32) -> (Hub, ScratchDir) {
            use std::os::unix::fs::PermissionsExt as _;
            let (mut hub, scratch) = test_hub(tag);
            hub.pending_hooks = PendingHooks::with_plugins(stop_agent);
            let script = scratch.path().join("agent.sh");
            let body = body.replace("{root}", &root.to_string());
            std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).expect("write the script");
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
                .expect("make the script runnable");
            let command = crate::state::AgentCommand {
                program: script.to_string_lossy().into_owned(),
                args: String::new(),
            };
            hub.state
                .set_agent_command(&agent_registry::default_agent(), command)
                .expect("set the launch command");
            (hub, scratch)
        }

        /// The process table, read afresh, with command lines when `cmd`.
        fn table(cmd: bool) -> sysinfo::System {
            let kind = if cmd {
                sysinfo::ProcessRefreshKind::new().with_cmd(sysinfo::UpdateKind::Always)
            } else {
                sysinfo::ProcessRefreshKind::new()
            };
            let mut system = sysinfo::System::new();
            system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, kind);
            system
        }

        /// The start time of `pid` in `system`, when it runs and is no zombie.
        fn start_time(system: &sysinfo::System, pid: u32) -> Option<u64> {
            system
                .process(sysinfo::Pid::from_u32(pid))
                .filter(|process| process.status() != sysinfo::ProcessStatus::Zombie)
                .map(sysinfo::Process::start_time)
        }

        /// The session id of `pid`.
        fn session(pid: u32) -> Option<u32> {
            let pid = i32::try_from(pid).ok()?;
            // SAFETY: `getsid` only reads the pid; a missing process returns -1.
            u32::try_from(unsafe { libc::getsid(pid) }).ok()
        }

        /// A copy's task tree: `sh` (the root, leading a session of its own)
        /// running a `sleep` beside the marker sleep a subshell left behind.
        /// Dropping it sends SIGKILL to the marker and the root only while
        /// their start times still match, then reaps the root.
        struct TaskRig {
            child: std::process::Child,
            root: u32,
            created: u64,
            marker: u32,
            marker_created: u64,
        }

        impl TaskRig {
            /// Starts the rig and waits, failing as hung after 60 s, until
            /// its marker sleep runs in the root's session.
            fn start() -> Self {
                use std::os::unix::process::CommandExt as _;
                use std::process::{Command, Stdio};
                let mut command = Command::new("sh");
                command
                    .args(["-c", &format!("(sleep {MARKER} &); sleep 601")])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                // SAFETY: the closure runs in the forked child before exec
                // and calls only `setsid`, which is async-signal-safe.
                unsafe {
                    command.pre_exec(|| {
                        if libc::setsid() == -1 {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
                let child = command.spawn().expect("sh starts");
                let root = child.id();
                let created = start_time(&table(false), root).expect("the root's start time");
                let mut rig = Self {
                    child,
                    root,
                    created,
                    marker: 0,
                    marker_created: 0,
                };
                let deadline = std::time::Instant::now() + Duration::from_secs(60);
                while !rig.find() {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "hung: the rig's marker sleep never ran within 60 s"
                    );
                    std::thread::sleep(Duration::from_millis(100));
                }
                rig
            }

            /// Finds the marker sleep in the root's session.
            fn find(&mut self) -> bool {
                let system = table(true);
                let found = system.processes().iter().find(|(pid, process)| {
                    process
                        .cmd()
                        .iter()
                        .any(|arg| arg.to_string_lossy() == MARKER)
                        && session(pid.as_u32()) == Some(self.root)
                });
                let Some((pid, process)) = found else {
                    return false;
                };
                self.marker = pid.as_u32();
                self.marker_created = process.start_time();
                true
            }

            /// Whether the marker sleep still runs.
            fn marker_runs(&self) -> bool {
                start_time(&table(false), self.marker) == Some(self.marker_created)
            }
        }

        impl Drop for TaskRig {
            fn drop(&mut self) {
                let system = table(false);
                for (pid, created) in [
                    (self.marker, self.marker_created),
                    (self.root, self.created),
                ] {
                    if pid > 1
                        && start_time(&system, pid) == Some(created)
                        && let Ok(pid) = i32::try_from(pid)
                    {
                        // SAFETY: `kill` only reads the pid and the signal
                        // number; the start time matched just before.
                        unsafe {
                            libc::kill(pid, libc::SIGKILL);
                        }
                    }
                }
                let _ = self.child.wait();
            }
        }

        #[tokio::test]
        async fn a_stopped_copy_leaves_none_of_its_tasks_running() {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            let rig = TaskRig::start();
            let (hub, _scratch) =
                begin_stop("copies-tree-unix", ENDS_ROOT, (rig.root, rig.created)).await;
            stop_over(&hub).await;
            let ended = tokio::time::timeout(TASKS_END_GUARD, async {
                while rig.marker_runs() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await;
            assert!(
                ended.is_ok(),
                "the copy's marker task {} still runs",
                rig.marker
            );
        }

        /// Starts stopping session `s1`, whose one copy is process `root`
        /// (its pid and start time), with a program of `body` (see
        /// [`stop_hub_for_root`]).
        async fn begin_stop(tag: &str, body: &str, root: (u32, u64)) -> (Hub, ScratchDir) {
            let (root, created) = root;
            STOP_AGENT.set_background_process("copy-tree-1", root, created);
            STOP_AGENT.set_stoppable("copy-tree-1");
            let (hub, scratch) = stop_hub_for_root(tag, body, root);
            let mut rec = idle_record("s1");
            rec.background_copies = vec!["copy-tree-1".to_owned()];
            let (pty, _exit) = fake_pty();
            insert_live(&hub.sessions, &hub.dirs, rec, &pty);
            crate::history::test_support::write_meta_for(&hub.dirs, "s1");
            stop_session(&hub, "s1").await.expect("stop");
            (hub, scratch)
        }

        /// Waits until the stop [`begin_stop`] started has ended.
        async fn stop_over(hub: &Hub) {
            tokio::time::timeout(HANG_GUARD, hub.copy_stops.wait("s1"))
                .await
                .expect("hung: the background stop never ended");
        }

        /// How long a stop may take to get to the next step a test waits
        /// for, inside the stop's own limit and the test runner's.
        const STEP_GUARD: Duration = Duration::from_secs(60);

        /// Starts the marker sleep as a plain background job and names it in
        /// the `ready` file. `9$$` is the marker's duration, of the root's
        /// own pid, which finds it.
        const PLAIN_TASK: &str = r#"sleep 9$$ &
echo $! > "{dir}/pid"
mv "{dir}/pid" "{dir}/ready""#;

        /// Starts the marker sleep in a session of its own, which writes the
        /// `ready` file once it leads that session. Perl stands in for the
        /// `setsid` command, which macOS lacks.
        const SESSION_TASK: &str = r#"perl -MPOSIX -e '
my ($duration, $dir) = @ARGV;
POSIX::setsid();
open(my $out, ">", "$dir/pid");
print $out $$;
close $out;
rename("$dir/pid", "$dir/ready");
exec "sleep", $duration;' 9$$ "{dir}" &"#;

        /// Has the root start its task and waits until it has.
        const STARTS_TASK: &str = r#"touch "{dir}/go"
until [ -e "{dir}/ready" ]; do kill -0 {root} || exit 1; sleep 0.05; done"#;

        /// Waits until the test has seen the task taken in by a walk.
        const WAITS_SEEN: &str =
            r#"until [ -e "{dir}/seen" ]; do kill -0 {root} || exit 1; sleep 0.05; done"#;

        /// Ends the root and waits until it is reaped, so no zombie of it is
        /// left to link its session.
        const REAPS_ROOT: &str =
            "kill {root}\nwhile kill -0 {root} 2>/dev/null; do sleep 0.05; done";

        /// A copy that starts its marker task only once the stop program asks
        /// for it: `sh` leading a session of its own, reaped by a thread as
        /// soon as it exits. Dropping it ends every process it started.
        struct LateRig {
            root: u32,
            created: u64,
            dir: ScratchDir,
            reaper: Option<std::thread::JoinHandle<()>>,
        }

        impl LateRig {
            /// Starts the root, which runs `task` once the `go` file is
            /// there.
            fn start(tag: &str, task: &str) -> Self {
                use std::os::unix::process::CommandExt as _;
                use std::process::{Command, Stdio};
                let dir = ScratchDir::new(tag);
                let script =
                    format!("until [ -e \"{{dir}}/go\" ]; do sleep 0.05; done\n{task}\nsleep 601");
                let mut command = Command::new("sh");
                command
                    .args(["-c", &in_dir(&script, &dir)])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                // SAFETY: the closure runs in the forked child before exec
                // and calls only `setsid`, which is async-signal-safe.
                unsafe {
                    command.pre_exec(|| {
                        if libc::setsid() == -1 {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
                let mut child = command.spawn().expect("sh starts");
                let root = child.id();
                let created = start_time(&table(false), root).expect("the root's start time");
                let reaper = std::thread::spawn(move || {
                    let _ = child.wait();
                });
                Self {
                    root,
                    created,
                    dir,
                    reaper: Some(reaper),
                }
            }

            /// Starts stopping the rig's copy with a program of `steps`.
            async fn begin_stop(&self, tag: &str, steps: &[&str]) -> (Hub, ScratchDir) {
                let body = in_dir(&steps.join("\n"), &self.dir);
                begin_stop(tag, &body, (self.root, self.created)).await
            }

            /// The marker task's pid, once it has started.
            fn task(&self) -> Option<u32> {
                let pid = std::fs::read_to_string(self.dir.path().join("ready")).ok()?;
                pid.trim().parse().ok()
            }

            /// Waits until the marker task has started, answering its pid.
            async fn task_started(&self) -> u32 {
                let started = async {
                    loop {
                        if let Some(task) = self.task() {
                            return task;
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                };
                tokio::time::timeout(STEP_GUARD, started)
                    .await
                    .expect("hung: the copy never started its task")
            }

            /// Waits until a walk that began after this call has ended, then
            /// lets the stop program go on. The first walk to end may have
            /// begun before the call; the second cannot have.
            async fn let_a_walk_see_the_task(&self) {
                let finished = || FINISHED_WALKS.load(std::sync::atomic::Ordering::SeqCst);
                let before = finished();
                tokio::time::timeout(STEP_GUARD, async {
                    while finished() < before + 2 {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .expect("hung: no walk of the copy's tree ended during the stop");
                self.touch("seen");
            }

            /// Writes the empty file `name` the rig's scripts wait for.
            fn touch(&self, name: &str) {
                std::fs::write(self.dir.path().join(name), "").expect("write the file");
            }

            /// Waits until the marker task has exited.
            async fn task_ended(&self) {
                let ended = tokio::time::timeout(TASKS_END_GUARD, async {
                    while !self.markers().is_empty() {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                })
                .await;
                assert!(
                    ended.is_ok(),
                    "the task started during the stop still runs: {:?}",
                    self.markers()
                );
            }

            /// The processes started with the marker's duration.
            fn markers(&self) -> Vec<u32> {
                self.pids(&table(true), false)
            }

            /// The rig's processes in `system` but the root: those started
            /// with the marker's duration and, when `in_session`, those in
            /// the root's session.
            fn pids(&self, system: &sysinfo::System, in_session: bool) -> Vec<u32> {
                let marker = format!("9{}", self.root);
                system
                    .processes()
                    .iter()
                    .filter(|(_, process)| {
                        process.start_time() >= self.created
                            && process.thread_kind().is_none()
                            && process.status() != sysinfo::ProcessStatus::Zombie
                    })
                    .map(|(pid, process)| (pid.as_u32(), process))
                    .filter(|&(pid, process)| {
                        pid != self.root
                            && (process.cmd().iter().any(|arg| *arg == *marker)
                                || in_session && session(pid) == Some(self.root))
                    })
                    .map(|(pid, _)| pid)
                    .collect()
            }
        }

        impl Drop for LateRig {
            fn drop(&mut self) {
                let kill = |pid: u32| {
                    if pid > 1
                        && let Ok(pid) = i32::try_from(pid)
                    {
                        // SAFETY: `kill` only reads the pid and the signal
                        // number; the caller listed the process just before.
                        unsafe {
                            libc::kill(pid, libc::SIGKILL);
                        }
                    }
                };
                if start_time(&table(false), self.root) == Some(self.created) {
                    kill(self.root);
                }
                if let Some(reaper) = self.reaper.take() {
                    let _ = reaper.join();
                }
                let deadline = std::time::Instant::now() + STEP_GUARD;
                while std::time::Instant::now() < deadline {
                    let left = self.pids(&table(true), true);
                    if left.is_empty() {
                        break;
                    }
                    left.into_iter().for_each(kill);
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }

        /// `script` with `{dir}` naming `dir`.
        fn in_dir(script: &str, dir: &ScratchDir) -> String {
            script.replace("{dir}", &dir.path().to_string_lossy())
        }

        #[tokio::test]
        async fn a_task_started_during_the_stop_ends_with_the_copy() {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            let rig = LateRig::start("late-plain", PLAIN_TASK);
            let steps = [STARTS_TASK, REAPS_ROOT, "echo stopped $2"];
            let (hub, _scratch) = rig.begin_stop("copies-late-plain", &steps).await;
            stop_over(&hub).await;
            assert!(rig.task().is_some(), "the copy never started its task");
            rig.task_ended().await;
        }

        #[tokio::test]
        async fn a_task_that_left_the_copys_session_during_the_stop_ends_with_it() {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            let rig = LateRig::start("late-session", SESSION_TASK);
            let steps = [STARTS_TASK, WAITS_SEEN, REAPS_ROOT, "echo stopped $2"];
            let (hub, _scratch) = rig.begin_stop("copies-late-session", &steps).await;
            let task = rig.task_started().await;
            assert_eq!(session(task), Some(task), "the task leads its own session");
            rig.let_a_walk_see_the_task().await;
            stop_over(&hub).await;
            rig.task_ended().await;
        }

        #[tokio::test]
        async fn a_copy_that_exits_during_the_version_probe_leaves_none_of_its_tasks() {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            STOP_AGENT.set_probed();
            let rig = LateRig::start("late-probe", PLAIN_TASK);
            rig.touch("go");
            rig.task_started().await;
            let pinned = pinned_batches();
            let steps = [
                "if [ \"$1\" = stop ]; then echo stopped $2; exit; fi",
                WAITS_SEEN,
                REAPS_ROOT,
                "echo version 1",
            ];
            let (hub, _scratch) = rig.begin_stop("copies-late-probe", &steps).await;
            trees_pinned(pinned).await;
            rig.touch("seen");
            stop_over(&hub).await;
            rig.task_ended().await;
        }

        #[tokio::test]
        async fn an_unconfirmed_stop_ends_none_of_the_tasks_of_a_copy_that_exited() {
            unconfirmed_stop_spares_the_task(REAPS_ROOT).await;
        }

        #[tokio::test]
        async fn an_unconfirmed_stop_ends_none_of_the_tasks_of_a_running_copy() {
            unconfirmed_stop_spares_the_task("").await;
        }

        /// Stops a copy with a program that runs `last_step` once a walk has
        /// found the copy's task, then exits without confirming the stop, and
        /// checks that the task still runs.
        async fn unconfirmed_stop_spares_the_task(last_step: &str) {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            let rig = LateRig::start("late-unconfirmed", PLAIN_TASK);
            let steps = [STARTS_TASK, WAITS_SEEN, last_step, "exit 1"];
            let (hub, _scratch) = rig.begin_stop("copies-late-unconfirmed", &steps).await;
            let task = rig.task_started().await;
            rig.let_a_walk_see_the_task().await;
            stop_over(&hub).await;
            assert_eq!(rig.markers(), [task], "the copy's task was ended");
        }
    }

    /// Stopping a session's background copies, with a script standing in for
    /// the agent's program.
    #[cfg(windows)]
    mod background_copies {
        use super::*;
        use crate::hook_status::PendingHooks;
        use crate::server::test_support::{ScratchDir, orphaned};
        use std::sync::LazyLock;

        static STOP_AGENT: LazyLock<ProbedAgent> = LazyLock::new(ProbedAgent::default);

        #[expect(clippy::unnecessary_wraps, reason = "a PluginLookup answers an Option")]
        fn stop_agent(_agent: &protocol::AgentId) -> Option<&'static dyn agent_api::AgentPlugin> {
            Some(&*STOP_AGENT)
        }

        /// A hub whose agent's program is a batch file of `body`, where
        /// `{ran}` is the folder [`ran`] lists.
        fn stop_hub(tag: &str, body: &str) -> (Hub, ScratchDir) {
            let (mut hub, scratch) = test_hub(tag);
            with_stop_program(&mut hub, &scratch, body);
            (hub, scratch)
        }

        /// Makes `hub`'s agent's program a batch file of `body`, where `{ran}`
        /// is the folder [`ran`] lists and `{release}` the file [`release`]
        /// writes.
        fn with_stop_program(hub: &mut Hub, scratch: &ScratchDir, body: &str) {
            hub.pending_hooks = PendingHooks::with_plugins(stop_agent);
            let ran = scratch.path().join("ran");
            std::fs::create_dir_all(&ran).expect("create the ran folder");
            let script = scratch.path().join("agent.cmd");
            let body = body.replace("{ran}", &ran.to_string_lossy()).replace(
                "{release}",
                &scratch.path().join("release").to_string_lossy(),
            );
            std::fs::write(&script, format!("@echo off\r\n{body}\r\n")).expect("write the script");
            let command = crate::state::AgentCommand {
                program: script.to_string_lossy().into_owned(),
                args: String::new(),
            };
            hub.state
                .set_agent_command(&agent_registry::default_agent(), command)
                .expect("set the launch command");
        }

        /// Lets a [`BLOCKS`] program answer.
        fn release(scratch: &ScratchDir) {
            std::fs::write(scratch.path().join("release"), "").expect("write the release file");
        }

        /// Waits until `id`'s running background stop is over.
        async fn stop_over(hub: &Hub, id: &str) {
            tokio::time::timeout(HANG_GUARD, hub.copy_stops.wait(id))
                .await
                .expect("hung: the background stop never ended");
        }

        /// Waits until something waits on `id`'s running stop, or `task`
        /// ended without waiting.
        async fn waits_on_the_stop<T>(hub: &Hub, id: &str, task: &tokio::task::JoinHandle<T>) {
            wait_until("a wait on the stop, or the task's end", || {
                hub.copy_stops.waiting(id) || task.is_finished()
            })
            .await;
        }

        /// Leaves a file named after the id it stops, then answers.
        const ANSWERS: &str = ">\"{ran}\\%2\" echo %1\r\necho stopped %2";
        /// Leaves a file named after the id it stops, then answers once the
        /// release file exists.
        const BLOCKS: &str = ">\"{ran}\\%2\" echo %1\r\n:wait\r\nif exist \"{release}\" goto done\r\nping -n 2 127.0.0.1 >nul\r\ngoto wait\r\n:done\r\necho stopped %2";
        /// Says nothing and stays.
        const HANGS: &str = "ping -n 600 127.0.0.1 >nul";

        /// Ends the process `{root}` names, then answers for the copy.
        const ENDS_ROOT: &str = "taskkill /F /PID {root} >nul 2>&1\r\necho stopped %2";

        /// A hub as [`stop_hub`] makes, with `{root}` in `body` naming
        /// process `root`.
        fn stop_hub_for_root(tag: &str, body: &str, root: u32) -> (Hub, ScratchDir) {
            stop_hub(tag, &body.replace("{root}", &root.to_string()))
        }

        /// The stop limit the rig's tests run under: long enough that a
        /// stop that answers is never cut off on a loaded machine.
        const RIG_STOP_TIMEOUT: Duration = Duration::from_secs(120);

        /// How long a confirmed stop's tasks may take to exit once the stop
        /// is over, well inside the test runner's own limit.
        const TASKS_END_GUARD: Duration = Duration::from_secs(60);

        /// A rig process held open from when it was found, so its pid is
        /// never reused while held; it is waited on and ended only through
        /// this handle.
        struct Held {
            pid: u32,
            handle: windows::Win32::Foundation::HANDLE,
        }

        impl Held {
            fn open(pid: u32) -> Option<Self> {
                use windows::Win32::System::Threading::{
                    OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION,
                    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
                };
                let access = PROCESS_ACCESS_RIGHTS(
                    PROCESS_QUERY_LIMITED_INFORMATION.0
                        | PROCESS_TERMINATE.0
                        | PROCESS_SYNCHRONIZE.0,
                );
                // SAFETY: plain values in; the handle is owned here and closed
                // once, on drop.
                let handle = unsafe { OpenProcess(access, false, pid) }.ok()?;
                Some(Self { pid, handle })
            }

            fn running(&self) -> bool {
                use windows::Win32::Foundation::WAIT_OBJECT_0;
                use windows::Win32::System::Threading::WaitForSingleObject;
                // SAFETY: the handle is open with SYNCHRONIZE; a zero wait
                // only reads the state.
                (unsafe { WaitForSingleObject(self.handle, 0) }) != WAIT_OBJECT_0
            }

            fn end(&self) {
                if self.running() {
                    // SAFETY: the handle is open with PROCESS_TERMINATE and
                    // holds the process found when it was opened.
                    let _ = unsafe {
                        windows::Win32::System::Threading::TerminateProcess(self.handle, 1)
                    };
                }
            }
        }

        impl Drop for Held {
            fn drop(&mut self) {
                // SAFETY: the handle was opened here and is closed once.
                let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.handle) };
            }
        }

        /// A copy's task tree: `cmd` (the root) running a `ping` beside the
        /// marker ping its inner `cmd` left on the root's console with
        /// `start /b`, whose parent has exited. Dropping it ends every
        /// process it found through its handle and the root's tree by the
        /// root's pid, which `child` keeps from reuse.
        struct TaskRig {
            child: std::process::Child,
            root: u32,
            created: u64,
            marker: u32,
            sibling: u32,
            held: Vec<Held>,
        }

        impl TaskRig {
            /// Starts the rig and waits, failing as hung after 60 s, until
            /// its marker ping and the root's own ping run.
            fn start() -> Self {
                use std::os::windows::process::CommandExt as _;
                use std::process::{Command, Stdio};
                let child = Command::new("cmd.exe")
                    .raw_arg(r#"/d /c "cmd /d /c start /b ping -n 600 -w 24453 127.0.0.1 >nul & ping -n 601 127.0.0.1 >nul""#)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
                    .spawn()
                    .expect("cmd.exe starts");
                let root = child.id();
                let mut rig = Self {
                    child,
                    root,
                    created: 0,
                    marker: 0,
                    sibling: 0,
                    held: Vec::new(),
                };
                rig.created = crate::dispatch_runs::guard::creation_filetime(root)
                    .expect("the root's creation time");
                let deadline = std::time::Instant::now() + Duration::from_secs(60);
                while !rig.find() {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "hung: the rig's marker ping never ran within 60 s"
                    );
                    std::thread::sleep(Duration::from_millis(100));
                }
                rig
            }

            /// Finds the marker ping (its parent exited) and the root's own
            /// ping among the root's tree, holding every member but the root.
            fn find(&mut self) -> bool {
                // Parents are seen gone before the tree is read, so the tree
                // can only list an orphaned ping through its console host,
                // which it records a moment after it starts.
                let mut system = sysinfo::System::new();
                system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
                let orphans: Vec<u32> = system
                    .processes()
                    .iter()
                    .filter(|(_, process)| process.name().eq_ignore_ascii_case("ping.exe"))
                    .filter(|(pid, process)| {
                        process
                            .parent()
                            .is_some_and(|parent| orphaned(pid.as_u32(), parent.as_u32()))
                    })
                    .map(|(pid, _)| pid.as_u32())
                    .collect();
                let Some(tree) = proc_tree::windows::snapshot(self.root, self.created, &[])
                    .expect("the process list")
                else {
                    return false;
                };
                let ping_parent = |pid: u32| {
                    system
                        .process(sysinfo::Pid::from_u32(pid))
                        .filter(|process| process.name().eq_ignore_ascii_case("ping.exe"))
                        .map(|process| process.parent().map(sysinfo::Pid::as_u32))
                };
                let members = tree.pids();
                let root = Some(self.root);
                let marker = members.iter().copied().find(|pid| orphans.contains(pid));
                let sibling = members
                    .iter()
                    .copied()
                    .find(|&pid| ping_parent(pid) == Some(root));
                let (Some(marker), Some(sibling)) = (marker, sibling) else {
                    return false;
                };
                self.held = members
                    .iter()
                    .filter(|&&pid| pid != self.root)
                    .filter_map(|&pid| Held::open(pid))
                    .collect();
                self.marker = marker;
                self.sibling = sibling;
                true
            }

            /// Whether process `pid` the rig holds still runs.
            fn runs(&self, pid: u32) -> bool {
                self.held
                    .iter()
                    .any(|held| held.pid == pid && held.running())
            }

            /// The processes the rig holds that still run.
            fn running(&self) -> Vec<u32> {
                self.held
                    .iter()
                    .filter(|held| held.running())
                    .map(|held| held.pid)
                    .collect()
            }
        }

        impl Drop for TaskRig {
            fn drop(&mut self) {
                use std::os::windows::process::CommandExt as _;
                use std::process::{Command, Stdio};
                for held in &self.held {
                    held.end();
                }
                let _ = Command::new("taskkill")
                    .args(["/F", "/T", "/PID", &self.root.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
                    .status();
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }

        /// Stops session `s1` holding copy `copy-tree-1` with a program of
        /// `body`, `{root}` naming the rig's root, and waits for the stop
        /// to end.
        async fn stop_rig_copy(rig: &TaskRig, tag: &str, body: &str) -> ScratchDir {
            let (hub, scratch) = stop_hub_for_root(tag, body, rig.root);
            let _one = insert_with_copies(&hub, "s1", &["copy-tree-1"]);
            stop_session(&hub, "s1").await.expect("stop");
            stop_over(&hub, "s1").await;
            scratch
        }

        #[tokio::test]
        async fn a_stopped_copy_leaves_none_of_its_tasks_running() {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            let rig = TaskRig::start();
            STOP_AGENT.set_background_process("copy-tree-1", rig.root, rig.created);
            let _scratch = stop_rig_copy(&rig, "copies-tree", ENDS_ROOT).await;
            let ended = tokio::time::timeout(TASKS_END_GUARD, async {
                while !rig.running().is_empty() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await;
            assert!(
                ended.is_ok(),
                "the copy's tasks still run: {:?} (marker {})",
                rig.running(),
                rig.marker
            );
        }

        #[tokio::test]
        async fn an_unconfirmed_stop_ends_none_of_its_tasks() {
            let rig = TaskRig::start();
            STOP_AGENT.set_background_process("copy-tree-1", rig.root, rig.created);
            let _scratch = stop_rig_copy(&rig, "copies-tree-hang", HANGS).await;
            assert!(rig.runs(rig.marker), "the marker ping was ended");
        }

        #[tokio::test]
        async fn an_agent_process_first_listed_after_the_rewalk_is_spared() {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            let rig = TaskRig::start();
            STOP_AGENT.set_background_process("copy-tree-1", rig.root, rig.created);
            let started = crate::dispatch_runs::guard::creation_filetime(rig.sibling)
                .expect("the sibling's creation time");
            // The pin's read and the first re-walk's miss it; the read the
            // release that follows takes is the first to list it.
            STOP_AGENT.list_after(
                2,
                agent_api::AgentProcess {
                    pid: rig.sibling,
                    conversation_id: "started-late".to_owned(),
                    background: false,
                    started: Some(started),
                },
            );
            let _scratch = stop_rig_copy(&rig, "copies-tree-late-listed", ENDS_ROOT).await;
            assert!(rig.runs(rig.sibling), "the agent's process was ended");
        }

        /// Ends the process `{root}` names when asked its version, once the
        /// release file exists; answers for the copy when asked to stop it.
        const ENDS_ROOT_ON_PROBE: &str = "if \"%1\"==\"stop\" goto stop\r\n:wait\r\nif exist \"{release}\" goto done\r\n\
            ping -n 2 127.0.0.1 >nul\r\ngoto wait\r\n:done\r\n\
            taskkill /F /PID {root} >nul 2>&1\r\necho version 1\r\nexit /b\r\n:stop\r\necho stopped %2";

        #[tokio::test]
        async fn a_copy_that_exits_during_the_version_probe_leaves_none_of_its_tasks() {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            STOP_AGENT.set_probed();
            let rig = TaskRig::start();
            STOP_AGENT.set_background_process("copy-tree-1", rig.root, rig.created);
            let (hub, scratch) =
                stop_hub_for_root("copies-tree-probe", ENDS_ROOT_ON_PROBE, rig.root);
            let _one = insert_with_copies(&hub, "s1", &["copy-tree-1"]);
            let pinned = pinned_batches();
            stop_session(&hub, "s1").await.expect("stop");
            trees_pinned(pinned).await;
            release(&scratch);
            stop_over(&hub, "s1").await;
            tokio::time::timeout(TASKS_END_GUARD, async {
                while !rig.running().is_empty() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .expect("the copy's tasks still run");
        }

        #[tokio::test]
        async fn a_copy_whose_start_time_differs_is_left_alone() {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            let rig = TaskRig::start();
            STOP_AGENT.set_background_process("copy-tree-1", rig.root, rig.created + 1);
            let _scratch = stop_rig_copy(&rig, "copies-tree-stamp", ENDS_ROOT).await;
            assert!(rig.runs(rig.marker), "the marker ping was ended");
        }

        #[tokio::test]
        async fn another_listed_background_process_is_spared() {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            let rig = TaskRig::start();
            STOP_AGENT.set_background_process("copy-tree-1", rig.root, rig.created);
            let sibling_created = crate::dispatch_runs::guard::creation_filetime(rig.sibling)
                .expect("the sibling's creation time");
            STOP_AGENT.set_background_process("copy-tree-other", rig.sibling, sibling_created);
            let _scratch = stop_rig_copy(&rig, "copies-tree-spare", ENDS_ROOT).await;
            assert!(rig.runs(rig.sibling), "the other listed process was ended");
        }

        #[tokio::test]
        async fn an_interactive_agent_process_under_the_root_is_spared() {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            let rig = TaskRig::start();
            STOP_AGENT.set_background_process("copy-tree-1", rig.root, rig.created);
            let sibling_created = crate::dispatch_runs::guard::creation_filetime(rig.sibling)
                .expect("the sibling's creation time");
            STOP_AGENT.set_agent_process(agent_api::AgentProcess {
                pid: rig.sibling,
                conversation_id: "conversation-typed".to_owned(),
                background: false,
                started: Some(sibling_created),
            });
            let _scratch = stop_rig_copy(&rig, "copies-tree-typed", ENDS_ROOT).await;
            assert!(
                rig.runs(rig.sibling),
                "the interactive agent process was ended"
            );
        }

        #[tokio::test]
        async fn a_listed_agent_process_that_appears_after_the_snapshot_is_spared() {
            raise_stop_timeout(RIG_STOP_TIMEOUT);
            let rig = TaskRig::start();
            STOP_AGENT.set_background_process("copy-tree-1", rig.root, rig.created);
            let sibling_created = crate::dispatch_runs::guard::creation_filetime(rig.sibling)
                .expect("the sibling's creation time");
            let body = BLOCKS.replace(
                "echo stopped %2",
                "taskkill /F /PID {root} >nul 2>&1\r\necho stopped %2",
            );
            let (hub, scratch) = stop_hub_for_root("copies-tree-late", &body, rig.root);
            let _one = insert_with_copies(&hub, "s1", &["copy-tree-1"]);
            stop_session(&hub, "s1").await.expect("stop");
            wait_until("the stop's program running", || !ran(&scratch).is_empty()).await;
            STOP_AGENT.set_agent_process(agent_api::AgentProcess {
                pid: rig.sibling,
                conversation_id: "conversation-late".to_owned(),
                background: false,
                started: Some(sibling_created),
            });
            release(&scratch);
            stop_over(&hub, "s1").await;
            assert!(
                rig.runs(rig.sibling),
                "the agent process listed after the snapshot was ended"
            );
        }

        /// The ids the program was run to stop, sorted.
        fn ran(scratch: &ScratchDir) -> Vec<String> {
            let mut ids: Vec<String> = std::fs::read_dir(scratch.path().join("ran"))
                .expect("list the ran folder")
                .map(|entry| {
                    let name = entry.expect("read an entry").file_name();
                    name.to_string_lossy().into_owned()
                })
                .collect();
            ids.sort();
            ids
        }

        /// Inserts live session `id` holding `copies`, every one on record
        /// with the agent, and writes its sidecar.
        fn insert_with_copies(hub: &Hub, id: &str, copies: &[&str]) -> FakeExit {
            insert_record_with_copies(hub, idle_record(id), copies)
        }

        /// Inserts `rec` live, holding `copies`, every one on record with the
        /// agent, and writes its sidecar.
        fn insert_record_with_copies(
            hub: &Hub,
            mut rec: crate::session::SessionRecord,
            copies: &[&str],
        ) -> FakeExit {
            let (pty, exit) = fake_pty();
            let id = rec.id.clone();
            let id = id.as_str();
            rec.background_copies = copies.iter().map(|copy| (*copy).to_owned()).collect();
            for copy in copies {
                STOP_AGENT.set_stoppable(copy);
            }
            insert_live(&hub.sessions, &hub.dirs, rec, &pty);
            crate::history::test_support::write_meta_for(&hub.dirs, id);
            exit
        }

        #[tokio::test]
        async fn a_killed_session_stops_exactly_its_background_copies() {
            let (hub, scratch) = stop_hub("copies-stop", ANSWERS);
            let _one = insert_with_copies(&hub, "s1", &["copy-1a", "copy-1b"]);
            let _two = insert_with_copies(&hub, "s2", &["copy-2a"]);
            // The agent has no such copy on record: an idle spare.
            hub.sessions
                .update("s1", |r| r.background_copies.push("spare-1".to_owned()));
            stop_session(&hub, "s1").await.expect("stop");
            assert!(orphan::load_meta(&hub.dirs, "s1").is_err(), "sidecar gone");
            stop_over(&hub, "s1").await;
            assert_eq!(ran(&scratch), ["copy-1a", "copy-1b"]);
            assert!(
                orphan::load_meta(&hub.dirs, "s2").is_ok(),
                "the other's stays"
            );
        }

        #[tokio::test]
        async fn a_session_that_had_ended_stops_no_background_copy() {
            let (hub, scratch) = stop_hub("copies-ended", ANSWERS);
            STOP_AGENT.set_stoppable("copy-1a");
            let mut rec = idle_record("s1");
            rec.status = SessionStatus::Stopped;
            rec.background_copies = vec!["copy-1a".to_owned()];
            hub.sessions.insert(rec);
            stop_session(&hub, "s1").await.expect("stop");
            assert!(!stop_session_if_live(&hub, "s1").await);
            park_session(&hub, "s1").await;
            shutdown_all(&hub).await;
            assert_eq!(ran(&scratch), Vec::<String>::new());
        }

        #[tokio::test]
        async fn every_other_kill_stops_the_background_copies() {
            let (hub, scratch) = stop_hub("copies-sites", ANSWERS);
            let _live = insert_with_copies(&hub, "s1", &["copy-1a"]);
            assert!(stop_session_if_live(&hub, "s1").await);
            stop_over(&hub, "s1").await;
            assert_eq!(ran(&scratch), ["copy-1a"]);
            let _parked = insert_with_copies(&hub, "s2", &["copy-2a"]);
            park_session(&hub, "s2").await;
            stop_over(&hub, "s2").await;
            assert_eq!(ran(&scratch), ["copy-1a", "copy-2a"]);
            let _three = insert_with_copies(&hub, "s3", &["copy-3a"]);
            let _four = insert_with_copies(&hub, "s4", &["copy-4a"]);
            shutdown_all(&hub).await;
            assert_eq!(ran(&scratch), ["copy-1a", "copy-2a", "copy-3a", "copy-4a"]);
            for id in ["s3", "s4"] {
                assert!(orphan::load_meta(&hub.dirs, id).is_err(), "{id}'s sidecar");
            }
        }

        /// A stop returns while the program still runs, the session Stopped
        /// and its sidecar gone; a shutdown waits for the program until the
        /// limit and no longer.
        #[tokio::test(start_paused = true)]
        async fn a_program_that_never_answers_leaves_the_background_session_stopped() {
            let (hub, _scratch) = stop_hub("copies-hang", HANGS);
            let _one = insert_with_copies(&hub, "s1", &["copy-1a"]);
            let mut stop = Box::pin(stop_session(&hub, "s1"));
            assert!(
                matches!(futures::poll!(&mut stop), std::task::Poll::Ready(Ok(()))),
                "the stop returns at once"
            );
            assert_eq!(snapshot_of(&hub, "s1").status, SessionStatus::Stopped);
            assert!(orphan::load_meta(&hub.dirs, "s1").is_err(), "sidecar gone");

            let _two = insert_with_copies(&hub, "s2", &["copy-2a"]);
            let mut shutdown = Box::pin(shutdown_all(&hub));
            assert!(
                futures::poll!(&mut shutdown).is_pending(),
                "the shutdown waits for the program"
            );
            let last = Duration::from_millis(1);
            let before_limit = BACKGROUND_STOP_TIMEOUT
                .checked_sub(last)
                .expect("the limit is longer than a millisecond");
            tokio::time::advance(before_limit).await;
            assert!(
                futures::poll!(&mut shutdown).is_pending(),
                "the limit has not passed"
            );
            tokio::time::advance(last).await;
            shutdown.await;
            assert_eq!(snapshot_of(&hub, "s2").status, SessionStatus::Stopped);
            assert!(orphan::load_meta(&hub.dirs, "s2").is_err(), "sidecar gone");
        }

        #[tokio::test]
        async fn a_discard_removes_the_worktree_only_after_the_background_stop() {
            use crate::server::test_support::{git_init, git_ok};
            let (hub, scratch) = stop_hub("copies-discard", BLOCKS);
            let web = scratch.path().join("web");
            std::fs::create_dir_all(&web).expect("create the git repo");
            git_init(&web);
            git_ok(&web, &["commit", "--allow-empty", "-m", "seed"]);
            let tree = hub.state.worktrees_dir().join("wt.feat").join("web");
            git_ok(
                &web,
                &["worktree", "add", "-b", "feat", &tree.to_string_lossy()],
            );
            hub.state
                .mutate(|s| s.repos.push(repo_entry("web", "web", &web)))
                .expect("register the repo");
            let mut rec = idle_record("s1");
            rec.members = vec![SessionMember {
                repo_id: "web".to_owned(),
                repo_name: "web".to_owned(),
                branch: "feat".to_owned(),
                worktree_path: tree.to_string_lossy().into_owned(),
                start_sha: None,
            }];
            rec.worktree_paths = vec![tree.to_string_lossy().into_owned()];
            let _exit = insert_record_with_copies(&hub, rec, &["copy-1a"]);
            stop_session(&hub, "s1").await.expect("stop");
            wait_until("the stop's program running", || !ran(&scratch).is_empty()).await;

            let cleanup = vec![protocol::CleanupAction {
                repo_id: "web".to_owned(),
                remove_worktree: true,
                branch: BranchCleanup::Keep,
            }];
            let discard = tokio::spawn({
                let hub = hub.clone();
                async move {
                    let (out_tx, _out_rx) = mpsc::unbounded_channel();
                    discard_session(&hub, "s1", &cleanup, &out_tx).await;
                }
            });
            waits_on_the_stop(&hub, "s1", &discard).await;
            assert!(!discard.is_finished(), "the discard waits for the stop");
            assert!(tree.exists(), "the worktree stays while the stop runs");
            release(&scratch);
            tokio::time::timeout(HANG_GUARD, discard)
                .await
                .expect("hung: the discard")
                .expect("the discard task");
            assert!(
                !tree.exists(),
                "the worktree is removed once the stop is over"
            );
        }

        #[tokio::test]
        async fn a_resume_after_a_park_spawns_only_after_the_background_stop() {
            let (mut hub, scratch) = spawnless_test_hub("copies-resume");
            with_stop_program(&mut hub, &scratch, BLOCKS);
            let folder = scratch.path().to_string_lossy().into_owned();
            let rec = rerunnable_record("s1", &folder, Vec::new());
            let exit = insert_record_with_copies(&hub, rec, &["copy-1a"]);
            park_session(&hub, "s1").await;
            exit.send(PtyExit::Code(0)).expect("report the exit");
            wait_until("the parked child's exit", || {
                hub.sessions
                    .get("s1")
                    .is_some_and(|rec| child_gone(&crate::sync::lock(&rec)))
            })
            .await;
            wait_until("the stop's program running", || !ran(&scratch).is_empty()).await;

            let resume = tokio::spawn({
                let hub = hub.clone();
                async move { dispatch_one(&hub, resume_message("s1", "req-1")).await }
            });
            waits_on_the_stop(&hub, "s1", &resume).await;
            assert!(!resume.is_finished(), "the resume waits for the stop");
            release(&scratch);
            let reply = tokio::time::timeout(HANG_GUARD, resume)
                .await
                .expect("hung: the resume")
                .expect("the resume task");
            assert!(is_spawn_failure_for(&reply, "req-1"), "{reply:?}");
        }

        #[tokio::test]
        async fn a_shutdown_without_drain_waits_for_a_running_background_stop() {
            let (hub, scratch) = stop_hub("copies-no-drain", BLOCKS);
            let _exit = insert_with_copies(&hub, "s1", &["copy-1a"]);
            stop_session(&hub, "s1").await.expect("stop");
            wait_until("the stop's program running", || !ran(&scratch).is_empty()).await;

            let shutdown = tokio::spawn({
                let hub = hub.clone();
                async move { dispatch_one(&hub, ClientMessage::Shutdown { drain: false }).await }
            });
            waits_on_the_stop(&hub, "s1", &shutdown).await;
            assert!(!shutdown.is_finished(), "the shutdown waits for the stop");
            release(&scratch);
            let reply = tokio::time::timeout(HANG_GUARD, shutdown)
                .await
                .expect("hung: the shutdown")
                .expect("the shutdown task");
            assert!(matches!(reply, DaemonMessage::ShutdownAck {}), "{reply:?}");
        }
    }
}
