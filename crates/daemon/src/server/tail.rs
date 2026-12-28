//! The file follows: `TailFile` starts following any file the daemon's user
//! can read, a relative path taken from the session's working folder
//! ([`crate::file_tail`]), on a task of its own, whose `FileTail` messages
//! ride the connection's file queue; `UntailFile`, the session's removal and
//! the connection's end stop it. A connection runs as many follows as it
//! asks for. Every follow's first `FileTail` carries `reset`, a restart's
//! included. `UntailFile` and a restart wait for the stopped follow's task
//! to end, so nothing it sends comes after what follows; the follow does not
//! wait for a read still blocked.
//!
//! `TailGateLog` follows a gate run's log the same way, as `GateLogTail`
//! messages: the client names the run by its pid and its slot start (its
//! process start for one asked for before it took a slot), and the path comes
//! only from the claims the hub's gate state published and the runs the gate's
//! journal names ([`crate::gate_state::GateHub::find_gate_log`]), looked up on
//! the follow's own task. `UntailGateLog`, a restart and the connection's end
//! stop it, a lookup still going included; a tailnet device's follow is
//! audited.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::Hub;
use super::connection::{ConnCtx, TailRegistry};
use crate::file_tail::{self, Echo, Follow};
use crate::gate_state::{GateHub, NoGateLog, RepoFolders};
use crate::session::{SessionEvent, SessionRegistry};
use crate::sync::lock;
use chrono::{DateTime, Utc};
use protocol::error_codes::{INVALID_REQUEST, LOG_OVERWRITTEN, NOT_FOUND, UNSUPPORTED_MESSAGE};
use protocol::{ClientMessage, DaemonMessage};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

