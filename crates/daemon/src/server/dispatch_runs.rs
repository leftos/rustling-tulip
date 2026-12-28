//! Stopping a live dispatch run (`docs/plans/dispatch-follow.md` sections 8
//! and 10). A tailnet client may stop one too, as it may stop a session.
//!
//! The order is the design's: read the run, open its process guard and hold
//! it, mark the run `Stopping`, write `<run_id>.stop`, then kill the child's
//! tree. The marker lands before the kill, so the dispatch tool never sees its
//! child exit without it and never resumes a stopped run.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_api::ResolvedRows;
#[cfg(unix)]
use proc_tree::unix as run_tree;
#[cfg(windows)]
use proc_tree::windows as run_tree;
use protocol::{ClientMessage, DaemonMessage, error_codes};
use tracing::{info, warn};

use super::Hub;
use super::connection::ConnCtx;
use crate::dispatch_runs::{DispatchRuns, DispatchRunsHub, MarkStopping, StopTarget, guard};

/// The `ActionFailed` title for a run that is gone or is no longer its process.
const ALREADY_ENDED: &str = "The run already ended";
/// The `ActionFailed` title for a kill that failed.
const KILL_FAILED: &str = "Could not stop the run";

/// What a Stop came to.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// The run was marked, its marker written and its tree killed.
    Stopped,
    /// Another Stop already marked the run.
    NoOp,
    /// The run is gone, or its process is not the one its file recorded.
    Ended,
    /// The kill failed, with what failed; the run is no longer stopping.
    KillFailed(String),
}

/// Handle the dispatch-run messages `dispatch` routes here. The Stop runs on
/// a task of its own, since it opens a process, writes a file and waits on a
/// kill.
pub(super) fn handle(hub: &Hub, msg: ClientMessage, ctx: &ConnCtx<'_>) {
    match msg {
        ClientMessage::StopDispatchRun { run_id, request_id } => {
            stop_run(hub, ctx, run_id, request_id);
        }
        other => warn!(
            ?other,
            "dispatch_runs::handle: routed a message it does not own"
        ),
    }
}

/// Stop the run, answering the requester's reply when nothing was stopped.
fn stop_run(hub: &Hub, ctx: &ConnCtx<'_>, run_id: String, request_id: Option<String>) {
    let Some(dispatch) = hub.dispatch_runs.clone() else {
        let _ = ctx.out_tx.send(not_followed(request_id));
        return;
    };
    let out_tx = ctx.out_tx.clone();
    tokio::spawn(async move {
        if let Some(reply) = stop(&dispatch, &run_id, request_id).await {
            let _ = out_tx.send(reply);
        }
    });
}

/// The `Error` a dispatch-run request gets from a daemon that follows no runs.
pub(super) fn not_followed(request_id: Option<String>) -> DaemonMessage {
    DaemonMessage::Error {
        message: "dispatch runs are not followed by this daemon".to_owned(),
        request_id,
        code: Some(error_codes::UNSUPPORTED_MESSAGE.to_owned()),
    }
}

/// Stop the run `run_id` and answer the requester's reply, if any: an
/// `ActionFailed` carrying `request_id` when nothing was stopped, `None` on
/// success (the broadcast `Stopping` and removal answer it) or when another
/// Stop is already under way.
async fn stop(
    dispatch: &DispatchRunsHub,
    run_id: &str,
    request_id: Option<String>,
) -> Option<DaemonMessage> {
    let Some(target) = dispatch.runs.stop_target(run_id) else {
        return Some(already_ended(run_id, request_id));
    };
    if target.stopping {
        return None;
    }
    let runs = Arc::clone(&dispatch.runs);
    let owned_id = run_id.to_owned();
    let marker = marker_path(&dispatch.folder, run_id);
    let outcome =
        tokio::task::spawn_blocking(move || stop_process(&runs, &owned_id, target, &marker))
            .await
            .unwrap_or_else(|failure| {
                warn!(error = %failure, "dispatch_runs: the stop task ended early");
                Outcome::KillFailed(format!("the stop did not finish: {failure}"))
            });
    match outcome {
        Outcome::Stopped | Outcome::NoOp => None,
        Outcome::Ended => Some(already_ended(run_id, request_id)),
        Outcome::KillFailed(detail) => Some(action_failed(KILL_FAILED, detail, request_id)),
    }
}

