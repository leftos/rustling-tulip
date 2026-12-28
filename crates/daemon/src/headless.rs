//! Headless (`--print` / structured-JSON) driver.
//!
//! Generic over the agent: each [`agent_api::AgentPlugin`] owns its own
//! line parser via [`agent_api::AgentPlugin::parse_headless_line`].
//! `headless::spawn` wires stdout into that parser, applies the events it
//! yields to the session's record, and wires stderr into `recent_actions`;
//! the rest is agent-agnostic.

use crate::paths::Dirs;
use crate::session::{SessionRecord, SessionRegistry, push_recent_action};
use crate::stream_state::apply_event;
use agent_api::{AgentPlugin, AgentProcess, HeadlessEvent, ResolvedRows};
use anyhow::{Context as _, anyhow};
use protocol::{AgentId, SessionStatus};
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::{oneshot, watch};
use tracing::warn;

#[cfg(unix)]
use proc_tree::unix as run_tree;
#[cfg(windows)]
use proc_tree::windows as run_tree;

/// Which arm of the exit waiter's `select!` fired first.
enum Woke {
    /// The child exited on its own; carries its status code.
    Exited(Option<i32>),
    /// The kill channel resolved. `true` when a kill was actually requested,
    /// `false` when the sender was merely dropped.
    KillRequested(bool),
}

#[derive(Clone)]
pub struct HeadlessSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Agent kind. Drives which plugin's `parse_headless_line` parses
    /// stdout.
    pub agent: AgentId,
}

/// Shows the env's keys only: its values can hold resolved secrets.
impl std::fmt::Debug for HeadlessSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env_keys: Vec<&str> = self.env.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("HeadlessSpec")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("env_keys", &env_keys)
            .field("agent", &self.agent)
            .finish()
    }
}

pub struct HeadlessHandle {
    /// One-shot kill request handed to the exit-waiter task, which owns the
    /// `Child` outright. Deliberately *not* a mutex around the `Child`: the
    /// waiter has to hold the child across `wait().await` for the process's
    /// whole lifetime, so any lock it shared with `kill` would make a kill
    /// block until the child exited on its own — and by then the waiter has
    /// already reaped it, leaving nothing to signal.
    kill_tx: AsyncMutex<Option<oneshot::Sender<()>>>,
    /// Turns `true` once a requested kill has ended the child's process
    /// tree; the waiter drops its sender when the child has exited, whatever
    /// the reason. Every `kill` waits on it.
    ended: watch::Receiver<bool>,
    pid: Option<u32>,
}

impl HeadlessHandle {
    /// Ask the exit waiter to end the child and everything it started, and
    /// wait until it has (see [`TreeStop`]). The child's own exit is not
    /// waited for: the waiter reports its status through the registry. Only
    /// the first call sends the request; a call while the tree is being ended
    /// waits for the same end, and one after it, or after the child exited on
    /// its own, returns at once.
    pub async fn kill(&self) {
        let sender = self.kill_tx.lock().await.take();
        if let Some(tx) = sender {
            // `Err` means the waiter already finished: the child is gone and
            // there is nothing left to kill.
            let _ = tx.send(());
        }
        // `Err` means the waiter finished without a kill.
        let _ = self.ended.clone().wait_for(|ended| *ended).await;
    }

    /// Whether a kill has nothing left to wait for: the child's process tree
    /// has been ended, or the child has exited. Always so before the exit is
    /// recorded.
    pub(crate) fn finished(&self) -> bool {
        *self.ended.borrow() || self.ended.has_changed().is_err()
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }
}