/// A refused follow's error code and message.
type Refusal = (&'static str, String);

/// The refusal of a gate log follow on a daemon that serves no gate state,
/// as the gate view's own requests are refused there.
const NO_GATE_STATE: &str = "the gate view is not served by this daemon";

/// Tells one follow's entry from a later follow's of the same file.
static NEXT_FOLLOW: AtomicU64 = AtomicU64::new(0);

/// One follow in a connection's [`TailRegistry`].
pub(super) struct TailEntry {
    id: u64,
    token: CancellationToken,
    task: JoinHandle<()>,
}

impl TailEntry {
    /// Stop the follow without waiting for it.
    pub(super) fn cancel(&self) {
        self.token.cancel();
    }

    /// Stop the follow and wait for its task to end.
    async fn stop(self) {
        self.token.cancel();
        if let Err(err) = self.task.await {
            warn!(error = %err, "tail: a follow's task failed");
        }
    }
}

/// Handle the follow messages `dispatch` routes here.
pub(super) async fn handle(hub: &Hub, msg: ClientMessage, ctx: &ConnCtx<'_>) {
    match msg {
        ClientMessage::TailFile {
            session_id,
            path,
            request_id,
        } => {
            if let Err(refusal) = start(hub, ctx, session_id, path).await {
                answer(ctx.out_tx, refusal, request_id);
            }
        }
        ClientMessage::UntailFile { session_id, path } => {
            let unknown = "UntailFile for a file this connection does not follow";
            untail(ctx, &(session_id, path), unknown).await;
        }
        ClientMessage::TailGateLog {
            pid,
            started,
            request_id,
        } => start_gate_log(hub, ctx, pid, started, request_id).await,
        ClientMessage::UntailGateLog { pid, started } => {
            let unknown = "UntailGateLog for a run this connection does not follow";
            untail(ctx, &gate_key(pid, started), unknown).await;
        }
        other => warn!(
            ?other,
            "tail: a message that is not a follow was routed here"
        ),
    }
}

/// Answer a refused follow with an `Error` carrying `request_id`.
fn answer(
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
    (code, message): Refusal,
    request_id: Option<String>,
) {
    // A closed outbox is a connection already ending.
    let _ = out_tx.send(DaemonMessage::Error {
        message,
        code: Some(code.to_owned()),
        request_id,
    });
}

/// Stop this connection's follow under `key` and wait for its task to end;
/// a follow it does not have is logged with `unknown` and ignored.
async fn untail(ctx: &ConnCtx<'_>, key: &(String, String), unknown: &str) {
    let stopped = ctx.tails.lock().await.remove(key);
    if let Some(entry) = stopped {
        entry.stop().await;
    } else {
        debug!("{unknown}");
    }
}

/// A gate run's follow key in a connection's [`TailRegistry`]: `gate` and
/// `gate:<pid>@<started, RFC 3339>`, which also names the run in the audit.
fn gate_key(pid: u32, started: DateTime<Utc>) -> (String, String) {
    (
        "gate".to_owned(),
        format!("gate:{pid}@{}", started.to_rfc3339()),
    )
}

/// Start following `path` for `session_id`, replacing this connection's
/// follow of the same file; the refusal's code and message otherwise.
async fn start(
    hub: &Hub,
    ctx: &ConnCtx<'_>,
    session_id: String,
    path: String,
) -> Result<(), Refusal> {
    // Subscribed before the lookup, so a removal right after it is seen.
    let events = hub.sessions.subscribe();
    let Some(record) = hub.sessions.get(&session_id) else {
        return Err((NOT_FOUND, format!("unknown session: {session_id}")));
    };
    let working = file_tail::session_folders(&lock(&record))
        .into_iter()
        .next();
    let refuse = |why: String| {
        (
            INVALID_REQUEST,
            format!("refusing to follow {path:?}: {why}"),
        )
    };
    let normal = crate::host_path::check(working.as_deref(), &path).map_err(refuse)?;
    file_tail::prepare(normal.clone()).await.map_err(refuse)?;
    let key = (session_id.clone(), path.clone());
    stop_under(ctx, &key).await;
    if let Some(device) = super::folder::audit_device(ctx.auth) {
        super::folder::audit_read("tail", &device, &session_id, &normal);
    }
    let sessions = Arc::clone(&hub.sessions);
    let spec = Follow {
        echo: Echo::File {
            session_id: session_id.clone(),
            path,
        },
        normal,
    };
    let until = async move { removed(events, &sessions, &session_id).await };
    spawn_follow(ctx, key, std::future::ready(Some(spec)), until).await;
    Ok(())
}

/// Start following the log of gate `pid`'s run that took its slot, or whose
/// process started, at `started`, replacing this connection's follow of the
/// same run. The log is looked up on the follow's own task ([`GateLookup`]),
/// so the connection's loop waits for no disk read. The follow ends only when
/// stopped: by `UntailGateLog`, a restart or the connection's end.
async fn start_gate_log(
    hub: &Hub,
    ctx: &ConnCtx<'_>,
    pid: u32,
    started: DateTime<Utc>,
    request_id: Option<String>,
) {
    let Some(gate) = hub.gate_state.as_ref().filter(|gate| gate.installed()) else {
        let refusal = (UNSUPPORTED_MESSAGE, NO_GATE_STATE.to_owned());
        answer(ctx.out_tx, refusal, request_id);
        return;
    };
    let key = gate_key(pid, started);
    let lookup = GateLookup {
        gate: gate.clone(),
        repos: RepoFolders::registered(&hub.state),
        pid,
        started,
        device: super::folder::audit_device(ctx.auth),
        run: key.1.clone(),
    };
    let out_tx = ctx.out_tx.clone();
    let found = async move {
        lookup
            .find()
            .await
            .map_err(|refusal| answer(&out_tx, refusal, request_id))
            .ok()
    };
    stop_under(ctx, &key).await;
    spawn_follow(ctx, key, found, std::future::pending()).await;
}

/// What a gate log follow's task needs to find the log it follows.
struct GateLookup {
    gate: GateHub,
    repos: RepoFolders,
    pid: u32,
    started: DateTime<Utc>,
    /// The tailnet device to audit the follow for, when it is one.
    device: Option<String>,
    /// The run as the audit names it.
    run: String,
}

impl GateLookup {
    /// The follow of the run's log, the path taken from the hub's gate state
    /// or the gate's journal, or why there is none.
    async fn find(self) -> Result<Follow, Refusal> {
        let (pid, started) = (self.pid, self.started);
        let normal = self
            .gate
            .find_gate_log(pid, started, self.repos)
            .await
            .map_err(|why| no_gate_log(why, pid, started))?;
        file_tail::prepare(normal.clone()).await.map_err(|why| {
            (
                INVALID_REQUEST,
                format!("refusing to follow gate log {:?}: {why}", normal.display()),
            )
        })?;
        if let Some(device) = self.device {
            super::folder::audit_read("gate-log", &device, &self.run, &normal);
        }
        Ok(Follow {
            echo: Echo::GateLog { pid, started },
            normal,
        })
    }
}

/// The refusal's code and message for a run whose log the hub cannot give.
fn no_gate_log(why: NoGateLog, pid: u32, started: DateTime<Utc>) -> Refusal {
    match why {
        NoGateLog::Unknown => {
            let started = started.to_rfc3339();
            (
                NOT_FOUND,
                format!("unknown gate run: pid {pid} started {started}"),
            )
        }
        NoGateLog::Overwritten => (
            LOG_OVERWRITTEN,
            "a later run has overwritten this log".to_owned(),
        ),
    }
}

/// Stop this connection's follow under `key`, if it has one, and wait for
/// its task to end, so nothing it sends comes after what follows.
async fn stop_under(ctx: &ConnCtx<'_>, key: &(String, String)) {
    let old = ctx.tails.lock().await.remove(key);
    if let Some(old) = old {
        old.stop().await;
    }
}

/// Run the follow `spec` resolves to on a task of its own until it is stopped
/// or `until` resolves, registered in this connection's follows under `key`
/// before the task can end; the task forgets its entry when it ends. A stop
/// that comes before `spec` resolves drops it unfinished, and a `spec` of
/// `None` follows nothing.
async fn spawn_follow(
    ctx: &ConnCtx<'_>,
    key: (String, String),
    spec: impl Future<Output = Option<Follow>> + Send + 'static,
    until: impl Future<Output = ()> + Send + 'static,
) {
    let id = NEXT_FOLLOW.fetch_add(1, Ordering::Relaxed);
    let token = CancellationToken::new();
    let registry = Arc::clone(ctx.tails);
    let file_tx = ctx.file_tx.clone();
    let follow_token = token.clone();
    // Held across the spawn, so the task cannot forget its entry before it
    // is there.
    let mut tails = ctx.tails.lock().await;
    let entry_key = key.clone();
    let task = tokio::spawn(async move {
        let followed = async move {
            let spec = tokio::select! {
                biased;
                () = follow_token.cancelled() => None,
                spec = spec => spec,
            };
            if let Some(spec) = spec {
                file_tail::follow(spec, file_tx, follow_token).await;
            }
        };
        tokio::select! {
            () = followed => {}
            () = until => {}
        }
        forget(&registry, &entry_key, id).await;
    });
    tails.insert(key, TailEntry { id, token, task });
}

/// Drop a finished follow's entry, unless the key since belongs to a newer
/// follow or whoever stopped it already took it.
async fn forget(tails: &TailRegistry, key: &(String, String), id: u64) {
    let mut tails = tails.lock().await;
    if tails.get(key).is_some_and(|entry| entry.id == id) {
        tails.remove(key);
    }
}

/// Resolves once `session_id` leaves the registry.
async fn removed(
    mut events: broadcast::Receiver<SessionEvent>,
    sessions: &SessionRegistry,
    session_id: &str,
) {
    loop {
        match events.recv().await {
            Ok(SessionEvent::Removed(id)) if id == session_id => return,
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(_)) => {
                if sessions.get(session_id).is_none() {
                    return;
                }
            }
            Err(broadcast::error::RecvError::Closed) => std::future::pending::<()>().await,
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect; panic messages aid debugging"
)]
mod tests {
    use super::super::connection::{AuthKind, FetchRegistry, PtyLane, stop_transfers};
    use super::super::dispatch;
    use super::super::test_support::{
        HANG_GUARD, ScratchDir, enable_gate_state, enable_gate_state_with_history, idle_record,
        test_hub,
    };
    use super::*;
    use crate::file_tail::hooks::{OpenHold, make_dir_link};
    use crate::gate_state::{HistoryLists, busy_wire_state};
    use base64::Engine as _;
    use chrono::{DateTime, Utc};
    use protocol::SessionMember;
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use tokio::sync::mpsc;

    /// One connection's queues and registries, as `client_session` holds
    /// them.
    struct Conn {
        out_tx: mpsc::UnboundedSender<DaemonMessage>,
        out_rx: mpsc::UnboundedReceiver<DaemonMessage>,
        file_tx: mpsc::Sender<DaemonMessage>,
        file_rx: mpsc::Receiver<DaemonMessage>,
        lane: Arc<PtyLane>,
        fetches: FetchRegistry,
        tails: TailRegistry,
    }

    impl Conn {
        fn new() -> Self {
            let (out_tx, out_rx) = mpsc::unbounded_channel();
            let (file_tx, file_rx) = mpsc::channel(16);
            Self {
                out_tx,
                out_rx,
                file_tx,
                file_rx,
                lane: Arc::default(),
                fetches: FetchRegistry::default(),
                tails: TailRegistry::default(),
            }
        }

        async fn send(&self, hub: &Hub, msg: ClientMessage) {
            let ctx = ConnCtx {
                out_tx: &self.out_tx,
                file_tx: &self.file_tx,
                pty_lane: &self.lane,
                fetches: &self.fetches,
                tails: &self.tails,
                client_id: "c1",
                client_name: None,
                connection: 1,
                auth: &AuthKind::Local,
            };
            dispatch(hub, msg, &ctx).await.expect("dispatch succeeds");
        }

        async fn tail(&self, hub: &Hub, path: &str) {
            let msg = ClientMessage::TailFile {
                session_id: "s1".to_owned(),
                path: path.to_owned(),
                request_id: Some("req".to_owned()),
            };
            self.send(hub, msg).await;
        }

        /// The next `FileTail`: its data, offset and reset flag.
        async fn next_tail(&mut self) -> (Vec<u8>, u64, bool) {
            let msg = tokio::time::timeout(HANG_GUARD, self.file_rx.recv())
                .await
                .expect("hung waiting for a FileTail")
                .expect("the file queue stays open");
            let DaemonMessage::FileTail {
                data_b64,
                offset,
                reset,
                session_id,
                ..
            } = msg
            else {
                panic!("expected a FileTail, got {msg:?}");
            };
            assert_eq!(session_id, "s1");
            let data = base64::engine::general_purpose::STANDARD
                .decode(data_b64)
                .expect("valid base64");
            (data, offset, reset)
        }

        /// Collect the `FileTail`s after a change to a followed file until
        /// the held text is `new`. The first must be a reset; the change and
        /// the follow's read may overlap, so `new` can arrive in parts, and
        /// the held text is only ever the start of it.
        async fn reset_until_held(&mut self, new: &[u8]) {
            let mut held = Vec::new();
            let mut first = true;
            while first || held != new {
                let (data, offset, reset) = self.next_tail().await;
                assert!(reset || !first, "the change is a reset");
                first = false;
                if reset {
                    held.clear();
                }
                assert_eq!(offset, held.len() as u64);
                held.extend(data);
                assert!(
                    new.starts_with(&held),
                    "held {held:?} is not of the new file"
                );
            }
        }

        /// Wait until every follow has ended: with this side's sender gone,
        /// the file queue closes once the last follow drops its own.
        async fn follows_ended(mut self) {
            drop(self.file_tx);
            let ended = tokio::time::timeout(HANG_GUARD, async {
                while self.file_rx.recv().await.is_some() {}
            })
            .await;
            assert!(ended.is_ok(), "hung: a follow kept running");
        }

        fn refusal(&mut self) -> (String, Option<String>) {
            match self.out_rx.try_recv() {
                Ok(DaemonMessage::Error {
                    code, request_id, ..
                }) => (code.expect("a refusal carries a code"), request_id),
                other => panic!("expected a refusal, got {other:?}"),
            }
        }

        /// The next refusal's code and message.
        fn refusal_why(&mut self) -> (String, String) {
            match self.out_rx.try_recv() {
                Ok(DaemonMessage::Error { code, message, .. }) => {
                    (code.expect("a refusal carries a code"), message)
                }
                other => panic!("expected a refusal, got {other:?}"),
            }
        }

        /// The next refusal's code and message, waited for.
        async fn next_refusal_why(&mut self) -> (String, String) {
            let msg = tokio::time::timeout(HANG_GUARD, self.out_rx.recv())
                .await
                .expect("hung waiting for a refusal");
            match msg {
                Some(DaemonMessage::Error { code, message, .. }) => {
                    (code.expect("a refusal carries a code"), message)
                }
                other => panic!("expected a refusal, got {other:?}"),
            }
        }

        /// The next refusal's code and request id, waited for.
        async fn next_refusal(&mut self) -> (String, Option<String>) {
            let msg = tokio::time::timeout(HANG_GUARD, self.out_rx.recv())
                .await
                .expect("hung waiting for a refusal");
            match msg {
                Some(DaemonMessage::Error {
                    code, request_id, ..
                }) => (code.expect("a refusal carries a code"), request_id),
                other => panic!("expected a refusal, got {other:?}"),
            }
        }

        /// Wait until every follow's entry is forgotten.
        async fn entries_gone(&self) {
            tokio::time::timeout(HANG_GUARD, async {
                while !self.tails.lock().await.is_empty() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("hung: a follow's entry was kept");
        }

        /// Ask to follow gate `pid`'s run that took its slot at [`run_started`].
        async fn tail_gate(&self, hub: &Hub, pid: u32) {
            let msg = ClientMessage::TailGateLog {
                pid,
                started: run_started(),
                request_id: Some("req".to_owned()),
            };
            self.send(hub, msg).await;
        }

        /// The next `GateLogTail`: its data, offset and reset flag.
        async fn next_gate_tail(&mut self) -> (Vec<u8>, u64, bool) {
            let msg = tokio::time::timeout(HANG_GUARD, self.file_rx.recv())
                .await
                .expect("hung waiting for a GateLogTail")
                .expect("the file queue stays open");
            let DaemonMessage::GateLogTail {
                pid,
                started,
                data_b64,
                offset,
                reset,
            } = msg
            else {
                panic!("expected a GateLogTail, got {msg:?}");
            };
            assert_eq!((pid, started), (RUN_PID, run_started()));
            let data = base64::engine::general_purpose::STANDARD
                .decode(data_b64)
                .expect("valid base64");
            (data, offset, reset)
        }
    }

    /// A hub holding session `s1` whose working folder is `<scratch>/work`,
    /// beside `<scratch>/outside/secret.log`.
    fn hub_with_folder(tag: &str) -> (Hub, ScratchDir, PathBuf) {
        let (hub, scratch) = test_hub(tag);
        let folder = scratch.path().join("work");
        let outside = scratch.path().join("outside");
        std::fs::create_dir_all(&folder).expect("create folder");
        std::fs::create_dir_all(&outside).expect("create outside");
        std::fs::write(outside.join("secret.log"), "secret").expect("write outside");
        let mut record = idle_record("s1");
        record.members = vec![SessionMember {
            repo_id: "r1".to_owned(),
            repo_name: "repo".to_owned(),
            branch: "main".to_owned(),
            worktree_path: folder.display().to_string(),
            start_sha: None,
        }];
        hub.sessions.insert(record);
        (hub, scratch, folder)
    }

    fn append(path: &Path, bytes: &[u8]) {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .expect("open for append");
        file.write_all(bytes).expect("append");
    }

    #[tokio::test]
    async fn a_tail_sends_the_last_64k_then_new_bytes() {
        let (hub, _scratch, folder) = hub_with_folder("tail-last");
        let content: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(folder.join("build.log"), &content).expect("write log");
        let mut conn = Conn::new();
        conn.tail(&hub, "build.log").await;

        let (data, offset, reset) = conn.next_tail().await;
        assert_eq!(offset, 100_000 - 65_536);
        assert_eq!(data, content[100_000 - 65_536..]);
        assert!(reset);

        append(&folder.join("build.log"), b"hello\n");
        let (data, offset, reset) = conn.next_tail().await;
        assert_eq!(
            (data.as_slice(), offset, reset),
            (&b"hello\n"[..], 100_000, false)
        );
        assert!(conn.out_rx.try_recv().is_err(), "a follow sends no reply");
    }

    #[tokio::test]
    async fn a_shrunk_file_resets_the_tail() {
        let (hub, _scratch, folder) = hub_with_folder("tail-shrink");
        let log = folder.join("run.log");
        std::fs::write(&log, "0123456789").expect("write log");
        let mut conn = Conn::new();
        conn.tail(&hub, "run.log").await;
        assert_eq!(conn.next_tail().await, (b"0123456789".to_vec(), 0, true));

        std::fs::write(&log, "abc").expect("shrink log");
        conn.reset_until_held(b"abc").await;
    }

    #[tokio::test]
    async fn a_path_outside_the_sessions_folders_is_followed() {
        let (hub, scratch, _folder) = hub_with_folder("tail-outside");
        let mut conn = Conn::new();
        let absolute = scratch.path().join("outside").join("secret.log");
        for path in [
            absolute.display().to_string(),
            "../outside/secret.log".to_owned(),
        ] {
            conn.tail(&hub, &path).await;
            assert!(conn.out_rx.try_recv().is_err(), "{path:?} is not refused");
            assert_eq!(conn.next_tail().await, (b"secret".to_vec(), 0, true));
        }
        conn.send(
            &hub,
            ClientMessage::TailFile {
                session_id: "nobody".to_owned(),
                path: "a.log".to_owned(),
                request_id: None,
            },
        )
        .await;
        assert_eq!(conn.refusal(), ("not_found".to_owned(), None));
        assert_eq!(conn.tails.lock().await.len(), 2);
    }

    #[tokio::test]
    async fn a_symlink_out_of_the_folder_is_followed_to_its_target() {
        let (hub, scratch, folder) = hub_with_folder("tail-link");
        // A symlink needs developer mode or elevation on Windows and a
        // junction needs `cmd`; with neither there is no link to test.
        if !make_dir_link(&folder.join("link"), &scratch.path().join("outside")) {
            return;
        }
        let mut conn = Conn::new();
        conn.tail(&hub, "link/secret.log").await;
        assert!(conn.out_rx.try_recv().is_err(), "the link is not refused");
        assert_eq!(conn.next_tail().await, (b"secret".to_vec(), 0, true));
        let missing = OpenHold::new("not-yet.log");
        conn.tail(&hub, "link/not-yet.log").await;
        tokio::time::timeout(HANG_GUARD, missing.entered())
            .await
            .expect("hung: the follow never opened its file");
        assert!(
            conn.out_rx.try_recv().is_err(),
            "a missing file under the link is waited for"
        );
        let appearing = OpenHold::new("not-yet.log");
        drop(missing);
        tokio::time::timeout(HANG_GUARD, appearing.entered())
            .await
            .expect("hung: the follow never opened its file again");
        std::fs::write(scratch.path().join("outside").join("not-yet.log"), "late")
            .expect("write log");
        drop(appearing);
        assert_eq!(conn.next_tail().await, (b"late".to_vec(), 0, true));
    }

    #[tokio::test]
    async fn a_missing_file_is_followed_once_it_appears() {
        let (hub, _scratch, folder) = hub_with_folder("tail-missing");
        let missing = OpenHold::new("new.log");
        let mut conn = Conn::new();
        conn.tail(&hub, "later/new.log").await;
        tokio::time::timeout(HANG_GUARD, missing.entered())
            .await
            .expect("hung: the follow never opened its file");
        assert!(
            conn.out_rx.try_recv().is_err(),
            "a missing file is not refused"
        );

        // The first open is held until it is seen, then let go to find the
        // file missing; the second open, taken only once that step was
        // applied, is held while the folder and file appear.
        let appearing = OpenHold::new("new.log");
        drop(missing);
        tokio::time::timeout(HANG_GUARD, appearing.entered())
            .await
            .expect("hung: the follow never opened its file again");
        std::fs::create_dir_all(folder.join("later")).expect("create folder");
        std::fs::write(folder.join("later").join("new.log"), "hi").expect("write log");
        drop(appearing);
        assert_eq!(conn.next_tail().await, (b"hi".to_vec(), 0, true));
    }

    #[tokio::test]
    async fn untail_stops_the_follow() {
        let (hub, _scratch, folder) = hub_with_folder("tail-untail");
        std::fs::write(folder.join("a.log"), "a").expect("write log");
        let mut conn = Conn::new();
        conn.tail(&hub, "a.log").await;
        conn.next_tail().await;
        conn.send(
            &hub,
            ClientMessage::UntailFile {
                session_id: "s1".to_owned(),
                path: "a.log".to_owned(),
            },
        )
        .await;
        assert_eq!(conn.tails.lock().await.len(), 0);
        conn.follows_ended().await;
    }

    #[tokio::test]
    async fn a_dropped_connection_stops_its_follows() {
        let (hub, _scratch, folder) = hub_with_folder("tail-dropped");
        std::fs::write(folder.join("a.log"), "a").expect("write log");
        std::fs::write(folder.join("b.log"), "b").expect("write log");
        let mut conn = Conn::new();
        conn.tail(&hub, "a.log").await;
        conn.tail(&hub, "b.log").await;
        conn.next_tail().await;
        conn.next_tail().await;
        // What `client_session` runs as the connection goes.
        stop_transfers(&conn.lane, &conn.fetches, &conn.tails).await;
        conn.follows_ended().await;
    }

    #[tokio::test]
    async fn removing_the_session_stops_its_follows() {
        let (hub, _scratch, folder) = hub_with_folder("tail-removed");
        std::fs::write(folder.join("a.log"), "a").expect("write log");
        let mut conn = Conn::new();
        conn.tail(&hub, "a.log").await;
        conn.next_tail().await;
        hub.sessions.remove("s1");
        let tails = Arc::clone(&conn.tails);
        conn.follows_ended().await;
        // The task forgets its entry just after its follow ends.
        let forgotten = tokio::time::timeout(HANG_GUARD, async {
            while !tails.lock().await.is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            forgotten.is_ok(),
            "hung: the ended follow was never forgotten"
        );
    }

    #[tokio::test]
    async fn ten_follows_on_one_connection_all_start() {
        let (hub, _scratch, folder) = hub_with_folder("tail-many");
        let mut conn = Conn::new();
        let names: Vec<String> = (1..=10).map(|n| format!("{n}.log")).collect();
        for name in &names {
            std::fs::write(folder.join(name), name).expect("write log");
            conn.tail(&hub, name).await;
            assert!(conn.out_rx.try_recv().is_err(), "{name} is not refused");
        }
        assert_eq!(conn.tails.lock().await.len(), 10);
        let mut first = Vec::new();
        for _ in 0..10 {
            first.push(String::from_utf8(conn.next_tail().await.0).expect("utf-8"));
        }
        first.sort();
        let mut expected = names.clone();
        expected.sort();
        assert_eq!(
            first, expected,
            "the fifth, sixth and tenth follows send too"
        );
        conn.tail(&hub, "1.log").await;
        assert!(conn.out_rx.try_recv().is_err(), "a repeat is taken");
        assert_eq!(conn.next_tail().await, (b"1.log".to_vec(), 0, true));
        assert_eq!(conn.tails.lock().await.len(), 10);
    }

    /// Refuse `path` and return why, asserting the code is `invalid_request`.
    async fn refused_why(conn: &mut Conn, hub: &Hub, path: &str) -> String {
        conn.tail(hub, path).await;
        let (code, why) = conn.refusal_why();
        assert_eq!(code, "invalid_request", "{path:?}: {why}");
        why
    }

    #[tokio::test]
    async fn a_unc_path_is_refused_without_touching_the_disk() {
        let (hub, _scratch, _folder) = hub_with_folder("tail-unc");
        let mut conn = Conn::new();
        // The unroutable address last: reaching it on disk would block.
        for path in [
            r"\\?\C:\x.log",
            r"\\.\pipe\rt681\x.log",
            "//server/share/x.log",
            r"\\10.255.255.1\s\x.log",
        ] {
            let why = refused_why(&mut conn, &hub, path).await;
            assert!(why.contains("network or device path"), "{path:?}: {why}");
        }
    }

    #[tokio::test]
    async fn a_path_over_the_length_or_depth_cap_is_refused() {
        let (hub, _scratch, _folder) = hub_with_folder("tail-caps");
        let mut conn = Conn::new();
        let deep = format!("{}x.log", "a/".repeat(64));
        let why = refused_why(&mut conn, &hub, &deep).await;
        assert!(why.contains("more than 64"), "{why}");
        let long = format!("{}.log", "a".repeat(1021));
        let why = refused_why(&mut conn, &hub, &long).await;
        assert!(why.contains("longer than 1024"), "{why}");
        let at_caps = format!("{}x.log", "a/".repeat(63));
        conn.tail(&hub, &at_caps).await;
        assert!(conn.out_rx.try_recv().is_err(), "64 deep is taken");
    }

    #[tokio::test]
    async fn a_link_to_an_unresolvable_target_is_refused() {
        let (hub, scratch, folder) = hub_with_folder("tail-dangling");
        // No link without developer mode, elevation or `cmd`: nothing to test.
        if !make_dir_link(&folder.join("link"), &scratch.path().join("missing")) {
            return;
        }
        let mut conn = Conn::new();
        let why = refused_why(&mut conn, &hub, "link/x.log").await;
        assert!(why.contains("link"), "{why}");
    }

    #[tokio::test]
    async fn a_huge_gap_jumps_to_the_last_64k_with_reset() {
        let (hub, _scratch, folder) = hub_with_folder("tail-gap");
        let log = folder.join("big.log");
        std::fs::write(&log, "0123456789").expect("write log");
        let mut conn = Conn::new();
        conn.tail(&hub, "big.log").await;
        assert_eq!(conn.next_tail().await, (b"0123456789".to_vec(), 0, true));

        // One length change, as a preallocating writer makes it.
        let grown = 10 + 200_000u64;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&log)
            .expect("open log")
            .set_len(grown)
            .expect("grow log");
        let (data, offset, reset) = conn.next_tail().await;
        assert_eq!((offset, reset), (grown - 65_536, true));
        assert_eq!(data, vec![0u8; 65_536]);
    }

    #[tokio::test]
    async fn a_restarted_follow_starts_with_reset() {
        let (hub, _scratch, folder) = hub_with_folder("tail-restart");
        std::fs::write(folder.join("a.log"), "abc").expect("write log");
        let mut conn = Conn::new();
        conn.tail(&hub, "a.log").await;
        assert_eq!(conn.next_tail().await, (b"abc".to_vec(), 0, true));
        conn.tail(&hub, "a.log").await;
        assert_eq!(conn.next_tail().await, (b"abc".to_vec(), 0, true));
    }

    /// The client drops a follow's `FileTail`s until one carries `reset`
    /// (`ChatTails::on_file_tail`), so every fresh follow's first message
    /// carries it: for a file with bytes, an empty file and a file that
    /// appears later.
    #[tokio::test]
    async fn a_fresh_follow_starts_with_reset() {
        let (hub, _scratch, folder) = hub_with_folder("tail-fresh-reset");
        std::fs::write(folder.join("full.log"), "first\n").expect("write log");
        std::fs::write(folder.join("empty.log"), "").expect("write log");

        let mut full = Conn::new();
        full.tail(&hub, "full.log").await;
        assert_eq!(
            full.next_tail().await,
            (b"first\n".to_vec(), 0, true),
            "a file with bytes"
        );

        let mut empty = Conn::new();
        empty.tail(&hub, "empty.log").await;
        assert_eq!(
            empty.next_tail().await,
            (Vec::new(), 0, true),
            "an empty file"
        );

        // The first open is held until it is seen, then let go to find the
        // file missing; the second open, taken only once that step was
        // applied, is held while the file is written.
        let missing = OpenHold::new("later.log");
        let mut later = Conn::new();
        later.tail(&hub, "later.log").await;
        tokio::time::timeout(HANG_GUARD, missing.entered())
            .await
            .expect("hung: the follow never opened its file");
        let appearing = OpenHold::new("later.log");
        drop(missing);
        tokio::time::timeout(HANG_GUARD, appearing.entered())
            .await
            .expect("hung: the follow never opened its file again");
        std::fs::write(folder.join("later.log"), "x\n").expect("write log");
        drop(appearing);
        assert_eq!(
            later.next_tail().await,
            (b"x\n".to_vec(), 0, true),
            "a file that appears"
        );
    }

    #[tokio::test]
    async fn stopping_a_hung_open_does_not_wait_for_it() {
        let (hub, _scratch, folder) = hub_with_folder("tail-hung");
        for name in ["hung.log", "1.log", "2.log", "3.log", "4.log"] {
            std::fs::write(folder.join(name), name).expect("write log");
        }
        let hold = OpenHold::new("hung.log");
        let mut conn = Conn::new();
        conn.tail(&hub, "hung.log").await;
        tokio::time::timeout(HANG_GUARD, hold.entered())
            .await
            .expect("hung: the follow never opened its file");
        for name in ["1.log", "2.log", "3.log"] {
            conn.tail(&hub, name).await;
        }
        let untail = ClientMessage::UntailFile {
            session_id: "s1".to_owned(),
            path: "hung.log".to_owned(),
        };
        tokio::time::timeout(HANG_GUARD, conn.send(&hub, untail))
            .await
            .expect("hung: stopping the follow waited on its open");
        conn.tail(&hub, "4.log").await;
        assert!(
            conn.out_rx.try_recv().is_err(),
            "a follow after the stopped one starts"
        );
        let mut first = Vec::new();
        for _ in 0..4 {
            first.push(conn.next_tail().await.0);
        }
        first.sort();
        assert_eq!(first, [&b"1.log"[..], b"2.log", b"3.log", b"4.log"]);
        drop(hold);
    }

    #[tokio::test]
    async fn a_rerun_that_regrows_past_the_offset_is_a_reset() {
        let (hub, _scratch, folder) = hub_with_folder("tail-regrow");
        let log = folder.join("run.log");
        std::fs::write(&log, "0123456789").expect("write log");
        let mut conn = Conn::new();
        conn.tail(&hub, "run.log").await;
        assert_eq!(conn.next_tail().await, (b"0123456789".to_vec(), 0, true));

        // Rewritten in place and longer, never shorter than the offset.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&log)
            .expect("open log")
            .write_all(b"abcdefghijklmnop")
            .expect("rewrite log");
        conn.reset_until_held(b"abcdefghijklmnop").await;
    }

    /// The gate whose run the gate log tests follow.
    const RUN_PID: u32 = 4242;

    /// When [`RUN_PID`]'s run took its slot.
    fn run_started() -> DateTime<Utc> {
        "2026-10-01T11:00:00.5Z".parse().expect("a moment")
    }

    /// A hub whose published gate state holds one busy claim, [`RUN_PID`]'s,
    /// logging to `<scratch>/gate/<name>`, which this does not create.
    fn gate_log_hub(tag: &str, name: &str) -> (Hub, ScratchDir, PathBuf) {
        let (mut hub, scratch) = test_hub(tag);
        let log = scratch.path().join("gate").join(name);
        let claim = protocol::GateClaim {
            pid: Some(RUN_PID),
            started: Some(run_started()),
            log: Some(log.display().to_string()),
            ..protocol::GateClaim::default()
        };
        enable_gate_state(&mut hub, Some(busy_wire_state(vec![claim])), None);
        (hub, scratch, log)
    }

    /// Write `bytes` to `log`, creating its folder.
    fn write_log(log: &Path, bytes: &[u8]) {
        if let Some(folder) = log.parent() {
            std::fs::create_dir_all(folder).expect("create the log folder");
        }
        std::fs::write(log, bytes).expect("write log");
    }

    #[tokio::test]
    async fn a_gate_log_tail_sends_the_last_64k_then_new_bytes() {
        let (hub, _scratch, log) = gate_log_hub("gate-tail-last", "run.log");
        let content: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        write_log(&log, &content);
        let mut conn = Conn::new();
        conn.tail_gate(&hub, RUN_PID).await;

        let (data, offset, reset) = conn.next_gate_tail().await;
        assert_eq!(offset, 100_000 - 65_536);
        assert_eq!(data, content[100_000 - 65_536..]);
        assert!(reset);

        append(&log, b"hello\n");
        let (data, offset, reset) = conn.next_gate_tail().await;
        assert_eq!(
            (data.as_slice(), offset, reset),
            (&b"hello\n"[..], 100_000, false)
        );
        assert!(conn.out_rx.try_recv().is_err(), "a follow sends no reply");
    }

    #[tokio::test]
    async fn an_unknown_gate_run_is_refused() {
        let (hub, _scratch, log) = gate_log_hub("gate-tail-unknown", "run.log");
        write_log(&log, b"run");
        let mut conn = Conn::new();
        conn.tail_gate(&hub, RUN_PID + 1).await;
        let (code, message) = conn.next_refusal_why().await;
        assert_eq!(code, "not_found");
        assert_eq!(
            message,
            format!(
                "unknown gate run: pid {} started {}",
                RUN_PID + 1,
                run_started().to_rfc3339()
            )
        );
        conn.tail_gate(&hub, RUN_PID + 1).await;
        assert_eq!(
            conn.next_refusal().await,
            ("not_found".to_owned(), Some("req".to_owned()))
        );
        conn.entries_gone().await;
    }

    #[tokio::test]
    async fn an_overwritten_gate_log_is_refused() {
        let (mut hub, scratch) = test_hub("gate-tail-overwritten");
        let log = scratch.path().join("gate").join("run.log");
        let claim = |pid, started| protocol::GateClaim {
            pid: Some(pid),
            started: Some(started),
            log: Some(log.display().to_string()),
            ..protocol::GateClaim::default()
        };
        let later = run_started() + chrono::Duration::minutes(1);
        let claims = vec![claim(RUN_PID, run_started()), claim(RUN_PID + 1, later)];
        enable_gate_state(&mut hub, Some(busy_wire_state(claims)), None);
        write_log(&log, b"the later run's");
        let mut conn = Conn::new();
        conn.tail_gate(&hub, RUN_PID).await;
        assert_eq!(
            conn.next_refusal_why().await,
            (
                "log_overwritten".to_owned(),
                "a later run has overwritten this log".to_owned()
            )
        );
        conn.follows_ended().await;
    }

    #[tokio::test]
    async fn a_missing_gate_log_is_followed_once_it_appears() {
        let (hub, _scratch, log) = gate_log_hub("gate-tail-missing", "later/gate-new.log");
        let missing = OpenHold::new("gate-new.log");
        let mut conn = Conn::new();
        conn.tail_gate(&hub, RUN_PID).await;
        tokio::time::timeout(HANG_GUARD, missing.entered())
            .await
            .expect("hung: the follow never opened its log");
        assert!(
            conn.out_rx.try_recv().is_err(),
            "a missing log is not refused"
        );

        // As in `a_missing_file_is_followed_once_it_appears`: the second
        // open is held while the folder and log appear.
        let appearing = OpenHold::new("gate-new.log");
        drop(missing);
        tokio::time::timeout(HANG_GUARD, appearing.entered())
            .await
            .expect("hung: the follow never opened its log again");
        write_log(&log, b"hi");
        drop(appearing);
        assert_eq!(conn.next_gate_tail().await, (b"hi".to_vec(), 0, true));
    }

    #[tokio::test]
    async fn untail_gate_log_stops_the_follow() {
        let (hub, _scratch, log) = gate_log_hub("gate-tail-untail", "run.log");
        write_log(&log, b"a");
        let mut conn = Conn::new();
        conn.tail_gate(&hub, RUN_PID).await;
        conn.next_gate_tail().await;
        conn.send(
            &hub,
            ClientMessage::UntailGateLog {
                pid: RUN_PID,
                started: run_started(),
            },
        )
        .await;
        assert_eq!(conn.tails.lock().await.len(), 0);
        conn.follows_ended().await;
    }

    #[tokio::test]
    async fn a_gate_log_tail_without_gate_state_is_refused() {
        let (hub, _scratch) = test_hub("gate-tail-no-state");
        let mut conn = Conn::new();
        conn.tail_gate(&hub, RUN_PID).await;
        assert_eq!(
            conn.refusal(),
            (
                protocol::error_codes::UNSUPPORTED_MESSAGE.to_owned(),
                Some("req".to_owned())
            )
        );
        assert_eq!(conn.tails.lock().await.len(), 0);
    }

    /// A hub that has published no claim and served no history, whose gate's
    /// journal holds [`RUN_PID`]'s queued run, its process started at
    /// [`run_started`], logging to `log`; with the count of its reads.
    fn journal_hub(tag: &str, log: &str) -> (Hub, ScratchDir, PathBuf, Arc<AtomicU64>) {
        let (mut hub, scratch) = test_hub(tag);
        let log = scratch.path().join("gate").join(log);
        let mut run =
            crate::dashboard::tracks::test_run(protocol::GateRunState::Running, None, None);
        run.pid = RUN_PID;
        run.process_start = Some(run_started());
        run.log = Some(log.display().to_string());
        let reads = Arc::new(AtomicU64::new(0));
        let counted = Arc::clone(&reads);
        let history = move |_: RepoFolders| {
            counted.fetch_add(1, Ordering::SeqCst);
            Some(HistoryLists {
                runs: vec![run.clone()],
                ..HistoryLists::default()
            })
        };
        enable_gate_state_with_history(&mut hub, None, None, Arc::new(history));
        (hub, scratch, log, reads)
    }

    /// A hub as [`journal_hub`] makes it, whose every journal read says it began on `entered` and then parks until
    /// `release` is dropped.
    struct ParkedJournal {
        hub: Hub,
        _scratch: ScratchDir,
        entered: mpsc::UnboundedReceiver<()>,
        release: std::sync::mpsc::Sender<()>,
    }

    impl ParkedJournal {
        fn new(tag: &str) -> Self {
            let (mut hub, scratch) = test_hub(tag);
            let log = scratch.path().join("gate").join("run.log");
            write_log(&log, b"queued");
            let mut run =
                crate::dashboard::tracks::test_run(protocol::GateRunState::Running, None, None);
            run.pid = RUN_PID;
            run.process_start = Some(run_started());
            run.log = Some(log.display().to_string());
            let (began, entered) = mpsc::unbounded_channel();
            let (release, parked) = std::sync::mpsc::channel::<()>();
            let parked = std::sync::Mutex::new(parked);
            let history = move |_: RepoFolders| {
                let _ = began.send(());
                // Ends when `release` drops; the bound only keeps a failed test from hanging.
                let _ = lock(&parked).recv_timeout(HANG_GUARD);
                Some(HistoryLists {
                    runs: vec![run.clone()],
                    ..HistoryLists::default()
                })
            };
            enable_gate_state_with_history(&mut hub, None, None, Arc::new(history));
            Self {
                hub,
                _scratch: scratch,
                entered,
                release,
            }
        }

        /// Send `conn`'s follow of [`RUN_PID`] and wait for its journal read to begin.
        async fn park(&mut self, conn: &Conn) {
            tokio::time::timeout(HANG_GUARD, conn.tail_gate(&self.hub, RUN_PID))
                .await
                .expect("hung: the connection's loop waited for the journal read");
            tokio::time::timeout(HANG_GUARD, self.entered.recv())
                .await
                .expect("hung: the journal was never read");
        }
    }

    /// `conn` stops its follow of [`RUN_PID`].
    async fn untail_run(conn: &Conn, hub: &Hub) {
        let msg = ClientMessage::UntailGateLog {
            pid: RUN_PID,
            started: run_started(),
        };
        tokio::time::timeout(HANG_GUARD, conn.send(hub, msg))
            .await
            .expect("hung: stopping the lookup waited for the journal read");
    }

    /// How many messages still come on `conn`'s file queue before every task holding it has ended.
    async fn remaining_tails(conn: Conn) -> usize {
        let Conn {
            file_tx,
            mut file_rx,
            ..
        } = conn;
        drop(file_tx);
        let mut count = 0;
        tokio::time::timeout(HANG_GUARD, async {
            while file_rx.recv().await.is_some() {
                count += 1;
            }
        })
        .await
        .expect("hung: a follow kept running");
        count
    }

    #[tokio::test]
    async fn another_message_is_answered_while_the_journal_read_is_parked() {
        let mut journal = ParkedJournal::new("gate-park-other");
        let mut conn = Conn::new();
        journal.park(&conn).await;

        conn.tail(&journal.hub, "a.log").await;

        assert_eq!(
            conn.refusal().0,
            "not_found",
            "the unknown session is answered"
        );
        drop(journal.release);
        assert_eq!(conn.next_gate_tail().await, (b"queued".to_vec(), 0, true));
    }

    #[tokio::test]
    async fn untail_during_a_parked_lookup_sends_nothing() {
        let mut journal = ParkedJournal::new("gate-park-untail");
        let mut conn = Conn::new();
        journal.park(&conn).await;

        untail_run(&conn, &journal.hub).await;

        assert_eq!(conn.tails.lock().await.len(), 0);
        drop(journal.release);
        assert!(conn.out_rx.try_recv().is_err(), "no error is sent");
        assert_eq!(remaining_tails(conn).await, 0);
    }

    #[tokio::test]
    async fn a_repeat_during_a_parked_lookup_follows_once() {
        let mut journal = ParkedJournal::new("gate-park-repeat");
        let mut conn = Conn::new();
        journal.park(&conn).await;
        tokio::time::timeout(HANG_GUARD, conn.tail_gate(&journal.hub, RUN_PID))
            .await
            .expect("hung: the repeat waited for the journal read");

        drop(journal.release);

        assert_eq!(conn.next_gate_tail().await, (b"queued".to_vec(), 0, true));
        assert_eq!(conn.tails.lock().await.len(), 1);
        untail_run(&conn, &journal.hub).await;
        assert!(conn.out_rx.try_recv().is_err(), "no error is sent");
        assert_eq!(remaining_tails(conn).await, 0);
    }

    #[tokio::test]
    async fn a_closing_connection_ends_its_parked_lookup() {
        let mut journal = ParkedJournal::new("gate-park-close");
        let conn = Conn::new();
        journal.park(&conn).await;

        stop_transfers(&conn.lane, &conn.fetches, &conn.tails).await;

        assert_eq!(remaining_tails(conn).await, 0);
        drop(journal.release);
    }

    #[tokio::test]
    async fn a_run_only_the_gate_journal_holds_is_followed() {
        let (hub, _scratch, log, reads) = journal_hub("gate-tail-journal", "run.log");
        write_log(&log, b"queued");
        let mut conn = Conn::new();
        conn.tail_gate(&hub, RUN_PID).await;
        assert_eq!(conn.next_gate_tail().await, (b"queued".to_vec(), 0, true));
        conn.tail_gate(&hub, RUN_PID).await;
        assert_eq!(conn.next_gate_tail().await, (b"queued".to_vec(), 0, true));
        assert_eq!(
            reads.load(Ordering::SeqCst),
            1,
            "a run found once is known without another read"
        );
    }

    #[tokio::test]
    async fn a_run_the_gate_journal_does_not_hold_is_refused_after_one_read() {
        let (hub, _scratch, log, reads) = journal_hub("gate-tail-journal-miss", "run.log");
        write_log(&log, b"queued");
        let mut conn = Conn::new();
        conn.tail_gate(&hub, RUN_PID + 1).await;
        assert_eq!(
            conn.next_refusal().await,
            ("not_found".to_owned(), Some("req".to_owned()))
        );
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        conn.entries_gone().await;
    }
}