/// The stop marker of `run_id` in the live-run folder. The id is a listed
/// run's, which the watcher took from a file name in that folder.
fn marker_path(folder: &Path, run_id: &str) -> PathBuf {
    folder.join(format!("{run_id}.stop"))
}

/// Steps 2 to 6 on Windows: open the guard and hold its handle until the
/// tree kill returns, so the pid cannot be reused in between.
#[cfg(windows)]
fn stop_process(runs: &DispatchRuns, run_id: &str, target: StopTarget, marker: &Path) -> Outcome {
    let Some(held) = guard::open(target.child_pid, target.child_start, target.started_at) else {
        return Outcome::Ended;
    };
    if let Some(early) = mark(runs, run_id, target.generation) {
        return early;
    }
    if let Err(detail) = write_marker(marker) {
        return settle(runs, run_id, target.generation, Err(detail));
    }
    let counts = held
        .created()
        .and_then(|created| kill_tree(run_id, target.child_pid, created));
    let killed = kill_verdict(counts, || {
        held.current_exit_code()
            .is_some_and(|code| code != guard::STILL_ACTIVE)
    });
    drop(held);
    settle(runs, run_id, target.generation, killed)
}

/// Steps 2 to 6 off Windows: check the process again, then kill its tree,
/// root included, each member only while its start time is the one found.
/// A window between each check and its signal remains, as for a session's
/// kill.
#[cfg(not(windows))]
fn stop_process(runs: &DispatchRuns, run_id: &str, target: StopTarget, marker: &Path) -> Outcome {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    if guard::liveness(target.child_pid, target.child_start, target.started_at)
        != guard::Liveness::Alive
    {
        return Outcome::Ended;
    }
    let pid = Pid::from_u32(target.child_pid);
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::new(),
    );
    let Some(process) = sys
        .process(pid)
        .filter(|process| guard::start_within_window(process.start_time(), target.started_at))
    else {
        return Outcome::Ended;
    };
    if let Some(early) = mark(runs, run_id, target.generation) {
        return early;
    }
    if let Err(detail) = write_marker(marker) {
        return settle(runs, run_id, target.generation, Err(detail));
    }
    let counts = kill_tree(run_id, target.child_pid, process.start_time());
    let killed = unix_verdict(counts, &target);
    settle(runs, run_id, target.generation, killed)
}

/// Whether the kill stopped the run off Windows (see [`kill_verdict`]),
/// the run's child read afresh as the process its file records.
#[cfg(not(windows))]
fn unix_verdict(counts: Option<proc_tree::Counts>, target: &StopTarget) -> Result<(), String> {
    kill_verdict(counts, || {
        guard::liveness(target.child_pid, target.child_start, target.started_at)
            == guard::Liveness::Dead
    })
}

/// Mark the run stopping; `None` when this Stop marked it and goes on, else
/// the outcome that ends it.
fn mark(runs: &DispatchRuns, run_id: &str, generation: u64) -> Option<Outcome> {
    match runs.mark_stopping(run_id, generation) {
        MarkStopping::Marked => None,
        MarkStopping::AlreadyStopping => Some(Outcome::NoOp),
        MarkStopping::Gone => Some(Outcome::Ended),
    }
}

/// Write the empty stop marker. A failure stops the Stop before any kill: a
/// child killed without its marker would be resumed by the dispatch tool.
fn write_marker(marker: &Path) -> Result<(), String> {
    std::fs::write(marker, b"").map_err(|err| {
        warn!(path = %marker.display(), %err, "dispatch_runs: the stop marker could not be written; nothing is killed");
        format!("the stop marker could not be written: {err}")
    })
}

/// End the run's process tree, root included: the tree of `root` found
/// while it runs as the process `root_stamp` names, sparing what
/// [`protected`] names, ended; then the agents' processes read afresh and the
/// tree grown by what joined its members since, read once more and those now
/// spared dropped with all under them, and ended again, for any a dying
/// parent started.
/// `None` when `root` is no longer that process or the processes could not be
/// listed; a second reading that failed counts as one unsettled process.
fn kill_tree(run_id: &str, root: u32, root_stamp: u64) -> Option<proc_tree::Counts> {
    let mut tree = run_tree::snapshot(root, root_stamp, &protected(root)).unwrap_or_else(|err| {
        warn!(%run_id, root, %err, "dispatch_runs: the processes could not be listed to stop the run");
        None
    })?;
    let first = tree.kill(true);
    if let Err(err) = tree.rewalk(&protected(root)) {
        warn!(%run_id, root, %err, "dispatch_runs: the processes could not be listed again while stopping the run");
    }
    // Read again: the re-walk can wait, and an agent started meanwhile is
    // to be spared.
    tree.release(&protected(root));
    let second = tree.kill(true);
    Some(proc_tree::Counts {
        ended: first.ended + second.ended,
        gone: first.gone,
        failed: second.failed,
        unsettled: second.unsettled,
    })
}

