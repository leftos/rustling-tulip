//! Idle self-exit: shut the daemon down when it has nothing left to do.
//!
//! The daemon deliberately outlives the app so live sessions survive app
//! restarts. But once the last client disconnects AND no session has (or may
//! still have) a live child process, staying resident only pins the
//! executable on disk — the next app launch with an updated binary has to go
//! through the `/shutdown` + respawn dance instead of just starting fresh.
//! This watcher flips the daemon-wide shutdown watch once that idle state has
//! held continuously for [`GRACE_PERIOD`].
//!
//! What keeps the daemon alive:
//! - any attached WS client (`Hub::client_count` > 0), local or tailnet;
//! - any session whose child is (or may be) running — see [`blocks_exit`];
//! - an in-flight preset launch job, which is about to spawn sessions;
//! - the start-up resume of the sessions the last run lost, while it runs;
//! - remote access being switched on in `remote.json`, whatever the tailnet
//!   listener's own state: the host must be up when Tailscale recovers.
//!
//! What does NOT keep it alive: `Stopped`/`Error` records (inert — the child
//! is gone) and abandoned records (rebuilt from their on-disk sidecars by the
//! next daemon start, so nothing is lost by exiting).
//!
//! The shutdown mirrors the HTTP `/shutdown` path: no drain, sidecars and
//! scrollback stay on disk.

use crate::session::{SessionEvent, SessionRegistry};
use protocol::SessionStatus;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Mutex as AsyncMutex, broadcast, watch};
use tracing::info;

/// How long the zero-clients / zero-live-sessions state must hold before the
/// daemon exits. Long enough for an app restart, update install, or pop-out
/// reload to reconnect without killing the daemon out from under itself.
pub const GRACE_PERIOD: Duration = Duration::from_secs(30);

/// Cancellation handles for in-flight preset launch jobs — the same map as
/// `Hub::preset_cancellations`. A non-empty map means sessions are about to
/// be spawned, so the watcher holds off even though the registry is idle.
type PresetJobs = Arc<AsyncMutex<HashMap<String, watch::Sender<bool>>>>;

/// Work that is about to spawn sessions, so the watcher holds off at grace
/// expiry even though the registry is idle.
pub(crate) struct HoldOffs {
    /// In-flight preset launch jobs.
    pub(crate) preset_jobs: PresetJobs,
    /// The start-up resume of the sessions the last run lost, while it runs —
    /// the same flag as `Hub::resume_in_flight`.
    pub(crate) resume_in_flight: Arc<AtomicBool>,
    /// A host update downloading or launching: the daemon stays up for it.
    pub(crate) update_in_flight: Arc<AtomicBool>,
}

/// The activity watches the watcher reads beside the session events: the
/// attached-client count and the persisted remote-access switch.
pub(crate) struct Watches {
    client_count: watch::Receiver<usize>,
    remote_access: watch::Receiver<bool>,
}

impl Watches {
    pub(crate) fn new(
        client_count: watch::Receiver<usize>,
        remote_access: watch::Receiver<bool>,
    ) -> Self {
        Self {
            client_count,
            remote_access,
        }
    }
}

/// Spawn the idle-exit watcher task. Runs for the daemon's lifetime; flips
/// `shutdown_tx` to `true` (and exits) once the idle condition has held for
/// `grace`, or exits silently if an input channel closes (the daemon is
/// already tearing down some other way).
pub fn spawn(
    sessions: Arc<SessionRegistry>,
    watches: Watches,
    shutdown_tx: watch::Sender<bool>,
    hold_offs: HoldOffs,
    grace: Duration,
) {
    tokio::spawn(run(sessions, watches, shutdown_tx, hold_offs, grace));
}

/// A session keeps the daemon alive while its child is — or may still be —
/// running. `Stopped`/`Error` records are inert, and abandoned records come
/// back from their sidecars on the next daemon start, so neither blocks.
/// Orphans (live-but-detached children) conservatively DO block.
///
/// Shared with [`crate::keep_awake`]: the OS keep-awake hold must cover
/// exactly the sessions that keep this process resident, so both watchers
/// answer "is anything live?" the same way and can never disagree.
pub(crate) fn blocks_exit(status: SessionStatus, is_abandoned: bool) -> bool {
    !is_abandoned && !matches!(status, SessionStatus::Stopped | SessionStatus::Error)
}