/// Spawn the headless child and wire its stdout into the registry.
/// Returns immediately; the parser runs in a background task. `dirs` is where
/// the child's output is appended to its scrollback.
pub fn spawn(
    spec: &HeadlessSpec,
    registry: &Arc<SessionRegistry>,
    session_id: String,
    dirs: Dirs,
) -> anyhow::Result<Arc<HeadlessHandle>> {
    let plugin = agent_registry::plugin(&spec.agent)
        .ok_or_else(|| anyhow::anyhow!("no agent plugin `{}` is registered", spec.agent.0))?;
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.cwd)
        .env_clear()
        .envs(spec.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .with_context(|| format!("spawning {} for headless mode", spec.program))?;
    let pid = child.id();
    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
    let stderr = child.stderr.take().ok_or_else(|| anyhow!("no stderr"))?;

    let (kill_tx, kill_rx) = oneshot::channel();
    let (ended_tx, ended) = watch::channel(false);
    let handle = Arc::new(HeadlessHandle {
        kill_tx: AsyncMutex::new(Some(kill_tx)),
        ended,
        pid,
    });

    // stdout: parse the agent's headless output line by line. Also persist
    // each line to the scrollback file so the headless event log can be
    // replayed on reattach, under the session's scrollback gate so a discard
    // cannot recreate its dir.
    let registry_for_stdout = Arc::clone(registry);
    let session_for_stdout = session_id.clone();
    let dirs_for_stdout = dirs;
    let gate = registry.scrollback_gate(&session_id);
    let conversation = Arc::new(Mutex::new(None));
    let conversation_for_stdout = Arc::clone(&conversation);
    tokio::spawn(async move {
        let mut reader = BufReader::new(stdout).lines();
        loop {
            match reader.next_line().await {
                Ok(Some(line)) => {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let mut chunk = line.clone().into_bytes();
                    chunk.push(b'\n');
                    let over_cap = gate
                        .write(&dirs_for_stdout, &session_for_stdout, |writer| {
                            writer.write(&chunk)
                        })
                        .unwrap_or(false);
                    if over_cap {
                        gate.trim().await;
                    }
                    let events = plugin.parse_headless_line(&line);
                    for event in &events {
                        if let HeadlessEvent::SessionId(id) = event {
                            *crate::sync::lock(&conversation_for_stdout) = Some(id.clone());
                        }
                    }
                    if !events.is_empty() {
                        registry_for_stdout.update(&session_for_stdout, |rec| {
                            for event in events {
                                apply_headless_event(rec, event);
                            }
                        });
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    warn!(?err, "headless stdout read error");
                    break;
                }
            }
        }
        gate.close_writer();
    });

    // stderr: collect into recent_actions.
    let registry_for_stderr = Arc::clone(registry);
    let session_for_stderr = session_id.clone();
    tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            if !line.trim().is_empty() {
                registry_for_stderr.update(&session_for_stderr, |rec| {
                    push_recent_action(rec, format!("stderr: {line}"));
                });
            }
        }
    });

    let stop = TreeStop {
        plugin,
        rows: ResolvedRows::new(spec.env.clone()),
        conversation,
    };
    let registry_for_exit = Arc::clone(registry);
    tokio::spawn(async move {
        let exit = wait_for_exit(child, kill_rx, ended_tx, &stop, &session_id).await;
        record_exit(&registry_for_exit, &session_id, exit);
    });

    Ok(handle)
}

/// The exit waiter's wait: races the `child`'s natural exit, which ends
/// nothing, against a kill request, so [`HeadlessHandle::kill`] never reaches
/// for the child. A request is answered once the child's tree has been ended,
/// before the child's own exit is seen through, by `ended`, which is dropped
/// on return and so before the exit is recorded. Gives the child's exit code.
async fn wait_for_exit(
    mut child: Child,
    kill_rx: oneshot::Receiver<()>,
    ended: watch::Sender<bool>,
    stop: &TreeStop,
    session_id: &str,
) -> Option<i32> {
    let woke = tokio::select! {
        status = child.wait() => Woke::Exited(Some(reported_code(&status))),
        // `Err` means the handle was dropped without ever requesting a
        // kill; that must not terminate the child, so only `Ok` kills.
        recv = kill_rx => Woke::KillRequested(recv.is_ok()),
    };
    match woke {
        Woke::Exited(code) => return code,
        Woke::KillRequested(true) => {
            stop.end(&mut child, session_id).await;
            ended.send_replace(true);
        }
        Woke::KillRequested(false) => {}
    }
    Some(reported_code(&child.wait().await))
}

/// The code a headless exit reports: the child's own, else on Unix 128 plus
/// the number of the signal that ended it, and -1 when the wait failed.
fn reported_code(status: &std::io::Result<ExitStatus>) -> i32 {
    let Ok(status) = status else {
        return -1;
    };
    #[cfg(unix)]
    let signalled =
        std::os::unix::process::ExitStatusExt::signal(status).map(|signal| 128 + signal);
    #[cfg(not(unix))]
    let signalled = None;
    status.code().or(signalled).unwrap_or(-1)
}

/// What a requested kill needs to end a headless child with everything it
/// started. Not `Debug`: `rows` can hold resolved secrets.
struct TreeStop {
    plugin: &'static dyn AgentPlugin,
    /// The child's environment, which says where its agent keeps its records.
    rows: ResolvedRows,
    /// The child's own conversation id, once its output reported one.
    conversation: Arc<Mutex<Option<String>>>,
}