/// What a run's tree spares: every process an agent lists as running but
/// `root`, each only while its creation time is the stamp it records (by
/// pid alone when it records none), and this daemon.
fn protected(root: u32) -> Vec<proc_tree::Protected> {
    let rows = ResolvedRows::default();
    agent_registry::all()
        .iter()
        .flat_map(|plugin| plugin.agent_processes(&rows))
        .filter(|process| process.pid != root)
        .map(|process| (process.pid, process.started))
        .chain(std::iter::once((std::process::id(), None)))
        .collect()
}

/// Whether the kill stopped the run: never when a process was left unsettled,
/// which may be the run's own; else every member it found ended, or, when
/// one could not be ended or no tree was found (`counts` `None`), the run's
/// child has exited (`child_exited`, read through the held guard on
/// Windows).
fn kill_verdict(
    counts: Option<proc_tree::Counts>,
    child_exited: impl FnOnce() -> bool,
) -> Result<(), String> {
    if counts.is_some_and(|counts| counts.unsettled > 0) {
        return Err("a process started during the stop could not be matched to the run".to_owned());
    }
    if counts.is_some_and(|counts| counts.failed == 0) {
        return Ok(());
    }
    if child_exited() {
        info!(
            ?counts,
            "dispatch_runs: the kill was not whole but the run's child has exited"
        );
        return Ok(());
    }
    Err(counts.map_or_else(
        || "the run's process could not be read for its kill".to_owned(),
        |counts| {
            format!(
                "{} of the run's processes could not be ended",
                counts.failed
            )
        },
    ))
}

/// The outcome of a stop after the run was marked: a failed one clears the
/// run's stopping mark, so it shows its stream's status again; a marker
/// already written stays for the tool to remove.
fn settle(
    runs: &DispatchRuns,
    run_id: &str,
    generation: u64,
    killed: Result<(), String>,
) -> Outcome {
    match killed {
        Ok(()) => {
            info!(run_id, "dispatch_runs: stopped the run");
            Outcome::Stopped
        }
        Err(detail) => {
            warn!(run_id, %detail, "dispatch_runs: the run could not be stopped");
            runs.clear_stopping(run_id, generation);
            Outcome::KillFailed(detail)
        }
    }
}

/// The reply to a Stop of a run that is gone or no longer its process.
fn already_ended(run_id: &str, request_id: Option<String>) -> DaemonMessage {
    action_failed(
        ALREADY_ENDED,
        format!("The dispatch run {run_id} is no longer running, so there was nothing to stop."),
        request_id,
    )
}

/// An `ActionFailed` for the requester alone.
fn action_failed(title: &str, detail: String, request_id: Option<String>) -> DaemonMessage {
    DaemonMessage::ActionFailed {
        title: title.to_owned(),
        detail,
        hint: None,
        request_id,
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test asserts its preconditions and a wrong reply fails it loudly"
)]
mod tests {
    use super::*;
    use crate::server::accounts::fake::{dispatch_local, next_reply};
    use crate::server::test_support::{ScratchDir, enable_dispatch_runs, test_hub};
    use tokio::sync::mpsc;

    /// A hub following an empty live-run folder `live` in its scratch dir.
    fn dispatch_hub(tag: &str) -> (Hub, ScratchDir, Arc<DispatchRuns>, PathBuf) {
        let (mut hub, scratch) = test_hub(tag);
        let folder = scratch.path().join("live");
        std::fs::create_dir_all(&folder).expect("the live folder is created");
        let runs = enable_dispatch_runs(&mut hub, folder.clone());
        (hub, scratch, runs, folder)
    }

    /// A Stop of `run_id` carrying `request_id` `id`.
    fn stop_message(run_id: &str, id: &str) -> ClientMessage {
        ClientMessage::StopDispatchRun {
            run_id: run_id.to_owned(),
            request_id: Some(id.to_owned()),
        }
    }