/// True when no client is attached, no session blocks the exit, and remote
/// access is off. Reads the latest values (marking them seen, so a subsequent
/// `changed()` only wakes on a genuinely new one) and sweeps the full
/// registry — the watcher never trusts event payloads, only current state.
fn is_idle(watches: &mut Watches, sessions: &SessionRegistry) -> bool {
    let remote_on = *watches.remote_access.borrow_and_update();
    *watches.client_count.borrow_and_update() == 0
        && !remote_on
        && !sessions
            .snapshots()
            .iter()
            .any(|s| blocks_exit(s.status, s.is_abandoned))
}

/// Block until the client count, remote access or any session changes.
/// Returns `false` when a channel is gone (daemon teardown) — the watcher
/// should exit. A `Lagged` session-event receiver is fine: the caller
/// re-derives state from registry snapshots, so dropped events only mean a
/// spurious wake-up.
async fn wait_for_change(
    watches: &mut Watches,
    session_events: &mut broadcast::Receiver<SessionEvent>,
) -> bool {
    tokio::select! {
        res = watches.client_count.changed() => res.is_ok(),
        res = watches.remote_access.changed() => res.is_ok(),
        evt = session_events.recv() => !matches!(evt, Err(RecvError::Closed)),
    }
}

enum GraceOutcome {
    /// The idle state held for the whole grace period.
    Expired,
    /// A client attached or a session came alive before the timer fired.
    ActivityResumed,
    /// An input channel closed — the daemon is tearing down already.
    Closed,
}

/// Wait out the grace period, bailing early if the idle condition breaks.
async fn idle_held_for(
    grace: Duration,
    watches: &mut Watches,
    session_events: &mut broadcast::Receiver<SessionEvent>,
    sessions: &SessionRegistry,
) -> GraceOutcome {
    let deadline = tokio::time::sleep(grace);
    tokio::pin!(deadline);
    loop {
        let alive = tokio::select! {
            () = &mut deadline => return GraceOutcome::Expired,
            res = watches.client_count.changed() => res.is_ok(),
            res = watches.remote_access.changed() => res.is_ok(),
            evt = session_events.recv() => !matches!(evt, Err(RecvError::Closed)),
        };
        if !alive {
            return GraceOutcome::Closed;
        }
        if !is_idle(watches, sessions) {
            return GraceOutcome::ActivityResumed;
        }
    }
}

