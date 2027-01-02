//! What the tests of the file follows and of the gate log's follow and view
//! share: one connection's queues and registries, and hubs that know one gate
//! run.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect; panic messages aid debugging"
)]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Utc};
use protocol::{ClientMessage, DaemonMessage};
use tokio::sync::mpsc;

use super::connection::{AuthKind, ConnCtx, FetchRegistry, PtyLane, TailRegistry};
use super::test_support::{
    HANG_GUARD, ScratchDir, enable_gate_state, enable_gate_state_with_history, test_hub,
};
use super::{Hub, dispatch};
use crate::file_tail::hooks::OpenHold;
use crate::gate_state::{HistoryLists, RepoFolders, busy_wire_state};
use crate::sync::lock;

/// One connection's queues and registries, as `client_session` holds
/// them.
pub(super) struct Conn {
    pub(super) out_tx: mpsc::UnboundedSender<DaemonMessage>,
    pub(super) out_rx: mpsc::UnboundedReceiver<DaemonMessage>,
    pub(super) file_tx: mpsc::Sender<DaemonMessage>,
    pub(super) file_rx: mpsc::Receiver<DaemonMessage>,
    pub(super) lane: Arc<PtyLane>,
    pub(super) fetches: FetchRegistry,
    pub(super) tails: TailRegistry,
}

