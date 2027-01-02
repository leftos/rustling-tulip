//! The gate logs: `TailGateLog` follows a gate run's log as [`super::tail`]
//! follows a file, as `GateLogTail` messages: the client names the run by its
//! pid and its slot start (its process start for one asked for before it took
//! a slot), and the path comes only from the claims the hub's gate state
//! published and the runs the gate's journal names
//! ([`crate::gate_state::GateHub::find_gate_log`]), looked up on the follow's
//! own task. `UntailGateLog`, a restart and the connection's end stop it, a
//! lookup still going included; a tailnet device's follow is audited.
//!
//! `ViewGateLog` starts a view of the same log, found the same way and
//! audited the same, on a task of its own ([`crate::gate_log::view`]), which
//! `ReadGateLogLines` asks for lines, `FindInGateLog` searches and
//! `UnviewGateLog` stops. A run's follow
//! and its view are two entries, and neither touches the other.

use super::Hub;
use super::connection::ConnCtx;
use super::tail::{Refusal, answer, spawn_entry, spawn_follow, stop_under, untail};
use crate::file_tail::{self, Echo, Follow};
use crate::gate_log::view::{self, FindRequest, LineRequest, Request, View};
use crate::gate_state::{GateHub, NoGateLog, RepoFolders};
use chrono::{DateTime, Utc};
use protocol::error_codes::{INVALID_REQUEST, LOG_OVERWRITTEN, NOT_FOUND, UNSUPPORTED_MESSAGE};
use protocol::{ClientMessage, DaemonMessage};
use std::path::PathBuf;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::warn;

/// The refusal of a gate log follow on a daemon that serves no gate state,
/// as the gate view's own requests are refused there.
const NO_GATE_STATE: &str = "the gate view is not served by this daemon";