    /// The title and request id of an `ActionFailed` reply; `None` for any
    /// other reply.
    fn failure_of(reply: &DaemonMessage) -> Option<(&str, Option<&str>)> {
        match reply {
            DaemonMessage::ActionFailed {
                title, request_id, ..
            } => Some((title.as_str(), request_id.as_deref())),
            _ => None,
        }
    }

    #[tokio::test]
    async fn stop_dispatch_run_on_a_removed_run_fails_and_kills_nothing() {
        let (hub, _scratch, _runs, folder) = dispatch_hub("stop-removed-run");
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();

        dispatch_local(&hub, stop_message("gone", "req-1"), &out_tx).await;
        let reply = next_reply(&mut out_rx).await;
        assert_eq!(
            failure_of(&reply),
            Some((ALREADY_ENDED, Some("req-1"))),
            "{reply:?}"
        );
        assert!(
            !marker_path(&folder, "gone").exists(),
            "no marker is written"
        );
    }

    #[test]
    fn a_kill_that_left_a_member_is_a_stop_only_once_the_child_has_exited() {
        let counts = |failed| {
            Some(proc_tree::Counts {
                ended: 2,
                gone: 0,
                failed,
                unsettled: 0,
            })
        };
        assert_eq!(kill_verdict(counts(0), || false), Ok(()));
        assert_eq!(kill_verdict(counts(1), || true), Ok(()));
        assert_eq!(
            kill_verdict(counts(1), || false),
            Err("1 of the run's processes could not be ended".to_owned())
        );
        assert_eq!(kill_verdict(None, || true), Ok(()));
        assert_eq!(
            kill_verdict(None, || false),
            Err("the run's process could not be read for its kill".to_owned())
        );
    }

    #[test]
    fn a_process_that_could_not_be_matched_fails_the_stop_even_when_the_child_has_exited() {
        let counts = Some(proc_tree::Counts {
            ended: 2,
            gone: 0,
            failed: 1,
            unsettled: 1,
        });
        let unmatched =
            Err("a process started during the stop could not be matched to the run".to_owned());
        assert_eq!(kill_verdict(counts, || true), unmatched);
        assert_eq!(kill_verdict(counts, || false), unmatched);
    }

