//! The Unix side: list processes with their start times and session ids,
//! select a proven root's tree, and end it pid by pid. A pid cannot be
//! pinned on Unix, so every action reads the process table again and touches
//! a member only while its start time is still the one recorded; no process
//! group is ever signalled.

use std::collections::{HashMap, HashSet};
use std::io;
use std::time::{Duration, Instant};

use sysinfo::{ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};

use crate::{Counts, Protected, Row, grow, leads, release, select, stamp_matches};

/// How long the members have to exit after SIGTERM before SIGKILL, and after
/// SIGKILL before they count as failed.
const KILL_GRACE: Duration = Duration::from_millis(500);

/// How often a wait reads the process table again.
const POLL: Duration = Duration::from_millis(20);

/// A proven root's tree, each member with the row it was selected by, top
/// down.
pub struct Snapshot {
    root: u32,
    members: Vec<Row>,
    /// The members last listed leading a session of their own, one they may
    /// have started after they were selected. Each member keeps the row it
    /// was selected by, since that is what links it to the tree.
    led: HashSet<u32>,
    /// Every process the snapshot listed.
    seen: Vec<Row>,
    /// Every process the last re-walk listed; empty before one.
    listed: Vec<Row>,
}

/// The start time of the process `pid` names, in whole seconds since the
/// epoch: the stamp [`snapshot`] takes; `None` when it is not listed or its
/// start time cannot be read. The caller must know the pid is still its
/// process: it has not reaped it.
#[must_use]
pub fn created(pid: u32) -> Option<u64> {
    let pid = sysinfo::Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::new(),
    );
    system
        .process(pid)
        .map(sysinfo::Process::start_time)
        .filter(|&start| start != 0)
}

/// The tree of `root` (see [`select`]), or `Ok(None)` when `root` is not
/// running or its start time does not match `root_stamp` (see
/// [`stamp_matches`]).
///
/// Every process is listed with its parent, its start time in whole seconds
/// since the epoch and its session id; a member is recorded with the row it
/// was selected by.
///
/// # Errors
///
/// None here: the process table read reports no failure. The signature is the
/// Windows side's, so a caller is the same on both.
pub fn snapshot(
    root: u32,
    root_stamp: u64,
    protected: &[Protected],
) -> io::Result<Option<Snapshot>> {
    let rows = list();
    let Some(root_row) = rows
        .iter()
        .find(|row| row.pid == root && stamp_matches(row.created, root_stamp))
        .copied()
    else {
        return Ok(None);
    };
    let mut tree = Snapshot {
        root,
        members: vec![root_row],
        led: HashSet::new(),
        seen: rows.clone(),
        listed: Vec::new(),
    };
    let pids = select(&rows, root, protected);
    tree.add(&rows, pids.into_iter());
    Ok(Some(tree))
}

impl Snapshot {
    /// The members' pids, top down, the root first.
    #[must_use]
    pub fn pids(&self) -> Vec<u32> {
        self.members.iter().map(|member| member.pid).collect()
    }

    /// Lists the processes again and adds every new one that joins a member
    /// still running with its recorded start time, or the session an exited
    /// member led (see [`grow`] and [`anchors`]), pruned by `protected`;
    /// nothing is selected afresh from the root. The members keep the rows
    /// they were selected by, exited or not; none is dropped or added twice.
    /// The listing is kept for [`Self::release`].
    ///
    /// # Errors
    ///
    /// None here, as for [`snapshot`].
    pub fn rewalk(&mut self, protected: &[Protected]) -> io::Result<()> {
        self.grow_over(list(), protected, exists);
        Ok(())
    }

    /// [`Self::rewalk`] over the listing `rows`, with `exists` answering
    /// whether a process has a pid. Each member `rows` still lists with its
    /// recorded start time first counts as leading the session it leads
    /// there: one selected between its fork and its `setsid` led none.
    fn grow_over(&mut self, rows: Vec<Row>, protected: &[Protected], exists: impl Fn(u32) -> bool) {
        let leading: HashSet<(u32, u64)> = rows
            .iter()
            .filter(|row| leads(row))
            .map(|row| (row.pid, row.created))
            .collect();
        let now_leading = self
            .members
            .iter()
            .filter(|member| leading.contains(&(member.pid, member.created)))
            .map(|member| member.pid);
        self.led.extend(now_leading);
        let anchors = anchors(&self.in_led_sessions(), &rows, exists);
        let pids = grow(&rows, &anchors, protected);
        self.add(&rows, pids.into_iter());
        self.listed = rows;
    }