impl TreeStop {
    /// Ends `child`'s process tree, and the child alone when no tree is found
    /// or a member could not be ended or a process was left unsettled.
    async fn end(&self, child: &mut Child, session_id: &str) {
        match self.end_tree(child, session_id).await {
            Some(counts) if counts.failed == 0 => return,
            Some(counts) => warn!(
                %session_id,
                ended = counts.ended,
                gone = counts.gone,
                failed = counts.failed,
                unsettled = counts.unsettled,
                "some of the headless child's processes could not be ended"
            ),
            None => warn!(
                %session_id,
                "the headless child's process tree was not found; only the child is ended"
            ),
        }
        if !matches!(child.try_wait(), Ok(Some(_)))
            && let Err(err) = child.start_kill()
        {
            warn!(%session_id, ?err, "failed to kill headless child");
        }
    }

    /// Ends `child`'s process tree in a blocking task, sparing what
    /// [`spared`] names; `None` when no tree is found.
    ///
    /// The child is waited on meanwhile: on Unix it stays a zombie until it
    /// is reaped, which the kill would otherwise wait out.
    async fn end_tree(&self, child: &mut Child, session_id: &str) -> Option<proc_tree::Counts> {
        // Read while the child is unreaped, so the pid is still its own.
        let pid = child.id()?;
        let stamp = run_tree::created(pid)?;
        let (plugin, rows) = (self.plugin, self.rows.clone());
        let own = crate::sync::lock(&self.conversation).clone();
        let id = session_id.to_owned();
        let mut ending = tokio::task::spawn_blocking(move || {
            kill_tree(&id, pid, stamp, || {
                spared(&plugin.agent_processes(&rows), pid, own.as_deref())
            })
        });
        let ended = tokio::select! {
            ended = &mut ending => ended,
            _ = child.wait() => ending.await,
        };
        ended.unwrap_or_else(|err| {
            warn!(%session_id, %err, "ending the headless child's process tree failed");
            None
        })
    }
}

/// End the process tree of `root`, itself included, found while it runs as
/// the process `root_stamp` names, sparing what `protected` gives; then
/// `protected` is read afresh and the tree grown by what joined its members
/// since, read once more and those now spared dropped with all under them,
/// and ended again, for any a dying parent started. `None` when `root` is no longer that process or
/// the processes could not be listed; a second reading that failed counts as
/// one unsettled process.
fn kill_tree(
    session_id: &str,
    root: u32,
    root_stamp: u64,
    protected: impl Fn() -> Vec<proc_tree::Protected>,
) -> Option<proc_tree::Counts> {
    let mut tree = run_tree::snapshot(root, root_stamp, &protected()).unwrap_or_else(|err| {
        warn!(%session_id, root, %err, "the processes could not be listed to stop the headless child");
        None
    })?;
    let first = tree.kill(true);
    if let Err(err) = tree.rewalk(&protected()) {
        warn!(
            %session_id,
            root,
            %err,
            "the processes could not be listed again while stopping the headless child"
        );
    }
    // Read again: the re-walk can wait, and an agent started meanwhile is
    // to be spared.
    tree.release(&protected());
    let second = tree.kill(true);
    Some(proc_tree::Counts {
        ended: first.ended + second.ended,
        gone: first.gone,
        failed: second.failed,
        unsettled: second.unsettled,
    })
}

/// What a headless child's tree spares: every process in `listed`, each only
/// while its creation time is the stamp it records (by pid alone when it
/// records none), and this daemon. Not spared are the session's own: the
/// child `root`, and a process that holds the session's conversation `own`
/// and is no background copy, the program itself when `root` is a shim that
/// started it.
fn spared(listed: &[AgentProcess], root: u32, own: Option<&str>) -> Vec<proc_tree::Protected> {
    listed
        .iter()
        .filter(|process| process.pid != root)
        .filter(|process| process.background || own != Some(process.conversation_id.as_str()))
        .map(|process| (process.pid, process.started))
        .chain(std::iter::once((std::process::id(), None)))
        .collect()
}

/// Mark `session_id` stopped once its child exited with `exit`, then drop
/// its sidecar. A Stop claims the session (stopped, handle taken) before the
/// kill, so an exit after it is the kill's: no code of its own and no
/// attention, and so is the exit of a parked session. A child that exits on
/// its own records its code and asks for attention.
fn record_exit(registry: &SessionRegistry, session_id: &str, exit: Option<i32>) {
    let mut user_stopped = false;
    registry.update(session_id, |rec| {
        user_stopped =
            rec.is_inactive || (rec.headless.is_none() && rec.status == SessionStatus::Stopped);
        rec.status = SessionStatus::Stopped;
        rec.headless_stopping = None;
        if !user_stopped {
            rec.exit_code = exit;
        }
        push_recent_action(
            rec,
            format!(
                "exited with code {}",
                exit.map_or_else(|| "?".into(), |c| c.to_string())
            ),
        );
    });
    if !user_stopped {
        registry.fan_out_attention(session_id.to_owned(), protocol::AttentionReason::Stopped);
    }
    registry.delete_sidecar(session_id);
}