    #[tokio::test]
    async fn second_stop_while_stopping_is_a_no_op() {
        let (hub, _scratch, runs, folder) = dispatch_hub("stop-second");
        let generation = runs.list_for_test("run-s", 4242, Some(7), chrono::Utc::now());
        assert_eq!(
            runs.mark_stopping("run-s", generation),
            MarkStopping::Marked
        );
        let dispatch = hub
            .dispatch_runs
            .clone()
            .expect("the hub follows dispatch runs");

        let reply = stop(&dispatch, "run-s", Some("req-2".to_owned())).await;
        assert!(reply.is_none(), "a second Stop sends nothing: {reply:?}");
        assert!(
            !marker_path(&folder, "run-s").exists(),
            "a second Stop writes no marker"
        );
        assert_eq!(
            runs.mark_stopping("run-s", generation),
            MarkStopping::AlreadyStopping
        );
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use crate::server::test_support::HANG_GUARD;
        use chrono::Utc;
        use std::time::Duration;

        /// The duration the marker sleep is started with, which finds it.
        const MARKER: &str = "24756";

        /// The start time of `pid` when it runs and is no zombie.
        fn start_time(pid: u32) -> Option<u64> {
            use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};
            let mut sys = System::new();
            sys.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::new(),
            );
            sys.process(Pid::from_u32(pid))
                .filter(|process| process.status() != ProcessStatus::Zombie)
                .map(sysinfo::Process::start_time)
        }

        /// The marker sleep in session `root`.
        fn marker_sleep(root: u32) -> Option<u32> {
            use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
            let mut sys = System::new();
            sys.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::new().with_cmd(UpdateKind::Always),
            );
            sys.processes()
                .iter()
                .find(|(pid, process)| {
                    let session = i32::try_from(pid.as_u32())
                        // SAFETY: `getsid` only reads the pid; a missing
                        // process returns -1.
                        .map(|pid| unsafe { libc::getsid(pid) })
                        .ok()
                        .and_then(|sid| u32::try_from(sid).ok());
                    session == Some(root)
                        && process
                            .cmd()
                            .iter()
                            .any(|arg| arg.to_string_lossy() == MARKER)
                })
                .map(|(pid, _)| pid.as_u32())
        }

        /// `sh` leading a session of its own, running a `sleep` beside the
        /// marker sleep a subshell left behind. Dropping it sends SIGKILL to
        /// the marker and the root only while their start times still match,
        /// then reaps the root.
        struct Rig {
            child: std::process::Child,
            root: (u32, u64),
            marker: Option<(u32, u64)>,
        }

        impl Rig {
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
                let pid = child.id();
                let start = start_time(pid).expect("the root's start time");
                Self {
                    child,
                    root: (pid, start),
                    marker: None,
                }
            }
        }

        impl Drop for Rig {
            fn drop(&mut self) {
                for (pid, start) in self.marker.into_iter().chain([self.root]) {
                    if start_time(pid) == Some(start)
                        && let Ok(pid) = i32::try_from(pid)
                        && pid > 1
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

        /// Wait until `done` holds, failing as hung at the guard.
        async fn wait_until(what: &str, done: impl Fn() -> bool) {
            let wait = async {
                while !done() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            };
            tokio::time::timeout(HANG_GUARD, wait)
                .await
                .unwrap_or_else(|_| unreachable!("hung waiting until {what}"));
        }

        #[test]
        fn a_run_whose_child_exited_before_the_kill_counts_as_stopped() {
            let mut child = std::process::Command::new("sh")
                .args(["-c", "exit 0"])
                .spawn()
                .expect("sh starts");
            let pid = child.id();
            let started_at = Utc::now();
            let _ = child.wait();
            let target = StopTarget {
                generation: 1,
                child_pid: pid,
                child_start: None,
                started_at,
                stopping: false,
            };
            assert_eq!(unix_verdict(None, &target), Ok(()));
        }

        #[tokio::test]
        async fn stop_dispatch_run_ends_a_task_its_session_holds() {
            let (hub, _scratch, runs, _folder) = dispatch_hub("stop-session-leaf");
            let mut rig = Rig::start();
            let root = rig.root.0;
            wait_until("the marker sleep runs", || marker_sleep(root).is_some()).await;
            let marker = marker_sleep(root).expect("the marker sleep is listed");
            let marker_start = start_time(marker).expect("the marker's start time");
            rig.marker = Some((marker, marker_start));
            runs.list_for_test("run-u", root, None, Utc::now());
            let dispatch = hub
                .dispatch_runs
                .clone()
                .expect("the hub follows dispatch runs");

            let reply = stop(&dispatch, "run-u", Some("req-7".to_owned())).await;
            assert!(
                reply.is_none(),
                "a successful Stop sends no reply: {reply:?}"
            );
            wait_until("the marker sleep is gone", || {
                start_time(marker) != Some(marker_start)
            })
            .await;
        }
    }

    #[cfg(windows)]
    mod windows {
        use super::*;
        use crate::dispatch_runs::guard::{Liveness, creation_filetime, liveness};
        use crate::headless::test_support::wait_for;
        use crate::server::connection::spawn_dispatch_run_forwarder;
        use crate::server::test_support::{HANG_GUARD, orphaned, parent_gone};
        use chrono::Utc;
        use protocol::DispatchRunStatus;
        use std::process::{Child, Command, Stdio};
        use std::time::Duration;

        /// A `cmd` parent running a long `ping`, its tree killed and the
        /// parent reaped when dropped.
        struct Tree(Child);

        impl Tree {
            fn spawn() -> Self {
                let child = Command::new("cmd")
                    .args(["/C", "ping", "-n", "120", "127.0.0.1"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .expect("the cmd parent starts");
                Self(child)
            }

            fn pid(&self) -> u32 {
                self.0.id()
            }
        }

        impl Drop for Tree {
            fn drop(&mut self) {
                let _ = Command::new("taskkill")
                    .args(["/T", "/F", "/PID", &self.pid().to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        /// Wait until `done` holds, polling the observation, failing as hung
        /// at the guard.
        async fn wait_until(what: &str, done: impl Fn() -> bool) {
            let wait = async {
                while !done() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            };
            tokio::time::timeout(HANG_GUARD, wait)
                .await
                .unwrap_or_else(|_| unreachable!("hung waiting until {what}"));
        }

        /// The pid of `parent`'s child process, once it has one.
        async fn child_of(parent: u32) -> u32 {
            use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
            let find = || {
                let mut sys = System::new();
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::All,
                    true,
                    ProcessRefreshKind::new(),
                );
                sys.processes()
                    .iter()
                    .find(|(_, process)| process.parent() == Some(Pid::from_u32(parent)))
                    .map(|(pid, _)| pid.as_u32())
            };
            wait_until("the parent starts its child", || find().is_some()).await;
            find().expect("the child is listed")
        }

        #[tokio::test]
        async fn stop_dispatch_run_kills_the_tree_and_writes_the_marker() {
            let (hub, _scratch, runs, folder) = dispatch_hub("stop-kills-tree");
            let tree = Tree::spawn();
            let parent = tree.pid();
            let parent_start = creation_filetime(parent).expect("the parent's start is read");
            let grandchild = child_of(parent).await;
            let grandchild_start =
                creation_filetime(grandchild).expect("the grandchild's start is read");
            runs.list_for_test("run-k", parent, Some(parent_start), Utc::now());
            let (out_tx, mut out_rx) = mpsc::unbounded_channel();
            let forwarder = spawn_dispatch_run_forwarder(Arc::clone(&runs), out_tx);
            let dispatch = hub
                .dispatch_runs
                .clone()
                .expect("the hub follows dispatch runs");

            let reply = stop(&dispatch, "run-k", Some("req-3".to_owned())).await;
            assert!(
                reply.is_none(),
                "a successful Stop sends no reply: {reply:?}"
            );
            wait_until("the parent and the grandchild are gone", || {
                liveness(parent, Some(parent_start), Utc::now()) == Liveness::Dead
                    && liveness(grandchild, Some(grandchild_start), Utc::now()) == Liveness::Dead
            })
            .await;
            assert!(
                marker_path(&folder, "run-k").exists(),
                "the marker is written"
            );

            let first = next_reply(&mut out_rx).await;
            let status = match &first {
                DaemonMessage::DispatchRunUpdated { run } if run.run_id == "run-k" => {
                    Some(run.status)
                }
                _ => None,
            };
            assert_eq!(status, Some(DispatchRunStatus::Stopping), "{first:?}");
            while let Ok(message) = out_rx.try_recv() {
                assert!(failure_of(&message).is_none(), "{message:?}");
            }
            forwarder.abort();
        }

        /// The ping an inner `cmd` left behind with `start /b`, found by its
        /// marker `-w` value once its parent has exited.
        fn marker_ping(marker: &str) -> Option<u32> {
            use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
            let mut sys = System::new();
            sys.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::new().with_cmd(UpdateKind::Always),
            );
            sys.processes()
                .iter()
                .find(|(pid, process)| {
                    process
                        .cmd()
                        .iter()
                        .any(|arg| arg.to_string_lossy() == marker)
                        && process
                            .parent()
                            .is_some_and(|parent| orphaned(pid.as_u32(), parent.as_u32()))
                })
                .map(|(pid, _)| pid.as_u32())
        }

        /// The marker ping once its parent has exited and `root`'s tree lists
        /// it.
        fn linked_marker_ping(root: u32, root_start: u64, marker: &str) -> Option<u32> {
            // The parent is seen gone before the tree is read, so the tree
            // can only list the ping through its console host.
            let pid = marker_ping(marker)?;
            proc_tree::windows::snapshot(root, root_start, &[])
                .expect("the process list")
                .is_some_and(|tree| tree.pids().contains(&pid))
                .then_some(pid)
        }

        /// A `cmd` root running a `ping` beside the marker ping its inner
        /// `cmd` left on the root's console with `start /b`, whose parent
        /// has exited. Dropping it ends the marker through a pinned handle
        /// and the root's tree with `taskkill`.
        struct LeafRig {
            tree: Tree,
            marker: Option<(u32, u64)>,
        }

        impl Drop for LeafRig {
            fn drop(&mut self) {
                if let Some((pid, created)) = self.marker
                    && let Ok(Some(leaf)) = proc_tree::windows::snapshot(pid, created, &[])
                {
                    let _ = leaf.kill(true);
                }
            }
        }

        #[test]
        fn a_parent_is_gone_once_its_pid_is_free_or_reused() {
            assert!(parent_gone(None, 20), "the pid is free");
            assert!(parent_gone(Some(30), 20), "a later process holds the pid");
            assert!(!parent_gone(Some(10), 20), "the parent still runs");
        }

        #[tokio::test]
        async fn stop_dispatch_run_ends_a_leaf_whose_parent_has_exited() {
            use std::os::windows::process::CommandExt as _;
            let (hub, _scratch, runs, _folder) = dispatch_hub("stop-orphan-leaf");
            let child = Command::new("cmd.exe")
                .raw_arg(r#"/d /c "cmd /d /c start /b ping -n 600 -w 24755 127.0.0.1 >nul & ping -n 601 127.0.0.1 >nul""#)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(::windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
                .spawn()
                .expect("cmd.exe starts");
            let mut rig = LeafRig {
                tree: Tree(child),
                marker: None,
            };
            let root = rig.tree.pid();
            let root_start = creation_filetime(root).expect("the root's start is read");
            // A console program records its console host a moment after it
            // starts, and until then a Stop cannot find the orphan, so the
            // rig is ready only once the tree lists it.
            let marker = wait_for("the marker ping is linked to the run's console", || {
                linked_marker_ping(root, root_start, "24755")
            })
            .await;
            let marker_start = creation_filetime(marker).expect("the marker's start is read");
            rig.marker = Some((marker, marker_start));
            runs.list_for_test("run-l", root, Some(root_start), Utc::now());
            let dispatch = hub
                .dispatch_runs
                .clone()
                .expect("the hub follows dispatch runs");

            let reply = stop(&dispatch, "run-l", Some("req-6".to_owned())).await;
            assert!(
                reply.is_none(),
                "a successful Stop sends no reply: {reply:?}"
            );
            wait_until("the marker ping is gone", || {
                liveness(marker, Some(marker_start), Utc::now()) == Liveness::Dead
            })
            .await;
        }

        #[tokio::test]
        async fn stop_with_an_unwritable_marker_kills_nothing() {
            let (mut hub, scratch) = test_hub("stop-unwritable-marker");
            // A file where the live-run folder should be: no marker fits in it.
            let folder = scratch.path().join("live");
            std::fs::write(&folder, b"").expect("the file in the folder's place is written");
            let runs = enable_dispatch_runs(&mut hub, folder.clone());
            let tree = Tree::spawn();
            let start = creation_filetime(tree.pid()).expect("the parent's start is read");
            runs.list_for_test("run-w", tree.pid(), Some(start), Utc::now());
            let dispatch = hub
                .dispatch_runs
                .clone()
                .expect("the hub follows dispatch runs");

            let reply = stop(&dispatch, "run-w", Some("req-5".to_owned()))
                .await
                .expect("a Stop that wrote no marker answers");
            assert_eq!(
                failure_of(&reply),
                Some((KILL_FAILED, Some("req-5"))),
                "{reply:?}"
            );
            let DaemonMessage::ActionFailed { detail, .. } = &reply else {
                unreachable!("checked above");
            };
            assert!(
                detail.starts_with("the stop marker could not be written: "),
                "{detail}"
            );
            assert_eq!(
                liveness(tree.pid(), Some(start), Utc::now()),
                Liveness::Alive,
                "nothing was killed"
            );
            assert!(
                runs.snapshots()
                    .iter()
                    .all(|run| run.status != DispatchRunStatus::Stopping),
                "the run is no longer stopping"
            );
        }

        #[tokio::test]
        async fn stop_dispatch_run_with_a_failed_guard_fails() {
            let (hub, _scratch, runs, folder) = dispatch_hub("stop-failed-guard");
            let tree = Tree::spawn();
            let start = creation_filetime(tree.pid()).expect("the parent's start is read");
            runs.list_for_test("run-g", tree.pid(), Some(start + 1), Utc::now());
            let mut events = runs.subscribe();
            let (out_tx, mut out_rx) = mpsc::unbounded_channel();

            dispatch_local(&hub, stop_message("run-g", "req-4"), &out_tx).await;
            let reply = next_reply(&mut out_rx).await;
            assert_eq!(
                failure_of(&reply),
                Some((ALREADY_ENDED, Some("req-4"))),
                "{reply:?}"
            );
            assert!(
                !marker_path(&folder, "run-g").exists(),
                "no marker is written"
            );
            assert!(events.try_recv().is_err(), "the run never showed Stopping");
            assert!(
                runs.snapshots()
                    .iter()
                    .all(|run| run.status != DispatchRunStatus::Stopping)
            );
            assert_eq!(
                liveness(tree.pid(), Some(start), Utc::now()),
                Liveness::Alive,
                "nothing was killed"
            );
        }
    }
}