/// Handle the gate log messages `dispatch` routes here.
pub(super) async fn handle(hub: &Hub, msg: ClientMessage, ctx: &ConnCtx<'_>) {
    match msg {
        ClientMessage::TailGateLog {
            pid,
            started,
            request_id,
        } => start_gate_log(hub, ctx, pid, started, request_id).await,
        ClientMessage::UntailGateLog { pid, started } => {
            let unknown = "UntailGateLog for a run this connection does not follow";
            untail(ctx, &gate_key(pid, started), unknown).await;
        }
        ClientMessage::ViewGateLog {
            pid,
            started,
            request_id,
        } => start_view(hub, ctx, pid, started, request_id).await,
        ClientMessage::UnviewGateLog { pid, started } => {
            let unknown = "UnviewGateLog for a run this connection does not view";
            untail(ctx, &view_key(pid, started), unknown).await;
        }
        ClientMessage::ReadGateLogLines {
            pid,
            started,
            first,
            count,
            request_id,
        } => {
            let request = Request::Lines(LineRequest {
                first,
                count,
                tag: request_id,
            });
            ask_view(ctx, &view_key(pid, started), request).await;
        }
        ClientMessage::FindInGateLog {
            pid,
            started,
            query,
            from,
            request_id,
        } => {
            let request = Request::Find(FindRequest {
                query,
                from,
                tag: request_id,
            });
            ask_view(ctx, &view_key(pid, started), request).await;
        }
        other => warn!(
            ?other,
            "gate_log: a message that is not a gate log's was routed here"
        ),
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
    let lookup = match GateLookup::new(hub, ctx, pid, started) {
        Ok(lookup) => lookup,
        Err(refusal) => return answer(ctx.out_tx, refusal, request_id),
    };
    let key = gate_key(pid, started);
    let out_tx = ctx.out_tx.clone();
    let found = async move {
        let normal = lookup
            .find()
            .await
            .map_err(|refusal| answer(&out_tx, refusal, request_id))
            .ok()?;
        Some(Follow {
            echo: Echo::GateLog { pid, started },
            normal,
        })
    };
    stop_under(ctx, &key).await;
    spawn_follow(ctx, key, found, std::future::pending()).await;
}

/// A gate run's view key in a connection's [`super::connection::TailRegistry`],
/// beside its follow's [`gate_key`].
fn view_key(pid: u32, started: DateTime<Utc>) -> (String, String) {
    ("gate-view".to_owned(), gate_key(pid, started).1)
}

/// Start viewing the log of a gate run named as for [`start_gate_log`],
/// replacing this connection's view of the same run. The log is looked up on
/// the view's own task; a refused lookup refuses the requests that waited for
/// it too.
async fn start_view(
    hub: &Hub,
    ctx: &ConnCtx<'_>,
    pid: u32,
    started: DateTime<Utc>,
    request_id: Option<String>,
) {
    let lookup = match GateLookup::new(hub, ctx, pid, started) {
        Ok(lookup) => lookup,
        Err(refusal) => return answer(ctx.out_tx, refusal, request_id),
    };
    let key = view_key(pid, started);
    let (requests, asked) = mpsc::unbounded_channel();
    let (out_tx, file_tx) = (ctx.out_tx.clone(), ctx.file_tx.clone());
    let work = |token: CancellationToken| async move {
        let found = tokio::select! {
            biased;
            () = token.cancelled() => return,
            found = lookup.find() => found,
        };
        match found {
            Ok(path) => {
                let view = View { pid, started, path };
                view::serve(view, asked, file_tx, token).await;
            }
            Err(refusal) => {
                answer(&out_tx, refusal.clone(), request_id);
                refuse_all(&out_tx, &refusal, asked).await;
            }
        }
    };
    stop_under(ctx, &key).await;
    spawn_entry(ctx, key, Some(requests), work).await;
}

/// Refuse every request `asked` holds. It takes none from here on, so a later
/// one is refused as a run that is not viewed.
async fn refuse_all(
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
    refusal: &Refusal,
    mut asked: mpsc::UnboundedReceiver<Request>,
) {
    asked.close();
    while let Some(request) = asked.recv().await {
        answer(out_tx, refusal.clone(), Some(request.into_tag()));
    }
}

/// Hand `request` to this connection's view under `key`, or refuse it when
/// there is none.
async fn ask_view(ctx: &ConnCtx<'_>, key: &(String, String), request: Request) {
    let tails = ctx.tails.lock().await;
    let untaken = match tails.get(key) {
        Some(view) => view.ask(request),
        None => Some(request),
    };
    drop(tails);
    if let Some(request_id) = untaken.map(Request::into_tag) {
        let refusal = (
            NOT_FOUND,
            format!("this connection does not view {}", key.1),
        );
        answer(ctx.out_tx, refusal, Some(request_id));
    }
}

/// What the task of a gate log's follow or view needs to find the log.
struct GateLookup {
    gate: GateHub,
    repos: RepoFolders,
    pid: u32,
    started: DateTime<Utc>,
    /// The tailnet device to audit the reading for, when it is one.
    device: Option<String>,
    /// The run as the audit names it.
    run: String,
}

impl GateLookup {
    /// The lookup of `pid`'s run for this connection, or its refusal by a
    /// daemon that serves no gate state.
    fn new(
        hub: &Hub,
        ctx: &ConnCtx<'_>,
        pid: u32,
        started: DateTime<Utc>,
    ) -> Result<Self, Refusal> {
        let gate = hub
            .gate_state
            .as_ref()
            .filter(|gate| gate.installed())
            .ok_or_else(|| (UNSUPPORTED_MESSAGE, NO_GATE_STATE.to_owned()))?;
        Ok(Self {
            gate: gate.clone(),
            repos: RepoFolders::registered(&hub.state),
            pid,
            started,
            device: super::folder::audit_device(ctx.auth),
            run: gate_key(pid, started).1,
        })
    }

    /// The path of the run's log, taken from the hub's gate state or the
    /// gate's journal, or why there is none.
    async fn find(self) -> Result<PathBuf, Refusal> {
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
        Ok(normal)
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

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect; panic messages aid debugging"
)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use super::super::connection::stop_transfers;
    use super::super::follow_support::{
        Conn, ParkedJournal, RUN_PID, append, gate_log_hub, held, journal_hub, lines, log_of,
        run_started, write_log,
    };
    use super::super::test_support::{HANG_GUARD, enable_gate_state, test_hub};
    use super::*;
    use crate::file_tail::hooks::OpenHold;
    use crate::gate_state::busy_wire_state;
    use base64::Engine as _;
    use tokio::time::Instant;

    impl Conn {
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

    #[tokio::test]
    async fn a_view_opens_with_the_newest_lines_and_the_outline_then_sends_what_is_new() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-open", "run.log");
        write_log(&log, log_of(&["one", "error: a", "two"]).as_bytes());
        let mut conn = Conn::new();
        conn.view(&hub, RUN_PID).await;
        assert_eq!(
            conn.next_lines().await,
            lines(0, &["one", "error: a", "two"], 3).with_reset()
        );
        let begun = "2026-11-05T10:00:00Z".parse().expect("a moment");
        assert_eq!(
            conn.next_outline().await,
            (Some(begun), vec!["a".to_owned()])
        );
        append(&log, log_of(&["three"]).as_bytes());
        assert_eq!(conn.next_lines().await, lines(3, &["three"], 4));
        assert!(conn.out_rx.try_recv().is_err(), "a view sends no reply");
    }

    #[tokio::test]
    async fn a_range_is_answered_with_its_request_id() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-range", "run.log");
        let mut conn = Conn::new();
        conn.open_view(&hub, &log, &["one", "two", "three"]).await;
        conn.read(&hub, RUN_PID, (1, 2), "r1").await;
        conn.read(&hub, RUN_PID, (3, 5), "r2").await;
        assert_eq!(
            conn.next_lines().await,
            lines(1, &["two", "three"], 3).answering("r1")
        );
        assert_eq!(
            conn.next_lines().await,
            lines(3, &[], 3).answering("r2"),
            "past the end"
        );
    }

    #[tokio::test]
    async fn a_request_during_the_lookup_is_answered_after_the_reset() {
        let mut journal = ParkedJournal::new("gate-view-early");
        write_log(&journal.log, log_of(&["one", "two"]).as_bytes());
        let mut conn = Conn::new();
        conn.view(&journal.hub, RUN_PID).await;
        journal.parked().await;
        conn.read(&journal.hub, RUN_PID, (1, 1), "r1").await;
        drop(journal.release);
        assert_eq!(
            conn.next_lines().await,
            lines(0, &["one", "two"], 2).with_reset()
        );
        conn.next_outline().await;
        assert_eq!(
            conn.next_lines().await,
            lines(1, &["two"], 2).answering("r1")
        );
        assert!(conn.out_rx.try_recv().is_err(), "nothing is refused");
    }

    #[tokio::test]
    async fn a_run_not_viewed_is_not_read_and_its_unview_is_ignored() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-none", "run.log");
        write_log(&log, log_of(&["one"]).as_bytes());
        let mut conn = Conn::new();
        conn.unview(&hub).await;
        assert!(
            conn.out_rx.try_recv().is_err(),
            "an unknown view is ignored"
        );
        conn.tail_gate(&hub, RUN_PID).await;
        conn.read(&hub, RUN_PID, (0, 1), "r1").await;
        assert_eq!(
            conn.refusal(),
            ("not_found".to_owned(), Some("r1".to_owned())),
            "a follow is no view"
        );
    }

    #[tokio::test]
    async fn a_search_of_a_viewed_run_is_answered_with_its_request_id() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-find", "run.log");
        let mut conn = Conn::new();
        conn.open_view(&hub, &log, &["one", "Two", "three"]).await;
        conn.find(&hub, RUN_PID, ("two", 0), "f1").await;
        assert_eq!(
            conn.next_matches().await,
            ("f1".to_owned(), vec![1], 3, false)
        );
    }

    #[tokio::test]
    async fn a_search_of_a_run_not_viewed_is_refused() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-find-none", "run.log");
        write_log(&log, log_of(&["one"]).as_bytes());
        let mut conn = Conn::new();
        conn.find(&hub, RUN_PID, ("one", 0), "f1").await;
        assert_eq!(
            conn.refusal(),
            ("not_found".to_owned(), Some("f1".to_owned()))
        );
    }

    #[tokio::test]
    async fn a_refused_lookup_refuses_the_search_that_waited() {
        let mut journal = ParkedJournal::new("gate-view-find-refused");
        let mut conn = Conn::new();
        conn.view(&journal.hub, RUN_PID + 1).await;
        journal.parked().await;
        conn.find(&journal.hub, RUN_PID + 1, ("one", 0), "f1").await;
        drop(journal.release);
        assert_eq!(conn.next_error().await.2.as_deref(), Some("view"));
        let (code, _, id) = conn.next_error().await;
        assert_eq!((code.as_str(), id.as_deref()), ("not_found", Some("f1")));
        conn.entries_gone().await;
    }

    /// A view with a search waiting behind a held read of its log, which
    /// `end` then stops: nothing more is sent.
    async fn a_search_ended_by(name: &str, end: impl AsyncFnOnce(&Conn, &Hub)) {
        let (hub, _scratch, log) = gate_log_hub(name, name);
        let mut conn = Conn::new();
        conn.open_view(&hub, &log, &["one"]).await;
        let hold = OpenHold::new(name);
        held(&hold).await;
        conn.find(&hub, RUN_PID, ("one", 0), "f1").await;
        end(&conn, &hub).await;
        assert!(conn.out_rx.try_recv().is_err(), "nothing is refused");
        assert_eq!(remaining_tails(conn).await, 0);
        drop(hold);
    }

    #[tokio::test]
    async fn an_unview_during_a_search_sends_no_answer() {
        a_search_ended_by("find-unview.log", async |conn: &Conn, hub: &Hub| {
            conn.unview(hub).await;
        })
        .await;
    }

    #[tokio::test]
    async fn a_connection_closing_during_a_search_sends_no_answer() {
        a_search_ended_by("find-close.log", async |conn: &Conn, _: &Hub| {
            stop_transfers(&conn.lane, &conn.fetches, &conn.tails).await;
        })
        .await;
    }

    #[tokio::test]
    async fn a_refused_lookup_refuses_the_requests_that_waited() {
        let mut journal = ParkedJournal::new("gate-view-refused");
        let mut conn = Conn::new();
        conn.view(&journal.hub, RUN_PID + 1).await;
        journal.parked().await;
        conn.read(&journal.hub, RUN_PID + 1, (0, 1), "r1").await;
        drop(journal.release);
        let (code, why, id) = conn.next_error().await;
        assert_eq!((code.as_str(), id.as_deref()), ("not_found", Some("view")));
        assert!(why.starts_with("unknown gate run"), "{why}");
        assert_eq!(conn.next_error().await, (code, why, Some("r1".to_owned())));
        conn.entries_gone().await;
    }

    #[tokio::test]
    async fn a_view_without_gate_state_is_refused() {
        let (hub, _scratch) = test_hub("gate-view-no-state");
        let mut conn = Conn::new();
        conn.view(&hub, RUN_PID).await;
        assert_eq!(
            conn.refusal(),
            (UNSUPPORTED_MESSAGE.to_owned(), Some("view".to_owned()))
        );
    }

    #[tokio::test]
    async fn a_request_read_with_a_replaced_log_is_answered_from_the_new_one() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-replaced", "run.log");
        let mut conn = Conn::new();
        conn.open_view(&hub, &log, &["old one", "old two"]).await;
        // The request reaches the view during one round and is taken into the
        // next, which is held before it opens the log.
        let without = OpenHold::new("run.log");
        held(&without).await;
        conn.read(&hub, RUN_PID, (0, 9), "r1").await;
        let with = OpenHold::new("run.log");
        drop(without);
        held(&with).await;
        let other = log.with_extension("new");
        write_log(&other, log_of(&["new"]).as_bytes());
        std::fs::rename(&other, &log).expect("replace the log");
        drop(with);
        assert_eq!(conn.next_lines().await, lines(0, &["new"], 1).with_reset());
        conn.next_outline().await;
        assert_eq!(
            conn.next_lines().await,
            lines(0, &["new"], 1).answering("r1")
        );
    }

    #[tokio::test]
    async fn a_missing_log_answers_with_nothing_and_is_viewed_once_it_appears() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-missing", "later/run.log");
        let mut conn = Conn::new();
        conn.view(&hub, RUN_PID).await;
        conn.read(&hub, RUN_PID, (4, 2), "r1").await;
        assert_eq!(conn.next_lines().await, lines(4, &[], 0).answering("r1"));
        write_log(&log, b"");
        assert_eq!(conn.next_lines().await, lines(0, &[], 0).with_reset());
        assert_eq!(conn.next_outline().await, (None, vec![]), "an empty log");
        append(&log, b"2026-11-05T10:00:00Z gat gate: a note\n");
        assert_eq!(conn.next_lines().await, lines(0, &["gate: a note"], 1));
        assert!(
            conn.next_outline().await.0.is_some(),
            "the start alone is news"
        );
    }

    #[tokio::test]
    async fn a_log_that_cannot_be_read_refuses_the_request() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-folder", "run.log");
        std::fs::create_dir_all(&log).expect("create a folder in the log's place");
        let mut conn = Conn::new();
        conn.view(&hub, RUN_PID).await;
        conn.read(&hub, RUN_PID, (0, 1), "r1").await;
        let msg = conn.next_sent().await;
        let DaemonMessage::Error {
            code, request_id, ..
        } = msg
        else {
            panic!("expected a refusal, got {msg:?}");
        };
        assert_eq!(
            (code.as_deref(), request_id.as_deref()),
            (Some(INVALID_REQUEST), Some("r1"))
        );
    }

    #[tokio::test]
    async fn a_follow_and_a_view_of_one_run_do_not_touch_each_other() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-both", "run.log");
        write_log(&log, log_of(&["one"]).as_bytes());
        let mut conn = Conn::new();
        conn.tail_gate(&hub, RUN_PID).await;
        conn.view(&hub, RUN_PID).await;
        let mut kinds = Vec::new();
        for _ in 0..3 {
            kinds.push(match conn.next_sent().await {
                DaemonMessage::GateLogTail { .. } => "follow",
                DaemonMessage::GateLogLines { .. } => "lines",
                DaemonMessage::GateLogOutline { .. } => "outline",
                other => panic!("neither a follow's nor a view's: {other:?}"),
            });
        }
        kinds.sort_unstable();
        assert_eq!(kinds, ["follow", "lines", "outline"]);

        untail_run(&conn, &hub).await;
        append(&log, log_of(&["two"]).as_bytes());
        assert_eq!(conn.next_lines().await, lines(1, &["two"], 2));

        conn.tail_gate(&hub, RUN_PID).await;
        let whole = log_of(&["one", "two"]).into_bytes();
        let size = whole.len() as u64;
        assert_eq!(conn.next_gate_tail().await, (whole, 0, true));
        conn.unview(&hub).await;
        let three = log_of(&["three"]).into_bytes();
        append(&log, &three);
        assert_eq!(conn.next_gate_tail().await, (three, size, false));
    }

    #[tokio::test]
    async fn a_restarted_view_starts_over_and_its_unview_ends_it() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-restart", "run.log");
        let mut conn = Conn::new();
        conn.open_view(&hub, &log, &["one"]).await;
        conn.view(&hub, RUN_PID).await;
        assert_eq!(conn.next_lines().await, lines(0, &["one"], 1).with_reset());
        conn.next_outline().await;
        assert_eq!(conn.tails.lock().await.len(), 1);
        conn.unview(&hub).await;
        assert_eq!(conn.tails.lock().await.len(), 0);
        assert_eq!(remaining_tails(conn).await, 0);
    }

    #[tokio::test]
    async fn a_closing_connection_ends_its_view() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-close", "run.log");
        let mut conn = Conn::new();
        conn.open_view(&hub, &log, &["one"]).await;
        stop_transfers(&conn.lane, &conn.fetches, &conn.tails).await;
        conn.follows_ended().await;
    }

    #[tokio::test]
    async fn a_view_is_stopped_restarted_and_closed_during_its_lookup() {
        let mut journal = ParkedJournal::new("gate-view-park");
        let mut conn = Conn::new();
        conn.view(&journal.hub, RUN_PID).await;
        journal.parked().await;
        conn.view(&journal.hub, RUN_PID).await;
        assert_eq!(conn.tails.lock().await.len(), 1);
        conn.unview(&journal.hub).await;
        assert_eq!(conn.tails.lock().await.len(), 0);
        conn.view(&journal.hub, RUN_PID).await;
        stop_transfers(&conn.lane, &conn.fetches, &conn.tails).await;
        assert!(conn.out_rx.try_recv().is_err(), "no error is sent");
        assert_eq!(remaining_tails(conn).await, 0);
        drop(journal.release);
    }

    #[tokio::test]
    async fn stopping_a_view_does_not_wait_for_a_hung_open() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-hung", "run.log");
        write_log(&log, log_of(&["one"]).as_bytes());
        let hold = OpenHold::new("run.log");
        let conn = Conn::new();
        conn.view(&hub, RUN_PID).await;
        held(&hold).await;
        conn.unview(&hub).await;
        assert_eq!(remaining_tails(conn).await, 0);
        drop(hold);
    }

    /// The clock stands still while a round runs, so a request sent with an
    /// append is answered at the time it was sent.
    #[tokio::test(start_paused = true)]
    async fn the_outline_comes_at_most_once_a_second_and_the_last_change_is_kept() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-outline", "run.log");
        let mut conn = Conn::new();
        conn.open_view(&hub, &log, &["error: a"]).await;
        let mut sent = Instant::now();
        let mut failures = vec!["a"];
        for (title, more) in [("b", "c"), ("d", "e")] {
            for title in [title, more] {
                append(&log, log_of(&[&format!("error: {title}")]).as_bytes());
                conn.read(&hub, RUN_PID, (0, 1), title).await;
                assert_eq!(conn.outlines_until(title).await, 0, "{title}");
                failures.push(title);
            }
            assert_eq!(conn.next_outline().await.1, failures);
            assert!(sent.elapsed() >= Duration::from_secs(1));
            sent = Instant::now();
        }
        tokio::time::advance(Duration::from_secs(2)).await;
        append(&log, log_of(&["error: f"]).as_bytes());
        conn.read(&hub, RUN_PID, (0, 1), "f").await;
        assert_eq!(conn.outlines_until("f").await, 1, "a second has passed");
    }

    #[tokio::test]
    async fn long_lines_are_cut_to_what_fits_at_the_right_end() {
        let (hub, _scratch, log) = gate_log_hub("gate-view-long", "run.log");
        let texts: Vec<String> = (0..80).map(|n| format!("{n:04000}")).collect();
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        write_log(&log, log_of(&texts).as_bytes());
        let mut conn = Conn::new();
        conn.view(&hub, RUN_PID).await;
        conn.read(&hub, RUN_PID, (0, 80), "r1").await;
        // 65 lines of 4,000 bytes fit in 256 KiB.
        let newest = conn.next_lines().await;
        assert!(
            newest == lines(15, &texts[15..], 80).with_reset(),
            "the newest lines: {} from {}",
            newest.texts.len(),
            newest.first
        );
        conn.next_outline().await;
        let asked = conn.next_lines().await;
        assert!(
            asked == lines(0, &texts[..65], 80).answering("r1"),
            "the first lines: {} from {}",
            asked.texts.len(),
            asked.first
        );
    }
}