    /// The members' rows, each in the session it was last listed leading.
    fn in_led_sessions(&self) -> Vec<Row> {
        self.members
            .iter()
            .map(|member| Row {
                session: if self.led.contains(&member.pid) {
                    Some(member.pid)
                } else {
                    member.session
                },
                ..*member
            })
            .collect()
    }

    /// Drops every member the selection from the root over the members,
    /// the snapshot's listing and the last re-walk's listing leaves out with `protected` (see
    /// [`release`]): fenced, under a fenced row, or on the path to one; the
    /// root stays unless it is fenced itself.
    pub fn release(&mut self, protected: &[Protected]) {
        let led: Vec<u32> = self.led.iter().copied().collect();
        let kept: HashSet<u32> = release(
            &self.members,
            &led,
            [&self.seen, &self.listed],
            self.root,
            protected,
        )
        .into_iter()
        .collect();
        self.members.retain(|member| kept.contains(&member.pid));
        self.led.retain(|pid| kept.contains(pid));
    }

    /// Waits up to `timeout` for the root to exit, answering whether it has:
    /// it has once no live process has its pid and start time.
    #[must_use]
    pub fn wait_root(&self, timeout: Duration) -> bool {
        let root: Vec<Row> = self
            .members
            .iter()
            .filter(|member| member.pid == self.root)
            .copied()
            .collect();
        wait_gone(&root, timeout).is_empty()
    }

    /// Ends every member still running with its recorded start time, the
    /// root only when `include_root`: SIGTERM to each, top down, up to
    /// [`KILL_GRACE`] for them to exit, then SIGKILL to each still running
    /// with its start time and up to [`KILL_GRACE`] again. Pid by pid only.
    #[must_use]
    pub fn kill(&self, include_root: bool) -> Counts {
        let live = live();
        let (running, gone): (Vec<Row>, Vec<Row>) = self
            .members
            .iter()
            .filter(|member| include_root || member.pid != self.root)
            .partition(|member| same(&live, member));
        signal_each(&running, libc::SIGTERM);
        let left = wait_gone(&running, KILL_GRACE);
        signal_each(&left, libc::SIGKILL);
        let failed = wait_gone(&left, KILL_GRACE).len();
        Counts {
            ended: running.len() - failed,
            gone: gone.len(),
            failed,
            unsettled: 0,
        }
    }

    /// Adds each of `pids` listed in `rows` and not a member yet.
    fn add(&mut self, rows: &[Row], pids: impl Iterator<Item = u32>) {
        let mut known: HashSet<u32> = self.members.iter().map(|member| member.pid).collect();
        let by_pid: HashMap<u32, Row> = rows.iter().map(|row| (row.pid, *row)).collect();
        for pid in pids {
            if let Some(row) = by_pid.get(&pid)
                && known.insert(pid)
            {
                self.members.push(*row);
            }
        }
    }
}

/// The members a re-walk over `rows` grows from: each `rows` still lists
/// under its pid with its recorded start time, and each that led its own
/// session and has exited, since a session keeps its id, and the id stays out
/// of reuse, while any process is left in it. It has exited when `rows` does
/// not hold its pid and `exists` finds no process with it: `rows` leaves out
/// a process whose start time cannot be read, such as another user's. One
/// whose pid now names a later process anchors no link, and neither does an
/// exited one that led no session.
fn anchors(members: &[Row], rows: &[Row], exists: impl Fn(u32) -> bool) -> Vec<Row> {
    let listed: HashMap<u32, u64> = rows.iter().map(|row| (row.pid, row.created)).collect();
    members
        .iter()
        .filter(|member| {
            listed.get(&member.pid).map_or_else(
                || leads(member) && !exists(member.pid),
                |&created| created == member.created,
            )
        })
        .copied()
        .collect()
}