/// Apply one event a plugin read from its headless output to `rec`.
fn apply_headless_event(rec: &mut SessionRecord, event: HeadlessEvent) {
    let mut status = Some(rec.status);
    apply_event(
        event,
        &mut status,
        &mut rec.metrics,
        &mut rec.recent_actions,
    );
    if let Some(status) = status {
        rec.status = status;
    }
}

/// Real headless children for tests, each found through its own pid and
/// creation stamp and ended when the test is over.
#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
pub(crate) mod test_support {
    use super::*;
    use std::time::{Duration, Instant};

    /// A passing run never reaches this; it fires only when `kill` waits for the
    /// child's own exit or the exit waiter never runs. Sized in minutes, far above
    /// the longest scheduler stall measured here (31.8 s): raising a hang guard is
    /// free, while raising a must-beat bound only moves the flake.
    pub(crate) const HANG_GUARD: Duration = Duration::from_secs(120);

    /// A headless child that runs `command` in the platform's shell, with
    /// what that shell needs to find programs.
    pub(crate) fn shell_spec(command: &str) -> HeadlessSpec {
        let (program, args) = if cfg!(windows) {
            ("cmd", vec!["/d", "/c", command])
        } else {
            ("sh", vec!["-c", command])
        };
        HeadlessSpec {
            program: program.to_owned(),
            args: args.into_iter().map(str::to_owned).collect(),
            cwd: std::env::temp_dir(),
            env: ["PATH", "PATHEXT", "SystemRoot"]
                .into_iter()
                .filter_map(|name| Some((name.to_owned(), std::env::var(name).ok()?)))
                .collect(),
            agent: agent_registry::default_agent(),
        }
    }

    /// A process the test started, by pid and creation stamp.
    pub(crate) type Started = (u32, u64);

    /// Ends each process it holds, with its proven tree, when dropped, so a
    /// failed test leaves none of its own running.
    pub(crate) struct EndOnDrop(pub(crate) Vec<Started>);

    impl Drop for EndOnDrop {
        fn drop(&mut self) {
            for &(pid, stamp) in &self.0 {
                if let Ok(Some(tree)) = run_tree::snapshot(pid, stamp, &[]) {
                    let _ = tree.kill(true);
                }
            }
        }
    }

    /// The headless child behind `handle`, still running.
    pub(crate) fn started_root(handle: &HeadlessHandle) -> Started {
        let pid = handle.pid().expect("child reports a pid");
        (pid, run_tree::created(pid).expect("the child's stamp"))
    }