impl Conn {
    pub(super) fn new() -> Self {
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

    pub(super) async fn send(&self, hub: &Hub, msg: ClientMessage) {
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

    pub(super) async fn tail(&self, hub: &Hub, path: &str) {
        let msg = ClientMessage::TailFile {
            session_id: "s1".to_owned(),
            path: path.to_owned(),
            request_id: Some("req".to_owned()),
        };
        self.send(hub, msg).await;
    }

    /// Wait until every follow has ended: with this side's sender gone,
    /// the file queue closes once the last follow drops its own.
    pub(super) async fn follows_ended(mut self) {
        drop(self.file_tx);
        let ended = tokio::time::timeout(HANG_GUARD, async {
            while self.file_rx.recv().await.is_some() {}
        })
        .await;
        assert!(ended.is_ok(), "hung: a follow kept running");
    }

    pub(super) fn refusal(&mut self) -> (String, Option<String>) {
        match self.out_rx.try_recv() {
            Ok(DaemonMessage::Error {
                code, request_id, ..
            }) => (code.expect("a refusal carries a code"), request_id),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// The next refusal's code and message, waited for.
    pub(super) async fn next_refusal_why(&mut self) -> (String, String) {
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
    pub(super) async fn next_refusal(&mut self) -> (String, Option<String>) {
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
    pub(super) async fn entries_gone(&self) {
        tokio::time::timeout(HANG_GUARD, async {
            while !self.tails.lock().await.is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("hung: a follow's entry was kept");
    }

    /// Ask to follow gate `pid`'s run that took its slot at [`run_started`].
    pub(super) async fn tail_gate(&self, hub: &Hub, pid: u32) {
        let msg = ClientMessage::TailGateLog {
            pid,
            started: run_started(),
            request_id: Some("req".to_owned()),
        };
        self.send(hub, msg).await;
    }
}

pub(super) fn append(path: &Path, bytes: &[u8]) {
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("open for append");
    file.write_all(bytes).expect("append");
}

/// The gate whose run the gate log tests follow.
pub(super) const RUN_PID: u32 = 4242;

/// When [`RUN_PID`]'s run took its slot.
pub(super) fn run_started() -> DateTime<Utc> {
    "2026-10-01T11:00:00.5Z".parse().expect("a moment")
}

/// A hub whose published gate state holds one busy claim, [`RUN_PID`]'s,
/// logging to `<scratch>/gate/<name>`, which this does not create.
pub(super) fn gate_log_hub(tag: &str, name: &str) -> (Hub, ScratchDir, PathBuf) {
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
pub(super) fn write_log(log: &Path, bytes: &[u8]) {
    if let Some(folder) = log.parent() {
        std::fs::create_dir_all(folder).expect("create the log folder");
    }
    std::fs::write(log, bytes).expect("write log");
}

/// A hub that has published no claim and served no history, whose gate's
/// journal holds [`RUN_PID`]'s queued run, its process started at
/// [`run_started`], logging to `log`; with the count of its reads.
pub(super) fn journal_hub(tag: &str, log: &str) -> (Hub, ScratchDir, PathBuf, Arc<AtomicU64>) {
    let (mut hub, scratch) = test_hub(tag);
    let log = scratch.path().join("gate").join(log);
    let mut run = crate::dashboard::tracks::test_run(protocol::GateRunState::Running, None, None);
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
pub(super) struct ParkedJournal {
    pub(super) hub: Hub,
    _scratch: ScratchDir,
    pub(super) entered: mpsc::UnboundedReceiver<()>,
    pub(super) release: std::sync::mpsc::Sender<()>,
    /// The run's log, which holds one unfinished line.
    pub(super) log: PathBuf,
}

impl ParkedJournal {
    pub(super) fn new(tag: &str) -> Self {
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
            log,
        }
    }

    /// Send `conn`'s follow of [`RUN_PID`] and wait for its journal read to begin.
    pub(super) async fn park(&mut self, conn: &Conn) {
        tokio::time::timeout(HANG_GUARD, conn.tail_gate(&self.hub, RUN_PID))
            .await
            .expect("hung: the connection's loop waited for the journal read");
        self.parked().await;
    }

    /// Wait for a journal read to begin.
    pub(super) async fn parked(&mut self) {
        tokio::time::timeout(HANG_GUARD, self.entered.recv())
            .await
            .expect("hung: the journal was never read");
    }
}

/// A `GateLogLines`, but for its run and its lines' times and kinds.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Lines {
    pub(super) first: u64,
    pub(super) texts: Vec<String>,
    pub(super) total: u64,
    pub(super) reset: bool,
    pub(super) request_id: Option<String>,
}

/// The lines `texts`, sent unasked.
pub(super) fn lines(first: u64, texts: &[&str], total: u64) -> Lines {
    Lines {
        first,
        texts: texts.iter().map(|text| (*text).to_owned()).collect(),
        total,
        reset: false,
        request_id: None,
    }
}

impl Lines {
    pub(super) fn with_reset(self) -> Self {
        Self {
            reset: true,
            ..self
        }
    }

    pub(super) fn answering(self, request_id: &str) -> Self {
        Self {
            request_id: Some(request_id.to_owned()),
            ..self
        }
    }
}

/// The command's lines `texts` as a gate log holds them.
pub(super) fn log_of(texts: &[&str]) -> String {
    texts
        .iter()
        .map(|text| format!("2026-11-05T10:00:00Z out {text}\n"))
        .collect::<Vec<_>>()
        .concat()
}

impl Conn {
    pub(super) async fn view(&self, hub: &Hub, pid: u32) {
        let msg = ClientMessage::ViewGateLog {
            pid,
            started: run_started(),
            request_id: Some("view".to_owned()),
        };
        tokio::time::timeout(HANG_GUARD, self.send(hub, msg))
            .await
            .expect("hung: the view's start waited for a read");
    }

    pub(super) async fn unview(&self, hub: &Hub) {
        let msg = ClientMessage::UnviewGateLog {
            pid: RUN_PID,
            started: run_started(),
        };
        tokio::time::timeout(HANG_GUARD, self.send(hub, msg))
            .await
            .expect("hung: the view's stop waited for a read");
    }

    /// Ask for `count` lines of `pid`'s log from number `first` on.
    pub(super) async fn read(
        &self,
        hub: &Hub,
        pid: u32,
        (first, count): (u64, u32),
        request_id: &str,
    ) {
        let msg = ClientMessage::ReadGateLogLines {
            pid,
            started: run_started(),
            first,
            count,
            request_id: request_id.to_owned(),
        };
        self.send(hub, msg).await;
    }

    /// Search `pid`'s log for `query` from line `from` on.
    pub(super) async fn find(
        &self,
        hub: &Hub,
        pid: u32,
        (query, from): (&str, u64),
        request_id: &str,
    ) {
        let msg = ClientMessage::FindInGateLog {
            pid,
            started: run_started(),
            query: query.to_owned(),
            from,
            request_id: request_id.to_owned(),
        };
        self.send(hub, msg).await;
    }

    /// The next search's answer: its request id, lines, `searched` and
    /// `more`.
    pub(super) async fn next_matches(&mut self) -> (String, Vec<u64>, u64, bool) {
        let msg = self.next_sent().await;
        let DaemonMessage::GateLogMatches {
            pid,
            started,
            request_id,
            lines,
            searched,
            more,
        } = msg
        else {
            panic!("expected a GateLogMatches, got {msg:?}");
        };
        assert_eq!((pid, started), (RUN_PID, run_started()));
        (request_id, lines, searched, more)
    }

    /// The next message a follow or a view sends.
    pub(super) async fn next_sent(&mut self) -> DaemonMessage {
        tokio::time::timeout(HANG_GUARD, self.file_rx.recv())
            .await
            .expect("hung waiting for a message")
            .expect("the file queue stays open")
    }

    pub(super) async fn next_lines(&mut self) -> Lines {
        let msg = self.next_sent().await;
        let DaemonMessage::GateLogLines {
            pid,
            started,
            first,
            lines,
            total,
            reset,
            request_id,
        } = msg
        else {
            panic!("expected a GateLogLines, got {msg:?}");
        };
        assert_eq!((pid, started), (RUN_PID, run_started()));
        Lines {
            first,
            texts: lines.into_iter().map(|line| line.text).collect(),
            total,
            reset,
            request_id,
        }
    }

    /// The next outline's start and its failures' titles.
    pub(super) async fn next_outline(&mut self) -> (Option<DateTime<Utc>>, Vec<String>) {
        let msg = self.next_sent().await;
        let DaemonMessage::GateLogOutline {
            pid,
            started,
            begun_at,
            failures,
            ..
        } = msg
        else {
            panic!("expected a GateLogOutline, got {msg:?}");
        };
        assert_eq!((pid, started), (RUN_PID, run_started()));
        let titles = failures.into_iter().map(|failure| failure.title);
        (begun_at, titles.collect())
    }

    /// View [`RUN_PID`]'s log, which holds `texts`, up to its outline.
    pub(super) async fn open_view(&mut self, hub: &Hub, log: &Path, texts: &[&str]) {
        write_log(log, log_of(texts).as_bytes());
        self.view(hub, RUN_PID).await;
        let all = lines(0, texts, texts.len() as u64);
        assert_eq!(self.next_lines().await, all.with_reset());
        self.next_outline().await;
    }

    /// How many outlines come before the answer to `request_id`.
    pub(super) async fn outlines_until(&mut self, request_id: &str) -> usize {
        let mut outlines = 0;
        loop {
            match self.next_sent().await {
                DaemonMessage::GateLogOutline { .. } => outlines += 1,
                DaemonMessage::GateLogLines {
                    request_id: Some(id),
                    ..
                } if id == request_id => return outlines,
                _ => {}
            }
        }
    }

    /// The next refusal's code, message and request id, waited for.
    pub(super) async fn next_error(&mut self) -> (String, String, Option<String>) {
        let msg = tokio::time::timeout(HANG_GUARD, self.out_rx.recv())
            .await
            .expect("hung waiting for a refusal");
        match msg {
            Some(DaemonMessage::Error {
                code,
                message,
                request_id,
            }) => (code.expect("a refusal carries a code"), message, request_id),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}

/// Wait until `hold` holds an open.
pub(super) async fn held(hold: &OpenHold) {
    tokio::time::timeout(HANG_GUARD, hold.entered())
        .await
        .expect("hung: the log was never opened");
}