/// Whether a live process has `pid`, another user's included: only the
/// kernel's "no such process" says none has. It asks for the session id
/// rather than sending signal 0, which on macOS also reaches a process that
/// has exited and is not reaped yet, though the listing no longer holds it.
/// On Linux such a process still has a session id, and reads as live until it
/// is reaped.
fn exists(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    // SAFETY: `getsid` only reads the pid; a missing process returns -1.
    let answer = unsafe { libc::getsid(pid) };
    answer != -1 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// The rows of `rows` still running with their start time after up to
/// `timeout`; empty as soon as none is.
fn wait_gone(rows: &[Row], timeout: Duration) -> Vec<Row> {
    let deadline = Instant::now() + timeout;
    loop {
        let live = live();
        let left: Vec<Row> = rows
            .iter()
            .filter(|row| same(&live, row))
            .copied()
            .collect();
        if left.is_empty() || Instant::now() >= deadline {
            return left;
        }
        std::thread::sleep(POLL);
    }
}

/// Whether `row`'s process still runs with the start time it was recorded
/// with.
fn same(live: &HashMap<u32, u64>, row: &Row) -> bool {
    live.get(&row.pid) == Some(&row.created)
}

/// Sends `signal` to each of `rows` by pid, never to pid 1 or below or to
/// this process.
fn signal_each(rows: &[Row], signal: libc::c_int) {
    let own = std::process::id();
    for row in rows.iter().filter(|row| row.pid != own) {
        let Ok(pid) = i32::try_from(row.pid) else {
            continue;
        };
        if pid > 1 {
            // SAFETY: `kill` only reads the pid and the signal number; a pid
            // already gone is an error that is ignored.
            unsafe {
                libc::kill(pid, signal);
            }
        }
    }
}

/// Every process the table lists (threads left out) with its parent, start
/// time and session id; a process whose start time cannot be read is left
/// out.
fn list() -> Vec<Row> {
    let system = processes();
    system
        .processes()
        .iter()
        .filter(|(_, process)| process.thread_kind().is_none() && process.start_time() != 0)
        .map(|(pid, process)| Row {
            pid: pid.as_u32(),
            parent: process.parent().map(sysinfo::Pid::as_u32),
            created: process.start_time(),
            console_host: None,
            session: session_of(pid.as_u32()),
            undecided: false,
        })
        .collect()
}

/// The start time of every running process that is not a zombie, by pid.
fn live() -> HashMap<u32, u64> {
    let system = processes();
    system
        .processes()
        .iter()
        .filter(|(_, process)| {
            process.thread_kind().is_none() && process.status() != ProcessStatus::Zombie
        })
        .map(|(pid, process)| (pid.as_u32(), process.start_time()))
        .filter(|&(_, start)| start != 0)
        .collect()
}

/// The process table, read afresh.
fn processes() -> System {
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::new());
    system
}

/// The session id of `pid`; `None` when it cannot be read.
fn session_of(pid: u32) -> Option<u32> {
    let pid = i32::try_from(pid).ok()?;
    // SAFETY: `getsid` only reads the pid; a missing process returns -1.
    let sid = unsafe { libc::getsid(pid) };
    u32::try_from(sid).ok().filter(|&sid| sid > 0)
}