async fn run(
    sessions: Arc<SessionRegistry>,
    mut watches: Watches,
    shutdown_tx: watch::Sender<bool>,
    hold_offs: HoldOffs,
    grace: Duration,
) {
    let mut session_events = sessions.subscribe();
    loop {
        if !is_idle(&mut watches, &sessions) {
            if !wait_for_change(&mut watches, &mut session_events).await {
                return;
            }
            continue;
        }
        info!(
            grace_secs = grace.as_secs(),
            "idle-exit: no clients, no live sessions and remote access off; grace timer started"
        );
        match idle_held_for(grace, &mut watches, &mut session_events, &sessions).await {
            GraceOutcome::ActivityResumed => {
                info!("idle-exit: activity resumed; grace timer cancelled");
            }
            GraceOutcome::Closed => return,
            GraceOutcome::Expired => {
                if !hold_offs.preset_jobs.lock().await.is_empty() {
                    info!("idle-exit: preset launch still in flight; grace timer restarted");
                    continue;
                }
                if hold_offs.resume_in_flight.load(Ordering::SeqCst) {
                    info!(
                        "idle-exit: resume of sessions lost at start still in flight; grace timer restarted"
                    );
                    continue;
                }
                if hold_offs.update_in_flight.load(Ordering::SeqCst) {
                    info!("idle-exit: host update still in flight; grace timer restarted");
                    continue;
                }
                // The preset-lock await above could have raced a spawn.
                if !is_idle(&mut watches, &sessions) {
                    continue;
                }
                info!(
                    grace_secs = grace.as_secs(),
                    "idle-exit: idle for the full grace period; requesting daemon shutdown"
                );
                let _ = shutdown_tx.send(true);
                return;
            }
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::paths::Dirs;
    use crate::session::SessionRecord;
    use chrono::Utc;
    use protocol::{
        AppearanceOverrides, SessionKind, SessionMetrics, SessionMode, SessionRole, SessionStatus,
    };
    use tokio::time::timeout;

    fn scratch_dirs(tag: &str) -> Dirs {
        let root = std::env::temp_dir().join(format!("rt-idle-exit-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create scratch dir");
        Dirs {
            config: root.clone(),
            state_file: root.join("state.json"),
            handshake_file: root.join("daemon.json"),
            remote_config_file: root.join("remote.json"),
            sessions_dir: root.join("sessions"),
            worktrees_dir: root.join("worktrees"),
            binaries_dir: root.join("binaries"),
            bin_templates: None,
        }
    }

    fn test_record(id: &str, status: SessionStatus, is_abandoned: bool) -> SessionRecord {
        SessionRecord {
            subagents: Vec::new(),
            dispatch_links: crate::dispatch_runs::DispatchLinks::default(),
            id: id.to_string(),
            label: id.to_string(),
            default_label: id.to_string(),
            user_label: None,
            role: SessionRole::Normal,
            kind: SessionKind::Standalone,
            members: Vec::new(),
            mode: SessionMode::Interactive,
            started_at: Utc::now(),
            status,
            status_since: Some(Utc::now()),
            status_seq: 0,
            exit_code: None,
            metrics: SessionMetrics::default(),
            recent_actions: Vec::new(),
            pty: None,
            headless: None,
            headless_stopping: None,
            workspace_id: None,
            agent: agent_registry::default_agent(),
            terminal_title: None,
            program_name: None,
            current_cwd: None,
            appearance: AppearanceOverrides::default(),
            spawn_config: None,
            is_abandoned,
            is_inactive: false,
            worktree_paths: Vec::new(),
            last_prompt: None,
            input_notifier: None,
            screen: None,
            scrollback_snapshot_req: None,
            spawn_origin: None,
            conversation_id: None,
            background_copies: Vec::new(),
            fork_origin: None,
            agent_folder: None,
            pending_input: None,
            last_hook_time: None,
            main_hook_time: None,
            pending_owner: crate::session::PromptOwner::Main,
            pending_raise: None,
            hook_driven: false,
            pin_handoff: false,
            turn_unconfirmed: false,
            background: false,
            turn_end: None,
            last_assistant_message: None,
            summary: None,
            busy_excluded: false,
            agent_in_shell: false,
            shell_label: None,
            agent_exit_announced: false,
            applied_size: None,
            size_client: None,
            work: crate::background_work::BackgroundWork::default(),
            hook_agent: None,
            hook_options: protocol::OptionValues::new(),
            resumed_from: Vec::new(),
            announced: false,
            held_events: Vec::new(),
            listed_at: None,
            chat_answers: 0,
        }
    }

    struct Harness {
        sessions: Arc<SessionRegistry>,
        count_tx: watch::Sender<usize>,
        remote_tx: watch::Sender<bool>,
        shutdown_rx: watch::Receiver<bool>,
        preset_jobs: PresetJobs,
        resume_in_flight: Arc<AtomicBool>,
    }

    const GRACE: Duration = Duration::from_secs(30);

    fn start(tag: &str, initial_clients: usize) -> Harness {
        start_with_remote(tag, initial_clients, false)
    }

    fn start_with_remote(tag: &str, initial_clients: usize, remote_access: bool) -> Harness {
        let sessions = SessionRegistry::new(scratch_dirs(tag));
        let (count_tx, count_rx) = watch::channel(initial_clients);
        let (remote_tx, remote_rx) = watch::channel(remote_access);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let preset_jobs: PresetJobs = Arc::new(AsyncMutex::new(HashMap::new()));
        let resume_in_flight = Arc::new(AtomicBool::new(false));
        spawn(
            Arc::clone(&sessions),
            Watches::new(count_rx, remote_rx),
            shutdown_tx,
            HoldOffs {
                preset_jobs: Arc::clone(&preset_jobs),
                resume_in_flight: Arc::clone(&resume_in_flight),
                update_in_flight: Arc::default(),
            },
            GRACE,
        );
        Harness {
            sessions,
            count_tx,
            remote_tx,
            shutdown_rx,
            preset_jobs,
            resume_in_flight,
        }
    }

    async fn assert_shutdown_within(h: &mut Harness, window: Duration) {
        timeout(window, h.shutdown_rx.changed())
            .await
            .expect("watcher should have requested shutdown within the window")
            .expect("shutdown channel closed unexpectedly");
        assert!(*h.shutdown_rx.borrow());
    }

    async fn assert_no_shutdown_for(h: &mut Harness, window: Duration) {
        assert!(
            timeout(window, h.shutdown_rx.changed()).await.is_err(),
            "watcher must not request shutdown while activity blocks it"
        );
    }

    #[test]
    fn live_statuses_block_exit_terminal_and_abandoned_do_not() {
        for status in [
            SessionStatus::Spawning,
            SessionStatus::Idle,
            SessionStatus::Working,
            SessionStatus::AwaitingInput,
        ] {
            assert!(blocks_exit(status, false), "{status:?} must block exit");
        }
        assert!(!blocks_exit(SessionStatus::Stopped, false));
        assert!(!blocks_exit(SessionStatus::Error, false));
        // Abandoned sessions are rebuilt from sidecars on the next start.
        assert!(!blocks_exit(SessionStatus::Working, true));
    }

    #[tokio::test(start_paused = true)]
    async fn exits_after_grace_when_no_clients_and_no_sessions() {
        let mut h = start("empty", 0);
        assert_shutdown_within(&mut h, GRACE * 2).await;
    }

    #[tokio::test(start_paused = true)]
    async fn attached_client_blocks_exit_until_disconnect() {
        let mut h = start("client", 1);
        assert_no_shutdown_for(&mut h, GRACE * 4).await;
        h.count_tx.send(0).expect("watcher holds the receiver");
        assert_shutdown_within(&mut h, GRACE * 2).await;
    }

    #[tokio::test(start_paused = true)]
    async fn live_session_blocks_exit_until_it_stops() {
        let mut h = start("session", 0);
        h.sessions
            .insert(test_record("s1", SessionStatus::Idle, false));
        assert_no_shutdown_for(&mut h, GRACE * 4).await;
        h.sessions
            .update("s1", |r| r.status = SessionStatus::Stopped);
        assert_shutdown_within(&mut h, GRACE * 2).await;
    }

    #[tokio::test(start_paused = true)]
    async fn abandoned_session_does_not_block_exit() {
        let mut h = start("abandoned", 0);
        h.sessions
            .insert(test_record("s1", SessionStatus::Working, true));
        assert_shutdown_within(&mut h, GRACE * 2).await;
    }

    #[tokio::test(start_paused = true)]
    async fn preset_launch_in_flight_defers_exit() {
        let mut h = start("preset", 0);
        {
            let (job_tx, _job_rx) = watch::channel(false);
            h.preset_jobs
                .lock()
                .await
                .insert("job-1".to_string(), job_tx);
        }
        assert_no_shutdown_for(&mut h, GRACE * 4).await;
        h.preset_jobs.lock().await.remove("job-1");
        // The watcher only re-checks the job map at grace expiry, so allow a
        // couple of cycles.
        assert_shutdown_within(&mut h, GRACE * 3).await;
    }

    #[tokio::test(start_paused = true)]
    async fn resume_in_flight_blocks_exit() {
        let mut h = start("resume", 0);
        h.resume_in_flight.store(true, Ordering::SeqCst);
        assert_no_shutdown_for(&mut h, GRACE * 4).await;
        h.resume_in_flight.store(false, Ordering::SeqCst);
        // The watcher only re-checks the flag at grace expiry, so allow a
        // couple of cycles.
        assert_shutdown_within(&mut h, GRACE * 3).await;
    }

    #[tokio::test(start_paused = true)]
    async fn reconnect_during_grace_cancels_the_timer() {
        let mut h = start("reconnect", 1);
        h.count_tx.send(0).expect("watcher holds the receiver");
        // Reconnect halfway through the grace period.
        tokio::time::sleep(GRACE / 2).await;
        h.count_tx.send(1).expect("watcher holds the receiver");
        assert_no_shutdown_for(&mut h, GRACE * 4).await;
        h.count_tx.send(0).expect("watcher holds the receiver");
        assert_shutdown_within(&mut h, GRACE * 2).await;
    }

    #[tokio::test(start_paused = true)]
    async fn remote_access_on_blocks_exit() {
        let mut h = start_with_remote("remote-on", 0, true);
        assert_no_shutdown_for(&mut h, GRACE * 4).await;
        h.remote_tx.send(false).expect("watcher holds the receiver");
        assert_shutdown_within(&mut h, GRACE * 2).await;
    }

    #[tokio::test(start_paused = true)]
    async fn turning_remote_access_off_restarts_the_grace_timer() {
        let mut h = start_with_remote("remote-off", 0, true);
        // No grace timer runs at all while remote access is on.
        assert_no_shutdown_for(&mut h, GRACE * 4).await;
        h.remote_tx.send(false).expect("watcher holds the receiver");
        // The grace period starts now, not when the daemon went idle.
        assert_no_shutdown_for(&mut h, GRACE / 2).await;
        assert_shutdown_within(&mut h, GRACE).await;
    }
}