    /// The process in `root`'s proven tree, `root` aside, that has `arg` as
    /// one of its arguments and whose parent is running or not as
    /// `parent_runs` says.
    pub(crate) fn task_of(root: Started, arg: &str, parent_runs: bool) -> Option<Started> {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let tree = run_tree::snapshot(root.0, root.1, &[]).expect("the process list")?;
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::new().with_cmd(UpdateKind::Always),
        );
        let pid = tree.pids().into_iter().find(|&pid| {
            pid != root.0
                && sys.process(Pid::from_u32(pid)).is_some_and(|process| {
                    let parent = process.parent().and_then(|parent| sys.process(parent));
                    parent.is_some() == parent_runs
                        && process.cmd().iter().any(|found| found == arg)
                })
        })?;
        Some((pid, run_tree::created(pid)?))
    }

    /// What `find` gives once it gives something, failing as "hung" when it
    /// never does.
    pub(crate) async fn wait_for<T>(what: &str, find: impl Fn() -> Option<T>) -> T {
        let deadline = Instant::now() + HANG_GUARD;
        loop {
            if let Some(found) = find() {
                return found;
            }
            assert!(Instant::now() < deadline, "hung: {what}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub(crate) fn runs((pid, stamp): Started) -> bool {
        pid_is_alive(pid) && run_tree::created(pid) == Some(stamp)
    }

    /// The argument that names [`ChildWithTask`]'s task.
    pub(crate) const TASK_ARG: &str = "602";

    /// A headless child running one task, which exits with code 3 once the
    /// task is gone.
    pub(crate) struct ChildWithTask {
        pub(crate) handle: Arc<HeadlessHandle>,
        pub(crate) root: Started,
        pub(crate) task: Started,
        pub(crate) _guard: EndOnDrop,
    }

    impl ChildWithTask {
        /// Waits for the child and its task to be gone.
        pub(crate) async fn gone(&self) {
            for process in [self.root, self.task] {
                wait_for(&format!("process {} still runs", process.0), || {
                    (!runs(process)).then_some(())
                })
                .await;
            }
        }

        /// Ends the task alone, which was still running.
        pub(crate) fn end_task(&self) {
            end_running(self.task);
        }
    }

    /// The creation stamp of `pid`, a process the test holds.
    pub(crate) fn stamp_of(pid: u32) -> u64 {
        run_tree::created(pid).expect("the process's stamp")
    }

    /// Ends `process` through its proven tree; it must still run.
    pub(crate) fn end_running(process: Started) {
        let ended = run_tree::snapshot(process.0, process.1, &[])
            .expect("the process list")
            .expect("the process still runs")
            .kill(true);
        assert_eq!((ended.ended, ended.gone, ended.failed), (1, 0, 0));
    }

    /// Spawns a [`ChildWithTask`] as session `id`.
    pub(crate) async fn child_with_task(
        registry: &Arc<SessionRegistry>,
        dirs: &Dirs,
        id: &str,
    ) -> ChildWithTask {
        let command = if cfg!(windows) {
            "ping -n 602 127.0.0.1 >nul & exit 3"
        } else {
            "sleep 602; exit 3"
        };
        let handle = spawn(&shell_spec(command), registry, id.to_owned(), dirs.clone())
            .expect("spawn the headless child");
        let root = started_root(&handle);
        let mut guard = EndOnDrop(vec![root]);
        let task = wait_for("the child started no task", || {
            task_of(root, TASK_ARG, true)
        })
        .await;
        guard.0.push(task);
        ChildWithTask {
            handle,
            root,
            task,
            _guard: guard,
        }
    }

    pub(crate) fn pid_is_alive(pid: u32) -> bool {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
        let pid = Pid::from_u32(pid);
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::new(),
        );
        sys.process(pid).is_some()
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect/panic; failure messages aid debugging"
)]
mod tests {
    use super::test_support::*;
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    #[test]
    fn spec_debug_shows_env_keys_but_not_values() {
        let spec = HeadlessSpec {
            program: "claude".to_owned(),
            args: Vec::new(),
            cwd: PathBuf::from("."),
            env: vec![(
                "EXAMPLE_API_KEY".to_owned(),
                "sk-example-hunter2".to_owned(),
            )],
            agent: agent_registry::default_agent(),
        };
        let shown = format!("{spec:?}");
        assert!(shown.contains("EXAMPLE_API_KEY"), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    #[test]
    fn a_kill_spares_listed_agents_but_the_sessions_own_process() {
        let process = |pid, conversation: &str, background, started| AgentProcess {
            pid,
            conversation_id: conversation.to_owned(),
            background,
            started,
        };
        let listed = [
            process(100, "own", false, Some(1)),
            process(101, "own", false, Some(2)),
            process(102, "own", true, Some(3)),
            process(103, "other", false, Some(4)),
            process(104, "other", true, None),
        ];
        let daemon = (std::process::id(), None);
        assert_eq!(
            spared(&listed, 100, Some("own")),
            [(102, Some(3)), (103, Some(4)), (104, None), daemon]
        );
        // Before the child names its conversation only its pid is its own.
        assert_eq!(
            spared(&listed, 100, None),
            [
                (101, Some(2)),
                (102, Some(3)),
                (103, Some(4)),
                (104, None),
                daemon
            ]
        );
        assert_eq!(spared(&[], 100, Some("own")), [daemon]);
    }

    /// Per-test scratch config dir so sidecar writes don't collide.
    fn scratch_dirs() -> Dirs {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let tag = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("rt-headless-{}-{tag}", std::process::id()));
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

    /// The child must outlive every bound below. `spawn` gives it
    /// `Stdio::null()`, so `cmd /c pause` and `timeout` exit immediately; `ping`
    /// against loopback ignores stdin and sleeps ~1 s per echo.
    fn long_lived_spec() -> HeadlessSpec {
        let (program, args) = if cfg!(windows) {
            (
                "ping".to_string(),
                vec!["-n".to_string(), "600".to_string(), "127.0.0.1".to_string()],
            )
        } else {
            ("sleep".to_string(), vec!["600".to_string()])
        };
        HeadlessSpec {
            program,
            args,
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            agent: agent_registry::default_agent(),
        }
    }

    /// Whether `events` held a `Stopped` attention, draining it.
    fn stopped_attention(
        events: &mut tokio::sync::broadcast::Receiver<crate::session::SessionEvent>,
    ) -> bool {
        let mut seen = false;
        while let Ok(event) = events.try_recv() {
            if let crate::session::SessionEvent::Attention {
                reason: protocol::AttentionReason::Stopped,
                ..
            } = event
            {
                seen = true;
            }
        }
        seen
    }

    /// An exit status as the platform's `wait` gives it for a child that
    /// exited with `code`.
    fn exited(code: u8) -> ExitStatus {
        #[cfg(windows)]
        let status = std::os::windows::process::ExitStatusExt::from_raw(u32::from(code));
        #[cfg(unix)]
        let status = std::os::unix::process::ExitStatusExt::from_raw(i32::from(code) << 8);
        status
    }

    #[test]
    fn a_headless_exit_reports_a_code_for_every_way_it_ends() {
        assert_eq!(reported_code(&Ok(exited(0))), 0);
        assert_eq!(reported_code(&Ok(exited(3))), 3);
        let failed = std::io::Error::other("wait failed");
        assert_eq!(reported_code(&Err(failed)), -1);
        // A wait status holding only a signal number: SIGTERM.
        #[cfg(unix)]
        assert_eq!(
            reported_code(&Ok(std::os::unix::process::ExitStatusExt::from_raw(15))),
            143
        );
    }

    /// A Stop claims a headless session (stopped, handle taken) before the
    /// kill, so the killed child's exit sets no code and asks for no
    /// attention.
    #[tokio::test]
    async fn a_user_stop_of_a_headless_session_sends_no_attention_and_no_exit_code() {
        use crate::history::test_support::{record, sidecar_gone, write_meta_for};
        let dirs = scratch_dirs();
        let registry = SessionRegistry::new(dirs.clone());
        let mut rec = record("h1", protocol::SessionMode::Headless);
        rec.status = SessionStatus::Stopped;
        registry.insert(rec);
        write_meta_for(&dirs, "h1");
        let mut events = registry.subscribe();
        let handle = spawn(
            &long_lived_spec(),
            &registry,
            "h1".to_string(),
            dirs.clone(),
        )
        .expect("spawn long-lived headless child");

        tokio::time::timeout(HANG_GUARD, handle.kill())
            .await
            .expect("kill returns");
        sidecar_gone(&dirs, "h1").await;

        assert!(
            !stopped_attention(&mut events),
            "a user stop asks for no attention"
        );
        let rec = registry.get("h1").expect("still listed");
        assert_eq!(crate::sync::lock(&rec).exit_code, None);
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A headless child that exits on its own reports its code and asks
    /// for attention.
    #[tokio::test]
    async fn a_headless_self_exit_still_reports_its_code() {
        use crate::history::test_support::{record, sidecar_gone, write_meta_for};
        let dirs = scratch_dirs();
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("h2", protocol::SessionMode::Headless));
        write_meta_for(&dirs, "h2");
        let mut events = registry.subscribe();
        let (program, args) = if cfg!(windows) {
            ("cmd", vec!["/c", "exit", "3"])
        } else {
            ("sh", vec!["-c", "exit 3"])
        };
        let spec = HeadlessSpec {
            program: program.to_owned(),
            args: args.into_iter().map(str::to_owned).collect(),
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            agent: agent_registry::default_agent(),
        };
        let _handle =
            spawn(&spec, &registry, "h2".to_string(), dirs.clone()).expect("spawn headless child");

        sidecar_gone(&dirs, "h2").await;
        assert!(
            stopped_attention(&mut events),
            "a self-exit asks for attention"
        );
        let rec = registry.get("h2").expect("still listed");
        assert_eq!(crate::sync::lock(&rec).exit_code, Some(3));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A parked session's exit is the owner's doing, so it sets no code and
    /// asks for no attention, even when parking left its status Error.
    #[tokio::test]
    async fn a_parked_headless_exit_sends_no_attention() {
        use crate::history::test_support::{record, sidecar_gone, write_meta_for};
        let dirs = scratch_dirs();
        let registry = SessionRegistry::new(dirs.clone());
        let mut rec = record("h3", protocol::SessionMode::Headless);
        rec.status = SessionStatus::Error;
        rec.is_inactive = true;
        registry.insert(rec);
        write_meta_for(&dirs, "h3");
        let mut events = registry.subscribe();
        let (program, args) = if cfg!(windows) {
            ("cmd", vec!["/c", "exit", "3"])
        } else {
            ("sh", vec!["-c", "exit 3"])
        };
        let spec = HeadlessSpec {
            program: program.to_owned(),
            args: args.into_iter().map(str::to_owned).collect(),
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            agent: agent_registry::default_agent(),
        };
        let _handle =
            spawn(&spec, &registry, "h3".to_string(), dirs.clone()).expect("spawn headless child");

        sidecar_gone(&dirs, "h3").await;
        assert!(
            !stopped_attention(&mut events),
            "a parked session asks for no attention"
        );
        let rec = registry.get("h3").expect("still listed");
        assert_eq!(crate::sync::lock(&rec).exit_code, None);
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// Regression: the exit waiter used to hold a mutex around the `Child`
    /// across `wait().await`, so `kill` blocked for the child's entire
    /// remaining lifetime and then found the child already taken — a stop
    /// request neither returned promptly nor terminated anything.
    #[tokio::test]
    async fn kill_returns_promptly_and_terminates_the_child() {
        let dirs = scratch_dirs();
        let registry = SessionRegistry::new(dirs.clone());
        let handle = spawn(
            &long_lived_spec(),
            &registry,
            "headless-kill-test".to_string(),
            dirs,
        )
        .expect("spawn long-lived headless child");
        let pid = handle.pid().expect("child reports a pid");

        assert!(pid_is_alive(pid), "fixture exited before kill()");

        // The old 2 s must-beat bound was removed deliberately: a wall-clock
        // bound flakes under load. A `kill()` that blocks still fails at the
        // 120 s hang guard, which is a hang guard, not a promptness bound.
        if tokio::time::timeout(HANG_GUARD, handle.kill())
            .await
            .is_err()
        {
            force_kill(pid);
            panic!("kill() waited on the child instead of returning at once");
        }

        // The waiter does the terminate. Wait for the state it reaches -- the pid
        // gone -- never for a wall-clock window: a loaded machine may not run this
        // process for tens of seconds.
        let deadline = Instant::now() + HANG_GUARD;
        while pid_is_alive(pid) {
            assert!(
                Instant::now() < deadline,
                "child pid {pid} still alive {HANG_GUARD:?} after kill()"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Force-terminates the fixture when the hang guard fires, so a broken
    /// `kill` does not leave a child running for the rest of its ten minutes.
    fn force_kill(pid: u32) {
        let pid = pid.to_string();
        let (program, args) = if cfg!(windows) {
            ("taskkill", vec!["/PID", pid.as_str(), "/F"])
        } else {
            ("kill", vec!["-9", pid.as_str()])
        };
        // Best effort: the test is already failing, and the child may have
        // exited between the guard firing and this call.
        let _ = std::process::Command::new(program).args(args).status();
    }

    /// Killing after the child has already exited must not panic, hang, or
    /// double-signal. Repeat calls are no-ops.
    #[tokio::test]
    async fn kill_is_idempotent_and_safe_after_exit() {
        use crate::history::test_support::{record, sidecar_gone, write_meta_for};
        let dirs = scratch_dirs();
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record(
            "headless-idempotent",
            protocol::SessionMode::Headless,
        ));
        write_meta_for(&dirs, "headless-idempotent");
        let spec = HeadlessSpec {
            program: if cfg!(windows) { "cmd" } else { "true" }.to_string(),
            args: if cfg!(windows) {
                vec!["/c".to_string(), "exit".to_string()]
            } else {
                Vec::new()
            },
            cwd: std::env::temp_dir(),
            env: Vec::new(),
            agent: agent_registry::default_agent(),
        };
        let handle = spawn(
            &spec,
            &registry,
            "headless-idempotent".to_string(),
            dirs.clone(),
        )
        .expect("spawn short-lived headless child");
        // The exit waiter drops the sidecar once the child has exited, so the
        // kills below come after the exit.
        sidecar_gone(&dirs, "headless-idempotent").await;
        handle.kill().await;
        handle.kill().await;
    }

    /// Kills through `handle`, then waits for every one of `started` to be
    /// gone.
    async fn kill_and_wait_gone(handle: &HeadlessHandle, started: &[Started]) {
        tokio::time::timeout(HANG_GUARD, handle.kill())
            .await
            .expect("hung: kill() did not return");
        for &process in started {
            wait_for(&format!("process {} still runs", process.0), || {
                (!runs(process)).then_some(())
            })
            .await;
        }
    }

    /// The marker ping's parent has exited, so only the console it shares
    /// with the child links it to the child.
    #[cfg(windows)]
    #[tokio::test]
    async fn kill_ends_the_childs_tasks_and_one_whose_parent_has_exited() {
        let dirs = scratch_dirs();
        let registry = SessionRegistry::new(dirs.clone());
        let spec = shell_spec(
            "cmd /d /c start /b ping -n 600 -w 24763 127.0.0.1 >nul & ping -n 601 127.0.0.1 >nul",
        );
        let handle = spawn(&spec, &registry, "headless-tree".to_owned(), dirs)
            .expect("spawn the headless child");
        let root = started_root(&handle);
        let mut rig = EndOnDrop(vec![root]);
        let marker = wait_for("no marker ping without its parent", || {
            task_of(root, "24763", false)
        })
        .await;
        rig.0.push(marker);
        let sibling = wait_for("the child started no ping", || task_of(root, "601", true)).await;
        rig.0.push(sibling);

        kill_and_wait_gone(&handle, &[root, sibling, marker]).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn kill_ends_the_childs_tasks() {
        let dirs = scratch_dirs();
        let registry = SessionRegistry::new(dirs.clone());
        let handle = spawn(
            &shell_spec("sleep 600 & wait"),
            &registry,
            "headless-tree".to_owned(),
            dirs,
        )
        .expect("spawn the headless child");
        let root = started_root(&handle);
        let mut rig = EndOnDrop(vec![root]);
        let task = wait_for("the child started no sleep", || task_of(root, "600", true)).await;
        rig.0.push(task);

        kill_and_wait_gone(&handle, &[root, task]).await;
    }

    /// The kill reads the protected processes for its snapshot, for its
    /// re-walk and then for its release: the task, spared by the first
    /// reading and missing from the second, is in the third again, as an
    /// agent is that the kill learns of while it re-walks.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_process_protected_again_after_the_re_walk_is_spared() {
        let dirs = scratch_dirs();
        let registry = SessionRegistry::new(dirs.clone());
        let child = child_with_task(&registry, &dirs, "headless-rewalk").await;
        let (root, task) = (child.root, child.task);
        let readings = std::cell::Cell::new(0);

        let counts = kill_tree("headless-rewalk", root.0, root.1, || {
            readings.set(readings.get() + 1);
            if readings.get() == 2 {
                Vec::new()
            } else {
                vec![(task.0, Some(task.1))]
            }
        })
        .expect("the root is proven");

        // The root alone. It may still be terminating at the second kill, which
        // then counts it as failed.
        assert_eq!(counts.ended, 1, "{counts:?}");
        // Ends the task, and fails when the kill had ended it already.
        child.end_task();
    }

    /// A second caller during the kill waits for the same end, and one after
    /// it returns at once.
    #[tokio::test]
    async fn every_kill_waits_for_the_same_end() {
        let dirs = scratch_dirs();
        let registry = SessionRegistry::new(dirs.clone());
        let child = child_with_task(&registry, &dirs, "headless-two-kills").await;
        let mut first = Box::pin(child.handle.kill());
        assert!(futures::poll!(&mut first).is_pending(), "the first waits");
        let mut second = Box::pin(child.handle.kill());
        assert!(futures::poll!(&mut second).is_pending(), "the second waits");
        assert!(!child.handle.finished());

        tokio::time::timeout(HANG_GUARD, second)
            .await
            .expect("hung: the second kill() did not return");
        child.gone().await;
        assert!(futures::poll!(&mut first).is_ready(), "the first is over");
        assert!(child.handle.finished());
        let mut third = Box::pin(child.handle.kill());
        assert!(futures::poll!(&mut third).is_ready(), "nothing to wait for");
    }

    /// The test ends the task itself, which lets the child exit with a code
    /// of its own: a task already gone, or another code, means the drop ended
    /// something.
    #[tokio::test]
    async fn dropping_the_handle_ends_neither_the_child_nor_its_task() {
        use crate::history::test_support::{record, sidecar_gone, write_meta_for};
        let dirs = scratch_dirs();
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(record("headless-drop", protocol::SessionMode::Headless));
        write_meta_for(&dirs, "headless-drop");
        let ChildWithTask {
            handle,
            root,
            task,
            _guard,
        } = child_with_task(&registry, &dirs, "headless-drop").await;

        drop(handle);
        // The exit waiter takes its turn, and has the time several listings
        // take, before the task is looked at.
        for _ in 0..3 {
            let listed = tokio::task::spawn_blocking(move || task_of(root, TASK_ARG, true))
                .await
                .expect("the listing runs");
            assert_eq!(listed, Some(task), "the drop ended the child or its task");
        }

        end_running(task);
        sidecar_gone(&dirs, "headless-drop").await;
        let rec = registry.get("headless-drop").expect("still listed");
        assert_eq!(crate::sync::lock(&rec).exit_code, Some(3));
        let _ = std::fs::remove_dir_all(&dirs.config);
    }
}