#[cfg(all(test, unix))]
#[expect(
    clippy::expect_used,
    reason = "the test spawns its rig and finds its processes with expect"
)]
mod tests {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Child, Command, Stdio};

    use sysinfo::UpdateKind;

    use super::*;

    /// The bound on each wait in the test: a hang guard a passing run never
    /// comes near, failing as "hung".
    const HANG_GUARD: Duration = Duration::from_secs(60);

    /// The duration the marker sleep is started with, which finds it.
    const MARKER: &str = "24753";

    /// The rig's root and the marker sleep it leaves behind; dropping it
    /// sends SIGKILL to each, and to whatever else is in a session either led,
    /// by pid only while its start time still matches, then reaps the root.
    struct Rig {
        child: Child,
        root: Row,
        marker: Option<Row>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let listed = list();
            let reused = listed
                .iter()
                .any(|row| row.pid == self.root.pid && row.created != self.root.created);
            let marker = self.marker.map(|marker| marker.pid);
            let in_session = listed.iter().filter(|row| {
                (!reused && row.session == Some(self.root.pid))
                    || (row.session.is_some() && row.session == marker)
            });
            let live = live();
            let rows: Vec<Row> = self
                .marker
                .iter()
                .chain([&self.root])
                .chain(in_session)
                .filter(|row| same(&live, row))
                .copied()
                .collect();
            signal_each(&rows, libc::SIGKILL);
            let _ = self.child.wait();
        }
    }

    /// `sh` leading a session of its own, running `script` with `stdin` and
    /// `stdout`.
    fn start_rig(script: &str, stdin: Stdio, stdout: Stdio) -> Rig {
        let mut command = Command::new("sh");
        command
            .args(["-c", script])
            .stdin(stdin)
            .stdout(stdout)
            .stderr(Stdio::null());
        // SAFETY: the closure runs in the forked child before exec and calls
        // only `setsid`, which is async-signal-safe.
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
        let root = list()
            .into_iter()
            .find(|row| row.pid == pid)
            .expect("the unreaped root is listed");
        Rig {
            child,
            root,
            marker: None,
        }
    }

    /// The marker sleep in `root`'s session once its parent has exited: its
    /// parent is neither the root nor in the root's session.
    fn reparented_marker(root: &Row) -> Option<Row> {
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::new().with_cmd(UpdateKind::Always),
        );
        let rows = list();
        let session_of_row = |pid: u32| {
            rows.iter()
                .find(|row| row.pid == pid)
                .and_then(|row| row.session)
        };
        system
            .processes()
            .iter()
            .filter(|(_, process)| {
                process
                    .cmd()
                    .iter()
                    .any(|arg| arg.to_string_lossy() == MARKER)
            })
            .filter_map(|(pid, _)| rows.iter().find(|row| row.pid == pid.as_u32()).copied())
            .find(|row| {
                row.session == Some(root.pid)
                    && row.parent != Some(root.pid)
                    && row.parent.and_then(session_of_row) != Some(root.pid)
            })
    }

    #[test]
    fn a_member_whose_pid_now_names_a_later_process_anchors_nothing() {
        let row = |pid, parent, created| Row {
            pid,
            parent: Some(parent),
            created,
            console_host: None,
            session: None,
            undecided: false,
        };
        let members = [row(40, 2, 100), row(50, 40, 110)];
        let rows = [
            row(40, 2, 100),
            row(41, 40, 120),
            row(50, 1, 300),
            row(51, 50, 310),
        ];
        let anchors = anchors(&members, &rows, |_| false);
        assert_eq!(anchors, [row(40, 2, 100)]);
        assert_eq!(grow(&rows, &anchors, &[]), [41]);
    }

    /// A row of `pid` created at `created` in `session`, whose parent is
    /// pid 1, as an orphan's is.
    fn orphan(pid: u32, created: u64, session: u32) -> Row {
        Row {
            pid,
            parent: Some(1),
            created,
            console_host: None,
            session: Some(session),
            undecided: false,
        }
    }

    #[test]
    fn an_exited_session_leader_still_anchors_its_session() {
        let leader = orphan(40, 100, 40);
        let rows = [orphan(41, 120, 40), orphan(60, 120, 60)];
        let anchors = anchors(&[leader], &rows, |_| false);
        assert_eq!(grow(&rows, &anchors, &[]), [41]);
    }

    #[test]
    fn a_session_leader_whose_pid_was_reused_anchors_nothing() {
        let leader = orphan(40, 100, 40);
        let rows = [orphan(40, 110, 40), orphan(41, 120, 40)];
        let anchors = anchors(&[leader], &rows, |_| false);
        assert_eq!(grow(&rows, &anchors, &[]), [0; 0]);
    }

    #[test]
    fn an_exited_member_that_led_no_session_anchors_nothing() {
        let member = orphan(40, 100, 30);
        let rows = [orphan(41, 120, 40), orphan(42, 120, 30)];
        let anchors = anchors(&[member], &rows, |_| false);
        assert_eq!(grow(&rows, &anchors, &[]), [0; 0]);
    }

    #[test]
    fn a_session_row_created_before_its_exited_leader_does_not_join() {
        let leader = orphan(40, 100, 40);
        let rows = [orphan(41, 99, 40), orphan(42, 100, 40)];
        let anchors = anchors(&[leader], &rows, |_| false);
        assert_eq!(grow(&rows, &anchors, &[]), [42]);
    }

    #[test]
    fn an_exited_leaders_session_with_a_protected_row_on_it_gives_nothing() {
        let leader = orphan(40, 100, 40);
        let rows = [orphan(41, 120, 40), orphan(42, 120, 40)];
        let anchors = anchors(&[leader], &rows, |_| false);
        assert_eq!(grow(&rows, &anchors, &[(42, Some(120))]), [0; 0]);
    }

    #[test]
    fn an_unlisted_leader_whose_pid_a_process_still_has_anchors_nothing() {
        let leader = orphan(40, 100, 40);
        let rows = [orphan(41, 120, 40)];
        assert_eq!(anchors(&[leader], &rows, |pid| pid == 40), []);
        assert_eq!(anchors(&[leader], &rows, |_| false), [leader]);
    }

    #[test]
    fn only_a_pid_no_process_has_does_not_exist() {
        assert!(exists(std::process::id()));
        assert!(exists(1), "another user's process exists");
        let mut child = Command::new("true").spawn().expect("true starts");
        let pid = child.id();
        child.wait().expect("the child is reaped");
        assert!(!exists(pid), "the reaped child {pid}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_exited_process_nobody_has_reaped_yet_does_not_exist() {
        let mut child = Command::new("true").spawn().expect("true starts");
        let pid = child.id();
        // SAFETY: `info` is a valid out pointer, and WNOWAIT leaves the
        // exited child for `child.wait` to reap.
        let waited = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(
                libc::P_PID,
                pid,
                &raw mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        let unreaped = exists(pid);
        child.wait().expect("the child is reaped");
        assert_eq!(waited, 0, "the child was waited for");
        assert!(!unreaped, "the exited child {pid}");
    }

    /// The root of the pure trees, leading its own session.
    const ROOT: u32 = 10;

    /// A tree of the root and member 40, an orphan that joined through the
    /// root's session, and the root's row.
    fn tree_with_an_orphan() -> (Snapshot, Row) {
        let root = orphan(ROOT, 100, ROOT);
        let members = vec![root, orphan(40, 110, ROOT)];
        let tree = Snapshot {
            root: ROOT,
            seen: members.clone(),
            members,
            led: HashSet::new(),
            listed: Vec::new(),
        };
        (tree, root)
    }

    #[test]
    fn a_running_member_that_started_a_session_brings_it_in_and_release_keeps_both() {
        let (mut tree, root) = tree_with_an_orphan();
        let rows = vec![root, orphan(40, 110, 40), orphan(41, 120, 40)];
        tree.grow_over(rows, &[], |_| false);
        assert_eq!(tree.pids(), [ROOT, 40, 41]);
        tree.release(&[]);
        assert_eq!(tree.pids(), [ROOT, 40, 41]);
    }

    #[test]
    fn a_member_that_started_a_session_and_exited_still_anchors_it() {
        let (mut tree, root) = tree_with_an_orphan();
        tree.grow_over(vec![root, orphan(40, 110, 40)], &[], |_| false);
        tree.grow_over(vec![root], &[], |_| false);
        tree.grow_over(vec![root, orphan(41, 120, 40)], &[], |_| false);
        assert_eq!(tree.pids(), [ROOT, 40, 41]);
        tree.release(&[]);
        assert_eq!(tree.pids(), [ROOT, 40, 41]);
    }

    #[test]
    fn a_later_process_under_a_members_pid_gives_the_member_no_session() {
        let (mut tree, root) = tree_with_an_orphan();
        let reused = vec![root, orphan(40, 115, 40), orphan(41, 120, 40)];
        tree.grow_over(reused, &[], |_| false);
        tree.grow_over(vec![root, orphan(41, 120, 40)], &[], |_| false);
        assert_eq!(tree.pids(), [ROOT, 40]);
    }

    #[test]
    fn a_protected_row_in_the_old_or_the_new_session_releases_the_member() {
        for session in [ROOT, 40] {
            let (mut tree, root) = tree_with_an_orphan();
            let mut rows = vec![root, orphan(40, 110, 40), orphan(41, 120, 40)];
            tree.grow_over(rows.clone(), &[], |_| false);
            rows.push(orphan(50, 130, session));
            tree.grow_over(rows, &[(50, Some(130))], |_| false);
            tree.release(&[(50, Some(130))]);
            assert_eq!(tree.pids(), [ROOT], "protected in session {session}");
        }
    }

    #[test]
    fn a_member_listed_before_its_setsid_anchors_the_session_it_then_leads() {
        use std::io::{BufRead as _, BufReader, Write as _};

        // The child names itself, and on each line it reads takes one step:
        // setsid, then a sleep left behind. The root says when it is reaped.
        let script = r#"perl -MPOSIX -e '
$| = 1;
print "$$\n";
<STDIN>;
POSIX::setsid();
print "led\n";
<STDIN>;
my $task = fork();
if (!$task) { open(STDOUT, ">", "/dev/null"); exec "sleep", "24756"; }
print "$task\n";'
echo reaped
sleep 601"#;
        let mut rig = start_rig(script, Stdio::piped(), Stdio::piped());
        let mut stdin = rig.child.stdin.take().expect("the root's stdin");
        let stdout = rig.child.stdout.take().expect("the root's stdout");
        let mut lines = BufReader::new(stdout).lines();
        let mut said = || lines.next().expect("a line").expect("the rig's output");

        let child: u32 = said().parse().expect("the child's pid");
        rig.marker = list().into_iter().find(|row| row.pid == child);
        let mut tree = snapshot(rig.root.pid, rig.root.created, &[])
            .expect("the process list")
            .expect("the root is proven");
        assert!(tree.pids().contains(&child), "the child is a member");
        writeln!(stdin).expect("the child is told to lead a session");
        assert_eq!(said(), "led");
        tree.rewalk(&[]).expect("the process list");
        writeln!(stdin).expect("the child is told to start its task");
        let task: u32 = said().parse().expect("the task's pid");
        assert_eq!(said(), "reaped");

        tree.rewalk(&[]).expect("the process list");
        assert!(tree.pids().contains(&task), "{task} joins");
        tree.release(&[]);
        assert!(tree.pids().contains(&task), "{task} is kept");
    }

    #[test]
    fn a_task_started_after_the_snapshot_joins_once_its_session_leader_is_gone() {
        use std::io::{BufRead as _, BufReader, Write as _};

        let script = "read go; sleep 24755 >/dev/null 2>&1 & echo $!";
        let mut rig = start_rig(script, Stdio::piped(), Stdio::piped());
        let mut tree = snapshot(rig.root.pid, rig.root.created, &[])
            .expect("the process list")
            .expect("the root is proven");

        let mut stdin = rig.child.stdin.take().expect("the root's stdin");
        writeln!(stdin).expect("the root is told to go on");
        let stdout = rig.child.stdout.take().expect("the root's stdout");
        let mut line = String::new();
        BufReader::new(stdout)
            .read_line(&mut line)
            .expect("the root names its task");
        let task: u32 = line.trim().parse().expect("the task's pid");
        rig.child.wait().expect("the root is reaped");
        assert!(
            !tree.pids().contains(&task),
            "the task started after the snapshot"
        );

        tree.rewalk(&[]).expect("the process list");

        assert!(
            tree.pids().contains(&task),
            "task {task} not in {:?}",
            tree.pids()
        );
    }

    #[test]
    fn a_reparented_task_joins_through_the_session_and_the_tree_ends() {
        let script = format!("(sleep {MARKER} &); sleep 601");
        let mut rig = start_rig(&script, Stdio::null(), Stdio::null());
        let root = rig.root;
        let deadline = Instant::now() + HANG_GUARD;
        let marker = loop {
            if let Some(marker) = reparented_marker(&root) {
                break marker;
            }
            assert!(
                Instant::now() < deadline,
                "hung: no reparented marker sleep ran in the root's session within 60 s"
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        rig.marker = Some(marker);

        let unproven = snapshot(root.pid, root.created + 3, &[]).expect("the process list");
        assert!(unproven.is_none());
        let tree = snapshot(root.pid, root.created, &[])
            .expect("the process list")
            .expect("the root is proven");
        assert!(
            tree.pids().contains(&marker.pid),
            "marker {} not in {:?}",
            marker.pid,
            tree.pids()
        );

        let _counts = tree.kill(true);
        let deadline = Instant::now() + HANG_GUARD;
        loop {
            let _ = rig.child.try_wait();
            let left = wait_gone(&tree.members, Duration::ZERO);
            if left.is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "hung: members {left:?} still run after the hang guard"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
